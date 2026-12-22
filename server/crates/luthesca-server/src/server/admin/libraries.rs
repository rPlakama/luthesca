//! Admin-managed library roots: list, create, edit and delete.
//!
//! `env.yaml` (`scanner.libraries`) is the declarative source for the initial
//! `library_roots` rows; this module adds the runtime CRUD half of the LIBUI
//! contract on top of the same table, so an operator can add a root from
//! **Admin → Libraries & Scanner** without editing configuration or
//! restarting the server:
//!
//! * `GET /api/v1/admin/libraries` — every root (enabled or not) with its
//!   canonical paths, `configured` flag (the id is declared in `env.yaml`) and
//!   catalogue `work_count`.
//! * `POST /api/v1/admin/libraries` — add a database-managed root; the id is
//!   either explicit or derived from the name as a unique URL-safe slug.
//! * `PATCH /api/v1/admin/libraries/{id}` — rename, re-type, replace the path
//!   list or toggle `enabled`. The id is immutable.
//! * `DELETE /api/v1/admin/libraries/{id}` — remove the root row; the
//!   `ON DELETE CASCADE` foreign keys remove works, series, per-account grants
//!   and user state, and the diet search projection is cleared in the same
//!   transaction. **Files on disk are never touched.**
//!
//! `env.yaml`-declared ids are read-only here (`409 configured_library`):
//! configuration is declarative, so the UI shows them with a read-only badge.
//! Every root path is validated before it is stored: absolute, existing,
//! directory, readable, canonicalized, unique and *outside* the server's
//! `storage.data_dir`/`cache_dir`/`covers_dir` — an admin must never be able to
//! point the scanner at the server's own state (path traversal via the web
//! session, threat T7-style defence in depth). Validation and SQL live here
//! (with [`super`]'s `Admin` extractor and CSRF/Origin guard) to keep
//! `admin.rs` under the 800-LOC modularity ceiling.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Extension, Path as RoutePath, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, patch};
use serde::Deserialize;
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::AssertSqlSafe;

use crate::db::is_unique_violation;
use crate::server::auth::Admin;
use crate::server::catalog::push_placeholders;
use crate::server::services::Services;
use crate::server::services::{decode, decode_opt, now_ms};
use crate::server::{ApiError, AppState};

/// Maximum number of path entries accepted for one library root.
const MAX_PATHS: usize = 16;
/// Maximum display-name length in characters (after trimming).
const MAX_NAME_CHARS: usize = 120;
/// Maximum library-id length in bytes (the frozen `[a-z0-9][a-z0-9_-]{0,63}`
/// contract, checked without a regex dependency).
const MAX_ID_BYTES: usize = 64;
/// Bound on derived-slug disambiguation before giving up with a `409`.
const MAX_SLUG_ATTEMPTS: u32 = 1_000;
/// Slug used when a display name has no `[a-z0-9]` characters at all.
const FALLBACK_SLUG: &str = "library";

/// Every admin-list column plus the catalogue work count (subquery, uses
/// `idx_works_library`), ordered by display name with the id as a stable
/// tie-break.
const LIST_SQL: &str = concat!(
    "SELECT lr.id, lr.name, lr.media_type, lr.paths_json, lr.enabled, lr.auto_match, ",
    "lr.match_policy_json, lr.created_at, lr.last_scan_at, lr.last_scan_ms, ",
    "(SELECT COUNT(*) FROM works w WHERE w.library_id = lr.id) AS work_count ",
    "FROM library_roots lr ORDER BY lr.name COLLATE NOCASE, lr.id",
);

/// One admin-library row by id (same projection as [`LIST_SQL`]).
const SINGLE_SQL: &str = concat!(
    "SELECT lr.id, lr.name, lr.media_type, lr.paths_json, lr.enabled, lr.auto_match, ",
    "lr.match_policy_json, lr.created_at, lr.last_scan_at, lr.last_scan_ms, ",
    "(SELECT COUNT(*) FROM works w WHERE w.library_id = lr.id) AS work_count ",
    "FROM library_roots lr WHERE lr.id = ?1",
);

/// The admin library routes, merged into the [`super::router`].
pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/admin/libraries",
            get(list_libraries).post(create_library),
        )
        .route(
            "/api/v1/admin/libraries/{id}",
            patch(update_library).delete(delete_library),
        )
}

// ---------------------------------------------------------------------------
// Wire types
// ---------------------------------------------------------------------------

/// One library root as the admin UI sees it (paths only on this admin route;
/// the catalog `GET /api/v1/libraries` never exposes them).
#[derive(Debug, Serialize)]
struct LibraryAdminView {
    id: String,
    name: String,
    media_type: String,
    /// Canonical absolute paths stored in `library_roots.paths_json`.
    paths: Vec<String>,
    enabled: bool,
    auto_match: bool,
    match_policy: Value,
    /// Whether `scanner.libraries` in `env.yaml` declares this id (read-only).
    configured: bool,
    created_at: i64,
    last_scan_at: Option<i64>,
    last_scan_ms: Option<i64>,
    work_count: i64,
}

#[derive(Debug, Serialize)]
struct LibrariesResponse {
    libraries: Vec<LibraryAdminView>,
    total: usize,
}

/// `POST /api/v1/admin/libraries` request body.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateLibraryRequest {
    #[serde(default)]
    id: Option<String>,
    name: String,
    media_type: String,
    paths: Vec<String>,
}

/// `PATCH /api/v1/admin/libraries/{id}` request body; every field is optional
/// and at least one must be present. The id is immutable (not part of the
/// body shape, so sending it is a typed `400`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateLibraryRequest {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    media_type: Option<String>,
    #[serde(default)]
    paths: Option<Vec<String>>,
    #[serde(default)]
    enabled: Option<bool>,
}

impl UpdateLibraryRequest {
    /// Whether the body would change anything at all.
    fn is_empty(&self) -> bool {
        self.name.is_none()
            && self.media_type.is_none()
            && self.paths.is_none()
            && self.enabled.is_none()
    }
}

// ---------------------------------------------------------------------------
// GET /api/v1/admin/libraries
// ---------------------------------------------------------------------------

/// `GET /api/v1/admin/libraries`: list every database library root.
async fn list_libraries(
    State(state): State<AppState>,
    Admin(_admin): Admin,
) -> Result<Json<LibrariesResponse>, ApiError> {
    let rows = sqlx::query(LIST_SQL)
        .fetch_all(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("list admin libraries", error))?;
    let configured = configured_ids(&state);
    let mut libraries = Vec::with_capacity(rows.len());
    for row in &rows {
        libraries.push(view_from_row(row, &configured)?);
    }
    let total = libraries.len();
    Ok(Json(LibrariesResponse { libraries, total }))
}

// ---------------------------------------------------------------------------
// POST /api/v1/admin/libraries
// ---------------------------------------------------------------------------

/// `POST /api/v1/admin/libraries`: add a database-managed library root.
async fn create_library(
    State(state): State<AppState>,
    Admin(_admin): Admin,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: CreateLibraryRequest = parse_body(&body)?;
    let name = validate_name(&request.name)?;
    let media_type = validate_media_type(&request.media_type)?;
    let requested_id = request.id.as_deref().map(validate_id).transpose()?;
    let entries = validate_path_entries(&request.paths)?;
    // Cheap duplicate check before the filesystem work; the UNIQUE constraint
    // below still closes the create/create race.
    if let Some(id) = requested_id.as_deref()
        && id_exists(&state, id).await?
    {
        return Err(ApiError::LibraryExists);
    }
    let paths = canonicalize_paths(&state, &entries).await?;
    let id = match requested_id {
        Some(id) => id,
        None => derive_unique_id(&state, &name).await?,
    };
    let paths_json = serde_json::to_string(&paths)
        .map_err(|error| ApiError::internal("serialize library paths", error))?;
    let inserted = sqlx::query(
        "INSERT INTO library_roots (id, name, media_type, paths_json, enabled, created_at) \
         VALUES (?1, ?2, ?3, ?4, 1, ?5)",
    )
    .bind(&id)
    .bind(&name)
    .bind(media_type)
    .bind(&paths_json)
    .bind(now_ms())
    .execute(&state.databases.library_write)
    .await;
    match inserted {
        Ok(_) => {}
        Err(error) if is_unique_violation(&error) => return Err(ApiError::LibraryExists),
        Err(error) => return Err(ApiError::database("create library root", error)),
    }
    state.databases.bump_write_epoch();
    tracing::info!(library_id = %id, paths = paths.len(), "created database-managed library root");
    let view = load_library_view(&state, &id).await?;
    Ok((StatusCode::CREATED, Json(json!({ "library": view }))).into_response())
}

// ---------------------------------------------------------------------------
// PATCH /api/v1/admin/libraries/{id}
// ---------------------------------------------------------------------------

/// `PATCH /api/v1/admin/libraries/{id}`: edit a database-managed root.
async fn update_library(
    State(state): State<AppState>,
    Extension(services): Extension<Arc<Services>>,
    Admin(_admin): Admin,
    RoutePath(library_id): RoutePath<String>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    // Declarative roots are read-only; report the conflict before parsing so
    // the UI can render the read-only badge state deterministically.
    if is_configured(&state, &library_id) {
        return Err(ApiError::ConfiguredLibrary);
    }
    let request: UpdateLibraryRequest = parse_body(&body)?;
    if request.is_empty() {
        return Err(ApiError::InvalidLibrary(
            "at least one of name, media_type, paths or enabled is required",
        ));
    }
    let name = request.name.as_deref().map(validate_name).transpose()?;
    let media_type = request
        .media_type
        .as_deref()
        .map(validate_media_type)
        .transpose()?;
    let paths = match request.paths.as_deref() {
        Some(raw_paths) => {
            let entries = validate_path_entries(raw_paths)?;
            Some(canonicalize_paths(&state, &entries).await?)
        }
        None => None,
    };
    let paths_json = match &paths {
        Some(paths) => Some(
            serde_json::to_string(paths)
                .map_err(|error| ApiError::internal("serialize library paths", error))?,
        ),
        None => None,
    };

    let mut transaction = state
        .databases
        .library_write
        .begin()
        .await
        .map_err(|error| ApiError::database("begin library update", error))?;
    let row = sqlx::query(
        "SELECT name, media_type, paths_json, enabled FROM library_roots WHERE id = ?1",
    )
    .bind(&library_id)
    .fetch_optional(&mut *transaction)
    .await
    .map_err(|error| ApiError::database("load library root for update", error))?
    .ok_or(ApiError::NotFound)?;
    let name = match name {
        Some(name) => name,
        None => decode(&row, "name")?,
    };
    let media_type = match media_type {
        Some(media_type) => media_type.to_owned(),
        None => decode(&row, "media_type")?,
    };
    let paths_json = match paths_json {
        Some(paths_json) => paths_json,
        None => decode(&row, "paths_json")?,
    };
    let enabled = match request.enabled {
        Some(enabled) => i64::from(enabled),
        None => decode::<i64>(&row, "enabled")?,
    };
    sqlx::query(
        "UPDATE library_roots SET name = ?1, media_type = ?2, paths_json = ?3, enabled = ?4 \
         WHERE id = ?5",
    )
    .bind(&name)
    .bind(&media_type)
    .bind(&paths_json)
    .bind(enabled)
    .bind(&library_id)
    .execute(&mut *transaction)
    .await
    .map_err(|error| ApiError::database("update library root", error))?;
    transaction
        .commit()
        .await
        .map_err(|error| ApiError::database("commit library update", error))?;
    state.databases.bump_write_epoch();
    if request.enabled.is_some() {
        services
            .refresh_catalog(
                &state.databases,
                u64::from(state.config.search.nucleo_budget_mib),
            )
            .await;
    }
    tracing::info!(library_id = %library_id, "updated database-managed library root");
    let view = load_library_view(&state, &library_id).await?;
    Ok(Json(json!({ "library": view })))
}

// ---------------------------------------------------------------------------
// DELETE /api/v1/admin/libraries/{id}
// ---------------------------------------------------------------------------

/// `DELETE /api/v1/admin/libraries/{id}`: remove a database-managed root and
/// its catalogue rows. Files on disk are left untouched.
async fn delete_library(
    State(state): State<AppState>,
    Extension(services): Extension<Arc<Services>>,
    Admin(_admin): Admin,
    RoutePath(library_id): RoutePath<String>,
) -> Result<Json<Value>, ApiError> {
    if is_configured(&state, &library_id) {
        return Err(ApiError::ConfiguredLibrary);
    }
    let mut transaction = state
        .databases
        .library_write
        .begin()
        .await
        .map_err(|error| ApiError::database("begin library deletion", error))?;
    let exists: Option<i64> = sqlx::query_scalar("SELECT 1 FROM library_roots WHERE id = ?1")
        .bind(&library_id)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(|error| ApiError::database("load library root for deletion", error))?;
    if exists.is_none() {
        return Err(ApiError::NotFound);
    }
    // Collect work ids before the cascade so we can report the count and clean
    // orphaned `media.db` `archive_entries`.
    let work_ids: Vec<String> = sqlx::query_scalar("SELECT id FROM works WHERE library_id = ?1")
        .bind(&library_id)
        .fetch_all(&mut *transaction)
        .await
        .map_err(|error| ApiError::database("load library works for deletion", error))?;
    let works_removed = i64::try_from(work_ids.len()).unwrap_or(i64::MAX);
    // `work_search` is a standalone FTS5 projection without a foreign key, so
    // clean it here instead of leaving orphan search rows behind the cascade.
    sqlx::query("DELETE FROM work_search WHERE library_id = ?1")
        .bind(&library_id)
        .execute(&mut *transaction)
        .await
        .map_err(|error| ApiError::database("clear library search rows", error))?;
    sqlx::query("DELETE FROM series_search WHERE library_id = ?1")
        .bind(&library_id)
        .execute(&mut *transaction)
        .await
        .map_err(|error| ApiError::database("clear library series search rows", error))?;
    let deleted = sqlx::query("DELETE FROM library_roots WHERE id = ?1")
        .bind(&library_id)
        .execute(&mut *transaction)
        .await
        .map_err(|error| ApiError::database("delete library root", error))?;
    if deleted.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    transaction
        .commit()
        .await
        .map_err(|error| ApiError::database("commit library deletion", error))?;
    state.databases.bump_write_epoch();
    if !work_ids.is_empty() {
        clear_media_archive_entries(&state.databases.media, &work_ids).await;
    }
    services
        .refresh_catalog(
            &state.databases,
            u64::from(state.config.search.nucleo_budget_mib),
        )
        .await;
    tracing::info!(
        library_id = %library_id,
        works_removed,
        "deleted database-managed library root (files on disk are untouched)"
    );
    Ok(Json(
        json!({ "deleted": true, "works_removed": works_removed }),
    ))
}

async fn clear_media_archive_entries(media: &sqlx::SqlitePool, work_ids: &[String]) {
    for chunk in work_ids.chunks(crate::db::IN_BATCH) {
        let mut sql = String::from("DELETE FROM archive_entries WHERE work_id IN (");
        push_placeholders(&mut sql, chunk.len());
        sql.push(')');
        let mut q = sqlx::query(AssertSqlSafe(sql));
        for id in chunk {
            q = q.bind(id);
        }
        if let Err(error) = q.execute(media).await {
            tracing::warn!(%error, "failed to clear media archive_entries for removed works");
        }
    }
}

// ---------------------------------------------------------------------------
// Row decoding and `configured` resolution
// ---------------------------------------------------------------------------

/// The ids declared under `scanner.libraries` in `env.yaml`.
///
/// Rebuilt per request from the immutable [`AppState`] config: the
/// `configured` flag is never stored in SQLite.
fn configured_ids(state: &AppState) -> HashSet<&str> {
    state
        .config
        .scanner
        .libraries
        .iter()
        .map(|library| library.id.as_str())
        .collect()
}

/// Whether `env.yaml` declares this library id.
fn is_configured(state: &AppState, library_id: &str) -> bool {
    state
        .config
        .scanner
        .libraries
        .iter()
        .any(|library| library.id == library_id)
}

/// Builds one admin view from a row selected by [`LIST_SQL`]/[`SINGLE_SQL`].
fn view_from_row(
    row: &sqlx::sqlite::SqliteRow,
    configured: &HashSet<&str>,
) -> Result<LibraryAdminView, ApiError> {
    let id: String = decode(row, "id")?;
    let paths_json: String = decode(row, "paths_json")?;
    Ok(LibraryAdminView {
        configured: configured.contains(id.as_str()),
        id,
        name: decode(row, "name")?,
        media_type: decode(row, "media_type")?,
        paths: decode_paths(&paths_json),
        enabled: decode::<i64>(row, "enabled")? != 0,
        auto_match: decode::<i64>(row, "auto_match")? != 0,
        match_policy: serde_json::from_str(&decode::<String>(row, "match_policy_json")?)
            .unwrap_or_else(|_| json!({})),
        created_at: decode(row, "created_at")?,
        last_scan_at: decode_opt(row, "last_scan_at")?,
        last_scan_ms: decode_opt(row, "last_scan_ms")?,
        work_count: decode(row, "work_count")?,
    })
}

/// Loads one admin view through the read pool.
async fn load_library_view(
    state: &AppState,
    library_id: &str,
) -> Result<LibraryAdminView, ApiError> {
    let row = sqlx::query(SINGLE_SQL)
        .bind(library_id)
        .fetch_optional(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("load admin library", error))?
        .ok_or(ApiError::NotFound)?;
    view_from_row(&row, &configured_ids(state))
}

/// Decodes `library_roots.paths_json`; a malformed value is logged and shown
/// as an empty list instead of failing the whole admin listing.
fn decode_paths(raw: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(raw).unwrap_or_else(|error| {
        tracing::warn!(%error, "library_roots.paths_json is not a JSON string array");
        Vec::new()
    })
}

/// Whether a library id row exists (read pool; create/create races are still
/// resolved by the UNIQUE constraint).
async fn id_exists(state: &AppState, library_id: &str) -> Result<bool, ApiError> {
    let existing: Option<i64> = sqlx::query_scalar("SELECT 1 FROM library_roots WHERE id = ?1")
        .bind(library_id)
        .fetch_optional(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("check library id", error))?;
    Ok(existing.is_some())
}

// ---------------------------------------------------------------------------
// Request parsing and validation
// ---------------------------------------------------------------------------

/// Parses a JSON request body, mapping every failure to the typed library
/// error family so clients always get the JSON error envelope.
fn parse_body<T: serde::de::DeserializeOwned>(body: &Bytes) -> Result<T, ApiError> {
    if body.is_empty() {
        return Err(ApiError::InvalidLibrary("request body is required"));
    }
    serde_json::from_slice(body).map_err(|error| match error.classify() {
        serde_json::error::Category::Syntax | serde_json::error::Category::Eof => {
            ApiError::InvalidLibrary("request body must be valid JSON")
        }
        serde_json::error::Category::Data | serde_json::error::Category::Io => {
            ApiError::InvalidLibrary("request body does not match the library schema")
        }
    })
}

/// Validates and trims a library display name.
fn validate_name(raw: &str) -> Result<String, ApiError> {
    let name = raw.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME_CHARS {
        return Err(ApiError::InvalidLibrary(
            "library name must be 1-120 characters long",
        ));
    }
    Ok(name.to_owned())
}

/// Validates `media_type`; returns the canonical wire spelling.
fn validate_media_type(raw: &str) -> Result<&'static str, ApiError> {
    match raw.trim() {
        "manga" => Ok("manga"),
        "novel" => Ok("novel"),
        "book" => Ok("book"),
        _ => Err(ApiError::InvalidLibrary(
            "media_type must be manga, novel or book",
        )),
    }
}

/// Validates an explicit library id against `^[a-z0-9][a-z0-9_-]{0,63}$`.
fn validate_id(raw: &str) -> Result<String, ApiError> {
    let id = raw.trim();
    if id.is_empty() || id.len() > MAX_ID_BYTES {
        return Err(ApiError::InvalidLibrary(
            "library id must be 1-64 characters long",
        ));
    }
    let first_is_valid = id
        .chars()
        .next()
        .is_some_and(|first| first.is_ascii_lowercase() || first.is_ascii_digit());
    if !first_is_valid {
        return Err(ApiError::InvalidLibrary(
            "library id must start with a lowercase letter or digit",
        ));
    }
    let body_is_valid = id.chars().all(|character| {
        character.is_ascii_lowercase()
            || character.is_ascii_digit()
            || character == '_'
            || character == '-'
    });
    if !body_is_valid {
        return Err(ApiError::InvalidLibrary(
            "library id may only contain lowercase letters, digits, '-' and '_'",
        ));
    }
    Ok(id.to_owned())
}

/// Shape-only path validation (no filesystem access): count, empty entries,
/// absoluteness, the filesystem root and exact payload duplicates.
fn validate_path_entries(raw_paths: &[String]) -> Result<Vec<String>, ApiError> {
    if raw_paths.is_empty() || raw_paths.len() > MAX_PATHS {
        return Err(ApiError::InvalidLibrary(
            "paths must contain between 1 and 16 entries",
        ));
    }
    let root = Path::new("/");
    let mut seen = HashSet::with_capacity(raw_paths.len());
    let mut entries = Vec::with_capacity(raw_paths.len());
    for raw in raw_paths {
        let entry = raw.trim();
        if entry.is_empty() {
            return Err(ApiError::InvalidLibraryPath(
                "library paths must not be empty",
            ));
        }
        let path = Path::new(entry);
        if !path.is_absolute() {
            return Err(ApiError::InvalidLibraryPath(
                "library paths must be absolute (start with '/')",
            ));
        }
        if path == root {
            return Err(ApiError::InvalidLibraryPath(
                "library path must not be the filesystem root",
            ));
        }
        if !seen.insert(entry.to_owned()) {
            return Err(ApiError::InvalidLibrary(
                "paths must not contain duplicates",
            ));
        }
        entries.push(entry.to_owned());
    }
    Ok(entries)
}

/// Filesystem validation for the (already shape-checked) path entries:
/// existence, directory type, readability, canonical form, uniqueness after
/// resolution and the server-state directory denylist.
///
/// All synchronous filesystem work (`canonicalize`, `is_dir`, `read_dir`) runs
/// on the blocking pool so a slow/hung mount never stalls a Tokio worker.
async fn canonicalize_paths(state: &AppState, entries: &[String]) -> Result<Vec<String>, ApiError> {
    let configured = vec![
        state.config.storage.data_dir.clone(),
        state.config.storage.cache_dir.clone(),
        state.config.storage.covers_dir.clone(),
    ];
    let entries = entries.to_vec();
    tokio::task::spawn_blocking(move || {
        let forbidden = forbidden_roots(&configured);
        canonicalize_paths_blocking(&forbidden, &entries)
    })
    .await
    .map_err(|error| {
        tracing::error!(%error, "library path validation task failed");
        ApiError::Internal
    })?
}

/// Blocking half of [`canonicalize_paths`]; runs on the blocking pool.
fn canonicalize_paths_blocking(
    forbidden: &[PathBuf],
    entries: &[String],
) -> Result<Vec<String>, ApiError> {
    let filesystem_root = Path::new("/");
    let mut seen = HashSet::with_capacity(entries.len());
    let mut canonical_paths = Vec::with_capacity(entries.len());
    for entry in entries {
        let canonical = std::fs::canonicalize(entry).map_err(|error| {
            tracing::warn!(%error, "library path rejected: cannot canonicalize");
            ApiError::InvalidLibraryPath("library path does not exist or is not accessible")
        })?;
        if canonical == filesystem_root {
            return Err(ApiError::InvalidLibraryPath(
                "library path must not be the filesystem root",
            ));
        }
        if !canonical.is_dir() {
            return Err(ApiError::InvalidLibraryPath(
                "library path is not a directory",
            ));
        }
        if forbidden.iter().any(|forbidden_root| {
            canonical.starts_with(forbidden_root) || forbidden_root.starts_with(&canonical)
        }) {
            return Err(ApiError::InvalidLibraryPath(
                "library path must not overlap the server data, cache or covers directory",
            ));
        }
        if let Err(error) = std::fs::read_dir(&canonical) {
            tracing::warn!(%error, "library path rejected: directory is not readable");
            return Err(ApiError::InvalidLibraryPath("library path is not readable"));
        }
        if !seen.insert(canonical.clone()) {
            return Err(ApiError::InvalidLibraryPath(
                "library paths must resolve to distinct directories",
            ));
        }
        let Some(canonical) = canonical.to_str() else {
            return Err(ApiError::InvalidLibraryPath(
                "library path must be valid UTF-8",
            ));
        };
        canonical_paths.push(canonical.to_owned());
    }
    Ok(canonical_paths)
}

/// The server-owned directories a library root may not point into.
///
/// Both the canonical form (resolves symlinked storage locations) and the
/// configured spelling (covers a directory that does not exist yet) are
/// collected; [`Path::starts_with`] is component-wise, so
/// `/var/lib/luthesca2` is not mistaken for `/var/lib/luthesca`.
fn forbidden_roots(configured: &[PathBuf]) -> Vec<PathBuf> {
    let mut roots = Vec::with_capacity(6);
    for configured in configured {
        if let Ok(canonical) = std::fs::canonicalize(configured) {
            roots.push(canonical);
        }
        if configured.is_absolute() {
            roots.push(configured.clone());
        }
    }
    roots
}

/// Derives a URL/id-safe slug from the display name and makes it unique.
///
/// Lowercases ASCII letters, maps every other run to `-`, collapses and trims
/// separators, caps the result at 64 bytes; a clash appends `-2`, `-3`, … (the
/// base is shortened when needed so the id never exceeds the 64-byte limit).
async fn derive_unique_id(state: &AppState, name: &str) -> Result<String, ApiError> {
    let base = slugify(name);
    for attempt in 1..=MAX_SLUG_ATTEMPTS {
        let candidate = if attempt == 1 {
            base.clone()
        } else {
            let suffix = format!("-{attempt}");
            let keep = MAX_ID_BYTES.saturating_sub(suffix.len());
            let mut stem = base.clone();
            stem.truncate(stem.len().min(keep));
            while stem.ends_with('-') {
                stem.pop();
            }
            if stem.is_empty() {
                format!("{FALLBACK_SLUG}{suffix}")
            } else {
                format!("{stem}{suffix}")
            }
        };
        if !id_exists(state, &candidate).await? {
            return Ok(candidate);
        }
    }
    Err(ApiError::Conflict)
}

/// Lowercase ASCII slug with `-` separators; never empty and never longer than
/// [`MAX_ID_BYTES`].
fn slugify(name: &str) -> String {
    let mut slug = String::with_capacity(name.len().min(MAX_ID_BYTES));
    let mut last_was_separator = false;
    for character in name.chars() {
        let character = character.to_ascii_lowercase();
        if character.is_ascii_lowercase() || character.is_ascii_digit() {
            if slug.len() < MAX_ID_BYTES {
                slug.push(character);
            }
            last_was_separator = false;
        } else if !last_was_separator && !slug.is_empty() && slug.len() < MAX_ID_BYTES {
            slug.push('-');
            last_was_separator = true;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        FALLBACK_SLUG.to_owned()
    } else {
        slug
    }
}
