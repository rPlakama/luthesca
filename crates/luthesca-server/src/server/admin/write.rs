//! Catalog persistence for the background scan (InitialIMPL.md §A.1.6
//! stage 3/4): stat-gate loading, work/chapter/tag/series upserts, cover cache
//! row writes, safe prune and revision/meta bookkeeping.
//!
//! The scan orchestrator ([`super::scan`]) owns the async pipeline; this module
//! owns every SQL statement it issues so the pipeline stays readable and all
//! identifiers are parameterized. Batch sizes follow `db.rs`:
//! [`crate::db::INSERT_BATCH`] rows per multi-row insert and one keyset page of
//! [`SCAN_PAGE`] works per query (no `OFFSET`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use sqlx::Row;
use sqlx::sqlite::SqlitePool;

use crate::formats::{ChapterInfo, FormatError, RenderPipeline};
use crate::scanner::covers::{
    CoverArt, CoverError, CoverOptions, CoverSource, CoverStore, ThumbFormat, process_cover,
};
use crate::scanner::fd::{FileFingerprint, StatGate};

/// Keyset page size for scan-time catalog walks (`LIMIT 500`, never `OFFSET`).
pub(crate) const SCAN_PAGE: i64 = 500;

/// One enabled library root row with its parsed configured paths.
#[derive(Debug, Clone)]
pub(crate) struct LibraryRow {
    /// `library_roots.id`.
    pub id: String,
    /// `library_roots.media_type` (`manga`/`novel`/`book`).
    pub media_type: String,
    /// Configured absolute paths from `paths_json`.
    pub paths: Vec<PathBuf>,
}

/// Loads enabled library roots, optionally filtered to one id.
pub(crate) async fn load_libraries(
    pool: &SqlitePool,
    filter: Option<&str>,
) -> Result<Vec<LibraryRow>> {
    let rows = match filter {
        Some(id) => {
            sqlx::query(
                "SELECT id, media_type, paths_json FROM library_roots \
                 WHERE enabled = 1 AND id = ?1 ORDER BY id",
            )
            .bind(id)
            .fetch_all(pool)
            .await?
        }
        None => {
            sqlx::query(
                "SELECT id, media_type, paths_json FROM library_roots \
                 WHERE enabled = 1 ORDER BY id",
            )
            .fetch_all(pool)
            .await?
        }
    };
    let mut libraries = Vec::with_capacity(rows.len());
    for row in &rows {
        let paths_json: String = row.try_get("paths_json")?;
        let raw_paths: Vec<String> = serde_json::from_str(&paths_json).unwrap_or_else(|error| {
            tracing::warn!(%error, "library_roots.paths_json is not valid JSON; skipping root");
            Vec::new()
        });
        libraries.push(LibraryRow {
            id: row.try_get("id")?,
            media_type: row.try_get("media_type")?,
            paths: raw_paths.into_iter().map(PathBuf::from).collect(),
        });
    }
    Ok(libraries)
}

/// One catalogued work as a scan-start snapshot exposes it: the stored stat
/// fingerprint, the id to reuse and the currently recorded owner.
#[derive(Debug, Clone)]
pub(crate) struct CataloguedWork {
    /// Stored `(fs_inode, fs_size, fs_mtime_ns)` for the stage-2 fast-stat gate.
    pub fingerprint: FileFingerprint,
    /// Stored `works.id`, reused when the path is re-inspected.
    pub work_id: String,
    /// Stored owning `library_roots.id`.
    pub library_id: String,
    /// Stored `works.media_type`.
    pub media_type: String,
}

/// Everything the catalog records about the files of a scan, keyed by canonical
/// `fs_path`.
///
/// The owner columns let the scan drop fast-stat gate entries whose recorded
/// owner (library id / media type) no longer matches the configured owner of the
/// most specific scanned root, so reconfiguring library ownership re-inspects
/// (and re-homes) already-indexed files on the next scan.
#[derive(Debug, Default)]
pub(crate) struct CatalogSnapshot {
    entries: HashMap<PathBuf, CataloguedWork>,
}

/// Stage-2 inputs built from a [`CatalogSnapshot`].
#[derive(Debug)]
pub(crate) struct ScanInputs {
    /// Fast-stat gate for the paths that keep the unchanged fast path.
    pub gate: StatGate,
    /// `fs_path -> works.id` for **every** catalogued work (id reuse).
    pub work_ids: HashMap<PathBuf, String>,
    /// Gate entries dropped because their stored owner no longer matches.
    pub rehomed: usize,
}

impl CatalogSnapshot {
    /// Exposes the snapshot entries for per-root baseline counting.
    pub(crate) fn entries(&self) -> &HashMap<PathBuf, CataloguedWork> {
        &self.entries
    }

    /// Builds the fast-stat gate and the `fs_path -> works.id` reuse map.
    ///
    /// `keep_in_gate` decides which catalogued paths may keep the fast-stat fast
    /// path. Every path still maps to its existing `works.id`, so a rejected
    /// entry is re-inspected as changed but reuses the same work row (no
    /// duplicate `works.id` and no FK-breaking chapter/tag inserts).
    pub(crate) fn into_scan_inputs(
        self,
        mut keep_in_gate: impl FnMut(&Path, &CataloguedWork) -> bool,
    ) -> ScanInputs {
        let mut gate = StatGate::new();
        let mut work_ids = HashMap::with_capacity(self.entries.len());
        let mut rehomed = 0_usize;
        for (path, work) in self.entries {
            if keep_in_gate(&path, &work) {
                gate.insert(path.clone(), work.fingerprint);
            } else {
                rehomed += 1;
            }
            work_ids.insert(path, work.work_id);
        }
        ScanInputs {
            gate,
            work_ids,
            rehomed,
        }
    }
}

/// Loads the catalogued-work snapshot: stat fingerprints, id reuse and the
/// stored owner of every `fs_path`.
pub(crate) async fn load_stat_gate(pool: &SqlitePool) -> Result<CatalogSnapshot> {
    let mut snapshot = CatalogSnapshot::default();
    let mut after = String::new();
    loop {
        let rows = sqlx::query(
            "SELECT id, library_id, media_type, fs_path, fs_inode, fs_size, fs_mtime_ns \
             FROM works WHERE id > ?1 ORDER BY id LIMIT ?2",
        )
        .bind(&after)
        .bind(SCAN_PAGE)
        .fetch_all(pool)
        .await
        .context("failed to page works into the stat gate")?;
        let Some(last) = rows.last() else {
            break;
        };
        after = last.try_get("id")?;
        for row in &rows {
            let path = PathBuf::from(row.try_get::<String, _>("fs_path")?);
            snapshot.entries.insert(
                path,
                CataloguedWork {
                    fingerprint: FileFingerprint {
                        inode: u64_of(row.try_get::<i64, _>("fs_inode")?),
                        size: u64_of(row.try_get::<i64, _>("fs_size")?),
                        mtime_ns: row.try_get("fs_mtime_ns")?,
                    },
                    work_id: row.try_get("id")?,
                    library_id: row.try_get("library_id")?,
                    media_type: row.try_get("media_type")?,
                },
            );
        }
    }
    Ok(snapshot)
}

fn u64_of(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

/// One work row ready to be written by stage 4.
#[derive(Debug, Clone)]
pub(crate) struct WorkWrite {
    /// `works.id` (existing id for an unchanged path, fresh UUIDv7 otherwise).
    pub id: String,
    /// Owning library root.
    pub library_id: String,
    /// Resolved series id.
    pub series_id: Option<String>,
    /// Series position.
    pub series_order: Option<f64>,
    /// Library media family.
    pub media_type: String,
    /// Canonical `works.format` id reported by the adapter.
    pub format: String,
    /// Adapter pipeline.
    pub pipeline: RenderPipeline,
    /// Display title.
    pub title: String,
    /// Sort key.
    pub sort_title: String,
    /// Author.
    pub author: Option<String>,
    /// Summary.
    pub summary: Option<String>,
    /// Language.
    pub language: Option<String>,
    /// Canonical filesystem path string.
    pub fs_path: String,
    /// Fresh stat fingerprint.
    pub fingerprint: FileFingerprint,
    /// Cover id when the cover pipeline succeeded.
    pub cover_id: Option<String>,
    /// Total pages (0 for text works).
    pub page_count: u32,
    /// Total chapters (0 for page works).
    pub chapter_count: u32,
    /// Chapter metadata.
    pub chapters: Vec<ChapterInfo>,
    /// Genre/tag names.
    pub tags: Vec<String>,
    /// Insert timestamp (kept from the existing row on update).
    pub added_at: i64,
    /// Update timestamp.
    pub updated_at: i64,
}

/// Upserts one work plus its chapters and tags in one micro-transaction.
pub(crate) async fn write_work(pool: &SqlitePool, work: &WorkWrite) -> Result<()> {
    let mut transaction = pool.begin().await?;
    sqlx::query(
        "INSERT INTO works (id, library_id, series_id, series_order, media_type, format, \
         render_pipeline, title, sort_title, author, summary, language, fs_path, fs_inode, \
         fs_size, fs_mtime_ns, page_count, chapter_count, cover_id, added_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, \
         ?18, ?19, ?20, ?21) \
         ON CONFLICT(fs_path) DO UPDATE SET library_id = excluded.library_id, \
         series_id = excluded.series_id, series_order = excluded.series_order, \
         media_type = excluded.media_type, format = excluded.format, \
         render_pipeline = excluded.render_pipeline, title = excluded.title, \
         sort_title = excluded.sort_title, author = excluded.author, summary = excluded.summary, \
         language = excluded.language, fs_inode = excluded.fs_inode, fs_size = excluded.fs_size, \
         fs_mtime_ns = excluded.fs_mtime_ns, page_count = excluded.page_count, \
         chapter_count = excluded.chapter_count, cover_id = excluded.cover_id, \
         updated_at = excluded.updated_at",
    )
    .bind(&work.id)
    .bind(&work.library_id)
    .bind(work.series_id.as_deref())
    .bind(work.series_order)
    .bind(&work.media_type)
    .bind(&work.format)
    .bind(work.pipeline.as_str())
    .bind(&work.title)
    .bind(&work.sort_title)
    .bind(work.author.as_deref())
    .bind(work.summary.as_deref())
    .bind(work.language.as_deref())
    .bind(&work.fs_path)
    .bind(i64::try_from(work.fingerprint.inode).unwrap_or(i64::MAX))
    .bind(i64::try_from(work.fingerprint.size).unwrap_or(i64::MAX))
    .bind(work.fingerprint.mtime_ns)
    .bind(i64::from(work.page_count))
    .bind(i64::from(work.chapter_count))
    .bind(work.cover_id.as_deref())
    .bind(work.added_at)
    .bind(work.updated_at)
    .execute(&mut *transaction)
    .await
    .context("failed to upsert a scanned work")?;

    sqlx::query("DELETE FROM chapters WHERE work_id = ?1")
        .bind(&work.id)
        .execute(&mut *transaction)
        .await
        .context("failed to clear scanned chapters")?;
    for chapter in &work.chapters {
        sqlx::query(
            "INSERT INTO chapters (id, work_id, idx, title, href, page_count, word_count) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )
        .bind(uuid::Uuid::now_v7().to_string())
        .bind(&work.id)
        .bind(i64::from(chapter.idx))
        .bind(
            chapter
                .title
                .clone()
                .unwrap_or_else(|| format!("Chapter {}", chapter.idx)),
        )
        .bind(chapter.href.as_deref().unwrap_or(""))
        .bind(i64::from(chapter.page_count))
        .bind(i64::from(chapter.word_count))
        .execute(&mut *transaction)
        .await
        .context("failed to insert a scanned chapter")?;
    }

    sqlx::query("DELETE FROM work_tags WHERE work_id = ?1")
        .bind(&work.id)
        .execute(&mut *transaction)
        .await
        .context("failed to clear scanned work tags")?;
    for tag in &work.tags {
        let tag = tag.trim();
        if tag.is_empty() || tag.chars().count() > 128 {
            continue;
        }
        sqlx::query(
            "INSERT INTO tags (kind, name) VALUES ('genre', ?1) \
                     ON CONFLICT(kind, name) DO NOTHING",
        )
        .bind(tag)
        .execute(&mut *transaction)
        .await
        .context("failed to insert a scanned tag")?;
        let tag_id: Option<i64> =
            sqlx::query_scalar("SELECT id FROM tags WHERE kind = 'genre' AND name = ?1")
                .bind(tag)
                .fetch_optional(&mut *transaction)
                .await
                .context("failed to resolve a scanned tag id")?;
        let Some(tag_id) = tag_id else {
            continue;
        };
        sqlx::query("INSERT OR IGNORE INTO work_tags (work_id, tag_id) VALUES (?1, ?2)")
            .bind(&work.id)
            .bind(tag_id)
            .execute(&mut *transaction)
            .await
            .context("failed to link a scanned work tag")?;
    }
    transaction.commit().await?;
    Ok(())
}

/// Finds or creates the series row for `(library_id, title)` and backfills its
/// series-level columns from the work's metadata.
///
/// The scan resolves every series title of a batch before writing works, so the
/// normal flow calls this once per distinct `(library_id, title)` (serial, on
/// the single scan writer). The find-or-create still tolerates a pre-existing
/// row: `author`/`summary`/`cover_id` are only ever filled where the column is
/// still `NULL`, so an explicitly stored value is never overwritten ("first
/// non-null wins", expected-metadata §8.4/G8).
///
/// Deferred follow-up (review A6): `series` has no `UNIQUE (library_id, title)`
/// constraint yet, so `ensure_series` has no database-level duplicate guard
/// across concurrent scans. Fixing it needs a new migration; the committed
/// `migrations_library/0001_init.sql` is immutable.
pub(crate) async fn ensure_series(
    pool: &SqlitePool,
    library_id: &str,
    title: &str,
    updated_at: i64,
    author: Option<&str>,
    summary: Option<&str>,
    cover_id: Option<&str>,
) -> Result<String> {
    if let Some(id) = sqlx::query_scalar::<_, String>(
        "SELECT id FROM series WHERE library_id = ?1 AND title = ?2 LIMIT 1",
    )
    .bind(library_id)
    .bind(title)
    .fetch_optional(pool)
    .await
    .context("failed to look up a scanned series")?
    {
        // COALESCE keeps every explicit (non-NULL) series value: the scan only
        // fills holes, it never replaces curated series metadata.
        sqlx::query(
            "UPDATE series SET author = COALESCE(author, ?1), \
             summary = COALESCE(summary, ?2), cover_id = COALESCE(cover_id, ?3), \
             updated_at = ?4 WHERE id = ?5",
        )
        .bind(author)
        .bind(summary)
        .bind(cover_id)
        .bind(updated_at)
        .bind(&id)
        .execute(pool)
        .await
        .context("failed to enrich a scanned series")?;
        return Ok(id);
    }
    let id = uuid::Uuid::now_v7().to_string();
    sqlx::query(
        "INSERT INTO series (id, library_id, title, sort_title, author, summary, cover_id, \
         updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )
    .bind(&id)
    .bind(library_id)
    .bind(title)
    .bind(crate::server::services::sort_title(title))
    .bind(author)
    .bind(summary)
    .bind(cover_id)
    .bind(updated_at)
    .execute(pool)
    .await
    .context("failed to insert a scanned series")?;
    Ok(id)
}

/// Persists the cover cache files and the media.db rows for one work.
pub(crate) async fn write_cover(
    media: &SqlitePool,
    store: &CoverStore,
    options: &CoverOptions,
    work_id: &str,
    cover: crate::formats::CoverImage,
) -> Result<Option<CoverArt>> {
    let source = CoverSource::new(work_id, cover.bytes, Some(cover.mime));
    let stored = match process_cover(store, source, options).await {
        Ok(stored) => stored,
        Err(CoverError::AlreadyInFlight(_)) => {
            // Another task is decoding the same cover; leave cover_id unset for
            // this pass so the next scan/request can pick it up.
            return Ok(None);
        }
        Err(error) => {
            return Err(anyhow::Error::new(error)).context("failed to process a scanned cover");
        }
    };
    let art = stored.art;
    let palette = &art.palette;
    let color = &palette.color;
    let mut role_material = color.dark_json.clone().into_bytes();
    role_material.extend_from_slice(color.light_json.as_bytes());
    let role_hash = crate::server::services::content_hash(&role_material);
    let now = crate::server::services::now_ms();
    let mut transaction = media.begin().await?;
    sqlx::query(
        "INSERT INTO covers (id, file_orig, file_thumb, hash, width, height, mime, size_bytes, \
         fetched_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) \
         ON CONFLICT(id) DO UPDATE SET file_orig = excluded.file_orig, \
         file_thumb = excluded.file_thumb, hash = excluded.hash, width = excluded.width, \
         height = excluded.height, mime = excluded.mime, size_bytes = excluded.size_bytes, \
         fetched_at = excluded.fetched_at",
    )
    .bind(&art.hash)
    .bind(art.source_file_name())
    .bind(art.thumb_file_name())
    .bind(&art.hash)
    .bind(i64::from(art.width))
    .bind(i64::from(art.height))
    .bind(&art.mime)
    .bind(i64::try_from(art.source_bytes.len()).unwrap_or(i64::MAX))
    .bind(now)
    .execute(&mut *transaction)
    .await
    .context("failed to persist a scanned cover row")?;
    for seed in &palette.seeds {
        sqlx::query(
            "INSERT OR REPLACE INTO color_seed \
             (cover_hash, mode, engine, seed, colorfulness, used) VALUES (?1, ?2, ?3, ?4, ?5, 1)",
        )
        .bind(&art.hash)
        .bind(seed.mode)
        .bind(seed.engine)
        .bind(i64::from(seed.seed))
        .bind(seed.colorfulness)
        .execute(&mut *transaction)
        .await
        .context("failed to persist a cover color seed")?;
    }
    sqlx::query(
        "INSERT OR REPLACE INTO cover_color \
         (cover_id, cover_hash, scheme, seed, colorfulness, dark_json, light_json, generator, \
          role_hash, generated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
    )
    .bind(&art.hash)
    .bind(&art.hash)
    .bind(&color.variant)
    .bind(i64::from(color.seed))
    .bind(color.colorfulness)
    .bind(&color.dark_json)
    .bind(&color.light_json)
    .bind(&color.generator)
    .bind(role_hash)
    .bind(now)
    .execute(&mut *transaction)
    .await
    .context("failed to persist a cover palette")?;
    transaction.commit().await?;
    Ok(Some(art))
}

/// Cover pipeline options derived from the `ui.*` configuration.
pub(crate) fn cover_options(config: &crate::config::Config) -> CoverOptions {
    use crate::config::{ColorSpec, ColorVariant};
    use luthesca_theme::{SourceMode, Spec, VariantChoice};

    let spec = match config.ui.color_spec {
        ColorSpec::Dms => Spec::Dms,
        ColorSpec::Spec2025 => Spec::Spec2025,
        ColorSpec::Spec2021 => Spec::Spec2021,
    };
    let variant = match config.ui.color_variant {
        ColorVariant::Smart => VariantChoice::Smart,
        ColorVariant::TonalSpot => VariantChoice::TonalSpot,
        ColorVariant::Vibrant => VariantChoice::Vibrant,
        ColorVariant::Expressive => VariantChoice::Expressive,
        ColorVariant::Neutral => VariantChoice::Neutral,
    };
    CoverOptions::new(
        spec,
        variant,
        config.ui.color_contrast,
        0.0,
        SourceMode::Dominant,
        ThumbFormat::WebP,
    )
}

/// Outcome of one prune pass.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct PruneOutcome {
    /// Works deleted because their file disappeared.
    pub pruned: u64,
}

/// Deletes catalogued works of one library whose file is verifiably gone.
///
/// Only works under a **healthy** root are eligible (`healthy_roots` excludes
/// roots protected by the empty-root abort guard). A work is deleted only when
/// its `fs_path` is not in `catalogued` **and** the path no longer exists on
/// disk: a file that is still present but failed re-extraction/classification
/// this scan (corrupt archive, transient I/O error, permission flip) must keep
/// its work row so `reading_progress`, `bookmarks`, `collection_items` and
/// `read_history` are not cascade-deleted (review B1 data-loss guard). A failed
/// `try_exists` also keeps the work. Missing `archive_entries` rows are removed
/// from `media.db` in the same pass.
pub(crate) async fn prune_library(
    library_pool: &SqlitePool,
    media_pool: &SqlitePool,
    library_id: &str,
    configured_roots: &[PathBuf],
    healthy_roots: &[PathBuf],
    catalogued: &HashSet<String>,
) -> Result<PruneOutcome> {
    let mut outcome = PruneOutcome::default();
    let mut after = String::new();
    loop {
        let rows = sqlx::query(
            "SELECT id, fs_path FROM works WHERE library_id = ?1 AND id > ?2 \
             ORDER BY id LIMIT ?3",
        )
        .bind(library_id)
        .bind(&after)
        .bind(SCAN_PAGE)
        .fetch_all(library_pool)
        .await
        .context("failed to page works for pruning")?;
        let Some(last) = rows.last() else {
            break;
        };
        after = last.try_get("id")?;
        for row in &rows {
            let id: String = row.try_get("id")?;
            let fs_path: String = row.try_get("fs_path")?;
            let path = Path::new(&fs_path);
            let under_configured_root = configured_roots.iter().any(|root| path.starts_with(root));
            if under_configured_root {
                let under_healthy_root = healthy_roots.iter().any(|root| path.starts_with(root));
                if !under_healthy_root || catalogued.contains(&fs_path) {
                    continue;
                }
                // Security/data-integrity guard (review B1): never cascade-delete
                // user state for a file that still exists under a configured root;
                // only a verifiably missing path may be pruned.
                match path.try_exists() {
                    Ok(true) => continue,
                    Ok(false) => {}
                    Err(error) => {
                        tracing::warn!(
                            %error,
                            fs_path = %fs_path,
                            "could not verify a catalogued path; keeping the work"
                        );
                        continue;
                    }
                }
            }
            // Works outside every currently configured root of this library
            // belong to a directory removed via PATCH /admin/libraries/{id}
            // and are pruned even if the directory still exists on disk (B4).
            sqlx::query("DELETE FROM works WHERE id = ?1")
                .bind(&id)
                .execute(library_pool)
                .await
                .context("failed to prune a missing work")?;
            sqlx::query("DELETE FROM archive_entries WHERE work_id = ?1")
                .bind(&id)
                .execute(media_pool)
                .await
                .context("failed to prune missing archive entries")?;
            outcome.pruned += 1;
        }
    }
    Ok(outcome)
}

/// Inserts or updates one `meta` key.
pub(crate) async fn set_meta(pool: &SqlitePool, key: &str, value: &str) -> Result<()> {
    sqlx::query(
        "INSERT INTO meta (key, value) VALUES (?1, ?2) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(key)
    .bind(value)
    .execute(pool)
    .await
    .context("failed to write scan metadata")?;
    Ok(())
}

/// Records the last scan time for one library root.
pub(crate) async fn mark_library_scanned(
    pool: &SqlitePool,
    library_id: &str,
    finished_at: i64,
    duration_ms: u64,
) -> Result<()> {
    sqlx::query("UPDATE library_roots SET last_scan_at = ?1, last_scan_ms = ?2 WHERE id = ?3")
        .bind(finished_at)
        .bind(i64::try_from(duration_ms).unwrap_or(i64::MAX))
        .bind(library_id)
        .execute(pool)
        .await
        .context("failed to record the library scan time")?;
    Ok(())
}

/// Shrinks the scan writer's page cache back to the OS after a bulk pass.
pub(crate) async fn shrink_scan_memory(pool: &SqlitePool) {
    if let Err(error) = sqlx::query("PRAGMA shrink_memory").execute(pool).await {
        tracing::warn!(%error, "PRAGMA shrink_memory failed after scan");
    }
}

/// Maps a format error to a short admin-facing scan warning message.
pub(crate) fn short_format_error(error: &FormatError) -> String {
    let message = error.to_string();
    message.chars().take(240).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// In-memory `series` table matching `migrations_library/0001_init.sql`.
    async fn series_pool() -> SqlitePool {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite");
        sqlx::query(
            "CREATE TABLE series (id TEXT PRIMARY KEY, library_id TEXT NOT NULL, \
             title TEXT NOT NULL, sort_title TEXT NOT NULL, author TEXT, summary TEXT, \
             cover_id TEXT, updated_at INTEGER NOT NULL)",
        )
        .execute(&pool)
        .await
        .expect("create series table");
        pool
    }

    #[tokio::test]
    async fn ensure_series_creates_then_backfills_only_null_columns() {
        let pool = series_pool().await;
        let id = ensure_series(
            &pool,
            "lib",
            "The Boxer",
            1,
            Some("Ada Lovelace"),
            Some("A summary"),
            Some("cover-hash"),
        )
        .await
        .expect("create series");
        let row =
            sqlx::query("SELECT author, summary, cover_id, sort_title FROM series WHERE id = ?1")
                .bind(&id)
                .fetch_one(&pool)
                .await
                .expect("load created series");
        assert_eq!(
            row.get::<Option<String>, _>("author").as_deref(),
            Some("Ada Lovelace")
        );
        assert_eq!(
            row.get::<Option<String>, _>("summary").as_deref(),
            Some("A summary")
        );
        assert_eq!(
            row.get::<Option<String>, _>("cover_id").as_deref(),
            Some("cover-hash")
        );
        assert_eq!(row.get::<String, _>("sort_title"), "boxer");

        // A later scan finds the row and must never overwrite explicit values.
        let same = ensure_series(
            &pool,
            "lib",
            "The Boxer",
            2,
            Some("Other Writer"),
            None,
            None,
        )
        .await
        .expect("reuse series");
        assert_eq!(id, same);
        let row = sqlx::query("SELECT author, summary, cover_id FROM series WHERE id = ?1")
            .bind(&id)
            .fetch_one(&pool)
            .await
            .expect("reload series");
        assert_eq!(
            row.get::<Option<String>, _>("author").as_deref(),
            Some("Ada Lovelace")
        );
        assert_eq!(
            row.get::<Option<String>, _>("summary").as_deref(),
            Some("A summary")
        );
        assert_eq!(
            row.get::<Option<String>, _>("cover_id").as_deref(),
            Some("cover-hash")
        );
    }

    #[tokio::test]
    async fn ensure_series_fills_columns_that_are_still_null() {
        let pool = series_pool().await;
        let id = ensure_series(&pool, "lib", "Vagabond", 1, None, None, None)
            .await
            .expect("create bare series");
        let row = sqlx::query("SELECT author FROM series WHERE id = ?1")
            .bind(&id)
            .fetch_one(&pool)
            .await
            .expect("load series");
        assert_eq!(row.get::<Option<String>, _>("author"), None);

        // The next scan backfills the NULL columns from its work metadata.
        ensure_series(
            &pool,
            "lib",
            "Vagabond",
            2,
            Some("Takehiko Inoue"),
            Some("Miyamoto Musashi"),
            None,
        )
        .await
        .expect("enrich series");
        let row = sqlx::query("SELECT author, summary FROM series WHERE id = ?1")
            .bind(&id)
            .fetch_one(&pool)
            .await
            .expect("reload series");
        assert_eq!(
            row.get::<Option<String>, _>("author").as_deref(),
            Some("Takehiko Inoue")
        );
        assert_eq!(
            row.get::<Option<String>, _>("summary").as_deref(),
            Some("Miyamoto Musashi")
        );
    }
}
