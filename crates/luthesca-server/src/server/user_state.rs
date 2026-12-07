//! Per-account user state: reading progress, preferences, bookmarks and
//! collections (InitialIMPL.md §3.2, threat T5).
//!
//! * `PUT`/`POST /api/v1/progress/{work_id}` upserts
//!   `(chapter_idx, page_idx, block_idx, char_offset, pct)` on the single
//!   `reading_progress` row of the calling account. `POST` is the
//!   `navigator.sendBeacon` path: the browser cannot set custom headers there,
//!   so the body may be `application/json` **or** `text/plain` (the beacon
//!   default for a string payload), and the CSRF token is accepted in the
//!   `?csrf_token=` query by the T2.2 guard. The write is a plain WAL commit
//!   (the 20 s `FsyncBatcher` owns the physical sync) and bumps the shared
//!   write epoch so the checkpointer cannot idle-skip it.
//! * `PATCH /api/v1/prefs` deep-merges an object patch into the account's
//!   `prefs_json` (theme, M3 color knobs, reader typography). A JSON `null`
//!   removes one key. The patch is validated and size-capped before it reaches
//!   SQLite.
//! * `/bookmarks` and `/collections` are private to `auth.account_id`; write
//!   paths first verify that every referenced work is readable by the account,
//!   so a user cannot bookmark/collect another library's content (T5).
//!
//! Every query binds the account id; no response can contain another
//! account's rows.

use std::collections::HashMap;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{delete, get, patch, put};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::auth::Authenticated;
use super::catalog::{
    ProgressView, ensure_works_readable, load_progress, load_work, push_placeholders,
    readable_library_ids,
};
use super::services::{decode, now_ms};
use super::{ApiError, AppState};

/// Hard cap on a progress payload (beacon bodies are tiny).
const MAX_PROGRESS_BYTES: usize = 4096;
/// Hard cap on one prefs patch.
const MAX_PREFS_BYTES: usize = 64 * 1024;
/// Longest bookmark label.
const MAX_LABEL_CHARS: usize = 200;
/// Maximum bookmark rows returned by one listing.
const BOOKMARK_PAGE: i64 = 500;

mod collections;
mod history;

/// The user-state routes.
pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/progress/{work_id}",
            put(update_progress).post(update_progress),
        )
        .route("/api/v1/prefs", patch(update_prefs))
        .route(
            "/api/v1/bookmarks",
            get(list_bookmarks)
                .post(create_bookmark)
                .delete(delete_bookmark_query),
        )
        .route("/api/v1/bookmarks/{id}", delete(delete_bookmark))
        .merge(collections::router())
        .merge(history::router())
}

// ---------------------------------------------------------------------------
// Progress
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
struct ProgressUpdate {
    chapter_idx: Option<i64>,
    page_idx: Option<i64>,
    block_idx: Option<i64>,
    char_offset: Option<i64>,
    pct: Option<f64>,
    completed: Option<Value>,
}

#[derive(Debug, Serialize)]
struct ProgressResponse {
    progress: ProgressView,
}

/// `PUT`/`POST /api/v1/progress/{work_id}`.
async fn update_progress(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    Path(work_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let account = &session.account;
    load_work(&state, account, &work_id).await?;
    let update = parse_progress_body(&headers, &body)?;
    let existing = load_progress(&state, account, &work_id).await?;

    let chapter_idx = update
        .chapter_idx
        .unwrap_or_else(|| existing.as_ref().map_or(1, |row| row.chapter_idx));
    let page_idx = update
        .page_idx
        .unwrap_or_else(|| existing.as_ref().map_or(0, |row| row.page_idx));
    let block_idx = update
        .block_idx
        .unwrap_or_else(|| existing.as_ref().map_or(0, |row| row.block_idx));
    let char_offset = update
        .char_offset
        .unwrap_or_else(|| existing.as_ref().map_or(0, |row| row.char_offset));
    if chapter_idx < 1 || page_idx < 0 || block_idx < 0 || char_offset < 0 {
        return Err(ApiError::BadRequest(
            "progress indices must not be negative",
        ));
    }
    let pct = match update.pct {
        Some(pct) => {
            if !pct.is_finite() || !(0.0..=1.0).contains(&pct) {
                return Err(ApiError::BadRequest("pct must be in 0.0..=1.0"));
            }
            pct
        }
        None => existing.as_ref().map_or(0.0, |row| row.pct),
    };
    let completed = match update.completed.as_ref() {
        Some(value) => match boolean_value(value) {
            Some(completed) => completed,
            None => return Err(ApiError::BadRequest("completed must be a boolean")),
        },
        None => existing.as_ref().is_some_and(|row| row.completed),
    };
    let updated_at = now_ms();
    let mut tx = state
        .databases
        .library_write
        .begin()
        .await
        .map_err(|error| ApiError::database("begin progress transaction", error))?;
    sqlx::query(
        "INSERT INTO reading_progress \
         (account_id, work_id, chapter_idx, page_idx, block_idx, char_offset, pct, completed, \
          updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) \
         ON CONFLICT(account_id, work_id) DO UPDATE SET \
          chapter_idx = excluded.chapter_idx, page_idx = excluded.page_idx, \
          block_idx = excluded.block_idx, char_offset = excluded.char_offset, \
          pct = excluded.pct, completed = excluded.completed, updated_at = excluded.updated_at",
    )
    .bind(&account.id)
    .bind(&work_id)
    .bind(chapter_idx)
    .bind(page_idx)
    .bind(block_idx)
    .bind(char_offset)
    .bind(pct)
    .bind(i64::from(completed))
    .bind(updated_at)
    .execute(&mut *tx)
    .await
    .map_err(|error| ApiError::database("upsert reading progress", error))?;
    history::record_open(&mut tx, &account.id, &work_id, chapter_idx, updated_at).await?;
    tx.commit()
        .await
        .map_err(|error| ApiError::database("commit reading progress", error))?;
    state.databases.bump_write_epoch();
    Ok(Json(ProgressResponse {
        progress: ProgressView {
            chapter_idx,
            page_idx,
            block_idx,
            char_offset,
            pct,
            completed,
            updated_at,
        },
    })
    .into_response())
}

/// Parses a beacon/browser payload: JSON, `text/plain` JSON or urlencoded form.
fn parse_progress_body(headers: &HeaderMap, body: &[u8]) -> Result<ProgressUpdate, ApiError> {
    if body.is_empty() {
        return Err(ApiError::BadRequest("progress payload must not be empty"));
    }
    if body.len() > MAX_PROGRESS_BYTES {
        return Err(ApiError::BadRequest("progress payload is too large"));
    }
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if content_type.starts_with("application/x-www-form-urlencoded") {
        let text = std::str::from_utf8(body)
            .map_err(|_| ApiError::BadRequest("progress payload must be valid UTF-8"))?;
        return progress_from_form(text);
    }
    // `application/json` and `text/plain` both parse as JSON: a beacon with a
    // string body sends `text/plain;charset=UTF-8`, a beacon with a JSON Blob
    // sends `application/json`.
    serde_json::from_slice::<ProgressUpdate>(body)
        .map_err(|_| ApiError::BadRequest("progress payload must be valid JSON"))
}

/// Parses a urlencoded progress form (numeric fields only).
fn progress_from_form(text: &str) -> Result<ProgressUpdate, ApiError> {
    let mut fields: HashMap<&str, &str> = HashMap::new();
    for pair in text.split('&') {
        let Some((name, value)) = pair.split_once('=') else {
            continue;
        };
        fields.insert(name, value);
    }
    let number = |name: &str| -> Result<Option<i64>, ApiError> {
        fields
            .get(name)
            .map(|raw| {
                raw.parse::<i64>()
                    .map_err(|_| ApiError::BadRequest("progress indices must be integers"))
            })
            .transpose()
    };
    let pct = fields
        .get("pct")
        .map(|raw| {
            raw.parse::<f64>()
                .map_err(|_| ApiError::BadRequest("pct must be a number"))
        })
        .transpose()?;
    let completed = fields
        .get("completed")
        .map(|raw| Value::Bool(matches!(raw.trim(), "1" | "true" | "yes" | "on")));
    Ok(ProgressUpdate {
        chapter_idx: number("chapter_idx")?,
        page_idx: number("page_idx")?,
        block_idx: number("block_idx")?,
        char_offset: number("char_offset")?,
        pct,
        completed,
    })
}

/// Interprets a JSON scalar as a boolean.
fn boolean_value(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(value) => Some(*value),
        Value::Number(number) => number.as_i64().map(|number| number != 0),
        Value::String(text) => match text.trim() {
            "1" | "true" => Some(true),
            "0" | "false" => Some(false),
            _ => None,
        },
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

// ---------------------------------------------------------------------------
// Preferences
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
struct PrefsResponse {
    prefs: Value,
}

/// `PATCH /api/v1/prefs`: deep-merge theme/typography knobs into `prefs_json`.
async fn update_prefs(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    Json(patch): Json<Value>,
) -> Result<Json<PrefsResponse>, ApiError> {
    let account = &session.account;
    let Value::Object(patch) = patch else {
        return Err(ApiError::BadRequest("prefs patch must be a JSON object"));
    };
    let encoded = serde_json::to_string(&patch)
        .map_err(|_| ApiError::BadRequest("prefs patch must be serializable"))?;
    if encoded.len() > MAX_PREFS_BYTES {
        return Err(ApiError::BadRequest("prefs patch is too large"));
    }
    let stored: Option<String> =
        sqlx::query_scalar("SELECT prefs_json FROM accounts WHERE id = ?1")
            .bind(&account.id)
            .fetch_optional(&state.databases.library_read)
            .await
            .map_err(|error| ApiError::database("load account prefs", error))?;
    let stored = stored.ok_or(ApiError::Unauthorized)?;
    let mut current = match serde_json::from_str::<Value>(&stored) {
        Ok(Value::Object(current)) => current,
        Ok(_) | Err(_) => Map::new(),
    };
    merge_json(&mut current, patch);
    let merged = Value::Object(current);
    let serialized = merged.to_string();
    if serialized.len() > MAX_PREFS_BYTES {
        return Err(ApiError::BadRequest("merged prefs would be too large"));
    }
    sqlx::query("UPDATE accounts SET prefs_json = ?1, updated_at = ?2 WHERE id = ?3")
        .bind(&serialized)
        .bind(now_ms())
        .bind(&account.id)
        .execute(&state.databases.library_write)
        .await
        .map_err(|error| ApiError::database("update account prefs", error))?;
    state.databases.bump_write_epoch();
    Ok(Json(PrefsResponse { prefs: merged }))
}

/// Recursively merges `patch` into `target`; `null` deletes one key.
fn merge_json(target: &mut Map<String, Value>, patch: Map<String, Value>) {
    for (key, value) in patch {
        match value {
            Value::Null => {
                target.remove(&key);
            }
            Value::Object(object) => {
                let entry = target
                    .entry(key)
                    .or_insert_with(|| Value::Object(Map::new()));
                if let Value::Object(existing) = entry {
                    merge_json(existing, object);
                } else {
                    *entry = Value::Object(object);
                }
            }
            value => {
                target.insert(key, value);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Bookmarks
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
struct BookmarksResponse {
    bookmarks: Vec<BookmarkView>,
}

#[derive(Debug, Serialize)]
struct BookmarkView {
    id: String,
    work_id: String,
    work_title: String,
    chapter_idx: i64,
    page_idx: i64,
    block_idx: i64,
    char_offset: i64,
    label: String,
    created_at: i64,
}

#[derive(Debug, Deserialize)]
struct CreateBookmark {
    work_id: String,
    #[serde(default)]
    chapter_idx: Option<i64>,
    #[serde(default)]
    page_idx: Option<i64>,
    #[serde(default)]
    block_idx: Option<i64>,
    #[serde(default)]
    char_offset: Option<i64>,
    #[serde(default)]
    label: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DeleteQuery {
    id: Option<String>,
}

/// `GET /api/v1/bookmarks`: the account's bookmarks, newest first.
///
/// Bookmarked works are filtered through the same `account_library_access` set
/// as every catalog route (review B2a): revoking a grant immediately hides the
/// bookmark's title/metadata without failing the request.
async fn list_bookmarks(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
) -> Result<Json<BookmarksResponse>, ApiError> {
    let allowed = readable_library_ids(&state, &session.account).await?;
    if allowed.is_empty() {
        return Ok(Json(BookmarksResponse {
            bookmarks: Vec::new(),
        }));
    }
    let mut sql = String::from(
        "SELECT b.id, b.work_id, b.chapter_idx, b.page_idx, b.block_idx, b.char_offset, \
         b.label, b.created_at, w.title AS work_title \
         FROM bookmarks b JOIN works w ON w.id = b.work_id \
         WHERE b.account_id = ? AND w.library_id IN (",
    );
    push_placeholders(&mut sql, allowed.len());
    sql.push_str(") ORDER BY b.created_at DESC, b.id DESC LIMIT ?");
    let mut query = sqlx::query(sqlx::AssertSqlSafe(sql)).bind(&session.account.id);
    for library_id in &allowed {
        query = query.bind(library_id);
    }
    let rows = query
        .bind(BOOKMARK_PAGE)
        .fetch_all(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("list bookmarks", error))?;
    let mut bookmarks = Vec::with_capacity(rows.len());
    for row in rows {
        bookmarks.push(BookmarkView {
            id: decode(&row, "id")?,
            work_id: decode(&row, "work_id")?,
            work_title: decode(&row, "work_title")?,
            chapter_idx: decode(&row, "chapter_idx")?,
            page_idx: decode(&row, "page_idx")?,
            block_idx: decode(&row, "block_idx")?,
            char_offset: decode(&row, "char_offset")?,
            label: decode(&row, "label")?,
            created_at: decode(&row, "created_at")?,
        });
    }
    Ok(Json(BookmarksResponse { bookmarks }))
}

/// `POST /api/v1/bookmarks`: create one bookmark for the calling account.
async fn create_bookmark(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    Json(request): Json<CreateBookmark>,
) -> Result<Response, ApiError> {
    let account = &session.account;
    ensure_works_readable(&state, account, std::slice::from_ref(&request.work_id)).await?;
    let work_title: Option<String> = sqlx::query_scalar("SELECT title FROM works WHERE id = ?1")
        .bind(&request.work_id)
        .fetch_optional(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("load bookmarked work title", error))?;
    let label = validate_label(request.label.as_deref())?;
    let id = uuid::Uuid::now_v7().to_string();
    let created_at = now_ms();
    let bookmark = BookmarkView {
        id: id.clone(),
        work_id: request.work_id,
        work_title: work_title.unwrap_or_default(),
        chapter_idx: request.chapter_idx.unwrap_or(1).max(1),
        page_idx: request.page_idx.unwrap_or(0).max(0),
        block_idx: request.block_idx.unwrap_or(0).max(0),
        char_offset: request.char_offset.unwrap_or(0).max(0),
        label,
        created_at,
    };
    sqlx::query(
        "INSERT INTO bookmarks (id, account_id, work_id, chapter_idx, page_idx, block_idx, \
         char_offset, label, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )
    .bind(&bookmark.id)
    .bind(&account.id)
    .bind(&bookmark.work_id)
    .bind(bookmark.chapter_idx)
    .bind(bookmark.page_idx)
    .bind(bookmark.block_idx)
    .bind(bookmark.char_offset)
    .bind(&bookmark.label)
    .bind(bookmark.created_at)
    .execute(&state.databases.library_write)
    .await
    .map_err(|error| ApiError::database("create bookmark", error))?;
    state.databases.bump_write_epoch();
    let body = serde_json::json!({ "bookmark": bookmark });
    Ok((StatusCode::CREATED, Json(body)).into_response())
}

fn validate_label(raw: Option<&str>) -> Result<String, ApiError> {
    let label = raw.unwrap_or("").trim();
    if label.chars().count() > MAX_LABEL_CHARS {
        return Err(ApiError::BadRequest(
            "label must be at most 200 characters long",
        ));
    }
    if label.chars().any(char::is_control) {
        return Err(ApiError::BadRequest(
            "label must not contain control characters",
        ));
    }
    Ok(label.to_owned())
}

/// `DELETE /api/v1/bookmarks/{id}`.
async fn delete_bookmark(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    delete_bookmark_for(&state, &session.account.id, &id).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// `DELETE /api/v1/bookmarks?id=…` (fetch-friendly variant).
async fn delete_bookmark_query(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    Query(query): Query<DeleteQuery>,
) -> Result<Json<Value>, ApiError> {
    let id = query
        .id
        .filter(|id| !id.trim().is_empty())
        .ok_or(ApiError::BadRequest("bookmark id is required"))?;
    delete_bookmark_for(&state, &session.account.id, id.trim()).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn delete_bookmark_for(
    state: &AppState,
    account_id: &str,
    bookmark_id: &str,
) -> Result<(), ApiError> {
    let deleted = sqlx::query("DELETE FROM bookmarks WHERE id = ?1 AND account_id = ?2")
        .bind(bookmark_id)
        .bind(account_id)
        .execute(&state.databases.library_write)
        .await
        .map_err(|error| ApiError::database("delete bookmark", error))?;
    if deleted.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    state.databases.bump_write_epoch();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefs_merge_is_deep_and_null_deletes() {
        let mut target = serde_json::json!({
            "theme": "dark",
            "reader": {"font_size": 18, "line_height": 1.6},
        })
        .as_object()
        .cloned()
        .expect("object");
        let patch = serde_json::json!({
            "reader": {"font_size": 20, "family": "serif"},
            "m3": {"spec": "dms"},
            "theme": null,
        })
        .as_object()
        .cloned()
        .expect("object");
        merge_json(&mut target, patch);
        let merged = Value::Object(target);
        assert_eq!(merged["theme"], Value::Null, "null removes the key");
        assert_eq!(merged["reader"]["font_size"], 20);
        assert_eq!(merged["reader"]["line_height"], 1.6);
        assert_eq!(merged["reader"]["family"], "serif");
        assert_eq!(merged["m3"]["spec"], "dms");
    }

    #[test]
    fn progress_form_parses_beacon_fields() {
        let update = progress_from_form(
            "chapter_idx=3&page_idx=7&block_idx=2&char_offset=42&pct=0.25&completed=1\
             &csrf_token=abc",
        )
        .expect("form parses");
        assert_eq!(update.chapter_idx, Some(3));
        assert_eq!(update.page_idx, Some(7));
        assert_eq!(update.block_idx, Some(2));
        assert_eq!(update.char_offset, Some(42));
        assert_eq!(update.pct, Some(0.25));
        assert_eq!(update.completed, Some(Value::Bool(true)));
        assert!(progress_from_form("page_idx=not-a-number").is_err());
    }

    #[test]
    fn progress_json_accepts_booleans_and_numbers() {
        let headers = HeaderMap::new();
        let json = br#"{"chapter_idx":2,"pct":0.5,"completed":true}"#;
        let update = parse_progress_body(&headers, json).expect("json parses");
        assert_eq!(update.completed, Some(Value::Bool(true)));
        assert!(parse_progress_body(&headers, b"").is_err());
        assert!(parse_progress_body(&headers, b"not json").is_err());
        assert!(parse_progress_body(&headers, &[b'x'; MAX_PROGRESS_BYTES + 1]).is_err());
    }

    #[test]
    fn labels_are_validated() {
        assert_eq!(
            validate_label(Some("  chapter one ")).expect("label"),
            "chapter one"
        );
        assert!(validate_label(Some(&"x".repeat(MAX_LABEL_CHARS + 1))).is_err());
        assert!(validate_label(Some("bad\nlabel")).is_err());
    }
}
