//! Direct SQLite fixture surgery for the two-phase real-server E2E.
//!
//! The scanner derives `works.id` from UUIDv7, so the only way to expose the
//! T4.3 shell's contract ids (`w0001`, `w0002`, …, hardcoded in
//! `web/tests/e2e-phases.mjs`) in a *real* catalog is to pre-create those rows
//! with a stale stat fingerprint: the first scan then re-extracts the real
//! files and keeps the pinned id because `existing_ids` maps canonical
//! `fs_path → id`. The same module resets the auth tables between the API phase
//! and the browser phase (the shell E2E starts at the one-time `/setup` card)
//! and injects the account state (progress + collection + history) the shell
//! asserts on once its fresh admin account exists.

#![allow(dead_code, reason = "shared E2E harness helpers")]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

use super::server::AliasWork;

/// What the injector wrote for the browser account.
pub struct Injected {
    pub account_id: String,
    pub progress_rows: u64,
    pub collection_items: u64,
}

/// Blocking handle to `library.db` with one dedicated connection.
pub struct DirectDb {
    runtime: tokio::runtime::Runtime,
    pool: SqlitePool,
}

impl Drop for DirectDb {
    fn drop(&mut self) {
        // Close the pool while the runtime still exists; letting the pool field
        // drop after the runtime would panic on a closed reactor.
        self.runtime.block_on(self.pool.close());
    }
}

impl DirectDb {
    pub fn open(path: &Path) -> Self {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build direct-db runtime");
        let pool = runtime.block_on(async {
            let options = SqliteConnectOptions::new()
                .filename(path)
                .foreign_keys(true)
                .busy_timeout(Duration::from_secs(10));
            SqlitePoolOptions::new()
                .max_connections(1)
                .connect_with(options)
                .await
                .unwrap_or_else(|error| panic!("open {} directly: {error}", path.display()))
        });
        Self { runtime, pool }
    }

    /// Inserts the pinned catalog rows before the first scan (stale stat gate).
    pub fn seed_alias_works(&self, aliases: &[AliasWork]) {
        for alias in aliases {
            let canonical = std::fs::canonicalize(&alias.path)
                .unwrap_or_else(|error| panic!("canonicalize {}: {error}", alias.path.display()));
            let fs_path = canonical.to_string_lossy().into_owned();
            let sort_title = alias.title.to_lowercase();
            self.runtime.block_on(async {
                sqlx::query(
                    "INSERT INTO works (id, library_id, media_type, format, render_pipeline, \
                         title, sort_title, fs_path, fs_inode, fs_size, fs_mtime_ns, added_at, \
                         updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, 1, 1, 0, 0)",
                )
                .bind(alias.id)
                .bind(alias.library_id)
                .bind(alias.media_type)
                .bind(alias.format)
                .bind(alias.render_pipeline)
                .bind(alias.title)
                .bind(&sort_title)
                .bind(&fs_path)
                .execute(&self.pool)
                .await
                .unwrap_or_else(|error| panic!("seed alias {}: {error}", alias.id))
            });
        }
    }

    /// Deletes the API-only root; `works`/`series` cascade through the FK.
    pub fn delete_library(&self, id: &str) {
        self.runtime.block_on(async {
            sqlx::query("DELETE FROM works WHERE library_id = ?1")
                .bind(id)
                .execute(&self.pool)
                .await
                .expect("delete extra works");
            sqlx::query("DELETE FROM series WHERE library_id = ?1")
                .bind(id)
                .execute(&self.pool)
                .await
                .expect("delete extra series");
            sqlx::query("DELETE FROM library_roots WHERE id = ?1")
                .bind(id)
                .execute(&self.pool)
                .await
                .expect("delete extra root");
            // FTS is a standalone table; stale rows are harmless but noisy.
            sqlx::query("DELETE FROM work_search WHERE library_id = ?1")
                .bind(id)
                .execute(&self.pool)
                .await
                .expect("delete extra FTS rows");
        });
    }

    /// Empties every account-scoped table so `/setup` is open again.
    pub fn reset_accounts(&self) {
        self.runtime.block_on(async {
            let accounts: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM accounts")
                .fetch_one(&self.pool)
                .await
                .expect("count accounts before reset");
            for table in [
                "DELETE FROM read_history",
                "DELETE FROM bookmarks",
                "DELETE FROM collection_items",
                "DELETE FROM collections",
                "DELETE FROM reading_progress",
                "DELETE FROM account_library_access",
                "DELETE FROM sessions",
            ] {
                sqlx::query(table)
                    .execute(&self.pool)
                    .await
                    .unwrap_or_else(|error| panic!("reset accounts: {error}"));
            }
            sqlx::query("DELETE FROM accounts")
                .execute(&self.pool)
                .await
                .expect("reset accounts");
            println!("phase-b: reset auth tables (removed {accounts} account rows)");
        });
    }

    /// Number of catalogued works (used as a phase-transition invariant).
    pub fn work_count(&self) -> i64 {
        self.runtime.block_on(async {
            sqlx::query_scalar("SELECT COUNT(*) FROM works")
                .fetch_one(&self.pool)
                .await
                .expect("count works")
        })
    }

    fn first_account(&self) -> Option<String> {
        self.runtime.block_on(async {
            sqlx::query_scalar::<_, String>("SELECT id FROM accounts LIMIT 1")
                .fetch_optional(&self.pool)
                .await
                .expect("poll accounts")
        })
    }

    /// Injects the reader-visible state the T4.3 shell asserts on.
    fn inject_account_state(&self, account: &str, collection_id: &str) -> Injected {
        let now = i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_millis()),
        )
        .unwrap_or(i64::MAX);
        self.runtime.block_on(async {
            // v2: `total_pct` is server-computed in the real handler, but this
            // injector writes the table directly, so seed the honest whole-work
            // value too (text: weighted by the first chapter's word count;
            // pages: pct is already whole-work).
            let progress = sqlx::query(
                "INSERT INTO reading_progress (account_id, work_id, chapter_idx, page_idx, \
                 block_idx, char_offset, pct, total_pct, completed, updated_at) \
                 SELECT ?1, w.id, 1, 0, 0, 0, 0.2, \
                   CASE \
                     WHEN w.render_pipeline = 'pages' THEN 0.2 \
                     WHEN (SELECT COALESCE(SUM(c.word_count), 0) FROM chapters c \
                           WHERE c.work_id = w.id AND c.word_count > 0) > 0 \
                     THEN MIN(MAX(0.2 * (SELECT COALESCE(MAX(c.word_count), 0) FROM chapters c \
                           WHERE c.work_id = w.id AND c.idx = 1 AND c.word_count > 0) / \
                         (SELECT SUM(c.word_count) FROM chapters c \
                           WHERE c.work_id = w.id AND c.word_count > 0), 0.0), 1.0) \
                     ELSE 0.2 \
                   END, \
                   0, ?2 FROM works w",
            )
            .bind(account)
            .bind(now)
            .execute(&self.pool)
            .await
            .expect("inject reading progress");
            let progress_rows = progress.rows_affected();

            sqlx::query(
                "INSERT INTO collections (id, account_id, name, description, created_at, \
                 updated_at) VALUES (?1, ?2, 'Cosy favourites', 'Rainy-day re-reads.', ?3, ?3)",
            )
            .bind(collection_id)
            .bind(account)
            .bind(now)
            .execute(&self.pool)
            .await
            .expect("inject collection");

            let mut collection_items = 0_u64;
            for (position, work) in ["w0001", "w0002", "w0005"].into_iter().enumerate() {
                let result = sqlx::query(
                    "INSERT INTO collection_items (collection_id, work_id, position, added_at) \
                     VALUES (?1, ?2, ?3, ?4)",
                )
                .bind(collection_id)
                .bind(work)
                .bind(i64::try_from(position).unwrap_or(0))
                .bind(now)
                .execute(&self.pool)
                .await
                .expect("inject collection item");
                collection_items += result.rows_affected();
            }

            for work in ["w0002", "w0005"] {
                sqlx::query(
                    "INSERT INTO read_history (account_id, work_id, chapter_idx, opened_at) \
                     VALUES (?1, ?2, 1, ?3)",
                )
                .bind(account)
                .bind(work)
                .bind(now)
                .execute(&self.pool)
                .await
                .expect("inject read history");
            }
            Injected {
                account_id: account.to_owned(),
                progress_rows,
                collection_items,
            }
        })
    }
}

/// Polls for the shell E2E's freshly created admin and injects its state.
///
/// `done` is set by the test once the browser run finished; if the shell never
/// reaches `/setup` (early failure) the poller exits without injecting instead
/// of stalling the suite.
pub fn spawn_state_injector(
    library_db: PathBuf,
    done: Arc<AtomicBool>,
    timeout: Duration,
) -> thread::JoinHandle<Result<Option<Injected>, String>> {
    thread::spawn(move || {
        let db = DirectDb::open(&library_db);
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(account) = db.first_account() {
                let injected = db.inject_account_state(&account, "col-favourites");
                return Ok(Some(injected));
            }
            if done.load(Ordering::Relaxed) {
                return Ok(None);
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "the browser E2E never created an admin account within {timeout:?}"
                ));
            }
            thread::sleep(Duration::from_millis(20));
        }
    })
}
