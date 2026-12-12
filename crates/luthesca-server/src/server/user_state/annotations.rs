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
    let _ = load_work(&state, &session.account, &work_id).await?;
    let selected = body.selected_text.trim();
    if selected.is_empty() || selected.len() > 8192 {
        return Err(ApiError::BadRequest("selected_text must be 1..=8192 bytes"));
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
    .bind(body.note_md.trim())
    .bind(i64::from(slot))
    .bind(now)
    .execute(&state.databases.library_write)
    .await
    .map_err(|e| ApiError::database("create annotation", e))?;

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
                note_md: body.note_md.trim().to_owned(),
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
    .bind(body.note_md.as_deref().map(str::trim))
    .bind(body.color_slot.map(|s| i64::from(s.min(4))))
    .bind(now)
    .execute(&state.databases.library_write)
    .await
    .map_err(|e| ApiError::database("update annotation", e))?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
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
    let _ = load_work(&state, &session.account, &work_id).await?;
    let id = uuid::Uuid::now_v7().to_string();
    let now = now_ms();
    let label = body.label.trim().chars().take(200).collect::<String>();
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
    Ok(StatusCode::NO_CONTENT)
}
