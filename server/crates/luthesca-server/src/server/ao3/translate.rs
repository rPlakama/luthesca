//! Per-account AO3 translation preferences and chapter translation jobs.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Extension, Json, Path, Query, State};
use axum::routing::{get, post};
use luthesca_ao3::{TranslateScope, TranslationPrefsUpdate, TranslationPrefsView};
use serde::Deserialize;
use serde_json::{Value, json};

use super::map_ao3_error;
use super::runtime::{normalize_engine_kind, translation_progress_payload};
use crate::formats::RenderPipeline;
use crate::server::auth::Authenticated;
use crate::server::catalog::load_work;
use crate::server::chapter_cache;
use crate::server::media::work_record;
use crate::server::services::Services;
use crate::server::{ApiError, AppState};

pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/ao3/translation/prefs",
            get(get_prefs).patch(patch_prefs),
        )
        .route(
            "/api/v1/ao3/translation/jobs",
            get(get_translation_jobs).delete(cancel_active_translation),
        )
        .route(
            "/api/v1/ao3/works/{id}/translate",
            post(translate_work).delete(cancel_work_translation),
        )
        .route(
            "/api/v1/ao3/works/{id}/chapters/{idx}/translate",
            post(start_translation).delete(cancel_translation),
        )
        .route(
            "/api/v1/works/{id}/translate",
            post(translate_local_work).delete(cancel_work_translation),
        )
        .route(
            "/api/v1/works/{id}/chapters/{idx}/translate",
            post(start_local_chapter_translation).delete(cancel_translation),
        )
}

async fn get_prefs(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let prefs = svc
        .get_translation_prefs(aid)
        .await
        .map_err(|e| map_ao3_error("ao3 get translation prefs", e))?;
    let cfg = services.ao3.config_snapshot().await;
    Ok(Json(prefs_response(&prefs, &cfg)))
}

#[derive(Debug, Default, Deserialize)]
#[serde(untagged)]
enum GlossaryInput {
    #[default]
    Empty,
    Pairs(Vec<(String, String)>),
    Map(BTreeMap<String, String>),
}

impl GlossaryInput {
    fn into_pairs(self) -> Vec<(String, String)> {
        match self {
            Self::Empty => Vec::new(),
            Self::Pairs(v) => v,
            Self::Map(m) => m.into_iter().collect(),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct PatchPrefsBody {
    target_lang: Option<String>,
    #[serde(alias = "engine_kind")]
    engine: Option<String>,
    #[serde(alias = "endpoint_url")]
    endpoint: Option<String>,
    model: Option<String>,
    api_key: Option<String>,
    #[serde(default)]
    clear_api_key: bool,
    use_admin_default: Option<bool>,
    translate_notes: Option<bool>,
    glossary: Option<GlossaryInput>,
}

async fn patch_prefs(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Json(body): Json<PatchPrefsBody>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let current = svc
        .get_translation_prefs(aid)
        .await
        .map_err(|e| map_ao3_error("ao3 load current translation prefs", e))?;

    let api_key = if body.clear_api_key {
        Some(None)
    } else {
        body.api_key
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .map(Some)
    };

    let update = TranslationPrefsUpdate {
        target_lang: body.target_lang.unwrap_or(current.target_lang),
        engine_kind: body
            .engine
            .map(|e| normalize_engine_kind(&e))
            .unwrap_or(current.engine_kind),
        endpoint_url: body.endpoint.unwrap_or(current.endpoint_url),
        model: body.model.unwrap_or(current.model),
        api_key,
        use_admin_default: body.use_admin_default.unwrap_or(current.use_admin_default),
        translate_notes: body.translate_notes.unwrap_or(current.translate_notes),
        glossary: body
            .glossary
            .map(GlossaryInput::into_pairs)
            .unwrap_or(current.glossary),
    };

    let saved = svc
        .save_translation_prefs(aid, &update)
        .await
        .map_err(|e| map_ao3_error("ao3 save translation prefs", e))?;
    let cfg = services.ao3.config_snapshot().await;
    Ok(Json(prefs_response(&saved, &cfg)))
}

fn prefs_response(prefs: &TranslationPrefsView, cfg: &luthesca_ao3::Ao3Config) -> Value {
    let admin_default_engine = cfg.default_translation.as_ref().map(|d| {
        if d.model.is_empty() {
            d.engine_kind.clone()
        } else {
            format!("{} ({})", d.engine_kind, d.model)
        }
    });
    let glossary_map: BTreeMap<&str, &str> = prefs
        .glossary
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    json!({
        "prefs": {
            "target_lang": prefs.target_lang,
            "engine": prefs.engine_kind,
            "engine_kind": prefs.engine_kind,
            "endpoint": prefs.endpoint_url,
            "endpoint_url": prefs.endpoint_url,
            "model": prefs.model,
            "has_api_key": prefs.has_api_key,
            "use_admin_default": prefs.use_admin_default,
            "translate_notes": prefs.translate_notes,
            "glossary": glossary_map,
            "admin_default_engine": admin_default_engine,
        },
        "admin_default_engine": admin_default_engine,
    })
}

#[derive(Debug, Default, Deserialize)]
struct JobsQuery {
    limit: Option<i64>,
}

async fn get_translation_jobs(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Query(query): Query<JobsQuery>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let active = svc
        .translation_status(aid)
        .map(|p| translation_progress_payload(&p));
    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let audit = svc
        .list_translation_audit(aid, limit)
        .await
        .map_err(|e| map_ao3_error("list translation audit", e))?;
    Ok(Json(json!({
        "active": active,
        "audit": audit,
    })))
}

async fn cancel_active_translation(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let cancelled = svc.cancel_translation(aid);
    Ok(Json(json!({ "ok": true, "cancelled": cancelled })))
}

#[derive(Debug, Default, Deserialize)]
struct TranslateWorkBody {
    chapter_idx: Option<usize>,
    scope: Option<TranslateScope>,
}

async fn translate_work(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path(work_id): Path<String>,
    body: Option<Json<TranslateWorkBody>>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let parsed = body.map(|Json(b)| b).unwrap_or_default();
    let scope = parsed.scope.unwrap_or(TranslateScope::FirstChapter);
    let (translation, progress) = svc
        .translate_work(aid, &work_id, parsed.chapter_idx, scope)
        .await
        .map_err(|e| map_ao3_error("ao3 translate work", e))?;
    Ok(Json(json!({
        "translation": translation,
        "progress": progress.as_ref().map(translation_progress_payload),
    })))
}

async fn cancel_work_translation(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path(_work_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let cancelled = svc.cancel_translation(aid);
    Ok(Json(json!({ "ok": true, "cancelled": cancelled })))
}

async fn start_translation(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path((work_id, idx)): Path<(String, usize)>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let progress = svc
        .start_translation(aid, &work_id, idx)
        .await
        .map_err(|e| map_ao3_error("ao3 start translation", e))?;
    Ok(Json(translation_progress_payload(&progress)))
}

async fn cancel_translation(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path((_work_id, _idx)): Path<(String, usize)>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let cancelled = svc.cancel_translation(aid);
    Ok(Json(json!({ "ok": true, "cancelled": cancelled })))
}

async fn load_local_chapter_html(
    state: &AppState,
    services: &Services,
    work: &crate::server::catalog::WorkAccess,
    chapter_idx: u32,
) -> Result<String, ApiError> {
    let adapter = services
        .formats
        .get_by_format_id(&work.format)
        .ok_or(ApiError::NotFound)?;
    let record = work_record(work);
    let cached = chapter_cache::load_or_read(
        &state.databases.media,
        &adapter,
        &record,
        chapter_idx,
        work.fs_mtime_ns,
        work.fs_size,
    )
    .await
    .map_err(|e| {
        tracing::error!(error = %e, work_id = %work.id, chapter_idx, "load local chapter for translation");
        ApiError::Internal
    })?;
    Ok(
        chapter_cache::chapter_response(work.id.clone(), cached.chapter)
            .chapter
            .html,
    )
}

async fn load_local_work_meta(
    state: &AppState,
    work_id: &str,
) -> Result<(String, Option<String>, Option<String>), ApiError> {
    let row: (String, Option<String>, Option<String>) =
        sqlx::query_as("SELECT title, summary, language FROM works WHERE id = ?1")
            .bind(work_id)
            .fetch_optional(&state.databases.library_read)
            .await
            .map_err(|e| ApiError::database("load local work meta for translation", e))?
            .ok_or(ApiError::NotFound)?;
    Ok(row)
}

async fn translate_local_work(
    State(state): State<AppState>,
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path(work_id): Path<String>,
    body: Option<Json<TranslateWorkBody>>,
) -> Result<Json<Value>, ApiError> {
    let work = load_work(&state, &session.account, &work_id).await?;
    let is_pdf_reflow = work.format == "pdf";
    if work.pipeline != RenderPipeline::Text && !is_pdf_reflow {
        return Err(ApiError::BadRequest("work is not a reflowable document"));
    }
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let (title, summary, language) = load_local_work_meta(&state, &work_id).await?;
    let parsed = body.map(|Json(b)| b).unwrap_or_default();
    let scope = parsed.scope.unwrap_or(TranslateScope::FirstChapter);
    let requested_idx = parsed.chapter_idx.unwrap_or(1).max(1);
    let max_chapters = if is_pdf_reflow && work.chapter_count == 0 {
        work.page_count.max(1).div_ceil(15)
    } else {
        work.chapter_count.max(1)
    };
    let cache_id = format!("local:{work_id}");
    let cached_set: std::collections::HashSet<i64> = if scope == TranslateScope::Remaining {
        svc.get_cached_work_translation(aid, &cache_id, &title, summary.as_deref())
            .await
            .ok()
            .flatten()
            .map(|c| c.translated_chapters.into_iter().collect())
            .unwrap_or_default()
    } else {
        std::collections::HashSet::new()
    };

    let mut chapters: Vec<(i64, String)> = Vec::new();
    match scope {
        TranslateScope::FirstChapter => {
            let clamped = u32::try_from(requested_idx)
                .unwrap_or(1)
                .clamp(1, max_chapters);
            if let Ok(html) = load_local_chapter_html(&state, &services, &work, clamped).await {
                chapters.push((i64::from(clamped), html));
            }
        }
        TranslateScope::FullWork | TranslateScope::RetranslateAll => {
            for idx in 1..=max_chapters {
                if let Ok(html) = load_local_chapter_html(&state, &services, &work, idx).await {
                    chapters.push((i64::from(idx), html));
                }
            }
        }
        TranslateScope::Remaining => {
            for idx in 1..=max_chapters {
                if !cached_set.contains(&i64::from(idx))
                    && let Ok(html) = load_local_chapter_html(&state, &services, &work, idx).await
                {
                    chapters.push((i64::from(idx), html));
                }
            }
        }
    }

    let force = scope == TranslateScope::RetranslateAll;
    let (translation, progress) = svc
        .translate_raw_work(
            aid,
            &cache_id,
            &title,
            summary.as_deref(),
            language.as_deref(),
            chapters,
            force,
        )
        .await
        .map_err(|e| map_ao3_error("local translate work", e))?;
    Ok(Json(json!({
        "translation": translation,
        "progress": progress.as_ref().map(translation_progress_payload),
    })))
}

async fn start_local_chapter_translation(
    State(state): State<AppState>,
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path((work_id, idx)): Path<(String, usize)>,
) -> Result<Json<Value>, ApiError> {
    let work = load_work(&state, &session.account, &work_id).await?;
    let is_pdf_reflow = work.format == "pdf";
    if work.pipeline != RenderPipeline::Text && !is_pdf_reflow {
        return Err(ApiError::BadRequest("work is not a reflowable document"));
    }
    let chapter_idx = u32::try_from(idx).map_err(|_| ApiError::NotFound)?;
    if chapter_idx == 0 {
        return Err(ApiError::NotFound);
    }
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let (title, _summary, language) = load_local_work_meta(&state, &work_id).await?;
    let body_html = load_local_chapter_html(&state, &services, &work, chapter_idx).await?;
    let cache_id = format!("local:{work_id}");
    let progress = svc
        .start_raw_chapter_translation(aid, &cache_id, &title, language.as_deref(), idx, body_html)
        .await
        .map_err(|e| map_ao3_error("local start chapter translation", e))?;
    Ok(Json(translation_progress_payload(&progress)))
}
