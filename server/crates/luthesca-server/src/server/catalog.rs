//! Catalog read API: libraries, works (keyset), work detail and hybrid search.
//!
//! InitialIMPL.md §3.2 (`/api/v1/libraries`, `/works`, `/works/{id}`,
//! `/search`) and threat T5 (strict `account_library_access` scoping):
//!
//! * [`readable_library_ids`] resolves the account's permitted, enabled
//!   library roots once per request; every catalog/media query is restricted
//!   to that set (administrators bypass the ACL exactly as
//!   [`crate::server::can_read_library`] specifies).
//! * `GET /works` uses keyset pagination ([`keyset`]): `LIMIT 500` chunks with
//!   a strict `(sort key, id)` comparison, never `OFFSET`.
//! * `GET /works/{id}` returns metadata, chapters, the persisted M3 palette
//!   (`cover_color.dark_json` / `light_json`) and the calling account's own
//!   progress — never another account's state.
//! * `GET /search` runs the T3.5 hybrid `nucleo` + FTS5 query and filters the
//!   ranked hits through the same ACL, so search can never leak a title from an
//!   unpermitted library.
//!
//! The media handlers (`/cover`, `/pages/{idx}`, `/chapters/{idx}`) live in
//! [`super::media`]; they share [`load_work`] so scoping is implemented once.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use axum::Router;
use axum::extract::{Query, State};
use axum::response::Json;
use axum::routing::get;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::AssertSqlSafe;
use sqlx::sqlite::SqliteRow;

use super::auth::{Account, Authenticated};
use super::services::{decode, decode_opt, parse_pipeline};
use super::{ApiError, AppState};

mod detail;
pub(crate) mod keyset;
mod search;
mod search_tags;
pub(crate) mod series;

use keyset::{
    Bind, SERIES_ORDER_KEY_SQL, Sort, apply_binds, decode_cursor, encode_cursor, key_arity,
    keyset_clause, page_limit,
};

/// Bind parameters per `IN (...)` chunk (shared SQLite budget from `db.rs`).
const IN_BATCH: usize = crate::db::IN_BATCH;

/// The catalog read routes.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/libraries", get(list_libraries))
        .route("/api/v1/works", get(list_works))
        .route("/api/v1/works/{id}", get(detail::work_detail))
        .route("/api/v1/search", get(search::search_works))
        .merge(series::router())
}

// ---------------------------------------------------------------------------
// Account scoping helpers (shared with media/user_state)
// ---------------------------------------------------------------------------

/// Enabled library roots the account may read: all of them for an
/// administrator, otherwise only explicit `can_read = 1` grants.
pub(crate) async fn readable_library_ids(
    state: &AppState,
    account: &Account,
) -> Result<Vec<String>, ApiError> {
    let rows: Vec<SqliteRow> = if account.role.is_admin() {
        sqlx::query(
            "SELECT id FROM library_roots WHERE enabled = 1 ORDER BY name COLLATE NOCASE, id",
        )
        .fetch_all(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("list permitted libraries for admin", error))?
    } else {
        sqlx::query(
            "SELECT lr.id FROM library_roots lr \
             JOIN account_library_access a ON a.library_id = lr.id \
             WHERE a.account_id = ?1 AND a.can_read = 1 AND lr.enabled = 1 \
             ORDER BY lr.name COLLATE NOCASE, lr.id",
        )
        .bind(&account.id)
        .fetch_all(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("list permitted libraries for account", error))?
    };
    let mut ids = Vec::with_capacity(rows.len());
    for row in rows {
        ids.push(decode(&row, "id")?);
    }
    Ok(ids)
}

/// Whether `library_id` exists, is enabled and is readable by `account`.
pub(crate) async fn is_library_readable(
    state: &AppState,
    account: &Account,
    library_id: &str,
) -> Result<bool, ApiError> {
    let readable: Option<i64> = if account.role.is_admin() {
        sqlx::query_scalar("SELECT 1 FROM library_roots WHERE id = ?1 AND enabled = 1")
            .bind(library_id)
            .fetch_optional(&state.databases.library_read)
            .await
            .map_err(|error| ApiError::database("check library root", error))?
    } else {
        sqlx::query_scalar(
            "SELECT 1 FROM library_roots lr \
             JOIN account_library_access a ON a.library_id = lr.id \
             WHERE lr.id = ?1 AND lr.enabled = 1 AND a.account_id = ?2 AND a.can_read = 1",
        )
        .bind(library_id)
        .bind(&account.id)
        .fetch_optional(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("check library root access", error))?
    };
    Ok(readable.is_some())
}

/// A work row resolved for a content/media request.
#[derive(Debug, Clone)]
pub(crate) struct WorkAccess {
    /// `works.id`.
    pub id: String,
    /// `works.format`.
    pub format: String,
    /// `works.render_pipeline`.
    pub pipeline: crate::formats::RenderPipeline,
    /// `works.fs_path` as stored.
    pub fs_path: PathBuf,
    /// `works.fs_size` as stored.
    pub fs_size: i64,
    /// `works.fs_mtime_ns` as stored.
    pub fs_mtime_ns: i64,
    /// `works.page_count`.
    pub page_count: u32,
    /// `works.chapter_count`.
    pub chapter_count: u32,
    /// `works.cover_id`.
    pub cover_id: Option<String>,
    /// `works.series_id`.
    pub series_id: Option<String>,
}

impl WorkAccess {
    /// Highest valid 1-based chapter index for this work.
    ///
    /// PDFs are persisted with `chapter_count = 0` and expose synthetic reflow
    /// chapters of 15 pages each (mirroring `media::work_chapter` and
    /// `ao3::translate`), so their effective chapter count is
    /// `ceil(page_count / 15)`; every other work uses `chapter_count` (at
    /// least 1).
    #[must_use]
    pub(crate) fn max_chapters(&self) -> u32 {
        if self.format == "pdf" && self.chapter_count == 0 {
            self.page_count.max(1).div_ceil(15)
        } else {
            self.chapter_count.max(1)
        }
    }

    /// Whether progress for `(chapter_idx, block_idx, char_offset)` should use
    /// the reflowable-text model instead of fixed-page pages.
    ///
    /// Every PDF is scanned with `render_pipeline = pages`, including ones the
    /// clients read as reflowable text (synthetic chapters of 15 pages). A PDF
    /// with no persisted chapter rows is therefore treated as text once the
    /// client anchors inside a chapter/block; plain page progress stays in
    /// pages mode.
    #[must_use]
    pub(crate) fn uses_text_progress(
        &self,
        chapter_idx: i64,
        block_idx: i64,
        char_offset: i64,
    ) -> bool {
        match self.pipeline {
            crate::formats::RenderPipeline::Text => true,
            crate::formats::RenderPipeline::Pages => {
                self.format == "pdf"
                    && self.chapter_count == 0
                    && (chapter_idx > 1 || block_idx > 0 || char_offset > 0)
            }
        }
    }
}

/// Loads one work and enforces per-account library scoping.
///
/// # Errors
///
/// `404 not_found` when the work does not exist, `403 forbidden` when the
/// account cannot read its library (threat T5) and `500` on a database failure.
pub(crate) async fn load_work(
    state: &AppState,
    account: &Account,
    work_id: &str,
) -> Result<WorkAccess, ApiError> {
    let row = if account.role.is_admin() {
        sqlx::query(
            "SELECT w.id, w.format, w.render_pipeline, w.fs_path, w.fs_size, w.fs_mtime_ns, \
             w.page_count, w.chapter_count, w.cover_id, w.series_id, COALESCE(lr.enabled, 0) AS can_access \
             FROM works w LEFT JOIN library_roots lr ON lr.id = w.library_id WHERE w.id = ?1",
        )
        .bind(work_id)
        .fetch_optional(&state.databases.library_read)
        .await
    } else {
        sqlx::query(
            "SELECT w.id, w.format, w.render_pipeline, w.fs_path, w.fs_size, w.fs_mtime_ns, \
             w.page_count, w.chapter_count, w.cover_id, w.series_id, \
             CASE WHEN lr.enabled = 1 AND a.can_read = 1 THEN 1 ELSE 0 END AS can_access \
             FROM works w \
             LEFT JOIN library_roots lr ON lr.id = w.library_id \
             LEFT JOIN account_library_access a ON a.library_id = w.library_id AND a.account_id = ?2 \
             WHERE w.id = ?1",
        )
        .bind(work_id)
        .bind(&account.id)
        .fetch_optional(&state.databases.library_read)
        .await
    }
    .map_err(|error| ApiError::database("load work", error))?
    .ok_or(ApiError::NotFound)?;
    if decode::<i64>(&row, "can_access")? == 0 {
        return Err(ApiError::Forbidden);
    }
    let render_pipeline: String = decode(&row, "render_pipeline")?;
    Ok(WorkAccess {
        id: decode(&row, "id")?,
        format: decode(&row, "format")?,
        pipeline: parse_pipeline(&render_pipeline)?,
        fs_path: PathBuf::from(decode::<String>(&row, "fs_path")?),
        fs_size: decode(&row, "fs_size")?,
        fs_mtime_ns: decode(&row, "fs_mtime_ns")?,
        page_count: u32::try_from(decode::<i64>(&row, "page_count")?).unwrap_or(u32::MAX),
        chapter_count: u32::try_from(decode::<i64>(&row, "chapter_count")?).unwrap_or(u32::MAX),
        cover_id: decode_opt(&row, "cover_id")?,
        series_id: decode_opt(&row, "series_id")?,
    })
}

/// Verifies every `work_id` exists and belongs to a library the account may
/// read (bookmarks/collections writes).
pub(crate) async fn ensure_works_readable(
    state: &AppState,
    account: &Account,
    work_ids: &[String],
) -> Result<(), ApiError> {
    if work_ids.is_empty() {
        return Ok(());
    }
    let readable: HashSet<String> = readable_library_ids(state, account)
        .await?
        .into_iter()
        .collect();
    for chunk in work_ids.chunks(IN_BATCH) {
        let mut sql = String::from("SELECT id, library_id FROM works WHERE id IN (");
        push_placeholders(&mut sql, chunk.len());
        sql.push(')');
        let mut query = sqlx::query(AssertSqlSafe(sql));
        for id in chunk {
            query = query.bind(id);
        }
        let rows = query
            .fetch_all(&state.databases.library_read)
            .await
            .map_err(|error| ApiError::database("verify works for account", error))?;
        let mut found = HashSet::with_capacity(rows.len());
        for row in &rows {
            let id: String = decode(row, "id")?;
            let library_id: String = decode(row, "library_id")?;
            if !readable.contains(&library_id) {
                return Err(ApiError::Forbidden);
            }
            found.insert(id);
        }
        if chunk.iter().any(|id| !found.contains(id)) {
            return Err(ApiError::NotFound);
        }
    }
    Ok(())
}

/// Appends `?,?,…` for `count` placeholders.
pub(crate) fn push_placeholders(sql: &mut String, count: usize) {
    for index in 0..count {
        if index > 0 {
            sql.push(',');
        }
        sql.push('?');
    }
}

/// Appends the readable-library ACL predicate for the `works w` alias:
/// `w.library_id IN (?,?,…)`, or `1 = 0` when the account can read nothing.
///
/// Bind `allowed` in order right after any earlier placeholders in the query.
/// Shared by the catalog, collection, history, progress, likes and bookmark
/// queries so revoking a grant hides works consistently everywhere.
pub(crate) fn push_library_acl(sql: &mut String, allowed: &[String]) {
    if allowed.is_empty() {
        sql.push_str("1 = 0");
        return;
    }
    sql.push_str("w.library_id IN (");
    push_placeholders(sql, allowed.len());
    sql.push(')');
}

// ---------------------------------------------------------------------------
// GET /api/v1/libraries
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
struct LibrariesResponse {
    libraries: Vec<LibraryView>,
}

#[derive(Debug, Serialize)]
struct LibraryView {
    id: String,
    name: String,
    media_type: String,
    work_count: i64,
    last_scan_at: Option<i64>,
    last_scan_ms: Option<i64>,
}

/// `GET /api/v1/libraries`: permitted library roots for the current account.
async fn list_libraries(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
) -> Result<Json<LibrariesResponse>, ApiError> {
    let account = &session.account;
    let rows: Vec<SqliteRow> = if account.role.is_admin() {
        sqlx::query(
            "SELECT lr.id, lr.name, lr.media_type, lr.last_scan_at, lr.last_scan_ms, \
             (SELECT COUNT(*) FROM works w WHERE w.library_id = lr.id) AS work_count \
             FROM library_roots lr WHERE lr.enabled = 1 \
             ORDER BY lr.name COLLATE NOCASE, lr.id",
        )
        .fetch_all(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("list libraries for admin", error))?
    } else {
        sqlx::query(
            "SELECT lr.id, lr.name, lr.media_type, lr.last_scan_at, lr.last_scan_ms, \
             (SELECT COUNT(*) FROM works w WHERE w.library_id = lr.id) AS work_count \
             FROM library_roots lr \
             JOIN account_library_access a ON a.library_id = lr.id \
             WHERE a.account_id = ?1 AND a.can_read = 1 AND lr.enabled = 1 \
             ORDER BY lr.name COLLATE NOCASE, lr.id",
        )
        .bind(&account.id)
        .fetch_all(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("list libraries for account", error))?
    };
    let mut libraries = Vec::with_capacity(rows.len());
    for row in rows {
        libraries.push(LibraryView {
            id: decode(&row, "id")?,
            name: decode(&row, "name")?,
            media_type: decode(&row, "media_type")?,
            work_count: decode(&row, "work_count")?,
            last_scan_at: decode_opt(&row, "last_scan_at")?,
            last_scan_ms: decode_opt(&row, "last_scan_ms")?,
        });
    }
    Ok(Json(LibrariesResponse { libraries }))
}

// ---------------------------------------------------------------------------
// GET /api/v1/works
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
struct WorksQuery {
    library_id: Option<String>,
    media_type: Option<String>,
    tag: Option<String>,
    status: Option<String>,
    sort: Option<String>,
    cursor: Option<String>,
    limit: Option<i64>,
}

#[derive(Debug, Serialize)]
struct WorksResponse {
    items: Vec<WorkSummary>,
    next_cursor: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct WorkSummary {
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
    page_count: i64,
    chapter_count: i64,
    cover_id: Option<String>,
    cover_url: Option<String>,
    added_at: i64,
    updated_at: i64,
    tags: Vec<String>,
    progress: Option<ProgressView>,
}

/// The calling account's progress on one work.
///
/// `pct` stays the *chapter-relative* progression (text pipeline) or the page
/// fraction (pages pipeline) because the readers anchor with it. `total_pct`
/// is the server-computed whole-work progression the UI renders in progress
/// bars and history; `finished_at` is the Unix-ms stamp of the first
/// completion (`0` = never finished).
#[derive(Debug, Clone, Serialize)]
pub(crate) struct ProgressView {
    pub chapter_idx: i64,
    pub page_idx: i64,
    pub block_idx: i64,
    pub char_offset: i64,
    pub pct: f64,
    pub total_pct: f64,
    pub completed: bool,
    pub finished_at: i64,
    pub updated_at: i64,
}

/// Shared work projection; appends the canonical series key under the
/// `series_canonical_key` alias so cursors and tie-breaks use one expression.
pub(crate) fn list_select() -> String {
    format!(
        "SELECT w.id, w.library_id, w.series_id, w.series_order, w.series_kind, \
         w.series_volume, w.series_chapter, w.series_sub, w.series_order_source, \
         w.media_type, w.format, w.render_pipeline, w.title, w.sort_title, w.author, w.summary, \
         w.language, w.page_count, w.chapter_count, w.cover_id, w.added_at, w.updated_at, \
         s.title AS series_title, p.chapter_idx AS p_chapter_idx, p.page_idx AS p_page_idx, \
         p.block_idx AS p_block_idx, p.char_offset AS p_char_offset, p.pct AS p_pct, \
         p.total_pct AS p_total_pct, p.completed AS p_completed, p.finished_at AS p_finished_at, \
         p.updated_at AS p_updated_at, {SERIES_ORDER_KEY_SQL} AS series_canonical_key \
         FROM works w \
         LEFT JOIN series s ON s.id = w.series_id \
         LEFT JOIN reading_progress p ON p.work_id = w.id AND p.account_id = ?"
    )
}

/// `GET /api/v1/works`: keyset-paginated, filtered catalog list.
async fn list_works(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    Query(query): Query<WorksQuery>,
) -> Result<Json<WorksResponse>, ApiError> {
    let account = &session.account;
    let sort = Sort::parse(query.sort.as_deref())?;
    let limit = page_limit(query.limit);
    let cursor = match query.cursor.as_deref().filter(|raw| !raw.is_empty()) {
        Some(raw) => Some(decode_cursor(raw, sort, key_arity(sort))?),
        None => None,
    };
    let scoped_library = if let Some(library_id) = query.library_id {
        if !is_library_readable(&state, account, &library_id).await? {
            return Err(ApiError::Forbidden);
        }
        Some(vec![library_id])
    } else {
        None
    };
    let media_type = validate_choice(
        query.media_type.as_deref(),
        &["manga", "novel", "book"],
        "media_type",
    )?;
    let status = validate_choice(
        query.status.as_deref(),
        &["unread", "reading", "completed"],
        "status",
    )?;
    let allowed = match scoped_library {
        Some(ids) => ids,
        None => readable_library_ids(&state, account).await?,
    };
    if allowed.is_empty() {
        return Ok(Json(WorksResponse {
            items: Vec::new(),
            next_cursor: None,
        }));
    }

    let mut sql = list_select();
    sql.push_str(" WHERE ");
    push_library_acl(&mut sql, &allowed);
    let mut binds: Vec<Bind> = Vec::new();
    if let Some(media_type) = media_type {
        sql.push_str(" AND w.media_type = ?");
        binds.push(Bind::Text(media_type));
    }
    if let Some(tag) = query
        .tag
        .as_deref()
        .map(str::trim)
        .filter(|tag| !tag.is_empty())
    {
        sql.push_str(
            " AND EXISTS (SELECT 1 FROM work_tags wt JOIN tags t ON t.id = wt.tag_id \
             WHERE wt.work_id = w.id AND t.name = ? COLLATE NOCASE)",
        );
        binds.push(Bind::Text(tag.to_owned()));
    }
    match status.as_deref() {
        Some("unread") => sql.push_str(" AND p.work_id IS NULL"),
        Some("reading") => sql.push_str(" AND p.work_id IS NOT NULL AND p.completed = 0"),
        Some("completed") => sql.push_str(" AND p.completed = 1"),
        Some(_) => return Err(ApiError::BadRequest("invalid status")),
        None => {}
    }
    let (keyset_sql, keyset_binds) = keyset_clause(sort, cursor.as_ref());
    sql.push_str(&keyset_sql);
    sql.push(' ');
    sql.push_str(&sort.order_by());
    sql.push_str(" LIMIT ?");

    let mut statement = sqlx::query(AssertSqlSafe(sql)).bind(&account.id);
    for library_id in &allowed {
        statement = statement.bind(library_id);
    }
    statement = apply_binds(statement, binds);
    statement = apply_binds(statement, keyset_binds);
    let rows = statement
        .bind(limit + 1)
        .fetch_all(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("list works", error))?;

    let mut page = rows;
    let has_more = page.len() as i64 > limit;
    if has_more {
        page.truncate(limit as usize);
    }
    let next_cursor = if has_more {
        page.last().map(|row| list_cursor(sort, row)).transpose()?
    } else {
        None
    };
    let items = build_summaries(&state, page).await?;
    Ok(Json(WorksResponse { items, next_cursor }))
}

/// Builds the next-page cursor from the last row of a page.
fn list_cursor(sort: Sort, row: &SqliteRow) -> Result<String, ApiError> {
    let id: String = decode(row, "id")?;
    let cursor = match sort {
        Sort::Title => {
            let key: String = decode(row, "sort_title")?;
            keyset::Cursor::new(sort, vec![Value::String(key)], id)
        }
        Sort::Added => {
            keyset::Cursor::new(sort, vec![Value::from(decode::<i64>(row, "added_at")?)], id)
        }
        Sort::Updated => keyset::Cursor::new(
            sort,
            vec![Value::from(decode::<i64>(row, "updated_at")?)],
            id,
        ),
        Sort::Series => {
            let title: Option<String> = decode_opt(row, "series_title")?;
            let key: String = decode(row, "series_canonical_key")?;
            keyset::Cursor::new(
                sort,
                vec![Value::String(title.unwrap_or_default()), Value::String(key)],
                id,
            )
        }
        // Internal series-page orderings never reach this public list cursor
        // builder; reporting a bad request keeps the match total without a
        // wildcard arm hiding future sort additions.
        Sort::SeriesList | Sort::SeriesUpdated | Sort::SeriesWorks => {
            return Err(ApiError::BadRequest("invalid sort"));
        }
    };
    Ok(encode_cursor(&cursor))
}

/// Maps list rows to summaries and batch-loads their tag names.
pub(crate) async fn build_summaries(
    state: &AppState,
    rows: Vec<SqliteRow>,
) -> Result<Vec<WorkSummary>, ApiError> {
    let mut items = Vec::with_capacity(rows.len());
    let mut ids = Vec::with_capacity(rows.len());
    for row in &rows {
        let id: String = decode(row, "id")?;
        ids.push(id.clone());
        let cover_id: Option<String> = decode_opt(row, "cover_id")?;
        let progress = decode_progress(row)?;
        items.push(WorkSummary {
            cover_url: cover_url(&id, cover_id.as_deref()),
            id,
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
            title: decode(row, "title")?,
            author: decode_opt(row, "author")?,
            summary: decode_opt(row, "summary")?,
            language: decode_opt(row, "language")?,
            page_count: decode(row, "page_count")?,
            chapter_count: decode(row, "chapter_count")?,
            cover_id,
            added_at: decode(row, "added_at")?,
            updated_at: decode(row, "updated_at")?,
            tags: Vec::new(),
            progress,
        });
    }
    let mut tags = load_tags(state, &ids).await?;
    for item in &mut items {
        if let Some(names) = tags.remove(&item.id) {
            item.tags = names;
        }
    }
    Ok(items)
}

/// Decodes the joined `p_*` progress columns; `None` when the account has no
/// row for the work.
///
/// Shared by the catalog list, the work detail and the history join so every
/// response exposes the same progress shape (`pct` = chapter/page progression,
/// `total_pct` = whole work, `finished_at` = first completion stamp).
pub(crate) fn decode_progress(row: &SqliteRow) -> Result<Option<ProgressView>, ApiError> {
    let Some(pct) = decode_opt::<f64>(row, "p_pct")? else {
        return Ok(None);
    };
    Ok(Some(ProgressView {
        chapter_idx: decode_opt(row, "p_chapter_idx")?.unwrap_or(1),
        page_idx: decode_opt(row, "p_page_idx")?.unwrap_or(0),
        block_idx: decode_opt(row, "p_block_idx")?.unwrap_or(0),
        char_offset: decode_opt(row, "p_char_offset")?.unwrap_or(0),
        pct,
        total_pct: decode_opt::<f64>(row, "p_total_pct")?.unwrap_or(0.0),
        completed: decode_opt::<i64>(row, "p_completed")?.unwrap_or(0) != 0,
        finished_at: decode_opt::<i64>(row, "p_finished_at")?.unwrap_or(0),
        updated_at: decode_opt(row, "p_updated_at")?.unwrap_or(0),
    }))
}

/// Batch-loads tag names per work id.
pub(super) async fn load_tags(
    state: &AppState,
    ids: &[String],
) -> Result<HashMap<String, Vec<String>>, ApiError> {
    let mut tags: HashMap<String, Vec<String>> = HashMap::new();
    for chunk in ids.chunks(IN_BATCH) {
        let mut sql = String::from(
            "SELECT wt.work_id, t.name FROM work_tags wt JOIN tags t ON t.id = wt.tag_id \
             WHERE wt.work_id IN (",
        );
        push_placeholders(&mut sql, chunk.len());
        sql.push_str(") ORDER BY wt.work_id, t.name COLLATE NOCASE");
        let mut query = sqlx::query(AssertSqlSafe(sql));
        for id in chunk {
            query = query.bind(id);
        }
        let rows = query
            .fetch_all(&state.databases.library_read)
            .await
            .map_err(|error| ApiError::database("load work tags", error))?;
        for row in rows {
            let work_id: String = decode(&row, "work_id")?;
            let name: String = decode(&row, "name")?;
            tags.entry(work_id).or_default().push(name);
        }
    }
    Ok(tags)
}

/// Versioned cover URL for a work's cover, when it has one.
pub(crate) fn cover_url(work_id: &str, cover_id: Option<&str>) -> Option<String> {
    let cover_id = cover_id?;
    Some(format!(
        "/api/v1/works/{work_id}/cover?size=thumb&v={cover_id}"
    ))
}

/// Validates an optional enum-like query value.
fn validate_choice(
    raw: Option<&str>,
    allowed: &[&'static str],
    field: &'static str,
) -> Result<Option<String>, ApiError> {
    let Some(raw) = raw.map(str::trim).filter(|raw| !raw.is_empty()) else {
        return Ok(None);
    };
    if allowed.contains(&raw) {
        Ok(Some(raw.to_owned()))
    } else {
        tracing::debug!(field, "invalid filter value");
        Err(ApiError::BadRequest("invalid filter value"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_validation_rejects_unknown_spellings() {
        assert_eq!(
            validate_choice(Some("manga"), &["manga", "novel", "book"], "media_type")
                .expect("valid"),
            Some("manga".to_owned())
        );
        assert!(validate_choice(Some("comic"), &["manga"], "media_type").is_err());
        assert_eq!(
            validate_choice(None, &["manga"], "media_type").expect("absent"),
            None
        );
        assert_eq!(
            validate_choice(Some("  "), &["manga"], "media_type").expect("blank"),
            None
        );
    }

    #[test]
    fn cover_urls_require_a_cover() {
        assert_eq!(cover_url("w1", None), None);
        assert_eq!(
            cover_url("w1", Some("hash")),
            Some("/api/v1/works/w1/cover?size=thumb&v=hash".to_owned())
        );
    }

    #[test]
    fn placeholders_grow_with_batch() {
        let mut sql = String::new();
        push_placeholders(&mut sql, 3);
        assert_eq!(sql, "?,?,?");
        let mut empty = String::new();
        push_placeholders(&mut empty, 0);
        assert!(empty.is_empty());
    }

    #[test]
    fn default_limit_matches_blueprint() {
        assert_eq!(keyset::DEFAULT_LIMIT, 50);
    }
}
