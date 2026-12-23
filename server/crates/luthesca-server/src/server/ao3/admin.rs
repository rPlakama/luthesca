//! Admin External AO3 routes (`GET/PATCH /api/v1/admin/external/ao3`).

use std::sync::Arc;
use std::time::Instant;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Extension, Json};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use luthesca_ao3::{
    MirrorHealthStatus, Solver, SolverDiagnostics, SolverMode, TranslationProbe,
    probe_translation_engine,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::map_ao3_error;
use super::runtime::{Ao3ConfigPatch, Ao3ConfigView, normalize_engine_kind};
use crate::server::auth::Admin;
use crate::server::services::Services;
use crate::server::{ApiError, AppState};

pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/admin/external/ao3",
            get(get_ao3_config).patch(patch_ao3_config),
        )
        .route(
            "/api/v1/admin/external/ao3/flaresolverr/ping",
            post(ping_flaresolverr),
        )
        .route(
            "/api/v1/admin/external/ao3/translation/ping",
            post(ping_translation),
        )
        .route(
            "/api/v1/admin/external/ao3/known-tags/export",
            get(export_known_tags_db),
        )
        .route(
            "/api/v1/admin/external/ao3/known-tags/import",
            post(import_known_tags_db).layer(DefaultBodyLimit::max(
                luthesca_ao3::consts::KNOWN_TAGS_IMPORT_MAX_BYTES,
            )),
        )
}

#[derive(Debug, Serialize)]
struct AdminAo3Response {
    config: Ao3ConfigView,
    diagnostics: AdminAo3Diagnostics,
}

#[derive(Debug, Serialize)]
struct AdminAo3Diagnostics {
    governor: GovernorDiag,
    cached_works: i64,
    cached_images: i64,
    known_tags: i64,
    recent_error_count: usize,
    recent_errors: Vec<luthesca_ao3::HttpErrorEvent>,
    audit_entries: i64,
    solver: SolverDiagnostics,
    mirrors: Vec<MirrorHealthStatus>,
}

#[derive(Debug, Serialize)]
struct GovernorDiag {
    state: &'static str,
    min_spacing_ms: u64,
}

/// `GET /api/v1/admin/external/ao3`: redacted AO3 config + diagnostics.
async fn get_ao3_config(
    Extension(services): Extension<Arc<Services>>,
    Admin(_admin): Admin,
) -> Result<Json<AdminAo3Response>, ApiError> {
    let config = services.ao3.config_view().await;
    let diagnostics = collect_diagnostics(&services, &config).await;
    Ok(Json(AdminAo3Response {
        config,
        diagnostics,
    }))
}

/// `PATCH /api/v1/admin/external/ao3`: update AO3 config, persist, apply live.
async fn patch_ao3_config(
    Extension(services): Extension<Arc<Services>>,
    Admin(_admin): Admin,
    Json(patch): Json<Ao3ConfigPatch>,
) -> Result<Json<AdminAo3Response>, ApiError> {
    let config = services.ao3.update_config(patch).await?;
    let diagnostics = collect_diagnostics(&services, &config).await;
    Ok(Json(AdminAo3Response {
        config,
        diagnostics,
    }))
}

#[derive(Debug, Default, Deserialize)]
struct PingFlaresolverrBody {
    #[serde(default)]
    port: Option<u16>,
}

#[derive(Debug, Serialize)]
struct PingFlaresolverrResponse {
    reachable: bool,
    url: String,
    version: Option<String>,
    latency_ms: u64,
    error: Option<String>,
}

/// `POST /api/v1/admin/external/ao3/flaresolverr/ping`: test connectivity to local FlareSolverr.
async fn ping_flaresolverr(
    Extension(services): Extension<Arc<Services>>,
    Admin(_admin): Admin,
    Json(body): Json<PingFlaresolverrBody>,
) -> Result<Json<PingFlaresolverrResponse>, ApiError> {
    let url = match body.port {
        Some(0) => {
            return Err(ApiError::BadRequest(
                "FlareSolverr port must be between 1 and 65535.",
            ));
        }
        Some(port) => format!("http://127.0.0.1:{port}"),
        None => services.ao3.config_view().await.flaresolverr_url,
    };
    let solver = match Solver::new(&url, false, SolverMode::Auto) {
        Ok(solver) => solver,
        Err(err) => {
            return Ok(Json(PingFlaresolverrResponse {
                reachable: false,
                url,
                version: None,
                latency_ms: 0,
                error: Some(err.to_string()),
            }));
        }
    };
    let started = Instant::now();
    let status = solver.probe().await;
    let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let error = if status.reachable {
        None
    } else {
        Some(format!(
            "Could not reach FlareSolverr at {url}. Verify the service is running on that port."
        ))
    };
    Ok(Json(PingFlaresolverrResponse {
        reachable: status.reachable,
        url,
        version: status.version,
        latency_ms,
        error,
    }))
}

#[derive(Debug, Default, Deserialize)]
struct PingTranslationBody {
    #[serde(default)]
    engine: Option<String>,
    #[serde(default)]
    endpoint: Option<String>,
    #[serde(default)]
    allow_remote: Option<bool>,
}

/// `POST /api/v1/admin/external/ao3/translation/ping`: test connectivity to
/// the configured translation engine (e.g. LibreTranslate `/languages` or
/// OpenAI-compatible `/models`).
async fn ping_translation(
    Extension(services): Extension<Arc<Services>>,
    Admin(_admin): Admin,
    Json(body): Json<PingTranslationBody>,
) -> Result<Json<TranslationProbe>, ApiError> {
    let cfg = services.ao3.config_snapshot().await;
    let raw_engine = body
        .engine
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            cfg.default_translation
                .as_ref()
                .map(|d| d.engine_kind.as_str())
        })
        .unwrap_or("none");
    let engine_id = normalize_engine_kind(raw_engine);
    let allow_remote = body.allow_remote.unwrap_or(cfg.translation_allow_remote);
    let endpoint = body
        .endpoint
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            cfg.default_translation
                .as_ref()
                .map(|d| d.endpoint_url.as_str())
                .filter(|s| !s.trim().is_empty())
        });
    let api_key = cfg
        .default_translation
        .as_ref()
        .and_then(|d| d.api_key.as_deref());

    let probe = probe_translation_engine(&engine_id, endpoint, api_key, allow_remote).await;
    Ok(Json(probe))
}

/// `GET /api/v1/admin/external/ao3/known-tags/export`: download a compacted,
/// shareable `ao3_known_tags.db` SQLite file (contains only public valid tags).
async fn export_known_tags_db(
    Extension(services): Extension<Arc<Services>>,
    Admin(_admin): Admin,
) -> Result<Response, ApiError> {
    let svc = services.ao3.service().await?;
    let bytes = svc
        .export_known_tags_db()
        .await
        .map_err(|e| map_ao3_error("ao3 known tags export", e))?;
    let mut resp = (StatusCode::OK, bytes).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/vnd.sqlite3"),
    );
    resp.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("attachment; filename=\"ao3_known_tags.db\""),
    );
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    Ok(resp)
}

/// `POST /api/v1/admin/external/ao3/known-tags/import`: validate and merge an
/// uploaded `ao3_known_tags.db` SQLite file into this server's Known Tags DB.
async fn import_known_tags_db(
    Extension(services): Extension<Arc<Services>>,
    Admin(_admin): Admin,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let report = svc
        .import_known_tags_db(&body)
        .await
        .map_err(|e| map_ao3_error("ao3 known tags import", e))?;
    Ok(Json(json!({
        "ok": true,
        "imported": report.imported,
        "total": report.total,
    })))
}

async fn collect_diagnostics(services: &Services, config: &Ao3ConfigView) -> AdminAo3Diagnostics {
    let Some(svc) = services.ao3.service_if_open().await else {
        let cfg = services.ao3.config_snapshot().await;
        let idle_mirrors = vec![
            MirrorHealthStatus {
                lane: "search".to_owned(),
                origin: cfg.normalized_search_base_url(),
                healthy: true,
                cooldown_remaining_secs: 0,
                last_status: None,
                last_error: None,
            },
            MirrorHealthStatus {
                lane: "work".to_owned(),
                origin: cfg.normalized_work_base_url(),
                healthy: true,
                cooldown_remaining_secs: 0,
                last_status: None,
                last_error: None,
            },
            MirrorHealthStatus {
                lane: "actions".to_owned(),
                origin: cfg.normalized_base_url(),
                healthy: true,
                cooldown_remaining_secs: 0,
                last_status: None,
                last_error: None,
            },
        ];
        return AdminAo3Diagnostics {
            governor: GovernorDiag {
                state: if config.enabled { "idle" } else { "disabled" },
                min_spacing_ms: config.min_spacing_ms,
            },
            cached_works: 0,
            cached_images: 0,
            known_tags: 0,
            recent_error_count: 0,
            recent_errors: Vec::new(),
            audit_entries: 0,
            solver: SolverDiagnostics {
                mode: SolverMode::parse_str(&config.flaresolverr_mode),
                configured_url: config.flaresolverr_url.clone(),
                allow_remote: config.flaresolverr_allow_remote,
                reachable: false,
                version: None,
                solves_last_hour: 0,
                hourly_budget: luthesca_ao3::consts::FLARESOLVERR_HOURLY_BUDGET,
                cooldown_remaining_secs: 0,
                last_error: None,
            },
            mirrors: idle_mirrors,
        };
    };

    let pool = svc.db().pool();
    let cached_works: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ao3_works")
        .fetch_one(pool)
        .await
        .unwrap_or(0);
    let cached_images: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ao3_images")
        .fetch_one(pool)
        .await
        .unwrap_or(0);
    let known_tags: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ao3_known_tags")
        .fetch_one(svc.known_tags_db().pool())
        .await
        .unwrap_or(0);
    let audit_entries: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ao3_audit_log")
        .fetch_one(pool)
        .await
        .unwrap_or(0);
    let (recent_errors, solver) = match svc.full_diagnostics(25).await {
        Ok(diag) => (diag.recent_errors, diag.solver),
        Err(_) => (Vec::new(), svc.solver_diagnostics().await),
    };

    AdminAo3Diagnostics {
        governor: GovernorDiag {
            state: "active",
            min_spacing_ms: config.min_spacing_ms,
        },
        cached_works,
        cached_images,
        known_tags,
        recent_error_count: recent_errors.len(),
        recent_errors,
        audit_entries,
        solver,
        mirrors: svc.mirror_health(),
    }
}
