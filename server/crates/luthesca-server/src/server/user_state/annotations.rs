//! Per-account text highlights, annotations, and in-reader bookmarks (T4.4).

use axum::Router;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json};
use axum::routing::{delete, get, patch};
use serde::{Deserialize, Serialize};
use sqlx::Row;

use super::super::auth::Authenticated;
use super::super::catalog::load_work;
use super::super::services::now_ms;
use super::super::{ApiError, AppState};

/// Hard cap on a reader note body (bytes).
const MAX_NOTE_BYTES: usize = 16 * 1024;
/// Hard cap on `selected_text` (bytes).
const MAX_SELECTED_TEXT_BYTES: usize = 8192;
/// Hard cap on annotations stored per `(account, work)`.
const MAX_ANNOTATIONS_PER_WORK: i64 = 500;
/// Upper bound on block indices / character offsets accepted from clients.
const MAX_BLOCK_INDEX: u32 = 10_000_000;
const MAX_BLOCK_OFFSET: u32 = 1_000_000;
/// Longest reader bookmark label.
const MAX_BOOKMARK_LABEL_CHARS: usize = 200;

pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/works/{id}/annotations",
            get(list_annotations).post(create_annotation),
        )
        .route(
            "/api/v1/annotations/{id}",
            patch(update_annotation).delete(delete_annotation),
        )
        .route(
            "/api/v1/works/{id}/bookmarks",
            get(list_reader_bookmarks).post(create_reader_bookmark),
        )
        .route(
            "/api/v1/works/{id}/bookmarks/{bm_id}",
            delete(delete_reader_bookmark),
        )
}

#[derive(Debug, Serialize)]
struct AnnotationView {
    id: String,
    work_id: String,
    chapter_idx: u32,
    start_block: u32,
    start_offset: u32,
    end_block: u32,
    end_offset: u32,
    selected_text: String,
    note_md: String,
    color_slot: u32,
    created_at: i64,
    updated_at: i64,
}

#[derive(Debug, Deserialize)]
struct CreateAnnotationBody {
    chapter_idx: u32,
    start_block: u32,
    start_offset: u32,
    end_block: u32,
    end_offset: u32,
    selected_text: String,
    #[serde(default)]
    note_md: String,
    #[serde(default)]
    color_slot: u32,
}

#[derive(Debug, Deserialize)]
struct UpdateAnnotationBody {
    note_md: Option<String>,
    color_slot: Option<u32>,
}

#[derive(Debug, Serialize)]
struct ReaderBookmarkView {
    id: String,
    work_id: String,
    chapter_idx: u32,
    page_idx: u32,
    block_idx: u32,
    char_offset: u32,
    label: String,
    created_at: i64,
}

#[derive(Debug, Deserialize)]
struct CreateReaderBookmarkBody {
    #[serde(default = "default_chapter")]
    chapter_idx: u32,
    #[serde(default)]
    page_idx: u32,
    #[serde(default)]
    block_idx: u32,
    #[serde(default)]
    char_offset: u32,
    #[serde(default)]
    label: String,
}

const fn default_chapter() -> u32 {
    1
}

async fn list_annotations(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    Path(work_id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let _ = load_work(&state, &session.account, &work_id).await?;
    let rows = sqlx::query(
        "SELECT id, work_id, chapter_idx, start_block, start_offset, end_block, end_offset, \
         selected_text, note_md, color_slot, created_at, updated_at \
         FROM annotations WHERE account_id = ?1 AND work_id = ?2 \
         ORDER BY chapter_idx ASC, start_block ASC, start_offset ASC",
    )
    .bind(&session.account.id)
    .bind(&work_id)
    .fetch_all(&state.databases.library_read)
    .await
    .map_err(|e| ApiError::database("list annotations", e))?;

    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        items.push(AnnotationView {
            id: row
                .try_get("id")
                .map_err(|e| ApiError::database("ann id", e))?,
            work_id: row
                .try_get("work_id")
                .map_err(|e| ApiError::database("ann wid", e))?,
            chapter_idx: u32::try_from(row.try_get::<i64, _>("chapter_idx").unwrap_or(1))
                .unwrap_or(1),
            start_block: u32::try_from(row.try_get::<i64, _>("start_block").unwrap_or(0))
                .unwrap_or(0),
            start_offset: u32::try_from(row.try_get::<i64, _>("start_offset").unwrap_or(0))
                .unwrap_or(0),
            end_block: u32::try_from(row.try_get::<i64, _>("end_block").unwrap_or(0)).unwrap_or(0),
            end_offset: u32::try_from(row.try_get::<i64, _>("end_offset").unwrap_or(0))
                .unwrap_or(0),
            selected_text: row.try_get("selected_text").unwrap_or_default(),
            note_md: row.try_get("note_md").unwrap_or_default(),
            color_slot: u32::try_from(row.try_get::<i64, _>("color_slot").unwrap_or(0))
                .unwrap_or(0),
            created_at: row.try_get("created_at").unwrap_or(0),
            updated_at: row.try_get("updated_at").unwrap_or(0),
        });
    }
    Ok(Json(serde_json::json!({ "annotations": items })))
}

async fn create_annotation(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    Path(work_id): Path<String>,
    Json(body): Json<CreateAnnotationBody>,
) -> Result<impl IntoResponse, ApiError> {
    let work = load_work(&state, &session.account, &work_id).await?;
    let selected = validate_selected_text(&body.selected_text)?;
    let note_md = validate_note_md(&body.note_md)?;
    validate_annotation_bounds(
        &work,
        body.chapter_idx,
        body.start_block,
        body.start_offset,
        body.end_block,
        body.end_offset,
    )?;
    let existing: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM annotations WHERE account_id = ?1 AND work_id = ?2",
    )
    .bind(&session.account.id)
    .bind(&work_id)
    .fetch_one(&state.databases.library_read)
    .await
    .map_err(|e| ApiError::database("count annotations", e))?;
    if existing >= MAX_ANNOTATIONS_PER_WORK {
        return Err(ApiError::BadRequest(
            "annotation limit reached for this work",
        ));
    }
    let id = uuid::Uuid::now_v7().to_string();
    let now = now_ms();
    let slot = body.color_slot.min(4);
    sqlx::query(
        "INSERT INTO annotations \
         (id, account_id, work_id, chapter_idx, start_block, start_offset, end_block, end_offset, \
          selected_text, note_md, color_slot, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?12)",
    )
    .bind(&id)
    .bind(&session.account.id)
    .bind(&work_id)
    .bind(i64::from(body.chapter_idx))
    .bind(i64::from(body.start_block))
    .bind(i64::from(body.start_offset))
    .bind(i64::from(body.end_block))
    .bind(i64::from(body.end_offset))
    .bind(selected)
    .bind(&note_md)
    .bind(i64::from(slot))
    .bind(now)
    .execute(&state.databases.library_write)
    .await
    .map_err(|e| ApiError::database("create annotation", e))?;
    state.databases.bump_write_epoch();

    Ok((
        StatusCode::CREATED,
        Json(serde_json::json!({
            "annotation": AnnotationView {
                id,
                work_id,
                chapter_idx: body.chapter_idx,
                start_block: body.start_block,
                start_offset: body.start_offset,
                end_block: body.end_block,
                end_offset: body.end_offset,
                selected_text: selected.to_owned(),
                note_md,
                color_slot: slot,
                created_at: now,
                updated_at: now,
            }
        })),
    ))
}

async fn update_annotation(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    Path(id): Path<String>,
    Json(body): Json<UpdateAnnotationBody>,
) -> Result<impl IntoResponse, ApiError> {
    let note_md = body.note_md.as_deref().map(validate_note_md).transpose()?;
    let now = now_ms();
    let res = sqlx::query(
        "UPDATE annotations \
         SET note_md = COALESCE(?3, note_md), \
             color_slot = COALESCE(?4, color_slot), \
             updated_at = ?5 \
         WHERE id = ?1 AND account_id = ?2",
    )
    .bind(&id)
    .bind(&session.account.id)
    .bind(note_md.as_deref())
    .bind(body.color_slot.map(|s| i64::from(s.min(4))))
    .bind(now)
    .execute(&state.databases.library_write)
    .await
    .map_err(|e| ApiError::database("update annotation", e))?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    state.databases.bump_write_epoch();
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_annotation(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let res = sqlx::query("DELETE FROM annotations WHERE id = ?1 AND account_id = ?2")
        .bind(&id)
        .bind(&session.account.id)
        .execute(&state.databases.library_write)
        .await
        .map_err(|e| ApiError::database("delete annotation", e))?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    state.databases.bump_write_epoch();
    Ok(StatusCode::NO_CONTENT)
}

async fn list_reader_bookmarks(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    Path(work_id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let _ = load_work(&state, &session.account, &work_id).await?;
    let rows = sqlx::query(
        "SELECT id, work_id, chapter_idx, page_idx, block_idx, char_offset, label, created_at \
         FROM reader_bookmarks WHERE account_id = ?1 AND work_id = ?2 \
         ORDER BY created_at DESC",
    )
    .bind(&session.account.id)
    .bind(&work_id)
    .fetch_all(&state.databases.library_read)
    .await
    .map_err(|e| ApiError::database("list reader bookmarks", e))?;

    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        items.push(ReaderBookmarkView {
            id: row
                .try_get("id")
                .map_err(|e| ApiError::database("bm id", e))?,
            work_id: row
                .try_get("work_id")
                .map_err(|e| ApiError::database("bm wid", e))?,
            chapter_idx: u32::try_from(row.try_get::<i64, _>("chapter_idx").unwrap_or(1))
                .unwrap_or(1),
            page_idx: u32::try_from(row.try_get::<i64, _>("page_idx").unwrap_or(0)).unwrap_or(0),
            block_idx: u32::try_from(row.try_get::<i64, _>("block_idx").unwrap_or(0)).unwrap_or(0),
            char_offset: u32::try_from(row.try_get::<i64, _>("char_offset").unwrap_or(0))
                .unwrap_or(0),
            label: row.try_get("label").unwrap_or_default(),
            created_at: row.try_get("created_at").unwrap_or(0),
        });
    }
    Ok(Json(serde_json::json!({ "bookmarks": items })))
}

async fn create_reader_bookmark(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    Path(work_id): Path<String>,
    Json(body): Json<CreateReaderBookmarkBody>,
) -> Result<impl IntoResponse, ApiError> {
    let work = load_work(&state, &session.account, &work_id).await?;
    validate_chapter_idx(&work, body.chapter_idx)?;
    if body.page_idx > MAX_BLOCK_INDEX
        || body.block_idx > MAX_BLOCK_INDEX
        || body.char_offset > MAX_BLOCK_OFFSET
    {
        return Err(ApiError::BadRequest("bookmark position is out of bounds"));
    }
    let id = uuid::Uuid::now_v7().to_string();
    let now = now_ms();
    let label = validate_bookmark_label(&body.label)?;
    sqlx::query(
        "INSERT INTO reader_bookmarks \
         (id, account_id, work_id, chapter_idx, page_idx, block_idx, char_offset, label, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )
    .bind(&id)
    .bind(&session.account.id)
    .bind(&work_id)
    .bind(i64::from(body.chapter_idx))
    .bind(i64::from(body.page_idx))
    .bind(i64::from(body.block_idx))
    .bind(i64::from(body.char_offset))
    .bind(&label)
    .bind(now)
    .execute(&state.databases.library_write)
    .await
    .map_err(|e| ApiError::database("create reader bookmark", e))?;
    state.databases.bump_write_epoch();

    Ok((
        StatusCode::CREATED,
        Json(serde_json::json!({
            "bookmark": ReaderBookmarkView {
                id,
                work_id,
                chapter_idx: body.chapter_idx,
                page_idx: body.page_idx,
                block_idx: body.block_idx,
                char_offset: body.char_offset,
                label,
                created_at: now,
            }
        })),
    ))
}

async fn delete_reader_bookmark(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    Path((work_id, bm_id)): Path<(String, String)>,
) -> Result<impl IntoResponse, ApiError> {
    let res = sqlx::query(
        "DELETE FROM reader_bookmarks WHERE id = ?1 AND account_id = ?2 AND work_id = ?3",
    )
    .bind(&bm_id)
    .bind(&session.account.id)
    .bind(&work_id)
    .execute(&state.databases.library_write)
    .await
    .map_err(|e| ApiError::database("delete reader bookmark", e))?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    state.databases.bump_write_epoch();
    Ok(StatusCode::NO_CONTENT)
}

/// Validates and trims `selected_text` (1..=8192 bytes).
fn validate_selected_text(raw: &str) -> Result<&str, ApiError> {
    let selected = raw.trim();
    if selected.is_empty() || selected.len() > MAX_SELECTED_TEXT_BYTES {
        return Err(ApiError::BadRequest("selected_text must be 1..=8192 bytes"));
    }
    Ok(selected)
}

/// Validates and trims an optional reader note (bytes, control characters).
fn validate_note_md(raw: &str) -> Result<String, ApiError> {
    let note = raw.trim();
    if note.len() > MAX_NOTE_BYTES {
        return Err(ApiError::BadRequest("note_md must be at most 16384 bytes"));
    }
    if note
        .chars()
        .any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
    {
        return Err(ApiError::BadRequest(
            "note_md must not contain control characters",
        ));
    }
    Ok(note.to_owned())
}

/// Ensures `chapter_idx` names a readable chapter of `work`.
fn validate_chapter_idx(
    work: &super::super::catalog::WorkAccess,
    chapter_idx: u32,
) -> Result<(), ApiError> {
    if chapter_idx == 0 || chapter_idx > work.max_chapters() {
        return Err(ApiError::BadRequest(
            "chapter_idx is out of range for this work",
        ));
    }
    Ok(())
}

/// Validates the anchor geometry of a highlight against one work.
fn validate_annotation_bounds(
    work: &super::super::catalog::WorkAccess,
    chapter_idx: u32,
    start_block: u32,
    start_offset: u32,
    end_block: u32,
    end_offset: u32,
) -> Result<(), ApiError> {
    validate_chapter_idx(work, chapter_idx)?;
    if start_block > end_block {
        return Err(ApiError::BadRequest(
            "start_block must not be after end_block",
        ));
    }
    if start_block == end_block && start_offset > end_offset {
        return Err(ApiError::BadRequest(
            "start_offset must not be after end_offset in the same block",
        ));
    }
    if start_block > MAX_BLOCK_INDEX
        || end_block > MAX_BLOCK_INDEX
        || start_offset > MAX_BLOCK_OFFSET
        || end_offset > MAX_BLOCK_OFFSET
    {
        return Err(ApiError::BadRequest("annotation bounds are out of range"));
    }
    Ok(())
}

/// Validates a reader bookmark label (trimmed, bounded, no control characters).
fn validate_bookmark_label(raw: &str) -> Result<String, ApiError> {
    let label = raw.trim();
    if label.chars().count() > MAX_BOOKMARK_LABEL_CHARS {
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
