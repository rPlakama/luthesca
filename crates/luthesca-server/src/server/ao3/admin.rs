//! Admin External AO3 routes (`GET/PATCH /api/v1/admin/external/ao3`).

use std::sync::Arc;

use axum::Router;
use axum::extract::{Extension, Json};
use axum::routing::get;
use luthesca_ao3::{SolverDiagnostics, SolverMode};
use serde::Serialize;

use super::runtime::{Ao3ConfigPatch, Ao3ConfigView};
use crate::server::auth::Admin;
use crate::server::services::Services;
use crate::server::{ApiError, AppState};

pub(super) fn router() -> Router<AppState> {
    Router::new().route(
        "/api/v1/admin/external/ao3",
        get(get_ao3_config).patch(patch_ao3_config),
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
    recent_error_count: usize,
    recent_errors: Vec<luthesca_ao3::HttpErrorEvent>,
    audit_entries: i64,
    solver: SolverDiagnostics,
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

async fn collect_diagnostics(services: &Services, config: &Ao3ConfigView) -> AdminAo3Diagnostics {
    let Some(svc) = services.ao3.service_if_open().await else {
        return AdminAo3Diagnostics {
            governor: GovernorDiag {
                state: if config.enabled { "idle" } else { "disabled" },
                min_spacing_ms: config.min_spacing_ms,
            },
            cached_works: 0,
            cached_images: 0,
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
        recent_error_count: recent_errors.len(),
        recent_errors,
        audit_entries,
        solver,
    }
}
