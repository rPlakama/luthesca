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

use super::keyset::page_limit;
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
    kind: &'static str,
    work_id: String,
    library_id: String,
    media_type: String,
    title: String,
    author: Option<String>,
    series_title: Option<String>,
    tags_text: Option<String>,
    score: u32,
    cover_id: Option<String>,
    cover_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    series_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    work_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ao3_work_id: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    fandoms: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rating: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    word_count: Option<u64>,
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

    let mut combined: Vec<SearchHitView> = Vec::new();

    if scopes.series && !allowed_ids.is_empty() {
        let series_hits = search_series(&state, &allowed_ids, trimmed, limit).await?;
        combined.extend(series_hits);
    }

    if scopes.works && !allowed.is_empty() {
        // Review A5: ranking happens before ACL filtering, so an account that can
        // only see a subset of the enabled libraries must over-fetch up to the
        // bounded search window to avoid under-filling the requested page. The
        // result is truncated back to `limit` after filtering.
        let total_libraries: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM library_roots")
            .fetch_one(&state.databases.library_read)
            .await
            .map_err(|error| ApiError::database("count libraries", error))?;
        let fetch_limit = if i64::try_from(allowed.len()).unwrap_or(i64::MAX) < total_libraries {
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
        let found = crate::search::search(
            &state.databases.search,
            catalog.as_deref(),
            trimmed,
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

    if scopes.ao3
        && let Ok(svc) = services.ao3.service().await
        && let Ok(ao3_hits) = svc.search_cached_fts(trimmed, limit).await
    {
        for w in ao3_hits {
            let author = if w.authors.is_empty() {
                None
            } else {
                Some(w.authors.join(", "))
            };
            combined.push(SearchHitView {
                kind: "ao3",
                work_id: w.work_id.clone(),
                library_id: "ao3".to_owned(),
                media_type: "novel".to_owned(),
                title: w.title,
                author,
                series_title: None,
                tags_text: None,
                score: 50,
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

    let cap = usize::try_from(limit).unwrap_or(20);
    combined.truncate(cap);
    response.hits = combined;
    Ok(Json(response))
}

async fn search_series(
    state: &AppState,
    allowed_ids: &[String],
    trimmed: &str,
    limit: i64,
) -> Result<Vec<SearchHitView>, ApiError> {
    let escaped = trimmed
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    let pattern = format!("%{escaped}%");
    let mut in_list = String::new();
    push_placeholders(&mut in_list, allowed_ids.len());
    let sql = format!(
        "SELECT s.id, s.library_id, s.title, s.author, s.cover_id, lr.media_type, \
                (SELECT COUNT(*) FROM works w \
                 WHERE w.series_id = s.id AND w.library_id IN ({in_list})) AS work_count, \
                (SELECT w.id FROM works w \
                 WHERE w.series_id = s.id AND w.library_id IN ({in_list}) \
                   AND w.cover_id IS NOT NULL \
                 ORDER BY COALESCE(w.series_order, 1e18) ASC, w.sort_title ASC, w.id ASC LIMIT 1) \
                 AS cover_work_id \
         FROM series s \
         JOIN library_roots lr ON lr.id = s.library_id \
         WHERE s.library_id IN ({in_list}) \
           AND (s.title LIKE ? ESCAPE '\\' OR COALESCE(s.author, '') LIKE ? ESCAPE '\\') \
         ORDER BY s.sort_title ASC LIMIT ?"
    );
    let mut q = sqlx::query(AssertSqlSafe(sql));
    for _ in 0..3 {
        for lib_id in allowed_ids {
            q = q.bind(lib_id);
        }
    }
    let rows = q
        .bind(&pattern)
        .bind(&pattern)
        .bind(limit)
        .fetch_all(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("search series", error))?;

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let id: String = decode(&row, "id")?;
        let cover_id: Option<String> = decode_opt(&row, "cover_id")?;
        let cover_work_id: Option<String> = decode_opt(&row, "cover_work_id")?;
        let series_cover_url =
            cover_work_id.map(|wid| format!("/api/v1/works/{wid}/cover?size=thumb"));
        let work_count: i64 = decode(&row, "work_count")?;
        out.push(SearchHitView {
            kind: "series",
            work_id: id.clone(),
            library_id: decode(&row, "library_id")?,
            media_type: decode(&row, "media_type")?,
            title: decode(&row, "title")?,
            author: decode_opt(&row, "author")?,
            series_title: None,
            tags_text: None,
            score: 80,
            cover_id,
            cover_url: series_cover_url,
            series_id: Some(id),
            work_count: Some(work_count),
            ao3_work_id: None,
            fandoms: Vec::new(),
            rating: None,
            word_count: None,
        });
    }
    Ok(out)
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
