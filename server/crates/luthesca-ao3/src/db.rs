//! SQLite database wrappers (`ao3.db` and shareable `ao3_known_tags.db`)
//! with WAL mode, migrations, and FTS5 sync.

use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use rand::Rng;
use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};

use crate::consts::KNOWN_TAGS_DB_FILENAME;
use crate::error::{Ao3Error, Result};

/// Returns the default sibling path `<dir>/ao3_known_tags.db` next to `ao3.db`.
#[must_use]
pub fn default_known_tags_db_path(ao3_db_path: &Path) -> PathBuf {
    ao3_db_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .join(KNOWN_TAGS_DB_FILENAME)
}

async fn open_wal_pool(path: &Path, label: &str) -> Result<SqlitePool> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        let parent_buf = parent.to_path_buf();
        let label_owned = label.to_owned();
        tokio::task::spawn_blocking(move || std::fs::create_dir_all(&parent_buf))
            .await
            .map_err(|e| Ao3Error::Io(format!("join create {label_owned} dir: {e}")))?
            .map_err(|e| Ao3Error::Io(format!("create {label} dir: {e}")))?;
    }
    let url = format!("sqlite://{}", path.display());
    let opts = SqliteConnectOptions::from_str(&url)
        .map_err(|e| Ao3Error::Db(format!("sqlite url ({label}): {e}")))?
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .foreign_keys(true)
        .busy_timeout(std::time::Duration::from_millis(5_000))
        .pragma("wal_autocheckpoint", "0");

    SqlitePoolOptions::new()
        .max_connections(8)
        .connect_with(opts)
        .await
        .map_err(|e| Ao3Error::Db(format!("open {label}: {e}")))
}

#[cfg(test)]
async fn open_memory_pool(label: &str) -> Result<SqlitePool> {
    let opts = SqliteConnectOptions::from_str("sqlite::memory:")
        .map_err(|e| Ao3Error::Db(format!("sqlite memory url ({label}): {e}")))?
        .foreign_keys(true);
    SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(opts)
        .await
        .map_err(|e| Ao3Error::Db(format!("open memory {label}: {e}")))
}

/// Private (`0o700`) temporary directory holding a single temporary SQLite file.
///
/// Cleanup should be performed asynchronously via [`Self::cleanup`] on the
/// blocking pool; `Drop` serves as a cancellation fallback so temp files never
/// leak even if a future is dropped mid-flight.
pub(crate) struct TempSqliteFile {
    dir: PathBuf,
    path: PathBuf,
    cleaned: bool,
}

impl TempSqliteFile {
    /// Creates a new `0o700` private temp directory and returns a target path
    /// inside it (without creating the file yet, as required by `VACUUM INTO`).
    pub(crate) async fn create_private_dir(prefix: &str) -> Result<Self> {
        let token: u64 = rand::rng().random();
        let pid = std::process::id();
        let dir = std::env::temp_dir().join(format!("luthesca-{prefix}-{pid}-{token:016x}"));
        let dir_for_create = dir.clone();
        tokio::task::spawn_blocking(move || {
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&dir_for_create)
        })
        .await
        .map_err(|e| Ao3Error::Io(format!("join create temp dir: {e}")))?
        .map_err(|e| Ao3Error::Io(format!("create private temp dir: {e}")))?;
        let path = dir.join("snapshot.db");
        Ok(Self {
            dir,
            path,
            cleaned: false,
        })
    }

    /// Creates a private `0o700` temp directory and writes `bytes` with `0o600`
    /// permissions on the blocking pool.
    pub(crate) async fn write_private(prefix: &str, bytes: Vec<u8>) -> Result<Self> {
        let guard = Self::create_private_dir(prefix).await?;
        let write_path = guard.path.clone();
        tokio::task::spawn_blocking(move || {
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&write_path)?;
            std::io::Write::write_all(&mut file, &bytes)
        })
        .await
        .map_err(|e| Ao3Error::Io(format!("join write temp db: {e}")))?
        .map_err(|e| Ao3Error::Io(format!("write temp db: {e}")))?;
        Ok(guard)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Removes the temporary directory on the blocking pool without stalling Tokio.
    pub(crate) async fn cleanup(mut self) {
        self.cleaned = true;
        let dir = self.dir.clone();
        let _ = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(&dir)).await;
    }
}

impl Drop for TempSqliteFile {
    fn drop(&mut self) {
        if !self.cleaned {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

/// SQLite WAL checkpoint modes exposed for `luthesca-server`'s `FsyncBatcher`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckpointMode {
    Passive,
    Full,
    Restart,
    Truncate,
}

impl CheckpointMode {
    fn pragma_sql(self) -> &'static str {
        match self {
            Self::Passive => "PRAGMA wal_checkpoint(PASSIVE)",
            Self::Full => "PRAGMA wal_checkpoint(FULL)",
            Self::Restart => "PRAGMA wal_checkpoint(RESTART)",
            Self::Truncate => "PRAGMA wal_checkpoint(TRUNCATE)",
        }
    }
}

/// Handle to the AO3 SQLite database (`ao3.db`).
#[derive(Clone)]
pub struct Ao3Db {
    pool: SqlitePool,
}

impl Ao3Db {
    /// Opens `path` (creating it if needed) in WAL mode with `synchronous=NORMAL`,
    /// `wal_autocheckpoint=0`, `foreign_keys=ON`, `busy_timeout=5000`, and runs
    /// embedded migrations.
    pub async fn open(path: &Path) -> Result<Self> {
        let pool = open_wal_pool(path, "ao3.db").await?;
        sqlx::migrate!("./migrations")
            .run(&pool)
            .await
            .map_err(|e| Ao3Error::Db(format!("migrate ao3.db: {e}")))?;
        Ok(Self { pool })
    }

    /// Opens an in-memory SQLite database for unit tests.
    #[cfg(test)]
    pub async fn open_in_memory() -> Result<Self> {
        let pool = open_memory_pool("ao3.db").await?;
        sqlx::migrate!("./migrations")
            .run(&pool)
            .await
            .map_err(|e| Ao3Error::Db(format!("migrate memory db: {e}")))?;
        Ok(Self { pool })
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Runs `PRAGMA wal_checkpoint(<mode>)` and returns `(busy, log_frames, checkpointed)`.
    pub async fn checkpoint(&self, mode: CheckpointMode) -> Result<(i64, i64, i64)> {
        let row: (i64, i64, i64) = sqlx::query_as(mode.pragma_sql())
            .fetch_one(&self.pool)
            .await
            .map_err(|e| Ao3Error::Db(format!("wal_checkpoint: {e}")))?;
        Ok(row)
    }

    /// Updates the FTS5 index row for `work_id`.
    #[allow(
        clippy::too_many_arguments,
        reason = "FTS5 row fields map 1:1 to columns"
    )]
    pub async fn sync_work_fts(
        &self,
        work_id: &str,
        title: &str,
        authors: &str,
        summary_text: &str,
        fandoms: &str,
        relationships: &str,
        characters: &str,
        additional_tags: &str,
    ) -> Result<()> {
        sqlx::query("DELETE FROM ao3_works_fts WHERE work_id = ?")
            .bind(work_id)
            .execute(&self.pool)
            .await
            .map_err(|e| Ao3Error::Db(format!("fts delete: {e}")))?;

        sqlx::query(
            "INSERT INTO ao3_works_fts \
             (work_id, title, authors, summary_text, fandoms, relationships, characters, additional_tags) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(work_id)
        .bind(title)
        .bind(authors)
        .bind(summary_text)
        .bind(fandoms)
        .bind(relationships)
        .bind(characters)
        .bind(additional_tags)
        .execute(&self.pool)
        .await
        .map_err(|e| Ao3Error::Db(format!("fts insert: {e}")))?;
        Ok(())
    }

    /// Searches `ao3_works_fts` and returns matching `work_id`s ordered by BM25 rank.
    pub async fn search_fts(&self, query: &str, limit: i64) -> Result<Vec<String>> {
        let fts_query = sanitize_fts_query(query);
        if fts_query.is_empty() {
            return Ok(Vec::new());
        }
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT work_id FROM ao3_works_fts WHERE ao3_works_fts MATCH ? ORDER BY bm25(ao3_works_fts) LIMIT ?",
        )
        .bind(&fts_query)
        .bind(limit.clamp(1, 200))
        .fetch_all(&self.pool)
        .await
        .map_err(|e| Ao3Error::Db(format!("fts search: {e}")))?;
        Ok(rows.into_iter().map(|(id,)| id).collect())
    }
}

/// Handle to the standalone, shareable AO3 Known Tags database (`ao3_known_tags.db`).
///
/// Contains exclusively public valid AO3 tags and FTS5 index data—never user
/// sessions, credentials, reading progress, or restricted works—so servers and
/// operators can safely share or swap the `.db` file directly.
#[derive(Clone)]
pub struct KnownTagsDb {
    pool: SqlitePool,
}

impl KnownTagsDb {
    /// Opens `path` (creating it if needed) in WAL mode and runs embedded
    /// known-tags migrations.
    pub async fn open(path: &Path) -> Result<Self> {
        let pool = open_wal_pool(path, KNOWN_TAGS_DB_FILENAME).await?;
        sqlx::migrate!("./migrations_known_tags")
            .run(&pool)
            .await
            .map_err(|e| Ao3Error::Db(format!("migrate {KNOWN_TAGS_DB_FILENAME}: {e}")))?;
        Ok(Self { pool })
    }

    /// Opens an in-memory known-tags SQLite database for unit tests.
    #[cfg(test)]
    pub async fn open_in_memory() -> Result<Self> {
        let pool = open_memory_pool(KNOWN_TAGS_DB_FILENAME).await?;
        sqlx::migrate!("./migrations_known_tags")
            .run(&pool)
            .await
            .map_err(|e| Ao3Error::Db(format!("migrate memory {KNOWN_TAGS_DB_FILENAME}: {e}")))?;
        Ok(Self { pool })
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Runs `PRAGMA wal_checkpoint(<mode>)` and returns `(busy, log_frames, checkpointed)`.
    pub async fn checkpoint(&self, mode: CheckpointMode) -> Result<(i64, i64, i64)> {
        let row: (i64, i64, i64) = sqlx::query_as(mode.pragma_sql())
            .fetch_one(&self.pool)
            .await
            .map_err(|e| Ao3Error::Db(format!("known_tags wal_checkpoint: {e}")))?;
        Ok(row)
    }

    /// Creates a compacted, self-contained SQLite snapshot (`VACUUM INTO`)
    /// inside a `0o700` private temporary directory, ready to download or share
    /// with another Luthesca instance.
    pub async fn export_snapshot_bytes(&self) -> Result<Vec<u8>> {
        let tmp = TempSqliteFile::create_private_dir("known-tags-export").await?;
        let dest = tmp.path().to_string_lossy().into_owned();
        sqlx::query("VACUUM INTO ?")
            .bind(&dest)
            .execute(&self.pool)
            .await
            .map_err(|e| Ao3Error::Db(format!("vacuum into known tags snapshot: {e}")))?;
        let read_path = tmp.path().to_path_buf();
        let bytes = tokio::task::spawn_blocking(move || std::fs::read(&read_path))
            .await
            .map_err(|e| Ao3Error::Io(format!("join read known tags snapshot: {e}")))?
            .map_err(|e| Ao3Error::Io(format!("read known tags snapshot: {e}")))?;
        tmp.cleanup().await;
        Ok(bytes)
    }
}

/// Quotes each whitespace-separated token for safe FTS5 prefix matching so user
/// punctuation cannot trigger SQLite FTS5 syntax errors.
pub fn sanitize_fts_query(raw: &str) -> String {
    raw.split_whitespace()
        .filter_map(|token| {
            let cleaned: String = token
                .chars()
                .filter(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '-' | '\''))
                .collect();
            if cleaned.is_empty() {
                None
            } else {
                Some(format!("\"{cleaned}\"*"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn migrations_and_fts5_search_work() {
        let db = Ao3Db::open_in_memory().await.unwrap();
        db.sync_work_fts(
            "1001",
            "The Clockwork Ferry",
            "Alice",
            "A journey across a brass river.",
            "Original Work",
            "A/B",
            "Alice, Bob",
            "Steampunk, Fluff",
        )
        .await
        .unwrap();
        db.sync_work_fts(
            "1002",
            "Starlight Harbor",
            "Carol",
            "Quiet night at the docks.",
            "Sci-Fi",
            "",
            "Carol",
            "Angst",
        )
        .await
        .unwrap();

        let hits = db.search_fts("clockwork steampunk", 10).await.unwrap();
        assert_eq!(hits, vec!["1001".to_string()]);

        let hits = db.search_fts("harbor", 10).await.unwrap();
        assert_eq!(hits, vec!["1002".to_string()]);

        // Punctuation/operators do not break FTS5 syntax.
        let hits = db.search_fts("OR NOT \"\" ((()))", 10).await.unwrap();
        assert!(hits.is_empty());
    }

    #[tokio::test]
    async fn file_db_opens_in_wal_and_checkpoints() {
        let dir = tempfile::tempdir().unwrap();
        let db = Ao3Db::open(&dir.path().join("ao3.db")).await.unwrap();
        let (busy, _log, _chk) = db.checkpoint(CheckpointMode::Passive).await.unwrap();
        assert_eq!(busy, 0);
    }
}
