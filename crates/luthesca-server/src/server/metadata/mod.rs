//! Admin metadata matching API routes.
//!
//! Mounted inside [`super::api_router`] so every mutating route is protected by
//! the CSRF/Origin/`Sec-Fetch-Site` middleware and the [`Admin`] extractor.

pub mod apply;
mod review;
pub mod runtime;
pub mod worker;

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::{Extension, Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, patch, post};
use luthesca_metadata::{
    MatchPolicy, MatchQuery, MediaKind, MetadataCandidate, MetadataError, ProviderHealth,
    ProviderId, TargetKind, fetch_cover_image, parse_magic_input, score_candidate,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub use runtime::{
    MatchQueueStats, MetadataConfig, MetadataConfigPatch, MetadataConfigView, MetadataDiagnostics,
    MetadataRuntime,
};
pub use worker::MetadataMatchNotice;

use crate::search;
use crate::server::auth::Admin;
use crate::server::services::{Services, now_ms};
use crate::server::{ApiError, AppState};

/// Complete Admin Metadata routes.
pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/admin/external/metadata",
            get(get_config).patch(patch_config),
        )
        .route(
            "/api/v1/admin/external/metadata/providers/{id}/ping",
            post(ping_provider),
        )
        .route(
            "/api/v1/admin/libraries/{id}/metadata",
            patch(patch_library_metadata),
        )
        .route("/api/v1/admin/metadata/match", post(trigger_match))
        .route("/api/v1/admin/metadata/queue/clear", post(clear_queue))
        .route("/api/v1/admin/metadata/search", post(live_search))
        .route("/api/v1/admin/metadata/apply", post(apply_manual_match))
        .route("/api/v1/admin/metadata/locks", patch(update_locks))
        .route("/api/v1/admin/metadata/preview-image", get(preview_image))
        .route(
            "/api/v1/admin/metadata/review",
            get(review::list_review_items),
        )
        .route(
            "/api/v1/admin/metadata/review/{target_kind}/{target_id}",
            get(review::get_review_candidates),
        )
        .route(
            "/api/v1/admin/metadata/review/{target_kind}/{target_id}/dismiss",
            post(review::dismiss_review_item),
        )
}

#[derive(Debug, Serialize)]
struct AdminMetadataResponse {
    config: MetadataConfigView,
    diagnostics: MetadataDiagnostics,
}

/// `GET /api/v1/admin/external/metadata`
async fn get_config(
    Extension(services): Extension<Arc<Services>>,
    Admin(_admin): Admin,
) -> Result<Json<AdminMetadataResponse>, ApiError> {
    let config = services.metadata.config_view().await;
    let diagnostics = services.metadata.diagnostics().await;
    Ok(Json(AdminMetadataResponse {
        config,
        diagnostics,
    }))
}

/// `PATCH /api/v1/admin/external/metadata`
async fn patch_config(
    Extension(services): Extension<Arc<Services>>,
    Admin(_admin): Admin,
    Json(patch): Json<MetadataConfigPatch>,
) -> Result<Json<AdminMetadataResponse>, ApiError> {
    let config = services.metadata.update_config(patch).await?;
    let diagnostics = services.metadata.diagnostics().await;
    Ok(Json(AdminMetadataResponse {
        config,
        diagnostics,
    }))
}

/// `POST /api/v1/admin/external/metadata/providers/{id}/ping`
async fn ping_provider(
    Extension(services): Extension<Arc<Services>>,
    Admin(_admin): Admin,
    Path(id): Path<String>,
) -> Result<Json<ProviderHealth>, ApiError> {
    let Some(pid) = ProviderId::parse(&id) else {
        return Err(ApiError::BadRequest("unknown metadata provider"));
    };
    services.metadata.ensure_loaded().await;
    let (_, map) = services.metadata.provider_bundle()?;
    let Some(provider) = map.get(&pid) else {
        return Err(ApiError::NotFound);
    };
    Ok(Json(provider.ping().await))
}

#[derive(Debug, Deserialize)]
struct LibraryMetadataPatch {
    #[serde(default)]
    auto_match: Option<bool>,
    #[serde(default)]
    match_policy: Option<MatchPolicy>,
}

/// `PATCH /api/v1/admin/libraries/{id}/metadata`
///
/// Works for both database-managed and `env.yaml`-configured libraries so
/// operators can opt any library into auto-match from the Admin UI.
async fn patch_library_metadata(
    State(state): State<AppState>,
    Extension(services): Extension<Arc<Services>>,
    Admin(_admin): Admin,
    Path(library_id): Path<String>,
    Json(body): Json<LibraryMetadataPatch>,
) -> Result<Json<Value>, ApiError> {
    let exists: Option<i64> = sqlx::query_scalar("SELECT 1 FROM library_roots WHERE id = ?1")
        .bind(&library_id)
        .fetch_optional(&state.databases.library_read)
        .await
        .map_err(|e| ApiError::database("check library for metadata patch", e))?;
    if exists.is_none() {
        return Err(ApiError::NotFound);
    }
    if let Some(auto_match) = body.auto_match {
        sqlx::query("UPDATE library_roots SET auto_match = ?1 WHERE id = ?2")
            .bind(i64::from(auto_match))
            .bind(&library_id)
            .execute(&state.databases.library_write)
            .await
            .map_err(|e| ApiError::database("update library auto_match", e))?;
    }
    if let Some(policy) = &body.match_policy {
        let json_str = serde_json::to_string(policy).map_err(|_| ApiError::Internal)?;
        sqlx::query("UPDATE library_roots SET match_policy_json = ?1 WHERE id = ?2")
            .bind(&json_str)
            .bind(&library_id)
            .execute(&state.databases.library_write)
            .await
            .map_err(|e| ApiError::database("update library match_policy", e))?;
    }
    state.databases.bump_write_epoch();
    let _ = services;
    Ok(Json(json!({ "ok": true, "library_id": library_id })))
}

#[derive(Debug, Default, Deserialize)]
struct TriggerMatchBody {
    #[serde(default)]
    library_id: Option<String>,
    #[serde(default)]
    target_kind: Option<String>,
    #[serde(default)]
    target_id: Option<String>,
    #[serde(default)]
    force: bool,
}

/// `POST /api/v1/admin/metadata/match`
async fn trigger_match(
    State(state): State<AppState>,
    Extension(services): Extension<Arc<Services>>,
    Admin(_admin): Admin,
    Json(body): Json<TriggerMatchBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    if !services.metadata.is_enabled().await {
        return Err(ApiError::BadRequest(
            "enable Metadata Matching in Admin -> External first",
        ));
    }
    if let (Some(kind_raw), Some(target_id)) =
        (body.target_kind.as_deref(), body.target_id.as_deref())
    {
        let kind = TargetKind::parse(kind_raw)
            .ok_or(ApiError::BadRequest("target_kind must be series or work"))?;
        let lib_id: Option<String> = match kind {
            TargetKind::Series => sqlx::query_scalar("SELECT library_id FROM series WHERE id = ?1")
                .bind(target_id)
                .fetch_optional(&state.databases.library_read)
                .await
                .map_err(|e| ApiError::database("load series library", e))?,
            TargetKind::Work => sqlx::query_scalar("SELECT library_id FROM works WHERE id = ?1")
                .bind(target_id)
                .fetch_optional(&state.databases.library_read)
                .await
                .map_err(|e| ApiError::database("load work library", e))?,
        };
        let lib_id = lib_id.ok_or(ApiError::NotFound)?;
        worker::enqueue_single(&services.metadata, kind, target_id, &lib_id, 10)
            .await
            .map_err(|e| ApiError::database("enqueue single match", e))?;
        return Ok((StatusCode::ACCEPTED, Json(json!({ "enqueued": 1 }))));
    }

    let count = worker::enqueue_sweep(
        &services.metadata,
        body.library_id.as_deref(),
        5,
        body.force,
    )
    .await
    .map_err(|e| ApiError::database("enqueue match sweep", e))?;
    Ok((StatusCode::ACCEPTED, Json(json!({ "enqueued": count }))))
}

/// `POST /api/v1/admin/metadata/queue/clear`
async fn clear_queue(
    State(state): State<AppState>,
    Admin(_admin): Admin,
) -> Result<Json<Value>, ApiError> {
    let res = sqlx::query("DELETE FROM metadata_match_jobs WHERE state <> 'running'")
        .execute(&state.databases.library_write)
        .await
        .map_err(|e| ApiError::database("clear match queue", e))?;
    state.databases.bump_write_epoch();
    Ok(Json(json!({ "cleared": res.rows_affected() })))
}

#[derive(Debug, Deserialize)]
struct LiveSearchBody {
    query: String,
    #[serde(default)]
    media_type: Option<String>,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    providers: Vec<ProviderId>,
}

/// `POST /api/v1/admin/metadata/search`: live interactive search or Magic URL/ID lookup.
async fn live_search(
    Extension(services): Extension<Arc<Services>>,
    Admin(_admin): Admin,
    Json(body): Json<LiveSearchBody>,
) -> Result<Json<Value>, ApiError> {
    if !services.metadata.is_enabled().await {
        return Err(ApiError::BadRequest(
            "enable Metadata Matching in Admin -> External first",
        ));
    }
    let raw_query = body.query.trim();
    if raw_query.is_empty() {
        return Err(ApiError::BadRequest("query must not be empty"));
    }

    let cfg = services.metadata.config_snapshot().await;
    let media_kind = body.media_type.as_deref().and_then(MediaKind::parse);
    let (_, map) = services.metadata.provider_bundle()?;

    // Magic URL / ID / ISBN input fast path
    if let Some(magic) = parse_magic_input(raw_query) {
        let mut results = Vec::new();
        if magic.provider == "isbn" {
            for pid in ProviderId::ALL {
                if !cfg.enabled_providers.contains(pid) {
                    continue;
                }
                if let Some(prov) = map.get(pid)
                    && prov.capabilities().supports_isbn
                    && let Ok(Some(mut cand)) = prov.get_by_isbn(&magic.external_id).await
                {
                    cand.confidence = 1.0;
                    results.push(cand);
                }
            }
        } else if let Some(pid) = ProviderId::parse(&magic.provider)
            && let Some(prov) = map.get(&pid)
            && let Ok(Some(mut cand)) = prov.get_by_id(&magic.external_id).await
        {
            cand.confidence = 1.0;
            results.push(cand);
        }
        if !results.is_empty() {
            return Ok(Json(json!({ "candidates": results, "magic": true })));
        }
    }

    let wanted_providers: Vec<ProviderId> = if !body.providers.is_empty() {
        body.providers
    } else {
        let default = media_kind.map_or(ProviderId::ALL, ProviderId::default_waterfall);
        default
            .iter()
            .copied()
            .filter(|p| cfg.enabled_providers.contains(p))
            .collect()
    };

    let mq = MatchQuery {
        title: raw_query.to_owned(),
        author: body.author.filter(|a| !a.trim().is_empty()),
        media_kind,
        ..MatchQuery::default()
    };

    let mut candidates: Vec<MetadataCandidate> = Vec::new();
    let mut errors: Vec<Value> = Vec::new();
    for pid in wanted_providers {
        let Some(prov) = map.get(&pid) else {
            continue;
        };
        match prov.search(&mq).await {
            Ok(mut list) => {
                for c in &mut list {
                    c.confidence = score_candidate(&mq, c);
                }
                candidates.extend(list);
            }
            Err(MetadataError::NotConfigured { .. }) => {}
            Err(err) => {
                errors.push(json!({ "provider": pid.as_str(), "message": err.to_string() }));
            }
        }
    }
    candidates.sort_by(|a, b| {
        b.confidence
            .partial_cmp(&a.confidence)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    candidates.truncate(24);
    Ok(Json(json!({ "candidates": candidates, "errors": errors })))
}

#[derive(Debug, Deserialize)]
struct ApplyMatchBody {
    target_kind: String,
    target_id: String,
    candidate: MetadataCandidate,
    #[serde(default)]
    policy: Option<MatchPolicy>,
}

/// `POST /api/v1/admin/metadata/apply`: applies an admin-chosen candidate.
async fn apply_manual_match(
    State(state): State<AppState>,
    Extension(services): Extension<Arc<Services>>,
    Admin(_admin): Admin,
    Json(body): Json<ApplyMatchBody>,
) -> Result<Json<Value>, ApiError> {
    let target_kind = TargetKind::parse(&body.target_kind)
        .ok_or(ApiError::BadRequest("target_kind must be series or work"))?;
    let cfg = services.metadata.config_snapshot().await;
    let policy = body.policy.unwrap_or(cfg.default_policy);
    let outcome = apply::apply_candidate(
        &services.metadata,
        target_kind,
        &body.target_id,
        &body.candidate,
        &policy,
        true,
    )
    .await
    .map_err(|err| {
        tracing::warn!(%err, "manual metadata apply failed");
        ApiError::BadGateway("failed to apply metadata candidate")
    })?;

    // Refresh FTS5 + in-memory search catalog immediately for interactive matches.
    let _ = search::rebuild_from_library(&state.databases.library_write).await;
    services
        .refresh_catalog(
            &state.databases,
            u64::from(state.config.search.nucleo_budget_mib),
        )
        .await;
    Ok(Json(json!({ "ok": true, "outcome": outcome })))
}

#[derive(Debug, Deserialize)]
struct UpdateLocksBody {
    target_kind: String,
    target_id: String,
    #[serde(default)]
    metadata_locked: Option<bool>,
    #[serde(default)]
    locked_fields: Option<Vec<String>>,
}

/// `PATCH /api/v1/admin/metadata/locks`: toggle "Do Not Match" or per-field locks.
async fn update_locks(
    State(state): State<AppState>,
    Admin(_admin): Admin,
    Json(body): Json<UpdateLocksBody>,
) -> Result<Json<Value>, ApiError> {
    let target_kind = TargetKind::parse(&body.target_kind)
        .ok_or(ApiError::BadRequest("target_kind must be series or work"))?;
    let table = match target_kind {
        TargetKind::Series => "series",
        TargetKind::Work => "works",
    };
    if let Some(locked) = body.metadata_locked {
        let sql = format!(
            "UPDATE {table} SET metadata_locked = ?1, \
             match_status = CASE WHEN ?1 = 1 THEN 'locked' \
             WHEN match_status = 'locked' THEN 'unmatched' ELSE match_status END, \
             updated_at = ?2 WHERE id = ?3"
        );
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(i64::from(locked))
            .bind(now_ms())
            .bind(&body.target_id)
            .execute(&state.databases.library_write)
            .await
            .map_err(|e| ApiError::database("update metadata_locked", e))?;
    }
    if let Some(fields) = body.locked_fields {
        let clean: Vec<String> = fields
            .into_iter()
            .filter(|f| {
                matches!(
                    f.as_str(),
                    "cover" | "summary" | "tags" | "author" | "status"
                )
            })
            .collect();
        let json_str = serde_json::to_string(&clean).map_err(|_| ApiError::Internal)?;
        let sql =
            format!("UPDATE {table} SET locked_fields_json = ?1, updated_at = ?2 WHERE id = ?3");
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(&json_str)
            .bind(now_ms())
            .bind(&body.target_id)
            .execute(&state.databases.library_write)
            .await
            .map_err(|e| ApiError::database("update locked_fields", e))?;
    }
    state.databases.bump_write_epoch();
    Ok(Json(json!({ "ok": true })))
}

#[derive(Debug, Deserialize)]
struct PreviewImageQuery {
    provider: String,
    url: String,
}

/// `GET /api/v1/admin/metadata/preview-image`: SSRF-allowlisted proxy for Match modal thumbnails.
async fn preview_image(
    Extension(services): Extension<Arc<Services>>,
    Admin(_admin): Admin,
    Query(query): Query<PreviewImageQuery>,
) -> Result<Response, ApiError> {
    let provider = ProviderId::parse(&query.provider)
        .ok_or(ApiError::BadRequest("unknown metadata provider"))?;
    let (ctx, _) = services.metadata.provider_bundle()?;
    let fetched = fetch_cover_image(&ctx.client, &query.url, Some(provider))
        .await
        .map_err(|err| match err {
            MetadataError::SsrfBlocked(_) => {
                ApiError::BadRequest("preview image URL is not on provider allowlist")
            }
            MetadataError::NotFound { .. } => ApiError::NotFound,
            _ => ApiError::BadGateway("failed to fetch preview image"),
        })?;
    let mut resp = (StatusCode::OK, Body::from(fetched.bytes)).into_response();
    if let Ok(val) = header::HeaderValue::from_str(&fetched.mime) {
        resp.headers_mut().insert(header::CONTENT_TYPE, val);
    }
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("private, max-age=3600"),
    );
    Ok(resp)
}
