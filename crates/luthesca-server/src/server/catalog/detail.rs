//! `GET /api/v1/works/{id}`: metadata, chapters, M3 cover palette and the
//! calling account's progress.
//!
//! Split out of [`super`] to keep every handler file inside the 800-LOC
//! modularity ceiling. Scoping comes from [`load_work`](super::load_work) and
//! media rows are read from `media.db` (`covers`, `cover_color`) so the catalog
//! list query stays index-friendly.

use axum::extract::{Path, State};
use axum::response::Json;
use serde::Serialize;
use serde_json::Value;

use super::{ProgressView, cover_url, load_tags, load_work};
use crate::server::auth::{Account, Authenticated};
use crate::server::services::{decode, decode_opt};
use crate::server::{ApiError, AppState};

/// Upper bound on chapters returned for one work detail.
const MAX_CHAPTERS: i64 = 2000;

// ---------------------------------------------------------------------------
// GET /api/v1/works/{id}
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
pub(super) struct WorkDetailResponse {
    work: WorkDetail,
}

#[derive(Debug, Serialize)]
struct WorkDetail {
    id: String,
    library_id: String,
    series_id: Option<String>,
    series_title: Option<String>,
    series_order: Option<f64>,
    media_type: String,
    format: String,
    render_pipeline: String,
    title: String,
    author: Option<String>,
    summary: Option<String>,
    language: Option<String>,
    fs_size: i64,
    page_count: i64,
    chapter_count: i64,
    content_hash: Option<String>,
    cover_id: Option<String>,
    cover_url: Option<String>,
    added_at: i64,
    updated_at: i64,
    tags: Vec<String>,
    chapters: Vec<ChapterView>,
    progress: Option<ProgressView>,
    palette: Option<PaletteView>,
    cover: Option<CoverView>,
}

#[derive(Debug, Serialize)]
struct ChapterView {
    idx: i64,
    title: String,
    page_count: i64,
    word_count: i64,
}

#[derive(Debug, Serialize)]
struct PaletteView {
    seed: i64,
    colorfulness: f64,
    generator: String,
    dark: Value,
    light: Value,
}

#[derive(Debug, Serialize)]
struct CoverView {
    id: String,
    width: i64,
    height: i64,
    mime: String,
    size_bytes: i64,
    thumb_url: String,
    full_url: String,
}

/// `GET /api/v1/works/{id}`: full metadata, chapters, palette and progress.
pub(super) async fn work_detail(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    Path(work_id): Path<String>,
) -> Result<Json<WorkDetailResponse>, ApiError> {
    let account = &session.account;
    load_work(&state, account, &work_id).await?;
    let row = sqlx::query(
        "SELECT w.id, w.library_id, w.series_id, w.series_order, w.media_type, w.format, \
         w.render_pipeline, w.title, w.author, w.summary, w.language, w.fs_size, w.page_count, \
         w.chapter_count, w.content_hash, w.cover_id, w.added_at, w.updated_at, \
         s.title AS series_title FROM works w LEFT JOIN series s ON s.id = w.series_id \
         WHERE w.id = ?1",
    )
    .bind(&work_id)
    .fetch_optional(&state.databases.library_read)
    .await
    .map_err(|error| ApiError::database("load work detail", error))?
    .ok_or(ApiError::NotFound)?;

    let mut chapters = Vec::new();
    let chapter_rows = sqlx::query(
        "SELECT idx, title, page_count, word_count FROM chapters WHERE work_id = ?1 \
         ORDER BY idx ASC LIMIT ?2",
    )
    .bind(&work_id)
    .bind(MAX_CHAPTERS)
    .fetch_all(&state.databases.library_read)
    .await
    .map_err(|error| ApiError::database("load work chapters", error))?;
    for chapter in &chapter_rows {
        chapters.push(ChapterView {
            idx: decode(chapter, "idx")?,
            title: decode(chapter, "title")?,
            page_count: decode(chapter, "page_count")?,
            word_count: decode(chapter, "word_count")?,
        });
    }

    let progress = load_progress(&state, account, &work_id).await?;
    let tags = load_tags(&state, std::slice::from_ref(&work_id))
        .await?
        .remove(&work_id)
        .unwrap_or_default();
    let cover_id: Option<String> = decode_opt(&row, "cover_id")?;
    let palette = load_palette(&state, cover_id.as_deref()).await?;
    let cover = load_cover_view(&state, &work_id, cover_id.as_deref()).await?;

    Ok(Json(WorkDetailResponse {
        work: WorkDetail {
            id: work_id.clone(),
            library_id: decode(&row, "library_id")?,
            series_id: decode_opt(&row, "series_id")?,
            series_title: decode_opt(&row, "series_title")?,
            series_order: decode_opt(&row, "series_order")?,
            media_type: decode(&row, "media_type")?,
            format: decode(&row, "format")?,
            render_pipeline: decode(&row, "render_pipeline")?,
            title: decode(&row, "title")?,
            author: decode_opt(&row, "author")?,
            summary: decode_opt(&row, "summary")?,
            language: decode_opt(&row, "language")?,
            fs_size: decode(&row, "fs_size")?,
            page_count: decode(&row, "page_count")?,
            chapter_count: decode(&row, "chapter_count")?,
            content_hash: decode_opt(&row, "content_hash")?,
            cover_id: cover_id.clone(),
            cover_url: cover_url(&work_id, cover_id.as_deref()),
            added_at: decode(&row, "added_at")?,
            updated_at: decode(&row, "updated_at")?,
            tags,
            chapters,
            progress,
            palette,
            cover,
        },
    }))
}

/// Loads the calling account's reading progress for one work.
pub(crate) async fn load_progress(
    state: &AppState,
    account: &Account,
    work_id: &str,
) -> Result<Option<ProgressView>, ApiError> {
    let row = sqlx::query(
        "SELECT chapter_idx, page_idx, block_idx, char_offset, pct, completed, updated_at \
         FROM reading_progress WHERE account_id = ?1 AND work_id = ?2",
    )
    .bind(&account.id)
    .bind(work_id)
    .fetch_optional(&state.databases.library_read)
    .await
    .map_err(|error| ApiError::database("load reading progress", error))?;
    let Some(row) = row else {
        return Ok(None);
    };
    Ok(Some(ProgressView {
        chapter_idx: decode(&row, "chapter_idx")?,
        page_idx: decode(&row, "page_idx")?,
        block_idx: decode(&row, "block_idx")?,
        char_offset: decode(&row, "char_offset")?,
        pct: decode(&row, "pct")?,
        completed: decode::<i64>(&row, "completed")? != 0,
        updated_at: decode(&row, "updated_at")?,
    }))
}

/// Loads the persisted M3 dark/light palette for a cover.
async fn load_palette(
    state: &AppState,
    cover_id: Option<&str>,
) -> Result<Option<PaletteView>, ApiError> {
    let Some(cover_id) = cover_id else {
        return Ok(None);
    };
    let row = sqlx::query(
        "SELECT seed, colorfulness, generator, dark_json, light_json FROM cover_color \
         WHERE cover_id = ?1",
    )
    .bind(cover_id)
    .fetch_optional(&state.databases.media)
    .await
    .map_err(|error| ApiError::database("load cover palette", error))?;
    let Some(row) = row else {
        return Ok(None);
    };
    Ok(Some(PaletteView {
        seed: decode(&row, "seed")?,
        colorfulness: decode(&row, "colorfulness")?,
        generator: decode(&row, "generator")?,
        dark: parse_json(&decode::<String>(&row, "dark_json")?),
        light: parse_json(&decode::<String>(&row, "light_json")?),
    }))
}

/// Loads the cover metadata for one work.
async fn load_cover_view(
    state: &AppState,
    work_id: &str,
    cover_id: Option<&str>,
) -> Result<Option<CoverView>, ApiError> {
    let Some(cover_id) = cover_id else {
        return Ok(None);
    };
    let row = sqlx::query("SELECT id, width, height, mime, size_bytes FROM covers WHERE id = ?1")
        .bind(cover_id)
        .fetch_optional(&state.databases.media)
        .await
        .map_err(|error| ApiError::database("load cover metadata", error))?;
    let Some(row) = row else {
        return Ok(None);
    };
    let id: String = decode(&row, "id")?;
    Ok(Some(CoverView {
        thumb_url: format!("/api/v1/works/{work_id}/cover?size=thumb"),
        full_url: format!("/api/v1/works/{work_id}/cover?size=full"),
        id,
        width: decode(&row, "width")?,
        height: decode(&row, "height")?,
        mime: decode(&row, "mime")?,
        size_bytes: decode(&row, "size_bytes")?,
    }))
}

/// Parses a persisted palette JSON object without surfacing parse details.
fn parse_json(raw: &str) -> Value {
    serde_json::from_str(raw).unwrap_or_else(|error| {
        tracing::warn!(%error, "stored cover palette is not valid JSON");
        Value::Object(serde_json::Map::new())
    })
}
