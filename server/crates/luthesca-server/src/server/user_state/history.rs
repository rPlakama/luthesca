//! Per-account reading history (`GET/DELETE /api/v1/history`,
//! `DELETE /api/v1/history/{work_id}`).
//!
//! Split out of [`super`] to keep the user-state handlers well inside the
//! 800-LOC ceiling. Every query is scoped to `auth.account_id` and filters
//! works through `readable_library_ids` so revoking a library grant
//! immediately hides those titles from history (threat T5).

use std::collections::HashMap;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Extension, Path, Query, State};
use axum::response::Json;
use axum::routing::{delete, get};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::AssertSqlSafe;
use sqlx::sqlite::{SqliteConnection, SqliteRow};

use crate::server::auth::Authenticated;
use crate::server::catalog::keyset::SERIES_ORDER_KEY_SQL;
use crate::server::catalog::{
    ProgressView, WorkSummary, build_summaries, cover_url, decode_progress, is_library_readable,
    list_select, push_library_acl, push_placeholders, readable_library_ids,
};
use crate::server::services::{Services, decode, decode_opt};
use crate::server::{ApiError, AppState};

/// Default history entries returned when `?limit=` is omitted.
const DEFAULT_HISTORY_LIMIT: i64 = 50;
/// Hard ceiling on `?limit=` for one history request.
const MAX_HISTORY_LIMIT: i64 = 200;
/// A reading sitting: progress writes closer together than 30 minutes belong to
/// the same `read_history` row; a longer gap starts a new visit.
const SESSION_WINDOW_MS: i64 = 30 * 60 * 1000;

/// The reading-history routes.
pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/history", get(list_history).delete(clear_history))
        .route("/api/v1/history/continue", get(list_continue_reading))
        .route("/api/v1/history/{work_id}", delete(delete_history_work))
}

#[derive(Debug, Serialize)]
struct ContinueReadingResponse {
    works: Vec<WorkSummary>,
}

#[derive(Debug, Default, Deserialize)]
struct HistoryQuery {
    limit: Option<i64>,
}

#[derive(Debug, Default, Deserialize)]
struct ContinueReadingQuery {
    limit: Option<i64>,
    library_id: Option<String>,
}

#[derive(Debug, Serialize)]
struct HistoryResponse {
    history: Vec<HistoryEntryView>,
}

#[derive(Debug, Serialize)]
struct HistoryEntryView {
    id: i64,
    source_kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    ao3_work_id: Option<String>,
    work_id: String,
    title: String,
    author: Option<String>,
    chapter_idx: i64,
    page_idx: i64,
    pct: f64,
    completed: bool,
    opened_at: i64,
    work: HistoryWorkView,
}

#[derive(Debug, Serialize)]
struct HistoryWorkView {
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
    page_count: i64,
    chapter_count: i64,
    cover_id: Option<String>,
    cover_url: Option<String>,
    added_at: i64,
    updated_at: i64,
    progress: Option<ProgressView>,
}

/// Records a reading event in `read_history` as one *session* per sitting.
///
/// Progress writes for the same work inside [`SESSION_WINDOW_MS`] advance the
/// most recent row (its `chapter_idx` and `opened_at` move, so Continue-reading
/// ordering stays stable during a sitting); a write after the window — or a
/// write for a work that has no recent row — starts a new visit. The
/// per-request dedupe in [`super::progress`] already suppresses no-op writes, so
/// this only runs for real position changes.
pub(super) async fn record_open(
    conn: &mut SqliteConnection,
    account_id: &str,
    work_id: &str,
    chapter_idx: i64,
    opened_at: i64,
) -> Result<(), ApiError> {
    let latest = sqlx::query(
        "SELECT id, opened_at FROM read_history \
         WHERE account_id = ?1 AND work_id = ?2 \
         ORDER BY opened_at DESC, id DESC LIMIT 1",
    )
    .bind(account_id)
    .bind(work_id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(|error| ApiError::database("load latest read history", error))?;

    if let Some(row) = latest {
        let latest_id: i64 = decode(&row, "id")?;
        let latest_opened: i64 = decode(&row, "opened_at")?;
        // A clock that moved backwards (negative age) is treated like a fresh
        // tick inside the same sitting.
        if opened_at.saturating_sub(latest_opened) < SESSION_WINDOW_MS {
            sqlx::query("UPDATE read_history SET chapter_idx = ?1, opened_at = ?2 WHERE id = ?3")
                .bind(chapter_idx)
                .bind(opened_at)
                .bind(latest_id)
                .execute(&mut *conn)
                .await
                .map_err(|error| ApiError::database("update read history", error))?;
            return Ok(());
        }
    }

    sqlx::query(
        "INSERT INTO read_history (account_id, work_id, chapter_idx, opened_at) \
         VALUES (?1, ?2, ?3, ?4)",
    )
    .bind(account_id)
    .bind(work_id)
    .bind(chapter_idx)
    .bind(opened_at)
    .execute(&mut *conn)
    .await
    .map_err(|error| ApiError::database("insert read history", error))?;
    Ok(())
}

/// `GET /api/v1/history`: deduplicated per-work reading history, newest first.
async fn list_history(
    State(state): State<AppState>,
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Query(query): Query<HistoryQuery>,
) -> Result<Json<HistoryResponse>, ApiError> {
    let limit = history_limit(query.limit);
    let allowed = readable_library_ids(&state, &session.account).await?;
    let mut history = Vec::new();

    if !allowed.is_empty() {
        let mut sql = String::from(
            "WITH latest AS ( \
                 SELECT rh.id, rh.work_id, rh.chapter_idx, rh.opened_at, \
                        ROW_NUMBER() OVER ( \
                            PARTITION BY rh.work_id \
                            ORDER BY rh.opened_at DESC, rh.id DESC \
                        ) AS rn \
                 FROM read_history rh \
                 JOIN works w ON w.id = rh.work_id \
                 WHERE rh.account_id = ? AND ",
        );
        push_library_acl(&mut sql, &allowed);
        sql.push_str(
            " ) \
             SELECT l.id, l.work_id, l.chapter_idx, l.opened_at, \
                    w.library_id, w.series_id, w.series_order, w.series_kind, \
                    w.series_volume, w.series_chapter, w.series_sub, w.series_order_source, \
                    w.media_type, w.format, \
                    w.render_pipeline, w.title, w.author, w.page_count, w.chapter_count, \
                    w.cover_id, w.added_at, w.updated_at, s.title AS series_title, \
                    p.chapter_idx AS p_chapter_idx, p.page_idx AS p_page_idx, \
                    p.block_idx AS p_block_idx, p.char_offset AS p_char_offset, \
                    p.pct AS p_pct, p.total_pct AS p_total_pct, p.completed AS p_completed, \
                    p.finished_at AS p_finished_at, p.updated_at AS p_updated_at \
             FROM latest l \
             JOIN works w ON w.id = l.work_id \
             LEFT JOIN series s ON s.id = w.series_id \
             LEFT JOIN reading_progress p ON p.work_id = w.id AND p.account_id = ? \
             WHERE l.rn = 1 \
             ORDER BY l.opened_at DESC, l.id DESC \
             LIMIT ?",
        );

        let mut statement = sqlx::query(AssertSqlSafe(sql)).bind(&session.account.id);
        for library_id in &allowed {
            statement = statement.bind(library_id);
        }
        let rows = statement
            .bind(&session.account.id)
            .bind(limit)
            .fetch_all(&state.databases.library_read)
            .await
            .map_err(|error| ApiError::database("list read history", error))?;

        history.reserve(rows.len());
        for row in &rows {
            history.push(entry_from_row(row)?);
        }
    }

    if services.ao3.features().await.ao3_enabled
        && let Ok(svc) = services.ao3.service().await
    {
        let aid = services.ao3.ao3_account_id(&session.account.id);
        if let Ok(items) = svc.continue_reading(aid, limit).await {
            for item in items {
                let opened_at_ms = item.progress.updated_at.saturating_mul(1000);
                let author = if item.authors.is_empty() {
                    None
                } else {
                    Some(item.authors.join(", "))
                };
                let pct_norm = if item.progress.pct > 1.0 {
                    (item.progress.pct / 100.0).clamp(0.0, 1.0)
                } else {
                    item.progress.pct.clamp(0.0, 1.0)
                };
                let wid = item.progress.work_id.clone();
                let ch_count = i64::try_from(item.chapter_count).unwrap_or(1);
                let work = HistoryWorkView {
                    id: wid.clone(),
                    library_id: "ao3".to_owned(),
                    series_id: None,
                    series_title: None,
                    series_order: None,
                    series_order_kind: None,
                    series_volume: None,
                    series_chapter: None,
                    series_sub: None,
                    series_order_source: None,
                    media_type: "novel".to_owned(),
                    format: "html".to_owned(),
                    render_pipeline: "text".to_owned(),
                    title: item.title.clone(),
                    author: author.clone(),
                    page_count: 0,
                    chapter_count: ch_count,
                    cover_id: None,
                    cover_url: None,
                    added_at: opened_at_ms,
                    updated_at: opened_at_ms,
                    progress: Some(ProgressView {
                        chapter_idx: item.progress.chapter_idx,
                        page_idx: 0,
                        block_idx: item.progress.block_idx,
                        char_offset: item.progress.char_offset,
                        pct: pct_norm,
                        total_pct: pct_norm,
                        completed: pct_norm >= 0.99,
                        finished_at: 0,
                        updated_at: opened_at_ms,
                    }),
                };
                history.push(HistoryEntryView {
                    id: 0,
                    source_kind: "ao3instance",
                    ao3_work_id: Some(wid.clone()),
                    work_id: wid,
                    title: item.title,
                    author,
                    chapter_idx: item.progress.chapter_idx,
                    page_idx: 0,
                    pct: pct_norm,
                    completed: pct_norm >= 0.99,
                    opened_at: opened_at_ms,
                    work,
                });
            }
        }
    }

    history.sort_by_key(|entry| std::cmp::Reverse(entry.opened_at));
    history.truncate(usize::try_from(limit).unwrap_or(50));
    Ok(Json(HistoryResponse { history }))
}

/// `GET /api/v1/history/continue`: local continue-reading shelf for Home.
///
/// Scoped exclusively to the account's readable local libraries (never crowded
/// out by AO3 entries), deduplicated per series/standalone work, newest
/// session first. When the most recently read work in a series is completed,
/// resolves the next unread work in canonical series order so the series stays
/// in Resume until its final chapter/volume is finished.
///
/// Optional `?library_id=` narrows the shelf to one readable library root so
/// Home can render an independent Continue reading row per library without one
/// busy library crowding the others out. An unreadable id is `403 forbidden`.
async fn list_continue_reading(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    Query(query): Query<ContinueReadingQuery>,
) -> Result<Json<ContinueReadingResponse>, ApiError> {
    let limit = history_limit(query.limit);
    let allowed = match query
        .library_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        Some(library_id) => {
            if !is_library_readable(&state, &session.account, library_id).await? {
                return Err(ApiError::Forbidden);
            }
            vec![library_id.to_owned()]
        }
        None => readable_library_ids(&state, &session.account).await?,
    };
    if allowed.is_empty() {
        return Ok(Json(ContinueReadingResponse { works: Vec::new() }));
    }

    // Over-fetch grouped history rows so completed standalone works or finished
    // series do not under-fill the requested page.
    let fetch_limit = limit.saturating_mul(4).clamp(limit, MAX_HISTORY_LIMIT);
    let mut sql = String::from(
        "WITH latest AS ( \
             SELECT rh.id, rh.work_id, rh.opened_at, \
                    ROW_NUMBER() OVER ( \
                        PARTITION BY COALESCE(w.series_id, w.id) \
                        ORDER BY rh.opened_at DESC, rh.id DESC \
                    ) AS rn \
             FROM read_history rh \
             JOIN works w ON w.id = rh.work_id \
             WHERE rh.account_id = ? AND ",
    );
    push_library_acl(&mut sql, &allowed);
    sql.push_str(&format!(
        " ) \
         SELECT w.id, w.library_id, w.series_id, w.series_order, w.series_kind, \
                w.series_volume, w.series_chapter, w.series_sub, w.series_order_source, \
                w.media_type, w.format, w.render_pipeline, w.title, w.sort_title, w.author, \
                w.summary, w.language, w.page_count, w.chapter_count, w.cover_id, w.added_at, \
                w.updated_at, s.title AS series_title, \
                p.chapter_idx AS p_chapter_idx, p.page_idx AS p_page_idx, \
                p.block_idx AS p_block_idx, p.char_offset AS p_char_offset, \
                p.pct AS p_pct, p.total_pct AS p_total_pct, p.completed AS p_completed, \
                p.finished_at AS p_finished_at, p.updated_at AS p_updated_at, \
                {SERIES_ORDER_KEY_SQL} AS series_canonical_key \
         FROM latest l \
         JOIN works w ON w.id = l.work_id \
         LEFT JOIN series s ON s.id = w.series_id \
         LEFT JOIN reading_progress p ON p.work_id = w.id AND p.account_id = ? \
         WHERE l.rn = 1 \
         ORDER BY l.opened_at DESC, l.id DESC \
         LIMIT ?"
    ));

    let mut statement = sqlx::query(AssertSqlSafe(sql)).bind(&session.account.id);
    for library_id in &allowed {
        statement = statement.bind(library_id);
    }
    let rows = statement
        .bind(&session.account.id)
        .bind(fetch_limit)
        .fetch_all(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("list continue reading", error))?;

    // Extract ordering keys before handing rows to `build_summaries`.
    let mut keys: Vec<(String, String, Option<String>, bool)> = Vec::with_capacity(rows.len());
    for row in &rows {
        let id: String = decode(row, "id")?;
        let series_id: Option<String> = decode_opt(row, "series_id")?;
        let canonical_key: String = decode(row, "series_canonical_key")?;
        let completed = decode_opt::<i64>(row, "p_completed")?.is_some_and(|v| v != 0);
        keys.push((id, canonical_key, series_id, completed));
    }
    let summaries = build_summaries(&state, rows).await?;

    // Resolve every completed work's next unread series entry in one batched
    // query instead of one SQL round-trip per completed series.
    let completed_requests: Vec<(usize, String, String, String)> = keys
        .iter()
        .enumerate()
        .filter_map(|(index, (work_id, canonical_key, series_id, completed))| {
            if !*completed {
                return None;
            }
            series_id
                .clone()
                .map(|series_id| (index, series_id, canonical_key.clone(), work_id.clone()))
        })
        .collect();
    let mut next_works =
        next_unread_for_completed(&state, &session.account.id, &allowed, &completed_requests)
            .await?;

    let cap = usize::try_from(limit).unwrap_or(12);
    let mut works = Vec::with_capacity(cap.min(summaries.len()));
    for (index, (summary, (_work_id, _canonical_key, _series_id, completed))) in
        summaries.into_iter().zip(keys).enumerate()
    {
        if works.len() >= cap {
            break;
        }
        if !completed {
            works.push(summary);
        } else if let Some(next_work) = next_works.remove(&index) {
            works.push(next_work);
        }
    }

    Ok(Json(ContinueReadingResponse { works }))
}

/// Batch form of [`next_unread_work_after`]: resolves the next unread visible
/// work for each `(original_index, series_id, after_key, after_id)` request in
/// bounded keyset chunks, returning summaries keyed by `original_index`.
async fn next_unread_for_completed(
    state: &AppState,
    account_id: &str,
    allowed: &[String],
    requests: &[(usize, String, String, String)],
) -> Result<HashMap<usize, WorkSummary>, ApiError> {
    let mut out = HashMap::new();
    if requests.is_empty() || allowed.is_empty() {
        return Ok(out);
    }
    let mut lib_in = String::new();
    push_placeholders(&mut lib_in, allowed.len());
    // Four binds per wanted row (series_id, after_key, after_id, ord).
    let chunk_size = (crate::db::IN_BATCH / 4).max(1);
    for (chunk_index, chunk) in requests.chunks(chunk_size).enumerate() {
        let mut values = String::new();
        for offset in 0..chunk.len() {
            if offset > 0 {
                values.push(',');
            }
            values.push_str("(?,?,?,?)");
        }
        let sql = format!(
            "WITH wanted(series_id, after_key, after_id, ord) AS (VALUES {values}) \
             SELECT * FROM ( \
               SELECT x.*, w2.ord AS want_ord, \
                      ROW_NUMBER() OVER ( \
                          PARTITION BY w2.ord \
                          ORDER BY x.series_canonical_key ASC, x.id ASC \
                      ) AS rn \
               FROM ({select}) x \
               JOIN wanted w2 ON w2.series_id = x.series_id \
               WHERE x.library_id IN ({lib_in}) \
                 AND (x.p_completed IS NULL OR x.p_completed = 0) \
                 AND (x.series_canonical_key > w2.after_key \
                      OR (x.series_canonical_key = w2.after_key AND x.id > w2.after_id)) \
             ) WHERE rn = 1",
            select = list_select(),
        );
        let mut query = sqlx::query(AssertSqlSafe(sql));
        for (offset, (_, series_id, after_key, after_id)) in chunk.iter().enumerate() {
            let ord = i64::try_from(chunk_index * chunk_size + offset).unwrap_or(i64::MAX);
            query = query
                .bind(series_id)
                .bind(after_key)
                .bind(after_id)
                .bind(ord);
        }
        query = query.bind(account_id);
        for library_id in allowed {
            query = query.bind(library_id);
        }
        let rows = query
            .fetch_all(&state.databases.library_read)
            .await
            .map_err(|error| ApiError::database("batch next unread series works", error))?;
        let mut found: Vec<(usize, SqliteRow)> = Vec::with_capacity(rows.len());
        for row in rows {
            let ord: i64 = decode(&row, "want_ord")?;
            let request_index = usize::try_from(ord).unwrap_or(usize::MAX);
            found.push((request_index, row));
        }
        found.sort_by_key(|(request_index, _)| *request_index);
        let original_indexes: Vec<usize> = found
            .iter()
            .map(|(request_index, _)| {
                requests
                    .get(*request_index)
                    .map_or(usize::MAX, |(original, ..)| *original)
            })
            .collect();
        let summary_rows: Vec<SqliteRow> = found.into_iter().map(|(_, row)| row).collect();
        let summaries = build_summaries(state, summary_rows).await?;
        for (original_index, summary) in original_indexes.into_iter().zip(summaries) {
            if original_index != usize::MAX {
                out.insert(original_index, summary);
            }
        }
    }
    Ok(out)
}

/// `DELETE /api/v1/history`: clears all reading history for the calling account.
async fn clear_history(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
) -> Result<Json<Value>, ApiError> {
    let deleted = sqlx::query("DELETE FROM read_history WHERE account_id = ?1")
        .bind(&session.account.id)
        .execute(&state.databases.library_write)
        .await
        .map_err(|error| ApiError::database("clear read history", error))?;
    if deleted.rows_affected() > 0 {
        state.databases.bump_write_epoch();
    }
    Ok(Json(serde_json::json!({
        "ok": true,
        "deleted": deleted.rows_affected(),
    })))
}

/// `DELETE /api/v1/history/{work_id}`: removes one work from the calling account's history.
async fn delete_history_work(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    Path(work_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let deleted = sqlx::query("DELETE FROM read_history WHERE account_id = ?1 AND work_id = ?2")
        .bind(&session.account.id)
        .bind(&work_id)
        .execute(&state.databases.library_write)
        .await
        .map_err(|error| ApiError::database("delete read history work", error))?;
    if deleted.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    state.databases.bump_write_epoch();
    Ok(Json(serde_json::json!({
        "ok": true,
        "deleted": deleted.rows_affected(),
    })))
}

fn history_limit(raw: Option<i64>) -> i64 {
    raw.unwrap_or(DEFAULT_HISTORY_LIMIT)
        .clamp(1, MAX_HISTORY_LIMIT)
}

fn entry_from_row(row: &SqliteRow) -> Result<HistoryEntryView, ApiError> {
    let work_id: String = decode(row, "work_id")?;
    let cover_id: Option<String> = decode_opt(row, "cover_id")?;
    let progress = decode_progress(row)?;
    let chapter_idx: i64 = decode(row, "chapter_idx")?;
    let page_idx = progress.as_ref().map_or(0, |p| p.page_idx);
    // The History bar must show honest whole-work progression; only a row with
    // no backfilled/loaded `total_pct` falls back to the chapter fraction.
    let pct = progress.as_ref().map_or(0.0, |p| {
        if p.total_pct > 0.0 {
            p.total_pct
        } else {
            p.pct
        }
    });
    let completed = progress.as_ref().is_some_and(|p| p.completed);
    let title: String = decode(row, "title")?;
    let author: Option<String> = decode_opt(row, "author")?;
    let work = HistoryWorkView {
        cover_url: cover_url(&work_id, cover_id.as_deref()),
        id: work_id.clone(),
        library_id: decode(row, "library_id")?,
        series_id: decode_opt(row, "series_id")?,
        series_title: decode_opt(row, "series_title")?,
        series_order: decode_opt(row, "series_order")?,
        series_order_kind: decode_opt(row, "series_kind")?,
        series_volume: decode_opt(row, "series_volume")?,
        series_chapter: decode_opt(row, "series_chapter")?,
        series_sub: decode_opt(row, "series_sub")?,
        series_order_source: decode_opt(row, "series_order_source")?,
        media_type: decode(row, "media_type")?,
        format: decode(row, "format")?,
        render_pipeline: decode(row, "render_pipeline")?,
        title: title.clone(),
        author: author.clone(),
        page_count: decode(row, "page_count")?,
        chapter_count: decode(row, "chapter_count")?,
        cover_id,
        added_at: decode(row, "added_at")?,
        updated_at: decode(row, "updated_at")?,
        progress,
    };
    Ok(HistoryEntryView {
        id: decode(row, "id")?,
        source_kind: "local",
        ao3_work_id: None,
        work_id,
        title,
        author,
        chapter_idx,
        page_idx,
        pct,
        completed,
        opened_at: decode(row, "opened_at")?,
        work,
    })
}
