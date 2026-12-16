//! Per-account AO3 translation preferences and chapter translation jobs.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Extension, Json, Path};
use axum::routing::{get, post};
use luthesca_ao3::{TranslationPrefsUpdate, TranslationPrefsView};
use serde::Deserialize;
use serde_json::{Value, json};

use super::map_ao3_error;
use super::runtime::{normalize_engine_kind, translation_progress_payload};
use crate::server::auth::Authenticated;
use crate::server::services::Services;
use crate::server::{ApiError, AppState};

pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/ao3/translation/prefs",
            get(get_prefs).patch(patch_prefs),
        )
        .route(
            "/api/v1/ao3/works/{id}/translate",
            post(translate_work).delete(cancel_work_translation),
        )
        .route(
            "/api/v1/ao3/works/{id}/chapters/{idx}/translate",
            post(start_translation).delete(cancel_translation),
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
struct TranslateWorkBody {
    chapter_idx: Option<usize>,
}

async fn translate_work(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path(work_id): Path<String>,
    body: Option<Json<TranslateWorkBody>>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let chapter_idx = body.and_then(|Json(b)| b.chapter_idx);
    let (translation, progress) = svc
        .translate_work(aid, &work_id, chapter_idx)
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
