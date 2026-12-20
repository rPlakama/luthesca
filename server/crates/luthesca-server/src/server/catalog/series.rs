//! Series browse API: `GET /api/v1/series` (keyset list) and
//! `GET /api/v1/series/{id}` (series row + the first page of its works).
//!
//! Visibility follows the works listing exactly: only series with at least one
//! work inside one of the account's readable libraries are returned, and every
//! count/cover/format summary is computed over those visible works only (threat
//! T5 — a series must never leak a title from an unpermitted library).
//! Unknown *and* invisible series both answer `404 not_found`, so the endpoint
//! cannot be used to probe hidden series.
//!
//! Both pages reuse the catalog keyset machinery: the internal
//! [`Sort::SeriesList`] / [`Sort::SeriesWorks`] orderings carry the cursor kind
//! (`series_list` / `series_works`), so a cursor minted for one page can never
//! be replayed against another. The detail works page reuses
//! [`list_select`](super::list_select) + [`build_summaries`](super::build_summaries),
//! keeping the work projection, tag batching and progress mapping in one place.

use std::collections::HashMap;

use axum::Router;
use axum::extract::{Path, Query, State};
use axum::response::Json;
use axum::routing::get;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::AssertSqlSafe;
use sqlx::sqlite::SqliteRow;

use super::keyset::{
    Cursor, SERIES_ORDER_KEY_SQL, Sort, apply_binds, decode_cursor, encode_cursor, key_arity,
    keyset_clause, page_limit,
};
use super::{WorkSummary, build_summaries, list_select, push_placeholders, readable_library_ids};
use crate::server::auth::Authenticated;
use crate::server::services::{decode, decode_opt};
use crate::server::{ApiError, AppState};

/// The series browse routes (merged into the catalog router).
pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/series", get(list_series))
        .route("/api/v1/series/{id}", get(series_detail))
}

/// Query string for `GET /api/v1/series` (keyset paging + optional filters).
#[derive(Debug, Default, Deserialize)]
struct SeriesListQuery {
    cursor: Option<String>,
    limit: Option<i64>,
    library_id: Option<String>,
    media_type: Option<String>,
    sort: Option<String>,
}

/// Query string for `GET /api/v1/series/{id}` (`keyset` paging).
#[derive(Debug, Default, Deserialize)]
struct SeriesQuery {
    cursor: Option<String>,
    limit: Option<i64>,
}

#[derive(Debug, Serialize)]
struct SeriesListResponse {
    items: Vec<SeriesSummary>,
    next_cursor: Option<String>,
}

#[derive(Debug, Serialize)]
struct SeriesSummary {
    id: String,
    library_id: String,
    title: String,
    author: Option<String>,
    work_count: i64,
    cover_work_id: Option<String>,
    cover_url: Option<String>,
    media_types: Vec<String>,
    formats: Vec<String>,
    updated_at: i64,
}

#[derive(Debug, Serialize)]
struct SeriesDetailResponse {
    series: SeriesDetail,
    works: Vec<WorkSummary>,
    next_cursor: Option<String>,
    continue_work: Option<WorkSummary>,
}

#[derive(Debug, Serialize)]
struct SeriesDetail {
    id: String,
    library_id: String,
    title: String,
    author: Option<String>,
    summary: Option<String>,
    status: Option<String>,
    release_year: Option<i64>,
    metadata_locked: bool,
    locked_fields: Vec<String>,
    match_status: String,
    match_provider: Option<String>,
    tags: Vec<String>,
    external_ids: Vec<SeriesExternalId>,
    palette: Option<Value>,
    work_count: i64,
    cover_work_id: Option<String>,
    cover_url: Option<String>,
    media_types: Vec<String>,
    formats: Vec<String>,
    updated_at: i64,
}

#[derive(Debug, Serialize)]
struct SeriesExternalId {
    provider: String,
    external_id: String,
    url: Option<String>,
}

/// One decoded series projection row (shared by the list and the detail page).
struct SeriesRow {
    id: String,
    library_id: String,
    title: String,
    author: Option<String>,
    summary: Option<String>,
    cover_id: Option<String>,
    status: Option<String>,
    release_year: Option<i64>,
    metadata_locked: bool,
    locked_fields: Vec<String>,
    match_status: String,
    match_provider: Option<String>,
    updated_at: i64,
    work_count: i64,
    cover_work_id: Option<String>,
    media_types: Vec<String>,
    formats: Vec<String>,
}

impl SeriesRow {
    /// Serializes the row for the series detail hero.
    fn detail_view(
        &self,
        tags: Vec<String>,
        external_ids: Vec<SeriesExternalId>,
        palette: Option<Value>,
    ) -> SeriesDetail {
        SeriesDetail {
            id: self.id.clone(),
            library_id: self.library_id.clone(),
            title: self.title.clone(),
            author: self.author.clone(),
            summary: self.summary.clone(),
            status: self.status.clone(),
            release_year: self.release_year,
            metadata_locked: self.metadata_locked,
            locked_fields: self.locked_fields.clone(),
            match_status: self.match_status.clone(),
            match_provider: self.match_provider.clone(),
            tags,
            external_ids,
            palette,
            work_count: self.work_count,
            cover_work_id: self.cover_work_id.clone(),
            cover_url: resolved_series_cover_url(
                &self.id,
                self.cover_id.as_deref(),
                self.cover_work_id.as_deref(),
            ),
            media_types: self.media_types.clone(),
            formats: self.formats.clone(),
            updated_at: self.updated_at,
        }
    }
}

fn parse_series_sort(raw: Option<&str>) -> Result<Sort, ApiError> {
    match raw.map(str::trim).filter(|raw| !raw.is_empty()) {
        None | Some("title") => Ok(Sort::SeriesList),
        Some("updated") => Ok(Sort::SeriesUpdated),
        Some(_) => Err(ApiError::BadRequest("sort must be one of: title, updated")),
    }
}

fn parse_series_media_type(raw: Option<&str>) -> Result<Option<&'static str>, ApiError> {
    match raw.map(str::trim).filter(|raw| !raw.is_empty()) {
        None => Ok(None),
        Some("manga") => Ok(Some("manga")),
        Some("novel") => Ok(Some("novel")),
        Some("book") => Ok(Some("book")),
        Some(_) => Err(ApiError::BadRequest(
            "media_type must be one of: manga, novel, book",
        )),
    }
}

/// `GET /api/v1/series`: keyset-paginated series index, optionally filtered by
/// `library_id` and `media_type` and ordered by `title` (default) or `updated`.
async fn list_series(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    Query(query): Query<SeriesListQuery>,
) -> Result<Json<SeriesListResponse>, ApiError> {
    let account = &session.account;
    let limit = page_limit(query.limit);
    let sort = parse_series_sort(query.sort.as_deref())?;
    let media_type = parse_series_media_type(query.media_type.as_deref())?;
    let cursor = decode_page_cursor(query.cursor.as_deref(), sort)?;
    let mut allowed = readable_library_ids(&state, account).await?;
    if let Some(requested) = query
        .library_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        if !allowed.iter().any(|id| id == requested) {
            return Err(ApiError::Forbidden);
        }
        allowed = vec![requested.to_owned()];
    }
    if allowed.is_empty() {
        return Ok(Json(SeriesListResponse {
            items: Vec::new(),
            next_cursor: None,
        }));
    }

    let mut sql = String::from(
        "SELECT s.id, s.library_id, s.title, s.sort_title, s.author, s.cover_id, s.updated_at \
         FROM series s \
         WHERE EXISTS (SELECT 1 FROM works v WHERE v.series_id = s.id AND v.library_id IN (",
    );
    push_placeholders(&mut sql, allowed.len());
    sql.push(')');
    if media_type.is_some() {
        sql.push_str(" AND v.media_type = ?");
    }
    sql.push(')');
    let (keyset_sql, keyset_binds) = keyset_clause(sort, cursor.as_ref());
    sql.push_str(&keyset_sql);
    sql.push(' ');
    sql.push_str(&sort.order_by());
    sql.push_str(" LIMIT ?");

    let mut statement = bind_library_sets(sqlx::query(AssertSqlSafe(sql)), &allowed, 1);
    if let Some(media_type) = media_type {
        statement = statement.bind(media_type);
    }
    let statement = apply_binds(statement, keyset_binds);
    let rows = statement
        .bind(limit + 1)
        .fetch_all(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("list series", error))?;

    let mut page = rows;
    let has_more = page.len() as i64 > limit;
    if has_more {
        page.truncate(limit as usize);
    }
    let next_cursor = if has_more {
        page.last()
            .map(|row| series_cursor(row, sort))
            .transpose()?
    } else {
        None
    };
    let series_ids: Vec<String> = page
        .iter()
        .map(|row| decode::<String>(row, "id"))
        .collect::<Result<_, _>>()?;
    let stats = load_series_batch_stats(&state, &series_ids, &allowed).await?;
    let mut items = Vec::with_capacity(page.len());
    for row in &page {
        let id: String = decode(row, "id")?;
        let cover_id: Option<String> = decode_opt(row, "cover_id")?;
        let stat = stats.get(&id);
        let cover_work_id = stat.and_then(|s| s.cover_work_id.clone());
        items.push(SeriesSummary {
            cover_url: resolved_series_cover_url(
                &id,
                cover_id.as_deref(),
                cover_work_id.as_deref(),
            ),
            id,
            library_id: decode(row, "library_id")?,
            title: decode(row, "title")?,
            author: decode_opt(row, "author")?,
            work_count: stat.map_or(0, |s| s.work_count),
            cover_work_id,
            media_types: stat.map_or_else(Vec::new, |s| s.media_types.clone()),
            formats: stat.map_or_else(Vec::new, |s| s.formats.clone()),
            updated_at: decode(row, "updated_at")?,
        });
    }
    Ok(Json(SeriesListResponse { items, next_cursor }))
}

#[derive(Default)]
struct SeriesBatchStat {
    work_count: i64,
    cover_work_id: Option<String>,
    media_types: Vec<String>,
    formats: Vec<String>,
}

async fn load_series_batch_stats(
    state: &AppState,
    series_ids: &[String],
    allowed: &[String],
) -> Result<HashMap<String, SeriesBatchStat>, ApiError> {
    let mut stats: HashMap<String, SeriesBatchStat> = HashMap::with_capacity(series_ids.len());
    if series_ids.is_empty() || allowed.is_empty() {
        return Ok(stats);
    }
    let (mut sid_in, mut lib_in) = (String::new(), String::new());
    push_placeholders(&mut sid_in, series_ids.len());
    push_placeholders(&mut lib_in, allowed.len());

    let agg_sql = format!(
        "SELECT w.series_id, COUNT(*) AS work_count, \
                GROUP_CONCAT(DISTINCT w.media_type) AS media_types, \
                GROUP_CONCAT(DISTINCT w.format) AS formats \
         FROM works w WHERE w.series_id IN ({sid_in}) AND w.library_id IN ({lib_in}) \
         GROUP BY w.series_id"
    );
    let agg_q = bind_library_sets(
        bind_library_sets(sqlx::query(AssertSqlSafe(agg_sql)), series_ids, 1),
        allowed,
        1,
    );
    for row in agg_q
        .fetch_all(&state.databases.library_read)
        .await
        .map_err(|e| ApiError::database("batch series stats", e))?
    {
        stats.insert(
            decode(&row, "series_id")?,
            SeriesBatchStat {
                work_count: decode(&row, "work_count")?,
                cover_work_id: None,
                media_types: split_summary_list(decode_opt::<String>(&row, "media_types")?),
                formats: split_summary_list(decode_opt::<String>(&row, "formats")?),
            },
        );
    }
    let cover_sql = format!(
        "SELECT series_id, id FROM (SELECT w.series_id, w.id, \
         ROW_NUMBER() OVER (PARTITION BY w.series_id ORDER BY {SERIES_ORDER_KEY_SQL} ASC, w.id ASC) AS rn \
         FROM works w WHERE w.series_id IN ({sid_in}) AND w.library_id IN ({lib_in}) AND w.cover_id IS NOT NULL) WHERE rn = 1"
    );
    let cover_q = bind_library_sets(
        bind_library_sets(sqlx::query(AssertSqlSafe(cover_sql)), series_ids, 1),
        allowed,
        1,
    );
    for row in cover_q
        .fetch_all(&state.databases.library_read)
        .await
        .map_err(|e| ApiError::database("batch series covers", e))?
    {
        if let Some(entry) = stats.get_mut(&decode::<String>(&row, "series_id")?) {
            entry.cover_work_id = Some(decode(&row, "id")?);
        }
    }
    Ok(stats)
}

/// `GET /api/v1/series/{id}`: series hero + the first page of its works,
/// ordered by the canonical series sort key (`rank|primary|secondary|kind|natural-title`).
async fn series_detail(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    Path(series_id): Path<String>,
    Query(query): Query<SeriesQuery>,
) -> Result<Json<SeriesDetailResponse>, ApiError> {
    let account = &session.account;
    let limit = page_limit(query.limit);
    let cursor = decode_page_cursor(query.cursor.as_deref(), Sort::SeriesWorks)?;
    let allowed = readable_library_ids(&state, account).await?;
    if allowed.is_empty() {
        return Err(ApiError::NotFound);
    }

    // Series row + visible-only stats (NULL author/summary/cover are fine).
    let mut sql = series_select(allowed.len());
    sql.push_str(" WHERE s.id = ?");
    let statement = sqlx::query(AssertSqlSafe(sql));
    let statement = bind_library_sets(statement, &allowed, 4);
    let row = statement
        .bind(&series_id)
        .fetch_optional(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("load series", error))?
        .ok_or(ApiError::NotFound)?;
    let series = parse_series_row(&row)?;
    // A series whose every work sits in unpermitted libraries is invisible.
    if series.work_count == 0 {
        return Err(ApiError::NotFound);
    }

    // First (and subsequent) page of works, scoped to the readable libraries.
    let mut works_sql = list_select();
    works_sql.push_str(" WHERE w.series_id = ? AND w.library_id IN (");
    push_placeholders(&mut works_sql, allowed.len());
    works_sql.push(')');
    let (keyset_sql, keyset_binds) = keyset_clause(Sort::SeriesWorks, cursor.as_ref());
    works_sql.push_str(&keyset_sql);
    works_sql.push(' ');
    works_sql.push_str(&Sort::SeriesWorks.order_by());
    works_sql.push_str(" LIMIT ?");

    let statement = sqlx::query(AssertSqlSafe(works_sql)).bind(&account.id);
    let statement = statement.bind(&series_id);
    let statement = bind_library_sets(statement, &allowed, 1);
    let statement = apply_binds(statement, keyset_binds);
    let rows = statement
        .bind(limit + 1)
        .fetch_all(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("list series works", error))?;

    let mut page = rows;
    let has_more = page.len() as i64 > limit;
    if has_more {
        page.truncate(limit as usize);
    }
    let next_cursor = if has_more {
        page.last().map(series_works_cursor).transpose()?
    } else {
        None
    };
    let works = build_summaries(&state, page).await?;
    let continue_work = if cursor.is_none() {
        resolve_series_continue_work(&state, &account.id, &allowed, &series_id).await?
    } else {
        None
    };
    let (tags, external_ids, palette) = tokio::try_join!(
        load_series_tags(&state, &series_id),
        load_series_external_ids(&state, &series_id),
        load_series_palette(&state, series.cover_id.as_deref()),
    )?;
    Ok(Json(SeriesDetailResponse {
        series: series.detail_view(tags, external_ids, palette),
        works,
        next_cursor,
        continue_work,
    }))
}

/// Resolves the next work to read in a series for `account_id`:
/// 1. Most recently updated in-progress work (`completed = 0`).
/// 2. Otherwise, the next unread work after the highest-ordered completed work.
/// 3. `None` when nothing has been started yet or all works after the latest
///    completed work are already read.
async fn resolve_series_continue_work(
    state: &AppState,
    account_id: &str,
    allowed: &[String],
    series_id: &str,
) -> Result<Option<WorkSummary>, ApiError> {
    if allowed.is_empty() {
        return Ok(None);
    }

    // 1. In-progress work in this series (most recently updated first).
    let mut in_progress_sql = list_select();
    in_progress_sql.push_str(" WHERE w.series_id = ? AND w.library_id IN (");
    push_placeholders(&mut in_progress_sql, allowed.len());
    in_progress_sql.push_str(&format!(
        ") AND p.account_id IS NOT NULL AND p.completed = 0 \
         ORDER BY p.updated_at DESC, {SERIES_ORDER_KEY_SQL} ASC, w.id ASC LIMIT 1"
    ));
    let statement = sqlx::query(AssertSqlSafe(in_progress_sql))
        .bind(account_id)
        .bind(series_id);
    let statement = bind_library_sets(statement, allowed, 1);
    let rows = statement
        .fetch_all(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("load series in-progress work", error))?;
    if !rows.is_empty() {
        return Ok(build_summaries(state, rows).await?.into_iter().next());
    }

    // 2. Latest completed work in series order → find the next unread work after it.
    let mut latest_done_sql = format!(
        "SELECT w.id, {SERIES_ORDER_KEY_SQL} AS series_key \
         FROM works w \
         JOIN reading_progress p ON p.work_id = w.id AND p.account_id = ? \
         WHERE w.series_id = ? AND w.library_id IN ("
    );
    push_placeholders(&mut latest_done_sql, allowed.len());
    latest_done_sql.push_str(
        ") AND p.completed = 1 \
         ORDER BY series_key DESC, w.id DESC LIMIT 1",
    );
    let statement = sqlx::query(AssertSqlSafe(latest_done_sql))
        .bind(account_id)
        .bind(series_id);
    let statement = bind_library_sets(statement, allowed, 1);
    let latest_done = statement
        .fetch_optional(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("load series latest completed work", error))?;
    let Some(row) = latest_done else {
        return Ok(None);
    };
    let done_id: String = decode(&row, "id")?;
    let done_key: String = decode(&row, "series_key")?;
    next_unread_work_after(state, account_id, allowed, series_id, &done_key, &done_id).await
}

/// Finds the first unread (or in-progress) visible work in `series_id` that
/// strictly follows `(after_key, after_id)` in canonical series order. Shared
/// by `GET /api/v1/series/{id}` and `GET /api/v1/history/continue`.
pub(crate) async fn next_unread_work_after(
    state: &AppState,
    account_id: &str,
    allowed: &[String],
    series_id: &str,
    after_key: &str,
    after_id: &str,
) -> Result<Option<WorkSummary>, ApiError> {
    if allowed.is_empty() {
        return Ok(None);
    }
    let mut sql = list_select();
    sql.push_str(" WHERE w.series_id = ? AND w.library_id IN (");
    push_placeholders(&mut sql, allowed.len());
    sql.push_str(&format!(
        ") AND (p.completed IS NULL OR p.completed = 0) \
         AND ({SERIES_ORDER_KEY_SQL} > ? \
              OR ({SERIES_ORDER_KEY_SQL} = ? AND w.id > ?)) \
         ORDER BY {SERIES_ORDER_KEY_SQL} ASC, w.id ASC LIMIT 1"
    ));
    let statement = sqlx::query(AssertSqlSafe(sql))
        .bind(account_id)
        .bind(series_id);
    let statement = bind_library_sets(statement, allowed, 1);
    let rows = statement
        .bind(after_key)
        .bind(after_key)
        .bind(after_id)
        .fetch_all(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("load next unread series work", error))?;
    if rows.is_empty() {
        return Ok(None);
    }
    Ok(build_summaries(state, rows).await?.into_iter().next())
}

/// One SELECT projection for a series row, with `allowed` readable libraries.
///
/// The four `IN (...)` sets are bound left-to-right; callers re-bind the same
/// library id list for each set (see [`bind_library_sets`]).
fn series_select(allowed_count: usize) -> String {
    let mut in_list = String::new();
    push_placeholders(&mut in_list, allowed_count);
    format!(
        "SELECT s.id, s.library_id, s.title, s.sort_title, s.author, s.summary, s.cover_id, \
         s.status, s.release_year, s.metadata_locked, s.locked_fields_json, s.match_status, \
         s.match_provider, s.updated_at, \
         (SELECT COUNT(*) FROM works w WHERE w.series_id = s.id AND w.library_id IN ({in_list})) \
           AS work_count, \
         (SELECT w.id FROM works w WHERE w.series_id = s.id AND w.library_id IN ({in_list}) \
            AND w.cover_id IS NOT NULL \
            ORDER BY {SERIES_ORDER_KEY_SQL} ASC, w.id ASC LIMIT 1) \
           AS cover_work_id, \
         (SELECT GROUP_CONCAT(DISTINCT w.media_type) FROM works w \
            WHERE w.series_id = s.id AND w.library_id IN ({in_list})) AS media_types, \
         (SELECT GROUP_CONCAT(DISTINCT w.format) FROM works w \
            WHERE w.series_id = s.id AND w.library_id IN ({in_list})) AS formats \
         FROM series s"
    )
}

/// Decodes a keyset cursor for one of the internal series orderings.
fn decode_page_cursor(raw: Option<&str>, sort: Sort) -> Result<Option<Cursor>, ApiError> {
    match raw.filter(|raw| !raw.is_empty()) {
        Some(raw) => Ok(Some(decode_cursor(raw, sort, key_arity(sort))?)),
        None => Ok(None),
    }
}

/// Binds the readable-library list `times` times (one per `IN (...)` set).
fn bind_library_sets<'q>(
    mut statement: sqlx::query::Query<'q, sqlx::Sqlite, sqlx::sqlite::SqliteArguments>,
    allowed: &'q [String],
    times: usize,
) -> sqlx::query::Query<'q, sqlx::Sqlite, sqlx::sqlite::SqliteArguments> {
    for _ in 0..times {
        for library_id in allowed {
            statement = statement.bind(library_id.as_str());
        }
    }
    statement
}

/// Decodes one projection row into [`SeriesRow`].
fn parse_series_row(row: &SqliteRow) -> Result<SeriesRow, ApiError> {
    Ok(SeriesRow {
        id: decode(row, "id")?,
        library_id: decode(row, "library_id")?,
        title: decode(row, "title")?,
        author: decode_opt(row, "author")?,
        summary: decode_opt(row, "summary")?,
        cover_id: decode_opt(row, "cover_id")?,
        status: decode_opt(row, "status")?,
        release_year: decode_opt(row, "release_year")?,
        metadata_locked: decode::<i64>(row, "metadata_locked")? != 0,
        locked_fields: serde_json::from_str(&decode::<String>(row, "locked_fields_json")?)
            .unwrap_or_default(),
        match_status: decode(row, "match_status")?,
        match_provider: decode_opt(row, "match_provider")?,
        updated_at: decode(row, "updated_at")?,
        work_count: decode(row, "work_count")?,
        cover_work_id: decode_opt(row, "cover_work_id")?,
        media_types: split_summary_list(decode_opt::<String>(row, "media_types")?),
        formats: split_summary_list(decode_opt::<String>(row, "formats")?),
    })
}

/// Next-page cursor for the series index (`sort_title` or `updated_at`, then id).
fn series_cursor(row: &SqliteRow, sort: Sort) -> Result<String, ApiError> {
    let id: String = decode(row, "id")?;
    let key = match sort {
        Sort::SeriesUpdated => Value::from(decode::<i64>(row, "updated_at")?),
        _ => Value::String(decode(row, "sort_title")?),
    };
    Ok(encode_cursor(&Cursor::new(sort, vec![key], id)))
}

/// Next-page cursor for a series' works page (canonical key + id).
fn series_works_cursor(row: &SqliteRow) -> Result<String, ApiError> {
    let id: String = decode(row, "id")?;
    let key: String = decode(row, "series_canonical_key")?;
    Ok(encode_cursor(&Cursor::new(
        Sort::SeriesWorks,
        vec![Value::String(key)],
        id,
    )))
}

/// `GROUP_CONCAT(DISTINCT …)` → a sorted, de-duplicated `Vec<String>`.
fn split_summary_list(raw: Option<String>) -> Vec<String> {
    let Some(raw) = raw else {
        return Vec::new();
    };
    let mut values: Vec<String> = raw
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .collect();
    values.sort();
    values.dedup();
    values
}

/// Series cover URL: prefers `series.cover_id` (`/api/v1/series/{id}/cover`),
/// falling back to the first visible work with a cover. Includes the cover hash
/// as `v=` so replacing a series cover immediately busts browser caches.
pub(crate) fn resolved_series_cover_url(
    series_id: &str,
    cover_id: Option<&str>,
    cover_work_id: Option<&str>,
) -> Option<String> {
    if let Some(cover_id) = cover_id {
        return Some(format!(
            "/api/v1/series/{series_id}/cover?size=thumb&v={cover_id}"
        ));
    }
    series_cover_url(cover_work_id)
}

/// Series cover URL fallback: the first visible work (by series order) with a cover.
fn series_cover_url(cover_work_id: Option<&str>) -> Option<String> {
    cover_work_id.map(|work_id| format!("/api/v1/works/{work_id}/cover?size=thumb"))
}

async fn load_series_tags(state: &AppState, series_id: &str) -> Result<Vec<String>, ApiError> {
    let tags: Vec<String> = sqlx::query_scalar(
        "SELECT t.name FROM series_tags st JOIN tags t ON t.id = st.tag_id \
         WHERE st.series_id = ?1 ORDER BY t.kind, t.name COLLATE NOCASE",
    )
    .bind(series_id)
    .fetch_all(&state.databases.library_read)
    .await
    .map_err(|e| ApiError::database("load series tags", e))?;
    Ok(tags)
}

async fn load_series_external_ids(
    state: &AppState,
    series_id: &str,
) -> Result<Vec<SeriesExternalId>, ApiError> {
    let rows = sqlx::query(
        "SELECT provider, external_id, url FROM metadata_external_ids \
         WHERE target_kind = 'series' AND target_id = ?1 ORDER BY provider",
    )
    .bind(series_id)
    .fetch_all(&state.databases.library_read)
    .await
    .map_err(|e| ApiError::database("load series external ids", e))?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        out.push(SeriesExternalId {
            provider: decode(&row, "provider")?,
            external_id: decode(&row, "external_id")?,
            url: decode_opt(&row, "url")?,
        });
    }
    Ok(out)
}

async fn load_series_palette(
    state: &AppState,
    cover_id: Option<&str>,
) -> Result<Option<Value>, ApiError> {
    let Some(cover_id) = cover_id else {
        return Ok(None);
    };
    let row = sqlx::query(
        "SELECT seed, colorfulness, generator, dark_json, light_json \
         FROM cover_color WHERE cover_id = ?1",
    )
    .bind(cover_id)
    .fetch_optional(&state.databases.media)
    .await
    .map_err(|e| ApiError::database("load series palette", e))?;
    let Some(row) = row else {
        return Ok(None);
    };
    let dark_raw: String = decode(&row, "dark_json")?;
    let light_raw: String = decode(&row, "light_json")?;
    Ok(Some(serde_json::json!({
        "seed": decode::<i64>(&row, "seed")?,
        "colorfulness": decode::<f64>(&row, "colorfulness")?,
        "generator": decode::<String>(&row, "generator")?,
        "dark": serde_json::from_str::<Value>(&dark_raw).unwrap_or(Value::Null),
        "light": serde_json::from_str::<Value>(&light_raw).unwrap_or(Value::Null),
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_lists_are_split_sorted_and_deduped() {
        assert_eq!(
            split_summary_list(Some("novel,manga,novel".to_owned())),
            vec!["manga".to_owned(), "novel".to_owned()]
        );
        assert_eq!(
            split_summary_list(Some("cbz, cbr,".to_owned())),
            vec!["cbr".to_owned(), "cbz".to_owned()]
        );
        assert!(split_summary_list(None).is_empty());
        assert!(split_summary_list(Some(String::new())).is_empty());
    }

    #[test]
    fn cover_urls_require_a_cover_work() {
        assert_eq!(series_cover_url(None), None);
        assert_eq!(
            series_cover_url(Some("w1")),
            Some("/api/v1/works/w1/cover?size=thumb".to_owned())
        );
    }

    #[test]
    fn projection_repeats_the_library_set_once_per_subquery() {
        let sql = series_select(3);
        assert_eq!(sql.matches("w.library_id IN (?,?,?)").count(), 4);
        assert!(sql.contains("AS cover_work_id"));
        assert!(sql.contains("AS media_types"));
        assert!(sql.contains("AS formats"));
    }

    #[test]
    fn invalid_cursors_are_rejected_for_each_page_kind() {
        assert!(decode_page_cursor(Some("not-a-cursor"), Sort::SeriesList).is_err());
        assert!(decode_page_cursor(Some(""), Sort::SeriesList).is_ok());
        let list_cursor = encode_cursor(&Cursor::new(
            Sort::SeriesList,
            vec![Value::String("a".into())],
            "s1",
        ));
        assert!(
            decode_page_cursor(Some(&list_cursor), Sort::SeriesWorks).is_err(),
            "a series-index cursor cannot page a works list"
        );
    }
}
