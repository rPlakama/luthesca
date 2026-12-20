//! SQLite FTS5 search, the revision-gated rebuild and keyset catalog paging.
//!
//! `work_search` is a standalone FTS5 table kept in sync by a revision-gated
//! rebuild (`meta.library_rev` vs `meta.search_rev` plus a row-count check).
//! Every pass walks `works` with keyset pagination in [`KEY_PAGE`] chunks, so
//! memory stays bounded regardless of catalog size and `OFFSET` is never used.

use anyhow::{Context, Result};
use sqlx::AssertSqlSafe;
use sqlx::sqlite::SqlitePool;

use super::catalog::{CatalogBuilder, FuzzyCatalog, WorkSearchRow};
use super::engine::{KEY_PAGE, MAX_SEARCH_LIMIT, clean_query, fts_query};

/// Rows per multi-row `INSERT` when rebuilding `work_search`.
const INSERT_BATCH: usize = 32;

/// The clause every FTS5 query selects, aliased to [`WorkSearchRow`] fields.
const FTS_SELECT: &str = "SELECT work_id, library_id, media_type, title, author, \
     series_title, tags_text, 0 AS sort_score FROM work_search";

/// Full-text search over `work_search`, ranked by SQLite's bm25 `rank`.
///
/// `limit` is clamped to [`MAX_SEARCH_LIMIT`]; an empty sanitized query returns
/// no rows and never reaches SQLite.
pub async fn fts_search(pool: &SqlitePool, raw: &str, limit: i64) -> Result<Vec<WorkSearchRow>> {
    let query = fts_query(raw);
    if query.is_empty() || limit <= 0 {
        return Ok(Vec::new());
    }
    let limit = limit.min(MAX_SEARCH_LIMIT);
    // Both literals are compile-time constants and the only user data is bound.
    let sql = format!("{FTS_SELECT} WHERE work_search MATCH ?1 ORDER BY rank LIMIT ?2");
    let rows = sqlx::query_as::<_, WorkSearchRow>(AssertSqlSafe(sql.clone()))
        .bind(&query)
        .bind(limit)
        .fetch_all(pool)
        .await
        .context("FTS5 search query failed")?;
    if !rows.is_empty() {
        return Ok(rows);
    }

    // Closest-result fallback for multi-word queries when one word has a typo
    // or doesn't appear verbatim: relax implicit AND to OR, still ranked by bm25.
    let tokens: Vec<String> = clean_query(raw)
        .split_whitespace()
        .map(|token| format!("\"{}\"*", token.replace('"', "\"\"")))
        .collect();
    if tokens.len() < 2 {
        return Ok(rows);
    }
    let relaxed = tokens.join(" OR ");
    sqlx::query_as::<_, WorkSearchRow>(AssertSqlSafe(sql))
        .bind(relaxed)
        .bind(limit)
        .fetch_all(pool)
        .await
        .context("FTS5 relaxed search query failed")
}

/// The `work_search` index rebuild, gated on `meta.library_rev == meta.search_rev`
/// plus a row-count check (a wiped FTS table with preserved `meta` is repaired).
///
/// Returns `true` when the index was rebuilt and `false` when the revision gate
/// skipped it. The full pass uses keyset pagination in [`KEY_PAGE`] chunks, so
/// memory stays bounded to one page plus one insert batch.
pub async fn rebuild_from_library(pool: &SqlitePool) -> Result<bool> {
    // Read the revision *before* the rows: a scan landing mid-rebuild leaves a
    // stale recorded revision, so the next scan rebuilds again rather than
    // marking unfinished rows fresh.
    let revision = library_revision(pool).await?;
    if let Some(revision) = revision
        && search_revision(pool).await? == Some(revision)
        && indexed_row_count_matches(pool).await?
    {
        return Ok(false);
    }

    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM work_search")
        .execute(&mut *tx)
        .await?;

    let mut after = String::new();
    loop {
        let rows = fetch_works_page(&mut *tx, &after, KEY_PAGE).await?;
        let Some(last) = rows.last() else {
            break;
        };
        after.clone_from(&last.work_id);
        insert_search_rows(&mut tx, &rows).await?;
    }

    tx.commit().await?;
    if let Some(revision) = revision {
        write_search_revision(pool, revision).await?;
    }
    Ok(true)
}

/// One keyset page of the library->search projection, ordered by `works.id`.
///
/// Public so the scanner (stage 4) and the catalog exporter can both page the
/// indexed projection without materializing the whole catalog.
pub async fn load_catalog_page(
    pool: &SqlitePool,
    after_id: &str,
    limit: i64,
) -> Result<Vec<WorkSearchRow>> {
    fetch_works_page(pool, after_id, limit.clamp(1, MAX_SEARCH_LIMIT)).await
}

/// Loads the whole catalog into a bounded [`FuzzyCatalog`], stopping as soon as
/// the budget is exhausted (the remaining pages are never fetched).
pub async fn build_catalog(pool: &SqlitePool, budget_bytes: usize) -> Result<FuzzyCatalog> {
    let revision = library_revision(pool).await?.unwrap_or_default();
    let mut builder = CatalogBuilder::new(budget_bytes);
    builder.set_revision(revision);
    let mut after = String::new();
    'pages: loop {
        let rows = load_catalog_page(pool, &after, KEY_PAGE).await?;
        let Some(last) = rows.last() else {
            break;
        };
        after.clone_from(&last.work_id);
        for row in rows {
            if !builder.push(row) {
                break 'pages;
            }
        }
    }
    Ok(builder.finish())
}

/// Keyset page over `works` joined with `series` and the work's tags.
async fn fetch_works_page<'e, E>(
    executor: E,
    after_id: &str,
    limit: i64,
) -> Result<Vec<WorkSearchRow>>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    // `group_concat` has no guaranteed ordering, but the tag text is only a
    // fuzzy/FTS haystack; deterministic catalog order comes from `w.id`.
    const SQL: &str = "SELECT w.id AS work_id, w.library_id, w.media_type, w.title, \
         w.author, s.title AS series_title, \
         COALESCE((SELECT group_concat(t.name, ' ') \
                   FROM work_tags wt JOIN tags t ON t.id = wt.tag_id \
                   WHERE wt.work_id = w.id), '') AS tags_text, \
         0 AS sort_score \
         FROM works w LEFT JOIN series s ON s.id = w.series_id \
         WHERE w.id > ?1 ORDER BY w.id LIMIT ?2";
    sqlx::query_as::<_, WorkSearchRow>(SQL)
        .bind(after_id)
        .bind(limit)
        .fetch_all(executor)
        .await
        .context("failed to page works for search indexing")
}

/// Binds one page of rows into the `work_search` FTS5 table.
async fn insert_search_rows(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    rows: &[WorkSearchRow],
) -> Result<()> {
    const INSERT: &str = "INSERT INTO work_search \
         (work_id, library_id, media_type, title, author, series_title, tags_text) ";
    for chunk in rows.chunks(INSERT_BATCH) {
        let mut query = sqlx::QueryBuilder::<sqlx::Sqlite>::new(INSERT);
        query.push_values(chunk, |mut values, row| {
            values
                .push_bind(&row.work_id)
                .push_bind(&row.library_id)
                .push_bind(&row.media_type)
                .push_bind(&row.title)
                .push_bind(row.author.as_deref().unwrap_or(""))
                .push_bind(row.series_title.as_deref().unwrap_or(""))
                .push_bind(row.tags_text.as_deref().unwrap_or(""));
        });
        query.build().execute(&mut **tx).await?;
    }
    Ok(())
}

/// The revision alone is not enough to trust the table: a wipe that kept
/// `meta` (or an interrupted rebuild) must be repaired when the indexed row
/// count no longer matches the library.
async fn indexed_row_count_matches(pool: &SqlitePool) -> Result<bool> {
    let (works, indexed): (i64, i64) =
        sqlx::query_as("SELECT (SELECT COUNT(*) FROM works), (SELECT COUNT(*) FROM work_search)")
            .fetch_one(pool)
            .await?;
    Ok(works == indexed)
}

/// Reads one integer `meta` row; missing or malformed values count as absent.
async fn read_meta_revision(pool: &SqlitePool, key: &str) -> Result<Option<i64>> {
    let value: Option<String> = sqlx::query_scalar("SELECT value FROM meta WHERE key = ?1")
        .bind(key)
        .fetch_optional(pool)
        .await?;
    Ok(value.and_then(|value| value.trim().parse().ok()))
}

/// Writes one integer `meta` row (upsert).
async fn write_meta_revision(pool: &SqlitePool, key: &str, revision: i64) -> Result<()> {
    sqlx::query(
        "INSERT INTO meta (key, value) VALUES (?1, ?2) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(key)
    .bind(revision.to_string())
    .execute(pool)
    .await?;
    Ok(())
}

/// `meta.library_rev`: the catalog generation the last scan committed.
pub async fn library_revision(pool: &SqlitePool) -> Result<Option<i64>> {
    read_meta_revision(pool, "library_rev").await
}

/// `meta.search_rev`: the catalog generation `work_search` (and the fuzzy
/// catalog snapshot) was last built from.
pub async fn search_revision(pool: &SqlitePool) -> Result<Option<i64>> {
    read_meta_revision(pool, "search_rev").await
}

/// Records `meta.library_rev`; the scanner calls this once per committed scan.
pub async fn write_library_revision(pool: &SqlitePool, revision: i64) -> Result<()> {
    write_meta_revision(pool, "library_rev", revision).await
}

/// Records `meta.search_rev`; [`rebuild_from_library`] does this after a pass.
pub async fn write_search_revision(pool: &SqlitePool, revision: i64) -> Result<()> {
    write_meta_revision(pool, "search_rev", revision).await
}
