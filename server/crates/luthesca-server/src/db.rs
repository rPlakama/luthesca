//! Dual SQLite storage engine: schemas, pool topology and Musika PRAGMAs (T1.1).
//!
//! Luthesca keeps two physical SQLite files and opens five logical pools over
//! them (InitialIMPL.md §A.1.3):
//!
//! | pool | file | connections | idle | durability | role |
//! |------|------|-------------|------|------------|------|
//! | [`Databases::library_read`] | `library.db` | 1..=4 | 60 s | `NORMAL` | HTTP read queries |
//! | [`Databases::library_write`] | `library.db` | 1 | none | `NORMAL`* | serialized instant WAL writes |
//! | [`Databases::scan_write`] | `library.db` | 1 | none | `NORMAL`* | `SCHED_IDLE`-demoted bulk scan reconciliation |
//! | [`Databases::search`] | `library.db` | lazy 0..=1 | 60 s | `NORMAL` | isolated FTS5 queries |
//! | [`Databases::media`] | `media.db` | 1..=2 | 60 s | `NORMAL` | covers, palettes, archive indexes |
//!
//! *`NORMAL` unless the caller selects [`Durability::PerCommit`] for the
//! `library.db` pools when `write_batch` batching is disabled.
//!
//! Every connection shares the Musika "cheat sheet" PRAGMA set: `WAL`,
//! `synchronous=NORMAL`, `wal_autocheckpoint=0` (the `FsyncBatcher` from T1.2
//! owns every disk sync), a 256 MiB `mmap` window, a 2 MiB per-connection page
//! cache, memory-backed temporaries and a bounded `PRAGMA optimize` on close.
//!
//! A `scan_write` connection only ever points at one physical file, so scan
//! reconciliation writes `library.db` rows through that pool and `media.db`
//! rows (archive offsets, page dimensions) through [`Databases::media`].
//!
//! Background work (page-cache warming, the bulk-scan writer) is demoted to
//! `SCHED_IDLE` + `IOPRIO_CLASS_IDLE` through the T0.3 [`crate::linux`]
//! primitives so it can never starve interactive HTTP reads.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context, Result};
use sqlx::sqlite::{
    SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions, SqliteSynchronous,
};

mod errors;
pub use errors::is_unique_violation;

/// Works rows per multi-row `INSERT` (`QueryBuilder::push_values`), keeping the
/// SQLite VM's per-statement parse/compile cost amortised.
pub const INSERT_BATCH: usize = 32;

/// Bind parameters per `IN (...)` chunk: far below SQLite's 32_766-parameter
/// limit, while small enough that a huge id list never builds one giant SQL
/// string.
pub const IN_BATCH: usize = 500;

/// `library.db` file name inside the configured data directory.
pub const LIBRARY_DB_FILE: &str = "library.db";

/// `media.db` file name inside the configured data directory.
pub const MEDIA_DB_FILE: &str = "media.db";

/// Kernel-level busy backoff shared by every connection, covering the case
/// where `scan_write` briefly overlaps `library_write`.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// Reap burst connections created by parallel page loads after a minute.
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);

/// Short, distinctive `comm` prefix for the demoted `scan_write` worker (the
/// kernel truncates `comm` to 15 bytes, so the probe prefix must fit).
const SCAN_WORKER_THREAD_PREFIX: &str = "luthesca-scan";

/// Commit durability selected from the `write_batch` configuration.
///
/// The default [`Durability::Batched`] is the zero-`fsync`-per-commit mode:
/// commits only append to the WAL and the T1.2 `FsyncBatcher` performs all
/// physical `fsync()` work on its 20 s cadence. [`Durability::PerCommit`]
/// restores `synchronous=FULL` for deployments that disable batching
/// (`write_batch.fsync_interval_secs == 0` or `write_batch.enabled == false`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Durability {
    /// `synchronous=NORMAL`: fast WAL commits, external checkpoint owns fsync.
    #[default]
    Batched,
    /// `synchronous=FULL`: every commit fsyncs (batching disabled).
    PerCommit,
}

impl Durability {
    fn synchronous(self) -> SqliteSynchronous {
        match self {
            Self::Batched => SqliteSynchronous::Normal,
            Self::PerCommit => SqliteSynchronous::Full,
        }
    }
}

/// The two physical SQLite files owned by the server.
///
/// [`DbPaths::under`] derives the blueprint's default layout
/// (`<data_dir>/library.db`, `<data_dir>/media.db`); the `database.library_db`
/// and `database.media_db` config keys can supply explicit paths instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbPaths {
    /// Path to `library.db` (catalog, accounts, progress, FTS5).
    pub library: PathBuf,
    /// Path to `media.db` (covers, palettes, archive entry indexes).
    pub media: PathBuf,
}

impl DbPaths {
    /// Places both databases directly under `data_dir`.
    pub fn under(data_dir: impl AsRef<Path>) -> Self {
        let data_dir = data_dir.as_ref();
        Self {
            library: data_dir.join(LIBRARY_DB_FILE),
            media: data_dir.join(MEDIA_DB_FILE),
        }
    }

    fn ensure_parent_dirs(&self) -> Result<()> {
        for path in [&self.library, &self.media] {
            if let Some(parent) = path.parent()
                && !parent.as_os_str().is_empty()
            {
                std::fs::create_dir_all(parent).with_context(|| {
                    format!("failed to create database directory {}", parent.display())
                })?;
            }
        }
        Ok(())
    }
}

/// Owns every SQLite pool plus the shared `AtomicU64` write epoch.
///
/// The struct is cheap to clone (pools and the epoch counter are reference
/// counted), so the `FsyncBatcher` from T1.2 can hold its own handle without
/// taking ownership of the pools the HTTP layer keeps serving from.
#[derive(Debug, Clone)]
pub struct Databases {
    /// Read-only HTTP traffic; seeing a new commit is instant through the WAL.
    pub library_read: SqlitePool,
    /// The single serialized writer for interactive mutations.
    pub library_write: SqlitePool,
    /// Single bulk-reconciliation writer, `SCHED_IDLE` + `IOPRIO_CLASS_IDLE`.
    pub scan_write: SqlitePool,
    /// Lazy pool isolated from writers and normal readers for FTS5 queries.
    pub search: SqlitePool,
    /// Covers, color seeds/palettes and archive entry metadata.
    pub media: SqlitePool,
    write_epoch: Arc<AtomicU64>,
    paths: DbPaths,
}

impl Databases {
    /// Opens both databases with the default [`Durability::Batched`] mode and
    /// applies all pending migrations through the single-writer pools.
    pub async fn open(paths: DbPaths) -> Result<Self> {
        Self::open_with_durability(paths, Durability::Batched).await
    }

    /// Opens both databases and runs the migration runners (embedded from
    /// `migrations_library/` and `migrations_media/` at compile time).
    ///
    /// `durability` selects the `synchronous` mode of the three `library.db`
    /// pools; `media.db` and the FTS5 pool always stay `NORMAL`.
    pub async fn open_with_durability(paths: DbPaths, durability: Durability) -> Result<Self> {
        let started = std::time::Instant::now();
        paths.ensure_parent_dirs()?;

        // The writer exists first and applies the schema before any reader or
        // scanner pool can observe a half-migrated file.
        let library_write = open_pool(&paths.library, PoolPolicy::LibraryWrite, durability)
            .await
            .context("failed to open the library_write pool")?;
        run_library_migrations(&library_write).await?;

        let media = open_pool(&paths.media, PoolPolicy::Media, Durability::Batched)
            .await
            .context("failed to open the media pool")?;
        run_media_migrations(&media).await?;

        let library_read = open_pool(&paths.library, PoolPolicy::LibraryRead, durability)
            .await
            .context("failed to open the library_read pool")?;
        let scan_write = open_scan_pool(&paths.library, durability).await?;
        let search = open_lazy_pool(&paths.library, Durability::Batched);

        tracing::debug!(
            elapsed_us = started.elapsed().as_micros() as u64,
            library = %paths.library.display(),
            media = %paths.media.display(),
            "sqlite engine ready"
        );

        Ok(Self {
            library_read,
            library_write,
            scan_write,
            search,
            media,
            write_epoch: Arc::new(AtomicU64::new(0)),
            paths,
        })
    }

    /// Re-runs both embedded migration runners.
    ///
    /// SQLx records applied versions in `_sqlx_migrations`, so calling this on
    /// an up-to-date database is a verified no-op (and the proof used by the
    /// idempotency test).
    pub async fn migrate(&self) -> Result<()> {
        run_library_migrations(&self.library_write).await?;
        run_media_migrations(&self.media).await
    }

    /// Pre-faults `library.db`, `media.db` and any pending `-wal` files into
    /// the Linux page cache.
    ///
    /// The prefetch runs on a detached blocking task: startup never waits for
    /// it, and every failure is logged rather than propagated, because a cold
    /// page cache only costs latency.
    pub async fn warm_startup(&self) {
        let paths = self.paths.clone();
        // Dropping the `JoinHandle` detaches the task instead of cancelling it.
        drop(tokio::task::spawn_blocking(move || warm_databases(&paths)));
    }

    /// Closes every pool in the T1.2 shutdown order (`search`, `media`,
    /// `scan_write`, `library_read`, `library_write`).
    ///
    /// `optimize_on_close` runs a bounded `PRAGMA optimize` per connection; the
    /// caller is responsible for the final WAL checkpoint beforehand.
    pub async fn close(&self) {
        self.search.close().await;
        self.media.close().await;
        self.scan_write.close().await;
        self.library_read.close().await;
        self.library_write.close().await;
    }

    /// Current value of the write epoch: every successful write transaction
    /// bumps it so the `FsyncBatcher` can skip idle checkpoints entirely.
    pub fn write_epoch(&self) -> u64 {
        self.write_epoch.load(Ordering::SeqCst)
    }

    /// Marks one committed mutation and returns the new epoch value.
    pub fn bump_write_epoch(&self) -> u64 {
        self.write_epoch.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Shares the epoch counter with the `FsyncBatcher`.
    pub fn write_epoch_handle(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.write_epoch)
    }

    /// Paths of the two physical database files.
    pub fn paths(&self) -> &DbPaths {
        &self.paths
    }
}

/// Pool policy: connection limits and lifetime from the §A.1.3 topology table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PoolPolicy {
    LibraryRead,
    LibraryWrite,
    ScanWrite,
    Media,
}

impl PoolPolicy {
    fn max_connections(self) -> u32 {
        match self {
            Self::LibraryRead => 4,
            Self::LibraryWrite | Self::ScanWrite => 1,
            Self::Media => 2,
        }
    }

    /// `None` opts out of idle reaping for the long-lived writer workers.
    fn idle_timeout(self) -> Option<Duration> {
        match self {
            Self::LibraryRead | Self::Media => Some(IDLE_TIMEOUT),
            Self::LibraryWrite | Self::ScanWrite => None,
        }
    }

    /// The single-writer workers must never be recycled: replacing the
    /// demoted scan worker with a fresh normal-priority one would undo the
    /// `SCHED_IDLE` demotion mid-scan.
    fn pins_worker_lifetime(self) -> bool {
        matches!(self, Self::LibraryWrite | Self::ScanWrite)
    }
}

fn connect_options(path: &Path, durability: Durability) -> SqliteConnectOptions {
    SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(durability.synchronous())
        .busy_timeout(BUSY_TIMEOUT)
        .foreign_keys(true)
        // `wal_autocheckpoint = 0` removes SQLite's random 1000-page
        // checkpoint stalls; the T1.2 FsyncBatcher owns all disk syncs.
        .pragma("wal_autocheckpoint", "0")
        // 2 MiB page cache per connection while the shared 256 MiB mmap
        // window still maps hot pages without `read(2)` copies.
        .pragma("cache_size", "-2048")
        .pragma("mmap_size", "268435456")
        .pragma("temp_store", "MEMORY")
        .pragma("journal_size_limit", "16777216")
        .statement_cache_capacity(96)
        .optimize_on_close(true, 400)
}

async fn open_pool(path: &Path, policy: PoolPolicy, durability: Durability) -> Result<SqlitePool> {
    let mut options = connect_options(path, durability);
    if policy == PoolPolicy::ScanWrite {
        // Distinguishable `comm` so the demotion probe below only ever touches
        // this pool's worker.
        options = options.thread_name(|id| format!("{SCAN_WORKER_THREAD_PREFIX}-{id}"));
    }

    let mut builder = SqlitePoolOptions::new()
        .max_connections(policy.max_connections())
        .min_connections(1)
        .idle_timeout(policy.idle_timeout());
    if policy.pins_worker_lifetime() {
        builder = builder.max_lifetime(None);
    }

    builder
        .connect_with(options)
        .await
        .with_context(|| format!("failed to open SQLite pool at {}", path.display()))
}

/// A pool that opens its single connection on first use (FTS5 fallback).
fn open_lazy_pool(path: &Path, durability: Durability) -> SqlitePool {
    SqlitePoolOptions::new()
        .max_connections(1)
        .min_connections(0)
        .idle_timeout(Some(IDLE_TIMEOUT))
        .connect_lazy_with(connect_options(path, durability))
}

/// Opens the bulk-scan writer and demotes its SQLite worker off the hot path.
async fn open_scan_pool(path: &Path, durability: Durability) -> Result<SqlitePool> {
    // Snapshot before opening: only workers born from this pool are demoted.
    let before = task_ids();
    let pool = open_pool(path, PoolPolicy::ScanWrite, durability)
        .await
        .context("failed to open the scan_write pool")?;
    // `min_connections(1)` normally establishes the worker eagerly; acquire
    // once anyway so the `/proc` probe below cannot race connection setup.
    let warmed = pool
        .acquire()
        .await
        .context("failed to warm the scan_write worker")?;
    drop(warmed);
    demote_new_sqlite_workers(&before);
    Ok(pool)
}

async fn run_library_migrations(pool: &SqlitePool) -> Result<()> {
    sqlx::migrate!("../../migrations_library")
        .run(pool)
        .await
        .context("library.db migrations failed")
}

async fn run_media_migrations(pool: &SqlitePool) -> Result<()> {
    sqlx::migrate!("../../migrations_media")
        .run(pool)
        .await
        .context("media.db migrations failed")
}

// ---------------------------------------------------------------------------
// Page-cache warming
// ---------------------------------------------------------------------------

/// Pre-faults both database files and their `-wal` siblings.
fn warm_databases(paths: &DbPaths) {
    crate::linux::demote_current();
    for database in [&paths.library, &paths.media] {
        for target in [database.clone(), wal_path(database)] {
            if let Err(err) = crate::linux::prefetch_file(&target) {
                // A `-wal` only exists while writes are pending; its absence
                // is the normal case, not a warm-up failure.
                if err.kind() != std::io::ErrorKind::NotFound {
                    tracing::debug!(
                        path = %target.display(),
                        error = %err,
                        "sqlite warm-up prefetch failed"
                    );
                }
            }
        }
    }
}

fn wal_path(path: &Path) -> PathBuf {
    let mut raw = path.as_os_str().to_os_string();
    raw.push("-wal");
    PathBuf::from(raw)
}

// ---------------------------------------------------------------------------
// SCHED_IDLE / IOPRIO_CLASS_IDLE demotion
// ---------------------------------------------------------------------------

/// Snapshots the process' current task ids from `/proc/self/task`.
fn task_ids() -> HashSet<u32> {
    let Ok(entries) = std::fs::read_dir("/proc/self/task") else {
        return HashSet::new();
    };
    entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_string_lossy().parse::<u32>().ok())
        .collect()
}

/// Demotes every scan-writer SQLite worker created since `before`.
fn demote_new_sqlite_workers(before: &HashSet<u32>) {
    let Ok(entries) = std::fs::read_dir("/proc/self/task") else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(tid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        if before.contains(&tid) {
            continue;
        }
        let comm = std::fs::read_to_string(entry.path().join("comm")).unwrap_or_default();
        if !comm.starts_with(SCAN_WORKER_THREAD_PREFIX) {
            continue;
        }
        if !crate::linux::set_idle_priority(tid) {
            tracing::debug!(tid, "could not demote the scan_write SQLite worker");
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::error::ErrorKind;
    use tempfile::TempDir;

    async fn open_temp() -> (TempDir, Databases) {
        let dir = tempfile::tempdir().expect("create temp data dir");
        let db = Databases::open(DbPaths::under(dir.path()))
            .await
            .expect("open databases");
        (dir, db)
    }

    async fn pragma_i64(pool: &SqlitePool, pragma: &str) -> i64 {
        // The pragma names are test literals; nothing is user supplied.
        let statement = format!("PRAGMA {pragma}");
        let (value,): (i64,) = sqlx::query_as(sqlx::AssertSqlSafe(statement))
            .fetch_one(pool)
            .await
            .expect("PRAGMA must return one integer row");
        value
    }

    async fn pragma_text(pool: &SqlitePool, pragma: &str) -> String {
        let statement = format!("PRAGMA {pragma}");
        let (value,): (String,) = sqlx::query_as(sqlx::AssertSqlSafe(statement))
            .fetch_one(pool)
            .await
            .expect("PRAGMA must return one text row");
        value
    }

    async fn assert_i64(pool: &SqlitePool, statement: &'static str) -> i64 {
        let (value,): (i64,) = sqlx::query_as(statement)
            .fetch_one(pool)
            .await
            .expect("count query must return one row");
        value
    }

    fn assert_constraint(err: &sqlx::Error, expected: ErrorKind) {
        let database_error = err
            .as_database_error()
            .expect("constraint violation must surface as a database error");
        assert_eq!(database_error.kind(), expected, "unexpected error: {err:?}");
    }

    async fn seed_library_root(db: &Databases) {
        sqlx::query(
            "INSERT INTO library_roots (id, name, media_type, paths_json, created_at) \
             VALUES ('lib-1', 'Main', 'manga', '[]', 1)",
        )
        .execute(&db.library_write)
        .await
        .expect("insert library root");
    }

    async fn insert_work(
        db: &Databases,
        id: &str,
        format: &str,
        render_pipeline: &str,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO works (id, library_id, media_type, format, render_pipeline, title, \
             sort_title, fs_path, fs_inode, fs_size, fs_mtime_ns, added_at, updated_at) \
             VALUES (?1, 'lib-1', 'manga', ?2, ?3, ?1, ?1, ?4, 1, 1, 1, 1, 1)",
        )
        .bind(id)
        .bind(format)
        .bind(render_pipeline)
        .bind(format!("/library/{id}.bin"))
        .execute(&db.library_write)
        .await
        .map(|_| ())
    }

    #[tokio::test]
    async fn migrations_are_idempotent_across_reopens() {
        let dir = tempfile::tempdir().expect("create temp data dir");
        let paths = DbPaths::under(dir.path());

        let db = Databases::open(paths.clone()).await.expect("first open");
        db.migrate()
            .await
            .expect("re-running migrations is a no-op");
        db.migrate()
            .await
            .expect("re-running migrations is a no-op");
        db.close().await;

        let db = Databases::open(paths).await.expect("second open");
        assert_eq!(
            assert_i64(
                &db.library_write,
                "SELECT COUNT(*) FROM _sqlx_migrations WHERE version = 1",
            )
            .await,
            1,
            "the library migration must be recorded exactly once"
        );
        assert_eq!(
            assert_i64(
                &db.media,
                "SELECT COUNT(*) FROM _sqlx_migrations WHERE version = 1",
            )
            .await,
            1,
            "the media migration must be recorded exactly once"
        );
        assert_eq!(
            assert_i64(
                &db.library_read,
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'works'",
            )
            .await,
            1,
            "library DDL must be applied"
        );
        assert_eq!(
            assert_i64(
                &db.library_read,
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'work_search'",
            )
            .await,
            1,
            "the FTS5 virtual table must be applied"
        );
        assert_eq!(
            assert_i64(
                &db.library_read,
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'series_search'",
            )
            .await,
            1,
            "the series FTS5 virtual table must be applied"
        );
        assert_eq!(
            assert_i64(
                &db.media,
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'covers'",
            )
            .await,
            1,
            "media DDL must be applied"
        );
    }

    #[tokio::test]
    async fn work_search_fts5_is_queryable() {
        let (_dir, db) = open_temp().await;
        sqlx::query(
            "INSERT INTO work_search (work_id, library_id, media_type, title, author, \
             series_title, tags_text) VALUES ('w-1', 'lib-1', 'manga', 'Re:Zero', 'Tappei', \
             '', 'isekai')",
        )
        .execute(&db.library_write)
        .await
        .expect("insert FTS row");

        assert_eq!(
            assert_i64(
                &db.search,
                "SELECT COUNT(*) FROM work_search WHERE work_search MATCH 're*'",
            )
            .await,
            1,
            "the lazy search pool must answer FTS5 prefix queries"
        );
    }

    #[tokio::test]
    async fn foreign_keys_are_enforced_and_cascade() {
        let (_dir, db) = open_temp().await;
        sqlx::query(
            "INSERT INTO accounts (id, username, display_name, password_hash, created_at, \
             updated_at) VALUES ('acc-1', 'admin', 'Admin', 'hash', 1, 1)",
        )
        .execute(&db.library_write)
        .await
        .expect("insert account");
        sqlx::query(
            "INSERT INTO sessions (token_hash, account_id, csrf_secret_enc, created_at, \
             last_seen_at, expires_at) VALUES ('tok-1', 'acc-1', 'csrf', 1, 1, 2)",
        )
        .execute(&db.library_write)
        .await
        .expect("insert session for an existing account");

        let err = sqlx::query(
            "INSERT INTO sessions (token_hash, account_id, csrf_secret_enc, created_at, \
             last_seen_at, expires_at) VALUES ('tok-2', 'missing-account', 'csrf', 1, 1, 2)",
        )
        .execute(&db.library_write)
        .await
        .expect_err("a dangling account_id must violate the foreign key");
        assert_constraint(&err, ErrorKind::ForeignKeyViolation);

        sqlx::query("DELETE FROM accounts WHERE id = 'acc-1'")
            .execute(&db.library_write)
            .await
            .expect("delete account");
        assert_eq!(
            assert_i64(&db.library_read, "SELECT COUNT(*) FROM sessions").await,
            0,
            "ON DELETE CASCADE must remove the account's sessions"
        );
    }

    #[tokio::test]
    async fn works_format_check_rejects_unknown_formats() {
        let (_dir, db) = open_temp().await;
        seed_library_root(&db).await;

        insert_work(&db, "work-cbz", "cbz", "pages")
            .await
            .expect("cbz must be accepted");
        let err = insert_work(&db, "work-zip", "zip", "pages")
            .await
            .expect_err("an unknown format must violate the CHECK constraint");
        assert_constraint(&err, ErrorKind::CheckViolation);
    }

    #[tokio::test]
    async fn works_render_pipeline_check_rejects_unknown_pipelines() {
        let (_dir, db) = open_temp().await;
        seed_library_root(&db).await;

        insert_work(&db, "work-pages", "cbz", "pages")
            .await
            .expect("pages pipeline must be accepted");
        insert_work(&db, "work-text", "epub", "text")
            .await
            .expect("text pipeline must be accepted");
        let err = insert_work(&db, "work-bogus", "cbz", "image")
            .await
            .expect_err("an unknown render pipeline must violate the CHECK constraint");
        assert_constraint(&err, ErrorKind::CheckViolation);
    }

    #[tokio::test]
    async fn write_epoch_increments_and_is_shared() {
        let (_dir, db) = open_temp().await;
        assert_eq!(db.write_epoch(), 0, "the epoch starts at zero");
        assert_eq!(db.bump_write_epoch(), 1);
        assert_eq!(db.bump_write_epoch(), 2);
        assert_eq!(db.write_epoch(), 2);

        // The FsyncBatcher receives a handle; clones observe the same counter.
        let shared = db.write_epoch_handle();
        let clone = db.clone();
        clone.bump_write_epoch();
        assert_eq!(db.write_epoch(), 3);
        shared.fetch_add(1, Ordering::SeqCst);
        assert_eq!(db.write_epoch(), 4);
    }

    #[tokio::test]
    async fn musika_pragmas_are_applied_to_every_pool() {
        let (_dir, db) = open_temp().await;
        let pools = [
            ("library_read", &db.library_read),
            ("library_write", &db.library_write),
            ("scan_write", &db.scan_write),
            ("search", &db.search),
            ("media", &db.media),
        ];
        for (name, pool) in pools {
            assert_eq!(
                pragma_text(pool, "journal_mode").await,
                "wal",
                "{name}: journal_mode"
            );
            assert_eq!(
                pragma_i64(pool, "synchronous").await,
                1,
                "{name}: synchronous=NORMAL"
            );
            assert_eq!(
                pragma_i64(pool, "wal_autocheckpoint").await,
                0,
                "{name}: wal_autocheckpoint"
            );
            assert_eq!(
                pragma_i64(pool, "mmap_size").await,
                268_435_456,
                "{name}: mmap_size"
            );
            assert_eq!(
                pragma_i64(pool, "cache_size").await,
                -2048,
                "{name}: cache_size"
            );
            assert_eq!(
                pragma_i64(pool, "temp_store").await,
                2,
                "{name}: temp_store=MEMORY"
            );
            assert_eq!(
                pragma_i64(pool, "journal_size_limit").await,
                16_777_216,
                "{name}: journal_size_limit"
            );
            assert_eq!(
                pragma_i64(pool, "busy_timeout").await,
                5000,
                "{name}: busy_timeout"
            );
            assert_eq!(
                pragma_i64(pool, "foreign_keys").await,
                1,
                "{name}: foreign_keys"
            );
        }
    }

    #[tokio::test]
    async fn per_commit_durability_uses_full_synchronous() {
        let dir = tempfile::tempdir().expect("create temp data dir");
        let db = Databases::open_with_durability(DbPaths::under(dir.path()), Durability::PerCommit)
            .await
            .expect("open databases with per-commit durability");

        assert_eq!(
            pragma_i64(&db.library_write, "synchronous").await,
            2,
            "write_batch disabled: library.db must fsync on every commit"
        );
        assert_eq!(
            pragma_i64(&db.library_read, "synchronous").await,
            2,
            "write_batch disabled: library_read must fsync on every commit"
        );
        assert_eq!(
            pragma_i64(&db.scan_write, "synchronous").await,
            2,
            "write_batch disabled: scan_write must fsync on every commit"
        );
        assert_eq!(
            pragma_i64(&db.media, "synchronous").await,
            1,
            "media.db always stays WAL/NORMAL"
        );
    }
}
