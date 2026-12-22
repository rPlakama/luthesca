//! `GET /api/v1/search`: hybrid `nucleo` + FTS5 query, ACL-filtered.
//!
//! The ranked hits come from the T3.5 hybrid engine; this module only
//! validates parameters, resolves the lazily-built in-memory catalog and
//! filters every hit through the caller's `account_library_access` set so a
//! search can never leak a title from an unpermitted library (threat T5).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use axum::extract::{Extension, Query, State};
use axum::response::Json;
use serde::{Deserialize, Serialize};
use sqlx::AssertSqlSafe;

use super::keyset::{SERIES_ORDER_KEY_SQL, page_limit};
use super::search_tags::{TagFilter, resolve_tag_filter, search_works_by_tags_only};
use super::{cover_url, push_placeholders, readable_library_ids};
use crate::server::auth::Authenticated;
use crate::server::services::{Services, decode, decode_opt};
use crate::server::{ApiError, AppState};

/// Bind parameters per `IN (...)` chunk (shared SQLite budget from `db.rs`).
const IN_BATCH: usize = crate::db::IN_BATCH;

// ---------------------------------------------------------------------------
// GET /api/v1/search
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
pub(super) struct SearchQuery {
    q: Option<String>,
    engine: Option<String>,
    limit: Option<i64>,
    scope: Option<String>,
}

#[derive(Debug, Clone, Copy)]
struct SearchScopes {
    works: bool,
    series: bool,
    ao3: bool,
}

impl SearchScopes {
    fn parse(raw: Option<&str>, ao3_enabled: bool) -> Self {
        let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
            return Self {
                works: true,
                series: true,
                ao3: ao3_enabled,
            };
        };
        let mut scopes = Self {
            works: false,
            series: false,
            ao3: false,
        };
        for part in raw.split(',').map(|s| s.trim().to_ascii_lowercase()) {
            match part.as_str() {
                "work" | "works" => scopes.works = true,
                "series" => scopes.series = true,
                "ao3" => scopes.ao3 = ao3_enabled,
                "all" => {
                    scopes.works = true;
                    scopes.series = true;
                    scopes.ao3 = ao3_enabled;
                }
                _ => {}
            }
        }
        scopes
    }
}

#[derive(Debug, Serialize)]
pub(super) struct SearchResponseView {
    query: String,
    requested_engine: &'static str,
    nucleo_used: bool,
    fts_used: bool,
    catalog_truncated: bool,
    hits: Vec<SearchHitView>,
}

#[derive(Debug, Serialize)]
pub(super) struct SearchHitView {
    pub(super) kind: &'static str,
    pub(super) work_id: String,
    pub(super) library_id: String,
    pub(super) media_type: String,
    pub(super) title: String,
    pub(super) author: Option<String>,
    pub(super) series_title: Option<String>,
    pub(super) tags_text: Option<String>,
    pub(super) score: u32,
    pub(super) cover_id: Option<String>,
    pub(super) cover_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) series_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) work_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) ao3_work_id: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) fandoms: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) rating: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) word_count: Option<u64>,
}

/// `GET /api/v1/search`: hybrid `nucleo` + FTS5 query, ACL-filtered.
pub(super) async fn search_works(
    State(state): State<AppState>,
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Query(query): Query<SearchQuery>,
) -> Result<Json<SearchResponseView>, ApiError> {
    let account = &session.account;
    let raw_query = query.q.unwrap_or_default();
    let trimmed = raw_query.trim();
    let engine = match query
        .engine
        .as_deref()
        .map(str::trim)
        .filter(|raw| !raw.is_empty())
    {
        Some(raw) => crate::search::Engine::parse(raw),
        None => configured_engine(&state),
    };
    let limit = page_limit(query.limit).min(crate::search::MAX_SEARCH_LIMIT);
    let ao3_enabled = services.ao3.features().await.ao3_enabled;
    let scopes = SearchScopes::parse(query.scope.as_deref(), ao3_enabled);
    let allowed_ids = readable_library_ids(&state, account).await?;
    let allowed: HashSet<String> = allowed_ids.iter().cloned().collect();
    let mut response = SearchResponseView {
        query: trimmed.to_owned(),
        requested_engine: engine.as_str(),
        nucleo_used: false,
        fts_used: false,
        catalog_truncated: false,
        hits: Vec::new(),
    };
    if trimmed.is_empty() {
        return Ok(Json(response));
    }

    let parsed = crate::search::parse_search_query(trimmed);
    let has_tags = parsed.has_tags();
    let prepared = crate::search::PreparedQuery::new(&parsed.text);
    if !has_tags && prepared.is_empty() {
        return Ok(Json(response));
    }
    let tag_filter = if has_tags {
        Some(resolve_tag_filter(&state, &allowed_ids, &parsed).await?)
    } else {
        None
    };
    let mut combined: Vec<SearchHitView> = Vec::new();

    if scopes.series
        && !allowed_ids.is_empty()
        && (!prepared.is_empty() || has_tags)
        && !tag_filter.as_ref().is_some_and(|f| f.impossible)
    {
        let query_opt = (!prepared.is_empty()).then_some(&prepared);
        let series_hits =
            search_series(&state, &allowed_ids, query_opt, tag_filter.as_ref(), limit).await?;
        combined.extend(series_hits);
    }

    if scopes.works && !allowed.is_empty() && !tag_filter.as_ref().is_some_and(|f| f.impossible) {
        if prepared.is_empty() {
            if let Some(filter) = tag_filter.as_ref() {
                combined
                    .extend(search_works_by_tags_only(&state, &allowed_ids, filter, limit).await?);
            }
        } else {
            // Review A5: ranking happens before ACL/tag filtering, so an account
            // that can only see a subset of libraries (or when tag filters are
            // active) must over-fetch up to the bounded search window.
            let needs_overfetch = if has_tags {
                true
            } else if account.role.is_admin() {
                false
            } else {
                let total_libraries: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM library_roots")
                    .fetch_one(&state.databases.library_read)
                    .await
                    .map_err(|error| ApiError::database("count libraries", error))?;
                i64::try_from(allowed.len()).unwrap_or(i64::MAX) < total_libraries
            };
            let fetch_limit = if needs_overfetch {
                crate::search::MAX_SEARCH_LIMIT
            } else {
                limit
            };
            let catalog = services
                .catalog_snapshot(
                    &state.databases,
                    u64::from(state.config.search.nucleo_budget_mib),
                )
                .await;
            let found = crate::search::search_arc(
                &state.databases.search,
                catalog,
                &parsed.text,
                fetch_limit,
                engine,
            )
            .await
            .map_err(|error| {
                tracing::error!(%error, "hybrid search failed");
                ApiError::Internal
            })?;
            response.nucleo_used = found.nucleo_used;
            response.fts_used = found.fts_used;
            response.catalog_truncated = found.catalog_truncated;

            let mut work_hits = Vec::with_capacity(found.hits.len());
            let mut ids = Vec::with_capacity(found.hits.len());
            for hit in found.hits {
                if work_hits.len() as i64 >= limit {
                    break;
                }
                if !allowed.contains(&hit.row.library_id) {
                    continue;
                }
                if tag_filter
                    .as_ref()
                    .is_some_and(|f| !f.matches_work(&hit.row.work_id))
                {
                    continue;
                }
                ids.push(hit.row.work_id.clone());
                work_hits.push(SearchHitView {
                    kind: "work",
                    cover_url: cover_url(&hit.row.work_id, None),
                    work_id: hit.row.work_id,
                    library_id: hit.row.library_id,
                    media_type: hit.row.media_type,
                    title: hit.row.title,
                    author: hit.row.author,
                    series_title: hit.row.series_title,
                    tags_text: hit.row.tags_text,
                    score: hit.score,
                    cover_id: None,
                    series_id: None,
                    work_count: None,
                    ao3_work_id: None,
                    fandoms: Vec::new(),
                    rating: None,
                    word_count: None,
                });
            }
            let covers = load_cover_ids(&state, &ids).await?;
            for hit in &mut work_hits {
                if let Some(cover_id) = covers.get(&hit.work_id) {
                    hit.cover_id = Some(cover_id.clone());
                    hit.cover_url = cover_url(&hit.work_id, Some(cover_id));
                }
            }
            combined.extend(work_hits);
        }
    }

    if scopes.ao3
        && !prepared.is_empty()
        && let Ok(svc) = services.ao3.service().await
        && let Ok(ao3_hits) = svc.search_cached_fts(&parsed.text, limit).await
    {
        for w in ao3_hits {
            if tag_filter
                .as_ref()
                .is_some_and(|f| !f.matches_ao3_fandoms(&w.fandoms))
            {
                continue;
            }
            let author = if w.authors.is_empty() {
                None
            } else {
                Some(w.authors.join(", "))
            };
            let fandoms_text = w.fandoms.join(" ");
            let score = crate::search::score_text_fields(
                &prepared,
                &[
                    (w.title.as_str(), 100),
                    (author.as_deref().unwrap_or(""), 80),
                    (fandoms_text.as_str(), 75),
                ],
            )
            .unwrap_or(50);
            combined.push(SearchHitView {
                kind: "ao3",
                work_id: w.work_id.clone(),
                library_id: "ao3".to_owned(),
                media_type: "novel".to_owned(),
                title: w.title,
                author,
                series_title: None,
                tags_text: None,
                score,
                cover_id: None,
                cover_url: None,
                series_id: None,
                work_count: None,
                ao3_work_id: Some(w.work_id),
                fandoms: w.fandoms,
                rating: w.rating,
                word_count: w.word_count,
            });
        }
    }

    combined.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| kind_rank(a.kind).cmp(&kind_rank(b.kind)))
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
            .then_with(|| a.work_id.cmp(&b.work_id))
    });

    let cap = usize::try_from(limit).unwrap_or(20);
    combined.truncate(cap);
    response.hits = combined;
    Ok(Json(response))
}

fn kind_rank(kind: &str) -> u8 {
    match kind {
        "series" => 0,
        "work" => 1,
        _ => 2,
    }
}

/// One scored series candidate before metadata/cover resolution.
struct ScoredSeries {
    score: u32,
    lower_title: String,
    id: String,
    library_id: String,
    title: String,
    author: Option<String>,
}

/// Series metadata resolved in batches for the final hit list.
#[derive(Default)]
struct SeriesHitMeta {
    cover_id: Option<String>,
    media_type: String,
    work_count: i64,
    cover_work_id: Option<String>,
    cover_work_cover_id: Option<String>,
}

async fn search_series(
    state: &AppState,
    allowed_ids: &[String],
    prepared: Option<&crate::search::PreparedQuery>,
    tag_filter: Option<&TagFilter>,
    limit: i64,
) -> Result<Vec<SearchHitView>, ApiError> {
    let cap = usize::try_from(limit).unwrap_or(20);
    let mut matched = match prepared {
        // Text queries hit the `series_search` FTS5 index instead of scanning
        // every visible series row; the ACL restriction is pushed into SQL.
        Some(prepared) => {
            let candidates = crate::search::series_fts_search(
                &state.databases.search,
                &prepared.cleaned,
                allowed_ids,
                crate::search::MAX_SEARCH_LIMIT,
            )
            .await
            .map_err(|error| {
                tracing::error!(%error, "series search failed");
                ApiError::Internal
            })?;
            let mut matched = Vec::with_capacity(candidates.len());
            for row in candidates {
                if tag_filter.is_some_and(|filter| !filter.matches_series(&row.series_id)) {
                    continue;
                }
                let score = crate::search::score_text_fields(
                    prepared,
                    &[
                        (row.title.as_str(), 100),
                        (row.author.as_deref().unwrap_or(""), 80),
                    ],
                )
                .unwrap_or(1);
                matched.push(ScoredSeries {
                    score,
                    lower_title: row.title.to_lowercase(),
                    id: row.series_id,
                    library_id: row.library_id,
                    title: row.title,
                    author: row.author,
                });
            }
            // A fixture or upgraded database whose `series_search` projection
            // has never been rebuilt yet still needs series text search to work
            // before its first scan; only an entirely unbuilt index falls back
            // to the visible-series scan.
            if matched.is_empty() && series_index_unbuilt(state).await? {
                scan_series_candidates(state, allowed_ids, Some(prepared), tag_filter).await?
            } else {
                matched
            }
        }
        // Tag-only searches have no text to index; resolve matching series by
        // tag set (and fall back to the visible-series scan for pure `!@tag`).
        None => scan_series_candidates(state, allowed_ids, None, tag_filter).await?,
    };

    matched.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.lower_title.cmp(&b.lower_title))
            .then_with(|| a.id.cmp(&b.id))
    });
    matched.truncate(cap);
    if matched.is_empty() {
        return Ok(Vec::new());
    }

    let series_ids: Vec<String> = matched.iter().map(|s| s.id.clone()).collect();
    let meta = load_series_hit_meta(state, allowed_ids, &series_ids).await?;

    let mut out = Vec::with_capacity(matched.len());
    for item in matched {
        let (work_count, cover_work_id, cover_work_cover_id, cover_id, media_type) =
            match meta.get(&item.id) {
                Some(entry) => (
                    entry.work_count,
                    entry.cover_work_id.clone(),
                    entry.cover_work_cover_id.clone(),
                    entry.cover_id.clone(),
                    entry.media_type.clone(),
                ),
                None => (0, None, None, None, String::new()),
            };
        let series_cover_url = super::series::resolved_series_cover_url_versioned(
            &item.id,
            cover_id.as_deref(),
            cover_work_id.as_deref(),
            cover_work_cover_id.as_deref(),
        );
        out.push(SearchHitView {
            kind: "series",
            work_id: item.id.clone(),
            library_id: item.library_id,
            media_type,
            title: item.title,
            author: item.author,
            series_title: None,
            tags_text: None,
            score: item.score,
            cover_id,
            cover_url: series_cover_url,
            series_id: Some(item.id),
            work_count: Some(work_count),
            ao3_work_id: None,
            fandoms: Vec::new(),
            rating: None,
            word_count: None,
        });
    }
    Ok(out)
}

/// Whether `series_search` has never been populated while visible series rows
/// exist (pre-scan / fixture database), so the scan fallback is needed once.
async fn series_index_unbuilt(state: &AppState) -> Result<bool, ApiError> {
    let indexed: Option<i64> = sqlx::query_scalar("SELECT 1 FROM series_search LIMIT 1")
        .fetch_optional(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("check series search index", error))?;
    if indexed.is_some() {
        return Ok(false);
    }
    let any_series: Option<i64> = sqlx::query_scalar("SELECT 1 FROM series LIMIT 1")
        .fetch_optional(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("check series rows", error))?;
    Ok(any_series.is_some())
}

/// Visible-series scan used for tag-only queries and the unbuilt-index
/// fallback; text queries still score with the shared fuzzy helper.
async fn scan_series_candidates(
    state: &AppState,
    allowed_ids: &[String],
    prepared: Option<&crate::search::PreparedQuery>,
    tag_filter: Option<&TagFilter>,
) -> Result<Vec<ScoredSeries>, ApiError> {
    let mut in_list = String::new();
    push_placeholders(&mut in_list, allowed_ids.len());
    let sql = format!(
        "SELECT s.id, s.library_id, s.title, s.author \
         FROM series s \
         WHERE s.library_id IN ({in_list})"
    );
    let mut q = sqlx::query(AssertSqlSafe(sql));
    for lib_id in allowed_ids {
        q = q.bind(lib_id);
    }
    let rows = q
        .fetch_all(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("search series", error))?;
    let mut matched = Vec::new();
    for row in rows {
        let id: String = decode(&row, "id")?;
        if tag_filter.is_some_and(|filter| !filter.matches_series(&id)) {
            continue;
        }
        let title: String = decode(&row, "title")?;
        let author: Option<String> = decode_opt(&row, "author")?;
        let score = match prepared {
            Some(prepared) => {
                let Some(score) = crate::search::score_text_fields(
                    prepared,
                    &[(title.as_str(), 100), (author.as_deref().unwrap_or(""), 80)],
                ) else {
                    continue;
                };
                score
            }
            None => 100,
        };
        matched.push(ScoredSeries {
            score,
            lower_title: title.to_lowercase(),
            id,
            library_id: decode(&row, "library_id")?,
            title,
            author,
        });
    }
    Ok(matched)
}

/// Batch-loads series metadata, visible work count and the first visible
/// cover work (with its cover id for cache-busting) for matched series hits.
async fn load_series_hit_meta(
    state: &AppState,
    allowed_ids: &[String],
    series_ids: &[String],
) -> Result<HashMap<String, SeriesHitMeta>, ApiError> {
    let mut meta: HashMap<String, SeriesHitMeta> = HashMap::with_capacity(series_ids.len());
    let mut lib_in = String::new();
    push_placeholders(&mut lib_in, allowed_ids.len());
    for chunk in series_ids.chunks(IN_BATCH) {
        let mut ser_in = String::new();
        push_placeholders(&mut ser_in, chunk.len());
        let series_sql = format!(
            "SELECT s.id, s.cover_id, lr.media_type FROM series s \
             JOIN library_roots lr ON lr.id = s.library_id WHERE s.id IN ({ser_in})"
        );
        let mut sq = sqlx::query(AssertSqlSafe(series_sql));
        for sid in chunk {
            sq = sq.bind(sid);
        }
        for row in sq
            .fetch_all(&state.databases.library_read)
            .await
            .map_err(|error| ApiError::database("load series search metadata", error))?
        {
            meta.insert(
                decode(&row, "id")?,
                SeriesHitMeta {
                    cover_id: decode_opt(&row, "cover_id")?,
                    media_type: decode(&row, "media_type")?,
                    ..SeriesHitMeta::default()
                },
            );
        }
        let works_sql = format!(
            "SELECT w.series_id, w.id, w.cover_id \
             FROM works w \
             WHERE w.series_id IN ({ser_in}) AND w.library_id IN ({lib_in}) \
             ORDER BY w.series_id ASC, {SERIES_ORDER_KEY_SQL} ASC, w.id ASC"
        );
        let mut q = sqlx::query(AssertSqlSafe(works_sql));
        for sid in chunk {
            q = q.bind(sid);
        }
        for lid in allowed_ids {
            q = q.bind(lid);
        }
        let rows = q
            .fetch_all(&state.databases.library_read)
            .await
            .map_err(|error| ApiError::database("load series search meta", error))?;
        for row in rows {
            let sid: String = decode(&row, "series_id")?;
            let wid: String = decode(&row, "id")?;
            let cover_id: Option<String> = decode_opt(&row, "cover_id")?;
            let entry = meta.entry(sid).or_default();
            entry.work_count += 1;
            if entry.cover_work_id.is_none() && cover_id.is_some() {
                entry.cover_work_id = Some(wid);
                entry.cover_work_cover_id = cover_id;
            }
        }
    }
    Ok(meta)
}

/// The configured default search engine.
fn configured_engine(state: &AppState) -> crate::search::Engine {
    match state.config.search.engine {
        crate::config::SearchEngine::Hybrid => crate::search::Engine::Hybrid,
        crate::config::SearchEngine::Nucleo => crate::search::Engine::Nucleo,
        crate::config::SearchEngine::Fts => crate::search::Engine::Fts,
    }
}

/// Batch-loads `works.cover_id` for search hits.
async fn load_cover_ids(
    state: &AppState,
    ids: &[String],
) -> Result<HashMap<String, String>, ApiError> {
    let mut covers = HashMap::new();
    for chunk in ids.chunks(IN_BATCH) {
        let mut sql = String::from("SELECT id, cover_id FROM works WHERE id IN (");
        push_placeholders(&mut sql, chunk.len());
        sql.push_str(") AND cover_id IS NOT NULL");
        let mut query = sqlx::query(AssertSqlSafe(sql));
        for id in chunk {
            query = query.bind(id);
        }
        let rows = query
            .fetch_all(&state.databases.library_read)
            .await
            .map_err(|error| ApiError::database("load search hit covers", error))?;
        for row in rows {
            let id: String = decode(&row, "id")?;
            let cover_id: Option<String> = decode_opt(&row, "cover_id")?;
            if let Some(cover_id) = cover_id {
                covers.insert(id, cover_id);
            }
        }
    }
    Ok(covers)
}
