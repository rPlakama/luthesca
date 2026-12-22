//! `PUT`/`POST /api/v1/progress/{work_id}`: the calling account's current
//! reading position and the work-level progress/completion model from the
//! EPUB/text reader remediation (`docs/epub-reader-analysis/03-synthesis.md`,
//! findings D4/F7; P2 "durable model").
//!
//! # Contract
//!
//! * `pct` keeps its v1 meaning: the fraction **inside the current chapter** for
//!   `render_pipeline = 'text'` and the fraction of the page count for
//!   `render_pipeline = 'pages'`. Readers anchor with it; it is not a whole-work
//!   figure for text works. PDFs are scanned as `pages` but read as synthetic
//!   reflow chapters (`ceil(page_count / 15)`): page-only writes keep the pages
//!   model, while a chapter/block anchor uses the text model.
//! * `total_pct` is always computed **server-side** from the work's readable
//!   chapters (`chapters.word_count > 0`):
//!   `(Σ words(idx < chapter_idx) + pct × words(chapter_idx)) / Σ words`,
//!   clamped to `0.0..=1.0`. A text work without word weights falls back to the
//!   uniform model `(chapter_idx - 1 + pct) / max(chapter_count, 1)`; the pages
//!   pipeline stores `total_pct = pct` (including PDF page-only writes). A
//!   client-supplied total is never trusted (the request model has no such
//!   field).
//! * `completed` is sticky: a progress write can set it but never clear it, and
//!   end-of-book is inferred too — text: `total_pct >= 0.995` while on the last
//!   readable chapter; pages: `pct >= 0.999`.
//! * `finished_at` is stamped once, the first time `completed` becomes true, and
//!   preserved on every later write (re-reading keeps the original completion).
//! * **Stale-write guard:** when the client sends `updated_at` (Unix ms) that is
//!   more than [`STALE_TOLERANCE_MS`] behind the stored row's `updated_at`, the
//!   write is ignored and the canonical stored row is returned. The 60 s
//!   tolerance absorbs client/server clock skew and beacon reordering; this is a
//!   single-row last-write-wins guard, not a distributed consistency protocol.
//! * **Dedupe:** a payload that matches the stored row (same anchor fields,
//!   `pct` within [`DEDUPE_PCT_EPSILON`], same completion) skips both the
//!   progress **and** the history writes and returns the stored row, so a chatty
//!   reader cannot advance `updated_at`/history ordering with no-op ticks.
//!
//! The upsert and the history session update share one WAL transaction (the
//! 20 s `FsyncBatcher` owns the physical sync) and bump the shared write epoch
//! so the checkpointer cannot idle-skip them.

use std::collections::HashMap;

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Json, Response};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::AssertSqlSafe;
use sqlx::sqlite::SqliteConnection;

use crate::server::auth::Authenticated;
use crate::server::catalog::{
    ProgressView, decode_progress, load_work, push_library_acl, readable_library_ids,
};
use crate::server::services::{decode, now_ms};
use crate::server::{ApiError, AppState};

use super::history;

/// Hard cap on a progress payload (beacon bodies are tiny).
const MAX_PROGRESS_BYTES: usize = 4096;
/// Client↔server clock-skew tolerance for the stale-write guard (60 s).
const STALE_TOLERANCE_MS: i64 = 60_000;
/// Two `pct` values this close describe the same anchor (the client rounds to
/// 1e-6 before sending, so an exact float comparison is unnecessary).
const DEDUPE_PCT_EPSILON: f64 = 1e-6;
/// Text pipeline end-of-book threshold on the last readable chapter.
const TEXT_END_OF_BOOK: f64 = 0.995;
/// Pages pipeline end-of-book threshold.
const PAGES_END_OF_BOOK: f64 = 0.999;

#[derive(Debug, Default, Deserialize)]
struct ProgressUpdate {
    chapter_idx: Option<i64>,
    page_idx: Option<i64>,
    block_idx: Option<i64>,
    char_offset: Option<i64>,
    pct: Option<f64>,
    completed: Option<Value>,
    /// Client wall clock in Unix ms, used only for the stale-write guard.
    updated_at: Option<i64>,
}

#[derive(Debug, Serialize)]
struct ProgressResponse {
    progress: ProgressView,
}

#[derive(Debug, Serialize)]
pub(super) struct ProgressGetResponse {
    progress: Option<ProgressView>,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct ProgressListQuery {
    limit: Option<i64>,
}

#[derive(Debug, Serialize)]
struct ProgressListItem {
    work_id: String,
    work_title: String,
    library_id: String,
    #[serde(flatten)]
    progress: ProgressView,
}

#[derive(Debug, Serialize)]
pub(super) struct ProgressListResponse {
    items: Vec<ProgressListItem>,
}

const PROGRESS_LIST_DEFAULT: i64 = 200;
const PROGRESS_LIST_MAX: i64 = 500;

/// `GET /api/v1/progress/{work_id}`: one work's current progress (or `null`).
pub(super) async fn get_progress(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    Path(work_id): Path<String>,
) -> Result<Json<ProgressGetResponse>, ApiError> {
    let account = &session.account;
    let _work = load_work(&state, account, &work_id).await?;
    let row = sqlx::query(
        "SELECT chapter_idx AS p_chapter_idx, page_idx AS p_page_idx, \
         block_idx AS p_block_idx, char_offset AS p_char_offset, pct AS p_pct, \
         total_pct AS p_total_pct, completed AS p_completed, \
         finished_at AS p_finished_at, updated_at AS p_updated_at \
         FROM reading_progress WHERE account_id = ?1 AND work_id = ?2",
    )
    .bind(&account.id)
    .bind(&work_id)
    .fetch_optional(&state.databases.library_read)
    .await
    .map_err(|error| ApiError::database("load reading progress", error))?;
    let progress = match row {
        Some(row) => decode_progress(&row)?,
        None => None,
    };
    Ok(Json(ProgressGetResponse { progress }))
}

/// `GET /api/v1/progress`: recent progress across readable libraries.
pub(super) async fn list_progress(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    Query(query): Query<ProgressListQuery>,
) -> Result<Json<ProgressListResponse>, ApiError> {
    let allowed = readable_library_ids(&state, &session.account).await?;
    if allowed.is_empty() {
        return Ok(Json(ProgressListResponse { items: Vec::new() }));
    }
    let limit = query
        .limit
        .unwrap_or(PROGRESS_LIST_DEFAULT)
        .clamp(1, PROGRESS_LIST_MAX);
    let mut sql = String::from(
        "SELECT p.work_id, p.chapter_idx AS p_chapter_idx, p.page_idx AS p_page_idx, \
         p.block_idx AS p_block_idx, p.char_offset AS p_char_offset, p.pct AS p_pct, \
         p.total_pct AS p_total_pct, p.completed AS p_completed, \
         p.finished_at AS p_finished_at, p.updated_at AS p_updated_at, \
         w.title AS work_title, w.library_id \
         FROM reading_progress p JOIN works w ON w.id = p.work_id \
         WHERE p.account_id = ? AND ",
    );
    push_library_acl(&mut sql, &allowed);
    sql.push_str(" ORDER BY p.updated_at DESC, p.work_id DESC LIMIT ?");
    let mut statement = sqlx::query(AssertSqlSafe(sql)).bind(&session.account.id);
    for library_id in &allowed {
        statement = statement.bind(library_id);
    }
    let rows = statement
        .bind(limit)
        .fetch_all(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("list reading progress", error))?;
    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        let progress = decode_progress(row)?.ok_or(ApiError::Internal)?;
        items.push(ProgressListItem {
            work_id: decode(row, "work_id")?,
            work_title: decode(row, "work_title")?,
            library_id: decode(row, "library_id")?,
            progress,
        });
    }
    Ok(Json(ProgressListResponse { items }))
}

/// `DELETE /api/v1/progress/{work_id}`: clears reading progress (marks unread).
pub(super) async fn delete_progress(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    Path(work_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let account = &session.account;
    let _work = load_work(&state, account, &work_id).await?;
    sqlx::query("DELETE FROM reading_progress WHERE account_id = ?1 AND work_id = ?2")
        .bind(&account.id)
        .bind(&work_id)
        .execute(&state.databases.library_write)
        .await
        .map_err(|error| ApiError::database("delete reading progress", error))?;
    state.databases.bump_write_epoch();
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT`/`POST /api/v1/progress/{work_id}`.
pub(super) async fn update_progress(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    Path(work_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let account = &session.account;
    let work = load_work(&state, account, &work_id).await?;
    let update = parse_progress_body(&headers, &body)?;
    let requested_updated_at = match update.updated_at {
        Some(timestamp) if timestamp < 0 => {
            return Err(ApiError::BadRequest("updated_at must not be negative"));
        }
        timestamp => timestamp,
    };
    // Validate the payload's own fields before touching the database; defaults
    // for omitted fields come from the stored row below.
    if update.chapter_idx.is_some_and(|idx| idx < 1)
        || update.page_idx.is_some_and(|idx| idx < 0)
        || update.block_idx.is_some_and(|idx| idx < 0)
        || update.char_offset.is_some_and(|idx| idx < 0)
    {
        return Err(ApiError::BadRequest(
            "progress indices must not be negative",
        ));
    }
    if let Some(idx) = update.chapter_idx
        && idx > i64::from(work.max_chapters())
    {
        return Err(ApiError::BadRequest(
            "chapter_idx is out of range for this work",
        ));
    }
    if let Some(pct) = update.pct
        && (!pct.is_finite() || !(0.0..=1.0).contains(&pct))
    {
        return Err(ApiError::BadRequest("pct must be in 0.0..=1.0"));
    }
    let requested_completed = match update.completed.as_ref() {
        Some(value) => {
            Some(boolean_value(value).ok_or(ApiError::BadRequest("completed must be a boolean"))?)
        }
        None => None,
    };

    let mut tx = state
        .databases
        .library_write
        .begin()
        .await
        .map_err(|error| ApiError::database("begin progress transaction", error))?;
    let stored = stored_progress(&mut tx, &account.id, &work_id).await?;

    // Stale-write guard: a client timestamp far enough behind the stored row
    // means a stale reader tab / old offline replay. Do not touch progress or
    // history; hand back the canonical row instead.
    let stale_row = requested_updated_at.and_then(|timestamp| {
        stored
            .as_ref()
            .filter(|row| row.updated_at > timestamp.saturating_add(STALE_TOLERANCE_MS))
    });
    if let Some(row) = stale_row {
        let canonical = row.clone();
        tx.rollback()
            .await
            .map_err(|error| ApiError::database("rollback stale progress", error))?;
        return Ok(progress_response(canonical));
    }

    let chapter_idx = update
        .chapter_idx
        .unwrap_or_else(|| stored.as_ref().map_or(1, |row| row.chapter_idx));
    let page_idx = update
        .page_idx
        .unwrap_or_else(|| stored.as_ref().map_or(0, |row| row.page_idx));
    let block_idx = update
        .block_idx
        .unwrap_or_else(|| stored.as_ref().map_or(0, |row| row.block_idx));
    let char_offset = update
        .char_offset
        .unwrap_or_else(|| stored.as_ref().map_or(0, |row| row.char_offset));
    let pct = update
        .pct
        .unwrap_or_else(|| stored.as_ref().map_or(0.0, |row| row.pct));
    let incoming_completed =
        requested_completed.unwrap_or_else(|| stored.as_ref().is_some_and(|row| row.completed));

    // PDFs are scanned with `render_pipeline = pages` even when read as
    // reflowable text; an anchor inside a synthetic chapter (chapter 2+, block
    // or char offset) uses the whole-work text model, while plain page progress
    // keeps the pages-pipeline logic unchanged.
    let text_mode = work.uses_text_progress(chapter_idx, block_idx, char_offset);
    let (total_pct, last_readable_idx) = if text_mode {
        text_total_pct(
            &mut tx,
            &work_id,
            chapter_idx,
            pct,
            i64::from(work.max_chapters()),
        )
        .await?
    } else {
        (pct.clamp(0.0, 1.0), None)
    };
    let end_of_book = if text_mode {
        total_pct >= TEXT_END_OF_BOOK && last_readable_idx.is_none_or(|last| chapter_idx >= last)
    } else {
        pct >= PAGES_END_OF_BOOK
    };
    // Completion is sticky: never let a re-open / top-of-chapter save clear it.
    let completed =
        incoming_completed || stored.as_ref().is_some_and(|row| row.completed) || end_of_book;
    let now = now_ms();
    let stored_finished_at = stored.as_ref().map_or(0, |row| row.finished_at);
    let finished_at = if stored_finished_at != 0 {
        stored_finished_at
    } else if completed {
        now
    } else {
        0
    };

    // No-op tick: identical anchor/completion. Skip both writes (the response
    // is the already-persisted row, whose `updated_at` stays untouched).
    let duplicate_row = stored.as_ref().filter(|row| {
        row.chapter_idx == chapter_idx
            && row.page_idx == page_idx
            && row.block_idx == block_idx
            && row.char_offset == char_offset
            && (row.pct - pct).abs() <= DEDUPE_PCT_EPSILON
            && row.completed == completed
    });
    if let Some(row) = duplicate_row {
        let canonical = row.clone();
        tx.rollback()
            .await
            .map_err(|error| ApiError::database("rollback duplicate progress", error))?;
        return Ok(progress_response(canonical));
    }

    sqlx::query(
        "INSERT INTO reading_progress \
         (account_id, work_id, chapter_idx, page_idx, block_idx, char_offset, pct, total_pct, \
          completed, finished_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11) \
         ON CONFLICT(account_id, work_id) DO UPDATE SET \
          chapter_idx = excluded.chapter_idx, page_idx = excluded.page_idx, \
          block_idx = excluded.block_idx, char_offset = excluded.char_offset, \
          pct = excluded.pct, total_pct = excluded.total_pct, \
          completed = excluded.completed, finished_at = excluded.finished_at, \
          updated_at = excluded.updated_at",
    )
    .bind(&account.id)
    .bind(&work_id)
    .bind(chapter_idx)
    .bind(page_idx)
    .bind(block_idx)
    .bind(char_offset)
    .bind(pct)
    .bind(total_pct)
    .bind(i64::from(completed))
    .bind(finished_at)
    .bind(now)
    .execute(&mut *tx)
    .await
    .map_err(|error| ApiError::database("upsert reading progress", error))?;
    history::record_open(&mut tx, &account.id, &work_id, chapter_idx, now).await?;
    tx.commit()
        .await
        .map_err(|error| ApiError::database("commit reading progress", error))?;
    state.databases.bump_write_epoch();
    Ok(progress_response(ProgressView {
        chapter_idx,
        page_idx,
        block_idx,
        char_offset,
        pct,
        total_pct,
        completed,
        finished_at,
        updated_at: now,
    }))
}

/// Wraps a progress row in the stable `{ "progress": … }` response body.
fn progress_response(progress: ProgressView) -> Response {
    Json(ProgressResponse { progress }).into_response()
}

/// Loads the account's stored row inside the progress transaction.
async fn stored_progress(
    conn: &mut SqliteConnection,
    account_id: &str,
    work_id: &str,
) -> Result<Option<ProgressView>, ApiError> {
    let row = sqlx::query(
        "SELECT chapter_idx AS p_chapter_idx, page_idx AS p_page_idx, \
         block_idx AS p_block_idx, char_offset AS p_char_offset, pct AS p_pct, \
         total_pct AS p_total_pct, completed AS p_completed, \
         finished_at AS p_finished_at, updated_at AS p_updated_at \
         FROM reading_progress WHERE account_id = ?1 AND work_id = ?2",
    )
    .bind(account_id)
    .bind(work_id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(|error| ApiError::database("load reading progress", error))?;
    let Some(row) = row else {
        return Ok(None);
    };
    decode_progress(&row)
}

/// Word-count-weighted work progression for the text pipeline.
///
/// Returns `(total_pct, last_readable_chapter_idx)`: the highest chapter `idx`
/// with `word_count > 0` is the "last readable chapter" used for end-of-book
/// detection; `None` when the work has no readable word weights at all.
async fn text_total_pct(
    conn: &mut SqliteConnection,
    work_id: &str,
    chapter_idx: i64,
    pct: f64,
    chapter_count: i64,
) -> Result<(f64, Option<i64>), ApiError> {
    let rows = sqlx::query(
        "SELECT idx, word_count FROM chapters \
         WHERE work_id = ?1 AND word_count > 0 ORDER BY idx ASC",
    )
    .bind(work_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(|error| ApiError::database("load chapter weights", error))?;
    let mut words_total: i64 = 0;
    let mut words_before: i64 = 0;
    let mut words_at: i64 = 0;
    let mut last_readable_idx: Option<i64> = None;
    for row in &rows {
        let idx: i64 = decode(row, "idx")?;
        let words: i64 = decode(row, "word_count")?;
        words_total += words;
        if idx < chapter_idx {
            words_before += words;
        } else if idx == chapter_idx {
            words_at = words;
        }
        last_readable_idx = Some(idx);
    }
    let total = if words_total > 0 {
        (words_before as f64 + pct * words_at as f64) / words_total as f64
    } else {
        // No extracted word weights yet: uniform chapter model fallback.
        (chapter_idx as f64 - 1.0 + pct) / chapter_count.max(1) as f64
    };
    Ok((total.clamp(0.0, 1.0), last_readable_idx))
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
    let mut fields: HashMap<String, String> = HashMap::new();
    for pair in text.split('&') {
        let Some((name, value)) = pair.split_once('=') else {
            continue;
        };
        fields.insert(percent_decode_form(name), percent_decode_form(value));
    }
    let number = |name: &str| -> Result<Option<i64>, ApiError> {
        fields
            .get(name)
            .map(|raw| {
                raw.trim()
                    .parse::<i64>()
                    .map_err(|_| ApiError::BadRequest("progress indices must be integers"))
            })
            .transpose()
    };
    let pct = fields
        .get("pct")
        .map(|raw| {
            raw.trim()
                .parse::<f64>()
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
        updated_at: number("updated_at")?,
    })
}

/// Percent-decodes one `application/x-www-form-urlencoded` name/value: `+`
/// becomes a space and valid `%XX` escapes decode; malformed escapes are kept
/// literally and invalid UTF-8 falls back to the raw text.
fn percent_decode_form(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                decoded.push(b' ');
                index += 1;
            }
            b'%' if index + 2 < bytes.len() => {
                match (hex_digit(bytes[index + 1]), hex_digit(bytes[index + 2])) {
                    (Some(high), Some(low)) => {
                        decoded.push(high * 16 + low);
                        index += 3;
                    }
                    _ => {
                        decoded.push(b'%');
                        index += 1;
                    }
                }
            }
            byte => {
                decoded.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8(decoded).unwrap_or_else(|_| raw.to_owned())
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_form_parses_beacon_fields() {
        let update = progress_from_form(
            "chapter_idx=3&page_idx=7&block_idx=2&char_offset=42&pct=0.25&completed=1\
             &updated_at=1700000000000&csrf_token=abc",
        )
        .expect("form parses");
        assert_eq!(update.chapter_idx, Some(3));
        assert_eq!(update.page_idx, Some(7));
        assert_eq!(update.block_idx, Some(2));
        assert_eq!(update.char_offset, Some(42));
        assert_eq!(update.pct, Some(0.25));
        assert_eq!(update.completed, Some(Value::Bool(true)));
        assert_eq!(update.updated_at, Some(1_700_000_000_000));
        assert!(progress_from_form("page_idx=not-a-number").is_err());
    }

    #[test]
    fn progress_json_accepts_booleans_and_numbers() {
        let headers = HeaderMap::new();
        let json = br#"{"chapter_idx":2,"pct":0.5,"completed":true,"updated_at":1700000000000}"#;
        let update = parse_progress_body(&headers, json).expect("json parses");
        assert_eq!(update.completed, Some(Value::Bool(true)));
        assert_eq!(update.updated_at, Some(1_700_000_000_000));
        assert!(parse_progress_body(&headers, b"").is_err());
        assert!(parse_progress_body(&headers, b"not json").is_err());
        assert!(parse_progress_body(&headers, &[b'x'; MAX_PROGRESS_BYTES + 1]).is_err());
    }

    #[test]
    fn progress_form_percent_decodes_values_and_names() {
        let update =
            progress_from_form("chapter%5Fidx=3&pct=0%2E25&completed=true&updated_at=17%30")
                .expect("percent-encoded form parses");
        assert_eq!(update.chapter_idx, Some(3));
        assert_eq!(update.pct, Some(0.25));
        assert_eq!(update.completed, Some(Value::Bool(true)));
        assert_eq!(update.updated_at, Some(170));

        assert_eq!(percent_decode_form("a+b%20c%2E"), "a b c.");
        assert_eq!(percent_decode_form("bad%ZZ"), "bad%ZZ");
        assert_eq!(percent_decode_form("100%"), "100%");
    }
}
