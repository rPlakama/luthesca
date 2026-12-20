//! The public hybrid query entry point and its response envelope.
//!
//! `hybrid` answers from the in-memory catalog first and backfills from FTS5
//! without duplicating a fuzzy hit; `nucleo` and `fts` are the documented
//! opt-outs (matching `search.engine` / `?engine=`).

use std::sync::Arc;

use anyhow::Result;
use sqlx::sqlite::SqlitePool;

use super::catalog::{FuzzyCatalog, SearchHit, WorkSearchRow};
use super::engine::{Engine, MAX_SEARCH_LIMIT, clean_query};
use super::fts::fts_search;

/// A search response. The `*_used` flags say which engines actually ran, so the
/// API and tests can prove the documented fallback happened.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchResponse {
    pub hits: Vec<SearchHit>,
    /// The engine the caller asked for.
    pub requested: Engine,
    /// Whether the in-memory fuzzy catalog answered.
    pub nucleo_used: bool,
    /// Whether FTS5 answered or backfilled.
    pub fts_used: bool,
    /// Whether the fuzzy catalog had to drop rows to stay inside its budget.
    pub catalog_truncated: bool,
}

/// Runs a search through the requested engine, using the optional in-memory
/// catalog for the `nucleo`/`hybrid` paths.
///
/// * `Engine::Nucleo` — fuzzy catalog only (empty when no catalog is loaded).
/// * `Engine::Fts` — SQLite FTS5 only.
/// * `Engine::Hybrid` — fuzzy hits first; FTS5 runs when the catalog is
///   missing/truncated or returned fewer rows than `limit`, and its rows are
///   appended without duplicating a fuzzy hit.
pub async fn search(
    pool: &SqlitePool,
    catalog: Option<&FuzzyCatalog>,
    raw: &str,
    limit: i64,
    engine: Engine,
) -> Result<SearchResponse> {
    let mut response = SearchResponse {
        requested: engine,
        catalog_truncated: catalog.is_some_and(FuzzyCatalog::is_truncated),
        ..SearchResponse::default()
    };
    if limit <= 0 || clean_query(raw).is_empty() {
        return Ok(response);
    }
    let limit = limit.min(MAX_SEARCH_LIMIT);
    let wanted = limit as usize;

    if engine.uses_nucleo()
        && let Some(catalog) = catalog
    {
        // An empty catalog (zero budget) could not answer, so it must not
        // claim the `nucleo_used` flag; hybrid then answers from FTS5.
        response.nucleo_used = !catalog.is_empty();
        response.hits = catalog.search(raw, wanted);
        if response.hits.len() >= wanted {
            return Ok(response);
        }
    }
    if engine.uses_fts() {
        let known: std::collections::HashSet<&str> = response
            .hits
            .iter()
            .map(|hit| hit.row.work_id.as_str())
            .collect();
        let backfill = limit - response.hits.len() as i64;
        if backfill > 0 {
            let rows = fts_search_without(pool, raw, backfill, &known).await?;
            if !rows.is_empty() {
                response.fts_used = true;
            }
            response
                .hits
                .extend(rows.into_iter().map(|row| SearchHit { row, score: 0 }));
        }
    }
    Ok(response)
}

/// Async-friendly variant of [`search`] that takes an owned `Arc<FuzzyCatalog>`
/// and offloads the CPU-bound in-memory fuzzy scan onto `spawn_blocking` so
/// Tokio worker threads are never blocked.
pub async fn search_arc(
    pool: &SqlitePool,
    catalog: Option<Arc<FuzzyCatalog>>,
    raw: &str,
    limit: i64,
    engine: Engine,
) -> Result<SearchResponse> {
    let mut response = SearchResponse {
        requested: engine,
        catalog_truncated: catalog.as_deref().is_some_and(FuzzyCatalog::is_truncated),
        ..SearchResponse::default()
    };
    if limit <= 0 || clean_query(raw).is_empty() {
        return Ok(response);
    }
    let limit = limit.min(MAX_SEARCH_LIMIT);
    let wanted = limit as usize;

    if engine.uses_nucleo()
        && let Some(catalog) = catalog
    {
        response.nucleo_used = !catalog.is_empty();
        if !catalog.is_empty() {
            let query_owned = raw.to_owned();
            response.hits =
                tokio::task::spawn_blocking(move || catalog.search(&query_owned, wanted))
                    .await
                    .map_err(|error| anyhow::anyhow!("fuzzy search task failed: {error}"))?;
        }
        if response.hits.len() >= wanted {
            return Ok(response);
        }
    }
    if engine.uses_fts() {
        let known: std::collections::HashSet<&str> = response
            .hits
            .iter()
            .map(|hit| hit.row.work_id.as_str())
            .collect();
        let backfill = limit - response.hits.len() as i64;
        if backfill > 0 {
            let rows = fts_search_without(pool, raw, backfill, &known).await?;
            if !rows.is_empty() {
                response.fts_used = true;
            }
            response
                .hits
                .extend(rows.into_iter().map(|row| SearchHit { row, score: 0 }));
        }
    }
    Ok(response)
}

/// FTS5 search that skips ids already present in the fuzzy result set.
async fn fts_search_without(
    pool: &SqlitePool,
    raw: &str,
    limit: i64,
    skip: &std::collections::HashSet<&str>,
) -> Result<Vec<WorkSearchRow>> {
    // Over-fetch by the number of skipped ids, then filter in memory: FTS5 has
    // no portable "NOT IN" against the ranked MATCH order, and the skipped set
    // is bounded by one result page (<= 500) anyway.
    let fetch = limit
        .saturating_add(skip.len() as i64)
        .min(MAX_SEARCH_LIMIT);
    let rows = fts_search(pool, raw, fetch).await?;
    Ok(rows
        .into_iter()
        .filter(|row| !skip.contains(row.work_id.as_str()))
        .take(limit as usize)
        .collect())
}

// ---------------------------------------------------------------------------
