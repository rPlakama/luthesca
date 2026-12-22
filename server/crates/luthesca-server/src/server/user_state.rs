//! Per-account user state: reading progress, preferences, bookmarks and
//! collections (InitialIMPL.md §3.2, threat T5).
//!
//! * [`progress`] handles `PUT`/`POST /api/v1/progress/{work_id}`: the current
//!   anchor plus the server-computed whole-work `total_pct`, sticky
//!   `completed`/`finished_at` semantics, the stale-write guard and the
//!   identical-payload dedupe. `POST` is the `navigator.sendBeacon` path: the
//!   browser cannot set custom headers there, so the body may be
//!   `application/json` **or** `text/plain` (the beacon default for a string
//!   payload), and the CSRF token is accepted in the `?csrf_token=` query by the
//!   T2.2 guard. The write is a plain WAL commit (the 20 s `FsyncBatcher` owns
//!   the physical sync) and bumps the shared write epoch so the checkpointer
//!   cannot idle-skip it.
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

use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{delete, get};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::auth::Authenticated;
use super::catalog::{ensure_works_readable, push_library_acl, readable_library_ids};
use super::services::{decode, now_ms};
use super::{ApiError, AppState};

/// Hard cap on one prefs patch.
const MAX_PREFS_BYTES: usize = 64 * 1024;
/// Longest bookmark label.
const MAX_LABEL_CHARS: usize = 200;
/// Maximum bookmark rows returned by one listing.
const BOOKMARK_PAGE: i64 = 500;

mod annotations;
mod collections;
mod history;
mod likes;
mod progress;

/// The user-state routes.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/progress", get(progress::list_progress))
        .route(
            "/api/v1/progress/{work_id}",
            get(progress::get_progress)
                .put(progress::update_progress)
                .post(progress::update_progress)
                .delete(progress::delete_progress),
        )
        .route("/api/v1/prefs", get(get_prefs).patch(update_prefs))
        .route(
            "/api/v1/bookmarks",
            get(list_bookmarks)
                .post(create_bookmark)
                .delete(delete_bookmark_query),
        )
        .route("/api/v1/bookmarks/{id}", delete(delete_bookmark))
        .merge(annotations::router())
        .merge(collections::router())
        .merge(history::router())
        .merge(likes::router())
}

// ---------------------------------------------------------------------------
// Preferences
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
struct PrefsResponse {
    prefs: Value,
}

/// `GET /api/v1/prefs`: current account preferences.
async fn get_prefs(Authenticated(session): Authenticated) -> Result<Json<PrefsResponse>, ApiError> {
    Ok(Json(PrefsResponse {
        prefs: session.account.prefs,
    }))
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
    // Read-merge-write inside one write transaction so concurrent PATCHes
    // cannot lose each other's keys.
    let mut transaction = state
        .databases
        .library_write
        .begin()
        .await
        .map_err(|error| ApiError::database("begin prefs update", error))?;
    let stored: Option<String> =
        sqlx::query_scalar("SELECT prefs_json FROM accounts WHERE id = ?1")
            .bind(&account.id)
            .fetch_optional(&mut *transaction)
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
        .execute(&mut *transaction)
        .await
        .map_err(|error| ApiError::database("update account prefs", error))?;
    transaction
        .commit()
        .await
        .map_err(|error| ApiError::database("commit prefs update", error))?;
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
         WHERE b.account_id = ? AND ",
    );
    push_library_acl(&mut sql, &allowed);
    sql.push_str(" ORDER BY b.created_at DESC, b.id DESC LIMIT ?");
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
    fn labels_are_validated() {
        assert_eq!(
            validate_label(Some("  chapter one ")).expect("label"),
            "chapter one"
        );
        assert!(validate_label(Some(&"x".repeat(MAX_LABEL_CHARS + 1))).is_err());
        assert!(validate_label(Some("bad\nlabel")).is_err());
    }
}
