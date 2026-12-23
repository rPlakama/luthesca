//! Admin API: account management, background scan trigger, WAL checkpoint and
//! diagnostics (InitialIMPL.md §3.2 `/api/v1/admin/*`, §B.1.5).
//!
//! Every handler in this module is protected by the T2.2 [`Admin`] extractor
//! (`401` unauthenticated, `403` non-admin) and by the build-wide CSRF/Origin
//! guard for mutating verbs.
//!
//! * **Accounts** — list, create and patch accounts plus their
//!   `account_library_access` grants. Passwords are scrypt-hashed through the
//!   same bounded hasher as login and are never echoed (threat T7). The last
//!   active administrator cannot be demoted or deactivated (`409 conflict`), so
//!   the instance can never lock itself out.
//! * **Scan** — `POST /admin/scan` claims the single-flight scan slot and
//!   returns `202` immediately; the `SCHED_IDLE` pipeline runs in the
//!   background and streams `scan` SSE events. A second concurrent scan is
//!   rejected with `409`.
//! * **Libraries** — `GET`/`POST /admin/libraries` and
//!   `PATCH`/`DELETE /admin/libraries/{id}` manage database-backed library
//!   roots added from the web UI (the LIBUI contract). `env.yaml`
//!   (`scanner.libraries`) roots stay declarative/read-only and are reported
//!   with `configured: true`; see [`libraries`].
//! * **Flush** — `POST /admin/flush` runs an immediate
//!   `PRAGMA wal_checkpoint(TRUNCATE)` on `library.db` and `media.db` (the
//!   "Checkpoint (fsync) Now" admin action) and announces the outcome on SSE.
//! * **Diagnostics** — RSS KiB (`/proc/self/smaps_rollup` via
//!   [`crate::linux::rss_kib`]), SQLite pool/`-wal` stats, the T1.2
//!   `FsyncBatcher` metrics when `main` wired the handle in, and scan metrics.
//!
//! The scan pipeline itself lives in [`scan`] and its SQL in [`write`] to stay
//! under the 800-LOC modularity ceiling.

use std::sync::Arc;

use axum::Router;
use axum::extract::{Extension, Query, State};
use axum::http::StatusCode;
use axum::response::Json;
use axum::routing::{get, post};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::db::Databases;

use super::auth::Admin;
use super::events::CheckpointNotice;
use super::services::{Services, now_ms};
use super::{ApiError, AppState};
use scan::ScanAccepted;

mod accounts;
mod libraries;
mod scan;
pub(crate) mod write;

/// The admin routes.
pub fn router() -> Router<AppState> {
    Router::new()
        .merge(accounts::router())
        .route("/api/v1/admin/scan", post(trigger_scan))
        .route("/api/v1/admin/flush", post(flush_wal))
        .route("/api/v1/admin/diagnostics", get(diagnostics))
        .merge(libraries::router())
}

// ---------------------------------------------------------------------------
// POST /api/v1/admin/scan
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
struct ScanQuery {
    library_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ScanBody {
    #[serde(default)]
    library_id: Option<String>,
}

/// `POST /api/v1/admin/scan`: trigger an all-or-one-library incremental scan.
///
/// Accepts `?library_id=` or a JSON `{"library_id": …}` body. Returns `202`
/// immediately; progress streams over `GET /api/v1/events`.
async fn trigger_scan(
    State(state): State<AppState>,
    Extension(services): Extension<Arc<Services>>,
    Admin(_admin): Admin,
    Query(query): Query<ScanQuery>,
    body: axum::body::Bytes,
) -> Result<(StatusCode, Json<ScanAccepted>), ApiError> {
    let mut library_id = query.library_id.filter(|id| !id.trim().is_empty());
    if library_id.is_none() && !body.is_empty() {
        let parsed: ScanBody = serde_json::from_slice(&body)
            .map_err(|_| ApiError::BadRequest("scan body must be JSON"))?;
        library_id = parsed.library_id.filter(|id| !id.trim().is_empty());
    }
    if let Some(library_id) = library_id.as_deref() {
        // Review A4: reject disabled roots up front instead of accepting a scan
        // that would immediately fail with "no enabled library roots".
        let enabled: Option<i64> =
            sqlx::query_scalar("SELECT enabled FROM library_roots WHERE id = ?1")
                .bind(library_id)
                .fetch_optional(&state.databases.library_read)
                .await
                .map_err(|error| ApiError::database("verify scan library", error))?;
        match enabled {
            None => return Err(ApiError::NotFound),
            Some(0) => {
                return Err(ApiError::BadRequest(
                    "library root is disabled; enable it before scanning",
                ));
            }
            Some(_) => {}
        }
    }
    let accepted = scan::spawn(state, services, library_id)?;
    Ok((StatusCode::ACCEPTED, Json(accepted)))
}

// ---------------------------------------------------------------------------
// POST /api/v1/admin/flush
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
struct FlushResponse {
    ok: bool,
    checkpoints: Vec<CheckpointView>,
}

#[derive(Debug, Serialize)]
struct CheckpointView {
    database: &'static str,
    mode: &'static str,
    busy: i64,
    log_frames: i64,
    checkpointed_frames: i64,
    wal_bytes: u64,
}

/// `POST /api/v1/admin/flush`: immediate WAL truncation on both databases.
async fn flush_wal(
    State(state): State<AppState>,
    Extension(services): Extension<Arc<Services>>,
    Admin(_admin): Admin,
) -> Result<Json<FlushResponse>, ApiError> {
    let mut checkpoints = Vec::with_capacity(2);
    for (database, pool, path) in [
        (
            "library.db",
            &state.databases.library_write,
            state.databases.paths().library.clone(),
        ),
        (
            "media.db",
            &state.databases.media,
            state.databases.paths().media.clone(),
        ),
    ] {
        let row: Option<(i64, i64, i64)> = sqlx::query_as("PRAGMA wal_checkpoint(TRUNCATE)")
            .fetch_optional(pool)
            .await
            .map_err(|error| ApiError::database("wal checkpoint", error))?;
        let (busy, log_frames, checkpointed_frames) = row.unwrap_or((-1, -1, -1));
        let (_, wal_bytes) = file_stats(path).await;
        services.events.publish_checkpoint(CheckpointNotice::new(
            database,
            "truncate",
            busy,
            log_frames,
            checkpointed_frames,
            wal_bytes,
        ));
        checkpoints.push(CheckpointView {
            database,
            mode: "truncate",
            busy,
            log_frames,
            checkpointed_frames,
            wal_bytes,
        });
    }
    if let Some((busy, log_frames, checkpointed_frames)) = services
        .ao3
        .checkpoint(luthesca_ao3::CheckpointMode::Truncate)
        .await
    {
        let (_, wal_bytes) = file_stats(services.ao3.db_path().to_path_buf()).await;
        services.events.publish_checkpoint(CheckpointNotice::new(
            "ao3.db",
            "truncate",
            busy,
            log_frames,
            checkpointed_frames,
            wal_bytes,
        ));
        checkpoints.push(CheckpointView {
            database: "ao3.db",
            mode: "truncate",
            busy,
            log_frames,
            checkpointed_frames,
            wal_bytes,
        });
    }
    if let Some((busy, log_frames, checkpointed_frames)) = services
        .ao3
        .checkpoint_known_tags(luthesca_ao3::CheckpointMode::Truncate)
        .await
    {
        let (_, wal_bytes) = file_stats(services.ao3.known_tags_db_path().to_path_buf()).await;
        services.events.publish_checkpoint(CheckpointNotice::new(
            "ao3_known_tags.db",
            "truncate",
            busy,
            log_frames,
            checkpointed_frames,
            wal_bytes,
        ));
        checkpoints.push(CheckpointView {
            database: "ao3_known_tags.db",
            mode: "truncate",
            busy,
            log_frames,
            checkpointed_frames,
            wal_bytes,
        });
    }
    Ok(Json(FlushResponse {
        ok: true,
        checkpoints,
    }))
}

/// `-wal` sibling size in bytes (`0` when absent).
fn wal_size(database: &std::path::Path) -> u64 {
    let mut raw = database.as_os_str().to_os_string();
    raw.push("-wal");
    std::fs::metadata(std::path::PathBuf::from(raw)).map_or(0, |metadata| metadata.len())
}

/// `(file size, -wal size)` read on the blocking pool so metadata lookups
/// never stall the Tokio runtime.
async fn file_stats(path: std::path::PathBuf) -> (u64, u64) {
    tokio::task::spawn_blocking(move || (file_size(&path), wal_size(&path)))
        .await
        .unwrap_or((0, 0))
}

// ---------------------------------------------------------------------------
// GET /api/v1/admin/diagnostics
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
struct DiagnosticsResponse {
    version: &'static str,
    uptime_secs: u64,
    write_epoch: u64,
    rss_kib: Option<u64>,
    sse_subscribers: usize,
    databases: DatabaseDiagnostics,
    fsync: Option<Value>,
    scan: super::services::ScanSnapshot,
    formats: Vec<&'static str>,
}

#[derive(Debug, Serialize)]
struct DatabaseDiagnostics {
    library: DatabaseFileStats,
    media: DatabaseFileStats,
}

#[derive(Debug, Serialize)]
struct DatabaseFileStats {
    path: String,
    size_bytes: u64,
    wal_bytes: u64,
    pool_size: u32,
    pool_idle: u32,
}

/// `GET /api/v1/admin/diagnostics`.
async fn diagnostics(
    State(state): State<AppState>,
    Extension(services): Extension<Arc<Services>>,
    Admin(_admin): Admin,
) -> Result<Json<DiagnosticsResponse>, ApiError> {
    let databases = &state.databases;
    let library_path = databases.paths().library.clone();
    let media_path = databases.paths().media.clone();
    let (library_size, library_wal) = file_stats(library_path.clone()).await;
    let (media_size, media_wal) = file_stats(media_path.clone()).await;
    let fsync = services.fsync_metrics().map(|metrics| {
        json!({
            "enabled": metrics.enabled,
            "shutdown_requested": metrics.shutdown_requested,
            "shutdown_complete": metrics.shutdown_complete,
            "write_epoch": metrics.write_epoch,
            "last_synced_epoch": metrics.last_synced_epoch,
            "idle_skips": metrics.idle_skips,
            "checkpoint_ticks": metrics.checkpoint_ticks,
            "passive_checkpoints": metrics.passive_checkpoints,
            "restart_checkpoints": metrics.restart_checkpoints,
            "truncate_checkpoints": metrics.truncate_checkpoints,
            "wal_high_water_escalations": metrics.wal_high_water_escalations,
            "deferred_checkpoints": metrics.deferred_checkpoints,
            "failed_checkpoints": metrics.failed_checkpoints,
            "wal_bytes_library": metrics.wal_bytes_library,
            "wal_bytes_media": metrics.wal_bytes_media,
            "last_checkpoint_unix_ms": metrics.last_checkpoint_unix_ms,
        })
    });
    Ok(Json(DiagnosticsResponse {
        version: env!("CARGO_PKG_VERSION"),
        uptime_secs: services.uptime_secs(),
        write_epoch: databases.write_epoch(),
        rss_kib: crate::linux::rss_kib(),
        sse_subscribers: services.events.subscriber_count(),
        databases: DatabaseDiagnostics {
            library: DatabaseFileStats {
                path: library_path.display().to_string(),
                size_bytes: library_size,
                wal_bytes: library_wal,
                pool_size: databases.library_read.size(),
                pool_idle: u32::try_from(databases.library_read.num_idle()).unwrap_or(u32::MAX),
            },
            media: DatabaseFileStats {
                path: media_path.display().to_string(),
                size_bytes: media_size,
                wal_bytes: media_wal,
                pool_size: databases.media.size(),
                pool_idle: u32::try_from(databases.media.num_idle()).unwrap_or(u32::MAX),
            },
        },
        fsync,
        scan: services.scan.snapshot(),
        formats: services.formats.format_ids(),
    }))
}

/// File size in bytes (`0` when the path does not exist).
fn file_size(path: &std::path::Path) -> u64 {
    std::fs::metadata(path).map_or(0, |metadata| metadata.len())
}

/// Offline lockout recovery used by `luthesca-server --recover-admin <name>`.
///
/// The admin API refuses to demote or deactivate the last active administrator,
/// so this path only matters when the database was edited directly or restored
/// in a locked state. It re-enables and re-promotes the named account
/// (case-insensitively) and revokes its sessions so a fresh sign-in is
/// required. Returns `Ok(false)` when no account has that username.
pub async fn recover_admin_account(
    databases: &Databases,
    username: &str,
) -> Result<bool, sqlx::Error> {
    let username = username.trim();
    if username.is_empty() {
        return Ok(false);
    }
    let mut transaction = databases.library_write.begin().await?;
    let account_id: Option<String> =
        sqlx::query_scalar("SELECT id FROM accounts WHERE username = ?1 COLLATE NOCASE")
            .bind(username)
            .fetch_optional(&mut *transaction)
            .await?;
    let Some(account_id) = account_id else {
        return Ok(false);
    };
    sqlx::query("UPDATE accounts SET role = 'admin', is_active = 1, updated_at = ?1 WHERE id = ?2")
        .bind(now_ms())
        .bind(&account_id)
        .execute(&mut *transaction)
        .await?;
    sqlx::query("DELETE FROM sessions WHERE account_id = ?1")
        .bind(&account_id)
        .execute(&mut *transaction)
        .await?;
    transaction.commit().await?;
    databases.bump_write_epoch();
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wal_size_of_missing_database_is_zero() {
        let missing = std::path::Path::new("/nonexistent/luthesca-test/library.db");
        assert_eq!(wal_size(missing), 0);
        assert_eq!(file_size(missing), 0);
    }
}
