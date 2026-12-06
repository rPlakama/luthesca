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
    if trimmed.is_empty() || allowed.is_empty() {
        return Ok(Json(response));
    }

    // Review A5: ranking happens before ACL filtering, so an account that can
    // only see a subset of the enabled libraries must over-fetch up to the
    // bounded search window to avoid under-filling the requested page. The
    // result is truncated back to `limit` after filtering.
    let total_enabled: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM library_roots WHERE enabled = 1")
            .fetch_one(&state.databases.library_read)
            .await
            .map_err(|error| ApiError::database("count enabled libraries", error))?;
    let fetch_limit = if i64::try_from(allowed.len()).unwrap_or(i64::MAX) < total_enabled {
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

    let mut hits = Vec::with_capacity(found.hits.len());
    let mut ids = Vec::with_capacity(found.hits.len());
    for hit in found.hits {
        if hits.len() as i64 >= limit {
            break;
        }
        if !allowed.contains(&hit.row.library_id) {
            continue;
        }
        ids.push(hit.row.work_id.clone());
        hits.push(SearchHitView {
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
        });
    }
    let covers = load_cover_ids(&state, &ids).await?;
    for hit in &mut hits {
        if let Some(cover_id) = covers.get(&hit.work_id) {
            hit.cover_id = Some(cover_id.clone());
            hit.cover_url = cover_url(&hit.work_id, Some(cover_id));
        }
    }
    response.hits = hits;
    Ok(Json(response))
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
