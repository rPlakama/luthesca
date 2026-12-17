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
use axum::extract::{Extension, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, patch, post};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::auth::{Admin, Role};
use super::events::CheckpointNotice;
use super::services::{Services, decode, now_ms};
use super::{ApiError, AppState};
use scan::ScanAccepted;

mod libraries;
mod scan;
pub(crate) mod write;

/// The admin routes.
pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/admin/accounts",
            get(list_accounts).post(create_account),
        )
        .route("/api/v1/admin/accounts/{id}", patch(update_account))
        .route("/api/v1/admin/scan", post(trigger_scan))
        .route("/api/v1/admin/flush", post(flush_wal))
        .route("/api/v1/admin/diagnostics", get(diagnostics))
        .merge(libraries::router())
}

// ---------------------------------------------------------------------------
// Account management
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
struct AccountsResponse {
    accounts: Vec<AdminAccountView>,
}

#[derive(Debug, Serialize)]
struct AdminAccountView {
    id: String,
    username: String,
    display_name: String,
    role: String,
    is_active: bool,
    prefs: Value,
    created_at: i64,
    updated_at: i64,
    libraries: Vec<GrantView>,
}

#[derive(Debug, Serialize)]
struct GrantView {
    library_id: String,
    can_read: bool,
}

#[derive(Debug, Deserialize)]
struct AccountCreate {
    username: String,
    #[serde(default)]
    display_name: Option<String>,
    password: String,
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    libraries: Option<Vec<GrantInput>>,
}

#[derive(Debug, Deserialize)]
struct AccountPatch {
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    password: Option<String>,
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    is_active: Option<bool>,
    /// Full replacement grant list when present.
    #[serde(default)]
    libraries: Option<Vec<GrantInput>>,
}

#[derive(Debug, Clone, Deserialize)]
struct GrantInput {
    library_id: String,
    #[serde(default)]
    can_read: Option<bool>,
}

/// `GET /api/v1/admin/accounts`.
async fn list_accounts(
    State(state): State<AppState>,
    Admin(_admin): Admin,
) -> Result<Json<AccountsResponse>, ApiError> {
    let rows = sqlx::query(
        "SELECT id, username, display_name, role, is_active, prefs_json, created_at, updated_at \
         FROM accounts ORDER BY created_at ASC, username COLLATE NOCASE",
    )
    .fetch_all(&state.databases.library_read)
    .await
    .map_err(|error| ApiError::database("list accounts", error))?;
    let mut accounts = Vec::with_capacity(rows.len());
    for row in rows {
        accounts.push(account_view(&state, &row).await?);
    }
    Ok(Json(AccountsResponse { accounts }))
}

/// Loads grants for one account and builds its admin view.
async fn account_view(
    state: &AppState,
    row: &sqlx::sqlite::SqliteRow,
) -> Result<AdminAccountView, ApiError> {
    let id: String = decode(row, "id")?;
    let prefs_json: String = decode(row, "prefs_json")?;
    let grants = sqlx::query(
        "SELECT library_id, can_read FROM account_library_access \
         WHERE account_id = ?1 ORDER BY library_id",
    )
    .bind(&id)
    .fetch_all(&state.databases.library_read)
    .await
    .map_err(|error| ApiError::database("load account grants", error))?;
    let mut libraries = Vec::with_capacity(grants.len());
    for grant in grants {
        libraries.push(GrantView {
            library_id: decode(&grant, "library_id")?,
            can_read: decode::<i64>(&grant, "can_read")? != 0,
        });
    }
    Ok(AdminAccountView {
        id,
        username: decode(row, "username")?,
        display_name: decode(row, "display_name")?,
        role: decode(row, "role")?,
        is_active: decode::<i64>(row, "is_active")? != 0,
        prefs: serde_json::from_str(&prefs_json).unwrap_or(Value::Object(serde_json::Map::new())),
        created_at: decode(row, "created_at")?,
        updated_at: decode(row, "updated_at")?,
        libraries,
    })
}

/// `POST /api/v1/admin/accounts`.
async fn create_account(
    State(state): State<AppState>,
    Admin(_admin): Admin,
    Json(request): Json<AccountCreate>,
) -> Result<Response, ApiError> {
    let username = validate_username(&request.username)?;
    let display_name = validate_display_name(request.display_name.as_deref(), &username)?;
    let password = validate_password(&request.password)?;
    let role = parse_role(request.role.as_deref().unwrap_or("user"))?;
    let grants = request.libraries.unwrap_or_default();
    let grants = normalize_grants(&state, grants).await?;
    let password_hash = state
        .password_hasher
        .hash_password(&password)
        .await
        .map_err(|error| ApiError::crypto("hash account password", error))?;
    let id = uuid::Uuid::now_v7().to_string();
    let now = now_ms();

    let mut transaction = state
        .databases
        .library_write
        .begin()
        .await
        .map_err(|error| ApiError::database("begin account creation", error))?;
    let inserted = sqlx::query(
        "INSERT INTO accounts (id, username, display_name, password_hash, role, is_active, \
         prefs_json, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, 1, '{}', ?6, ?7)",
    )
    .bind(&id)
    .bind(&username)
    .bind(&display_name)
    .bind(&password_hash)
    .bind(role.as_str())
    .bind(now)
    .bind(now)
    .execute(&mut *transaction)
    .await;
    match inserted {
        Ok(_) => {}
        Err(error) if is_unique_violation(&error) => return Err(ApiError::Conflict),
        Err(error) => return Err(ApiError::database("create account", error)),
    }
    for grant in &grants {
        sqlx::query(
            "INSERT INTO account_library_access (account_id, library_id, can_read) \
             VALUES (?1, ?2, ?3)",
        )
        .bind(&id)
        .bind(&grant.library_id)
        .bind(i64::from(grant.can_read))
        .execute(&mut *transaction)
        .await
        .map_err(|error| ApiError::database("grant library access", error))?;
    }
    transaction
        .commit()
        .await
        .map_err(|error| ApiError::database("commit account creation", error))?;
    state.databases.bump_write_epoch();

    let row = sqlx::query(
        "SELECT id, username, display_name, role, is_active, prefs_json, created_at, updated_at \
         FROM accounts WHERE id = ?1",
    )
    .bind(&id)
    .fetch_one(&state.databases.library_read)
    .await
    .map_err(|error| ApiError::database("reload created account", error))?;
    let view = account_view(&state, &row).await?;
    Ok((StatusCode::CREATED, Json(json!({ "account": view }))).into_response())
}

/// `PATCH /api/v1/admin/accounts/{id}`.
async fn update_account(
    State(state): State<AppState>,
    Admin(_admin): Admin,
    Path(id): Path<String>,
    Json(request): Json<AccountPatch>,
) -> Result<Json<Value>, ApiError> {
    // Slow/validation work happens before the transaction; the account row is
    // re-read **inside** it so the last-admin guard cannot race a concurrent
    // demotion/deactivation (review A3 TOCTOU).
    let display_name: Option<String> = request
        .display_name
        .as_deref()
        .map(|raw| {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(ApiError::BadRequest(
                    "display_name must be 1-80 characters long",
                ));
            }
            validate_display_name(Some(trimmed), trimmed)
        })
        .transpose()?;
    let grants = match request.libraries {
        Some(grants) => Some(normalize_grants(&state, grants).await?),
        None => None,
    };
    let password_hash = match request.password.as_deref() {
        Some(password) => {
            let password = validate_password(password)?;
            Some(
                state
                    .password_hasher
                    .hash_password(&password)
                    .await
                    .map_err(|error| ApiError::crypto("hash account password", error))?,
            )
        }
        None => None,
    };

    let mut transaction = state
        .databases
        .library_write
        .begin()
        .await
        .map_err(|error| ApiError::database("begin account update", error))?;
    let row = sqlx::query("SELECT id, role, is_active FROM accounts WHERE id = ?1")
        .bind(&id)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(|error| ApiError::database("load account for update", error))?
        .ok_or(ApiError::NotFound)?;
    let current_role: String = decode(&row, "role")?;
    let was_active = decode::<i64>(&row, "is_active")? != 0;
    let role = match request.role.as_deref() {
        Some(raw) => parse_role(raw)?,
        None => parse_role(&current_role)?,
    };
    let is_active = request.is_active.unwrap_or(was_active);
    if current_role == "admin" && (!is_active || !role.is_admin()) {
        let other_admins: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM accounts WHERE role = 'admin' AND is_active = 1 AND id <> ?1",
        )
        .bind(&id)
        .fetch_one(&mut *transaction)
        .await
        .map_err(|error| ApiError::database("count remaining administrators", error))?;
        if other_admins == 0 {
            return Err(ApiError::Conflict);
        }
    }
    let password_reset = password_hash.is_some();
    let updated = sqlx::query(
        "UPDATE accounts SET display_name = COALESCE(?1, display_name), \
         password_hash = COALESCE(?2, password_hash), role = ?3, is_active = ?4, updated_at = ?5 \
         WHERE id = ?6",
    )
    .bind(display_name)
    .bind(password_hash)
    .bind(role.as_str())
    .bind(i64::from(is_active))
    .bind(now_ms())
    .bind(&id)
    .execute(&mut *transaction)
    .await
    .map_err(|error| ApiError::database("update account", error))?;
    if updated.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    if password_reset || !is_active {
        sqlx::query("DELETE FROM sessions WHERE account_id = ?1")
            .bind(&id)
            .execute(&mut *transaction)
            .await
            .map_err(|error| ApiError::database("revoke account sessions", error))?;
    }
    if let Some(grants) = grants {
        sqlx::query("DELETE FROM account_library_access WHERE account_id = ?1")
            .bind(&id)
            .execute(&mut *transaction)
            .await
            .map_err(|error| ApiError::database("clear account grants", error))?;
        for grant in &grants {
            sqlx::query(
                "INSERT INTO account_library_access (account_id, library_id, can_read) \
                 VALUES (?1, ?2, ?3)",
            )
            .bind(&id)
            .bind(&grant.library_id)
            .bind(i64::from(grant.can_read))
            .execute(&mut *transaction)
            .await
            .map_err(|error| ApiError::database("grant library access", error))?;
        }
    }
    transaction
        .commit()
        .await
        .map_err(|error| ApiError::database("commit account update", error))?;
    state.databases.bump_write_epoch();

    let row = sqlx::query(
        "SELECT id, username, display_name, role, is_active, prefs_json, created_at, updated_at \
         FROM accounts WHERE id = ?1",
    )
    .bind(&id)
    .fetch_one(&state.databases.library_read)
    .await
    .map_err(|error| ApiError::database("reload updated account", error))?;
    let view = account_view(&state, &row).await?;
    Ok(Json(json!({ "account": view })))
}

// ---------------------------------------------------------------------------
// Validation helpers
// ---------------------------------------------------------------------------

fn validate_username(raw: &str) -> Result<String, ApiError> {
    let username = raw.trim();
    if username.is_empty() || username.chars().count() > 64 {
        return Err(ApiError::BadRequest(
            "username must be 1-64 characters long",
        ));
    }
    if username
        .chars()
        .any(|character| character.is_control() || character.is_whitespace())
    {
        return Err(ApiError::BadRequest(
            "username must not contain whitespace or control characters",
        ));
    }
    Ok(username.to_owned())
}

fn validate_display_name(raw: Option<&str>, fallback: &str) -> Result<String, ApiError> {
    let Some(raw) = raw else {
        return Ok(fallback.to_owned());
    };
    let display_name = raw.trim();
    if display_name.is_empty() {
        return Ok(fallback.to_owned());
    }
    if display_name.chars().count() > 100 {
        return Err(ApiError::BadRequest(
            "display_name must be at most 100 characters long",
        ));
    }
    if display_name.chars().any(char::is_control) {
        return Err(ApiError::BadRequest(
            "display_name must not contain control characters",
        ));
    }
    Ok(display_name.to_owned())
}

fn validate_password(raw: &str) -> Result<String, ApiError> {
    if raw.chars().count() < 8 {
        return Err(ApiError::BadRequest(
            "password must be at least 8 characters long",
        ));
    }
    if raw.len() > 1024 {
        return Err(ApiError::BadRequest(
            "password must be at most 1024 bytes long",
        ));
    }
    Ok(raw.to_owned())
}

fn parse_role(raw: &str) -> Result<Role, ApiError> {
    match raw.trim() {
        "admin" => Ok(Role::Admin),
        "user" => Ok(Role::User),
        _ => Err(ApiError::BadRequest("role must be admin or user")),
    }
}

/// Validates grant library ids and de-duplicates them.
async fn normalize_grants(
    state: &AppState,
    grants: Vec<GrantInput>,
) -> Result<Vec<GrantView>, ApiError> {
    let mut seen = std::collections::HashSet::with_capacity(grants.len());
    let mut normalized = Vec::with_capacity(grants.len());
    for grant in grants {
        if !seen.insert(grant.library_id.clone()) {
            continue;
        }
        let exists: Option<i64> = sqlx::query_scalar("SELECT 1 FROM library_roots WHERE id = ?1")
            .bind(&grant.library_id)
            .fetch_optional(&state.databases.library_read)
            .await
            .map_err(|error| ApiError::database("verify grant library", error))?;
        if exists.is_none() {
            return Err(ApiError::BadRequest("unknown library_id in grant list"));
        }
        normalized.push(GrantView {
            library_id: grant.library_id,
            can_read: grant.can_read.unwrap_or(true),
        });
    }
    Ok(normalized)
}

fn is_unique_violation(error: &sqlx::Error) -> bool {
    error
        .as_database_error()
        .is_some_and(|database| database.message().contains("UNIQUE constraint failed"))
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
        let wal_bytes = wal_size(&path);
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
        let wal_bytes = wal_size(services.ao3.db_path());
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
                size_bytes: file_size(&library_path),
                wal_bytes: wal_size(&library_path),
                pool_size: databases.library_read.size(),
                pool_idle: u32::try_from(databases.library_read.num_idle()).unwrap_or(u32::MAX),
            },
            media: DatabaseFileStats {
                path: media_path.display().to_string(),
                size_bytes: file_size(&media_path),
                wal_bytes: wal_size(&media_path),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validation_rejects_unsafe_account_input() {
        assert_eq!(validate_username("  alice ").expect("username"), "alice");
        assert!(validate_username("").is_err());
        assert!(validate_username("a b").is_err());
        assert!(validate_username(&"a".repeat(65)).is_err());
        assert!(validate_password("short").is_err());
        assert!(validate_password("long enough").is_ok());
        assert!(validate_display_name(Some("x\ny"), "fallback").is_err());
        assert_eq!(
            validate_display_name(Some("  Ada Lovelace "), "fallback").expect("display"),
            "Ada Lovelace"
        );
    }

    #[test]
    fn roles_parse_strictly() {
        assert_eq!(parse_role("admin").expect("admin"), Role::Admin);
        assert_eq!(parse_role("user").expect("user"), Role::User);
        assert!(parse_role("superuser").is_err());
        assert!(!Role::User.is_admin());
    }

    #[test]
    fn wal_size_of_missing_database_is_zero() {
        let missing = std::path::Path::new("/nonexistent/luthesca-test/library.db");
        assert_eq!(wal_size(missing), 0);
        assert_eq!(file_size(missing), 0);
    }
}
