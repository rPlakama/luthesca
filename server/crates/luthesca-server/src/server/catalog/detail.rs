//! `GET /api/v1/works/{id}`: metadata, chapters, M3 cover palette and the
//! calling account's progress.
//!
//! Split out of [`super`] to keep every handler file inside the 800-LOC
//! modularity ceiling. Scoping comes from [`load_work`](super::load_work) and
//! media rows are read from `media.db` (`covers`, `cover_color`) so the catalog
//! list query stays index-friendly.

use std::sync::Arc;

use axum::extract::{Extension, Path, State};
use axum::response::Json;
use serde::Serialize;
use serde_json::Value;

use super::{ProgressView, cover_url, load_tags};
use crate::server::auth::{Account, Authenticated};
use crate::server::services::{Services, decode, decode_opt};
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
    series_order_kind: Option<String>,
    series_volume: Option<f64>,
    series_chapter: Option<f64>,
    series_sub: Option<f64>,
    series_order_source: Option<String>,
    media_type: String,
    format: String,
    render_pipeline: String,
    title: String,
    author: Option<String>,
    summary: Option<String>,
    language: Option<String>,
    release_year: Option<i64>,
    isbn: Option<String>,
    metadata_locked: bool,
    locked_fields: Vec<String>,
    match_status: String,
    match_provider: Option<String>,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    translation: Option<luthesca_ao3::WorkTranslation>,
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
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path(work_id): Path<String>,
) -> Result<Json<WorkDetailResponse>, ApiError> {
    let account = &session.account;
    let row = if account.role.is_admin() {
        sqlx::query(
            "SELECT w.id, w.library_id, w.series_id, w.series_order, w.series_kind, \
             w.series_volume, w.series_chapter, w.series_sub, w.series_order_source, \
             w.media_type, w.format, \
             w.render_pipeline, w.title, w.author, w.summary, w.language, w.release_year, w.isbn, \
             w.metadata_locked, w.locked_fields_json, w.match_status, w.match_provider, \
             w.fs_size, w.page_count, \
             w.chapter_count, w.content_hash, w.cover_id, w.added_at, w.updated_at, \
             s.title AS series_title, COALESCE(lr.enabled, 0) AS can_access \
             FROM works w \
             LEFT JOIN series s ON s.id = w.series_id \
             LEFT JOIN library_roots lr ON lr.id = w.library_id \
             WHERE w.id = ?1",
        )
        .bind(&work_id)
        .fetch_optional(&state.databases.library_read)
        .await
    } else {
        sqlx::query(
            "SELECT w.id, w.library_id, w.series_id, w.series_order, w.series_kind, \
             w.series_volume, w.series_chapter, w.series_sub, w.series_order_source, \
             w.media_type, w.format, \
             w.render_pipeline, w.title, w.author, w.summary, w.language, w.release_year, w.isbn, \
             w.metadata_locked, w.locked_fields_json, w.match_status, w.match_provider, \
             w.fs_size, w.page_count, \
             w.chapter_count, w.content_hash, w.cover_id, w.added_at, w.updated_at, \
             s.title AS series_title, \
             CASE WHEN lr.enabled = 1 AND a.can_read = 1 THEN 1 ELSE 0 END AS can_access \
             FROM works w \
             LEFT JOIN series s ON s.id = w.series_id \
             LEFT JOIN library_roots lr ON lr.id = w.library_id \
             LEFT JOIN account_library_access a ON a.library_id = w.library_id AND a.account_id = ?2 \
             WHERE w.id = ?1",
        )
        .bind(&work_id)
        .bind(&account.id)
        .fetch_optional(&state.databases.library_read)
        .await
    }
    .map_err(|error| ApiError::database("load work detail", error))?
    .ok_or(ApiError::NotFound)?;
    if decode::<i64>(&row, "can_access")? == 0 {
        return Err(ApiError::Forbidden);
    }

    let cover_id: Option<String> = decode_opt(&row, "cover_id")?;
    let (chapters, progress, mut tags_map, (cover, palette)) = tokio::try_join!(
        load_chapters(&state, &work_id),
        load_progress(&state, account, &work_id),
        load_tags(&state, std::slice::from_ref(&work_id)),
        load_cover_and_palette(&state, &work_id, cover_id.as_deref()),
    )?;
    let tags = tags_map.remove(&work_id).unwrap_or_default();

    let title: String = decode(&row, "title")?;
    let summary: Option<String> = decode_opt(&row, "summary")?;
    let render_pipeline: String = decode(&row, "render_pipeline")?;
    let format: String = decode(&row, "format")?;
    let translation = if render_pipeline == "text" || format == "pdf" {
        if let Ok(svc) = services.ao3.service().await {
            let aid = services.ao3.ao3_account_id(&account.id);
            let cache_id = format!("local:{work_id}");
            svc.get_cached_work_translation(aid, &cache_id, &title, summary.as_deref())
                .await
                .ok()
                .flatten()
        } else {
            None
        }
    } else {
        None
    };

    Ok(Json(WorkDetailResponse {
        work: WorkDetail {
            id: work_id.clone(),
            library_id: decode(&row, "library_id")?,
            series_id: decode_opt(&row, "series_id")?,
            series_title: decode_opt(&row, "series_title")?,
            series_order: decode_opt(&row, "series_order")?,
            series_order_kind: decode_opt(&row, "series_kind")?,
            series_volume: decode_opt(&row, "series_volume")?,
            series_chapter: decode_opt(&row, "series_chapter")?,
            series_sub: decode_opt(&row, "series_sub")?,
            series_order_source: decode_opt(&row, "series_order_source")?,
            media_type: decode(&row, "media_type")?,
            format,
            render_pipeline,
            title,
            author: decode_opt(&row, "author")?,
            summary,
            language: decode_opt(&row, "language")?,
            release_year: decode_opt(&row, "release_year")?,
            isbn: decode_opt(&row, "isbn")?,
            metadata_locked: decode::<i64>(&row, "metadata_locked")? != 0,
            locked_fields: serde_json::from_str(&decode::<String>(&row, "locked_fields_json")?)
                .unwrap_or_default(),
            match_status: decode(&row, "match_status")?,
            match_provider: decode_opt(&row, "match_provider")?,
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
            translation,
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
        "SELECT chapter_idx AS p_chapter_idx, page_idx AS p_page_idx, \
         block_idx AS p_block_idx, char_offset AS p_char_offset, pct AS p_pct, \
         total_pct AS p_total_pct, completed AS p_completed, \
         finished_at AS p_finished_at, updated_at AS p_updated_at \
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
    super::decode_progress(&row)
}

async fn load_chapters(state: &AppState, work_id: &str) -> Result<Vec<ChapterView>, ApiError> {
    let chapter_rows = sqlx::query(
        "SELECT idx, title, page_count, word_count FROM chapters WHERE work_id = ?1 \
         ORDER BY idx ASC LIMIT ?2",
    )
    .bind(work_id)
    .bind(MAX_CHAPTERS)
    .fetch_all(&state.databases.library_read)
    .await
    .map_err(|error| ApiError::database("load work chapters", error))?;
    let mut chapters = Vec::with_capacity(chapter_rows.len());
    for chapter in &chapter_rows {
        chapters.push(ChapterView {
            idx: decode(chapter, "idx")?,
            title: decode(chapter, "title")?,
            page_count: decode(chapter, "page_count")?,
            word_count: decode(chapter, "word_count")?,
        });
    }
    Ok(chapters)
}

/// Loads the cover metadata and persisted M3 palette in one `media.db` query.
async fn load_cover_and_palette(
    state: &AppState,
    work_id: &str,
    cover_id: Option<&str>,
) -> Result<(Option<CoverView>, Option<PaletteView>), ApiError> {
    let Some(cover_id) = cover_id else {
        return Ok((None, None));
    };
    let row = sqlx::query(
        "SELECT c.id, c.width, c.height, c.mime, c.size_bytes, \
         cc.seed, cc.colorfulness, cc.generator, cc.dark_json, cc.light_json \
         FROM covers c LEFT JOIN cover_color cc ON cc.cover_id = c.id \
         WHERE c.id = ?1",
    )
    .bind(cover_id)
    .fetch_optional(&state.databases.media)
    .await
    .map_err(|error| ApiError::database("load cover metadata and palette", error))?;
    let Some(row) = row else {
        return Ok((None, None));
    };
    let id: String = decode(&row, "id")?;
    let cover = CoverView {
        // Version every URL with the cover id/hash so replacing a cover busts
        // browser caches immediately (matching `catalog::cover_url`).
        thumb_url: format!("/api/v1/works/{work_id}/cover?size=thumb&v={id}"),
        full_url: format!("/api/v1/works/{work_id}/cover?size=full&v={id}"),
        id,
        width: decode(&row, "width")?,
        height: decode(&row, "height")?,
        mime: decode(&row, "mime")?,
        size_bytes: decode(&row, "size_bytes")?,
    };
    let seed: Option<i64> = decode_opt(&row, "seed")?;
    let palette = match seed {
        Some(seed) => Some(PaletteView {
            seed,
            colorfulness: decode(&row, "colorfulness")?,
            generator: decode(&row, "generator")?,
            dark: parse_json(&decode::<String>(&row, "dark_json")?),
            light: parse_json(&decode::<String>(&row, "light_json")?),
        }),
        None => None,
    };
    Ok((Some(cover), palette))
}

/// Parses a persisted palette JSON object without surfacing parse details.
fn parse_json(raw: &str) -> Value {
    serde_json::from_str(raw).unwrap_or_else(|error| {
        tracing::warn!(%error, "stored cover palette is not valid JSON");
        Value::Object(serde_json::Map::new())
    })
}
