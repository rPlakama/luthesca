use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CacheError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("lock poisoned")]
    LockPoisoned,
}

/// Cache partitioning scope: `(server_origin, account_fingerprint)`.
///
/// Both the HTTP JSON cache and the parsed-chapter cache are keyed by this scope so a
/// different account or server on the same device never observes another account's
/// cached content. `account_fingerprint` is a SHA-256 digest of the API key, never the
/// raw key itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheScope {
    pub server_origin: String,
    pub account_fingerprint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedHttpEntry {
    pub cache_key: String,
    pub category: String,
    pub body: String,
    pub etag: Option<String>,
    pub cached_at: i64,
    pub ttl_secs: i64,
}

impl CachedHttpEntry {
    pub fn is_fresh(&self, now_secs: i64) -> bool {
        self.ttl_secs > 0 && now_secs.saturating_sub(self.cached_at) < self.ttl_secs
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedChapterEntry {
    pub server_origin: String,
    pub account_fingerprint: String,
    pub source: String,
    pub work_id: String,
    pub chapter_idx: i32,
    pub title: String,
    pub parsed_json: String,
    pub etag: Option<String>,
    pub cached_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheStats {
    pub http_entries: i64,
    pub chapter_entries: i64,
    pub total_bytes: i64,
    pub http_bytes: i64,
    pub chapter_bytes: i64,
}

pub struct CacheDb {
    conn: Mutex<Connection>,
    max_bytes: i64,
}

pub fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

impl CacheDb {
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self, CacheError> {
        let conn = Connection::open(path)?;
        Self::init_connection(conn)
    }

    pub fn open_in_memory() -> Result<Self, CacheError> {
        let conn = Connection::open_in_memory()?;
        Self::init_connection(conn)
    }

    fn init_connection(conn: Connection) -> Result<Self, CacheError> {
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA temp_store = MEMORY;
            PRAGMA busy_timeout = 3000;
            PRAGMA mmap_size = 67108864;
            ",
        )?;

        // Pre-scoping builds keyed chapter_cache by (source, work_id, chapter_idx) only.
        // Cached parsed chapters are disposable; drop the legacy table once so the new
        // (server_origin, account_fingerprint, source, work_id, chapter_idx) key applies.
        if !chapter_cache_has_scope(&conn)? {
            conn.execute("DROP TABLE IF EXISTS chapter_cache", [])?;
        }

        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS http_cache (
                cache_key TEXT PRIMARY KEY,
                category TEXT NOT NULL,
                body TEXT NOT NULL,
                etag TEXT,
                cached_at INTEGER NOT NULL,
                ttl_secs INTEGER NOT NULL,
                last_accessed INTEGER NOT NULL,
                size_bytes INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_http_cache_cat ON http_cache(category);
            CREATE INDEX IF NOT EXISTS idx_http_cache_lru ON http_cache(last_accessed);

            CREATE TABLE IF NOT EXISTS chapter_cache (
                server_origin TEXT NOT NULL,
                account_fingerprint TEXT NOT NULL,
                source TEXT NOT NULL,
                work_id TEXT NOT NULL,
                chapter_idx INTEGER NOT NULL,
                title TEXT NOT NULL,
                parsed_json TEXT NOT NULL,
                etag TEXT,
                cached_at INTEGER NOT NULL,
                last_accessed INTEGER NOT NULL,
                size_bytes INTEGER NOT NULL,
                PRIMARY KEY (server_origin, account_fingerprint, source, work_id, chapter_idx)
            );
            CREATE INDEX IF NOT EXISTS idx_chapter_cache_lru ON chapter_cache(last_accessed);

            CREATE TABLE IF NOT EXISTS cache_meta (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            ",
        )?;

        Ok(Self {
            conn: Mutex::new(conn),
            max_bytes: 128 * 1024 * 1024, // 128 MiB systematic cache budget
        })
    }

    /// Records the currently active `(server_origin, account_fingerprint)` scope.
    ///
    /// When the scope differs from the last recorded one, both SQLite caches are cleared
    /// so switching accounts or servers never leaves the previous account's rows around.
    /// Returns `true` when a scope change caused the caches to be cleared.
    pub fn set_active_scope(&self, scope: &CacheScope) -> Result<bool, CacheError> {
        let conn = self.conn.lock().map_err(|_| CacheError::LockPoisoned)?;
        let encoded = serde_json::to_string(&serde_json::json!({
            "server_origin": scope.server_origin,
            "account_fingerprint": scope.account_fingerprint,
        }))
        .unwrap_or_default();
        let existing: Option<String> = conn
            .query_row(
                "SELECT value FROM cache_meta WHERE key = 'active_scope'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        let changed = existing.as_deref().is_some_and(|old| old != encoded);
        if changed {
            conn.execute("DELETE FROM http_cache", [])?;
            conn.execute("DELETE FROM chapter_cache", [])?;
        }
        conn.execute(
            "INSERT INTO cache_meta (key, value) VALUES ('active_scope', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![encoded],
        )?;
        Ok(changed)
    }

    pub fn get_http(&self, cache_key: &str) -> Result<Option<CachedHttpEntry>, CacheError> {
        let conn = self.conn.lock().map_err(|_| CacheError::LockPoisoned)?;
        let now = now_unix_secs();
        let row: Option<CachedHttpEntry> = conn
            .query_row(
                "SELECT cache_key, category, body, etag, cached_at, ttl_secs
                 FROM http_cache WHERE cache_key = ?1",
                params![cache_key],
                |r| {
                    Ok(CachedHttpEntry {
                        cache_key: r.get(0)?,
                        category: r.get(1)?,
                        body: r.get(2)?,
                        etag: r.get(3)?,
                        cached_at: r.get(4)?,
                        ttl_secs: r.get(5)?,
                    })
                },
            )
            .optional()?;
        if row.is_some() {
            let _ = conn.execute(
                "UPDATE http_cache SET last_accessed = ?1 WHERE cache_key = ?2 AND last_accessed < ?3",
                params![now, cache_key, now - 300],
            );
        }
        Ok(row)
    }

    pub fn put_http(
        &self,
        cache_key: &str,
        category: &str,
        body: &str,
        etag: Option<&str>,
        ttl_secs: i64,
    ) -> Result<(), CacheError> {
        let conn = self.conn.lock().map_err(|_| CacheError::LockPoisoned)?;
        let now = now_unix_secs();
        let size_bytes = body.len() as i64;
        conn.execute(
            "INSERT INTO http_cache (cache_key, category, body, etag, cached_at, ttl_secs, last_accessed, size_bytes)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?5, ?7)
             ON CONFLICT(cache_key) DO UPDATE SET
               category = excluded.category,
               body = excluded.body,
               etag = COALESCE(excluded.etag, http_cache.etag),
               cached_at = excluded.cached_at,
               ttl_secs = excluded.ttl_secs,
               last_accessed = excluded.last_accessed,
               size_bytes = excluded.size_bytes",
            params![cache_key, category, body, etag, now, ttl_secs, size_bytes],
        )?;
        Ok(())
    }

    pub fn touch_http(&self, cache_key: &str, ttl_secs: i64) -> Result<(), CacheError> {
        let conn = self.conn.lock().map_err(|_| CacheError::LockPoisoned)?;
        let now = now_unix_secs();
        conn.execute(
            "UPDATE http_cache SET cached_at = ?1, last_accessed = ?1, ttl_secs = ?2 WHERE cache_key = ?3",
            params![now, ttl_secs, cache_key],
        )?;
        Ok(())
    }

    /// Deletes HTTP cache entries whose key ends with a `|` followed by `prefix`.
    ///
    /// `%` and `_` inside `prefix` are escaped so an API path such as
    /// `/api/v1/works/w_1` only matches that literal prefix and never acts as a LIKE
    /// wildcard over other works.
    pub fn invalidate_prefix(&self, prefix: &str) -> Result<usize, CacheError> {
        let conn = self.conn.lock().map_err(|_| CacheError::LockPoisoned)?;
        let pattern = format!("%|{}%", escape_like_pattern(prefix));
        let n = conn.execute(
            "DELETE FROM http_cache WHERE cache_key LIKE ?1 ESCAPE '\\'",
            params![pattern],
        )?;
        Ok(n)
    }

    pub fn get_chapter(
        &self,
        scope: &CacheScope,
        source: &str,
        work_id: &str,
        chapter_idx: i32,
    ) -> Result<Option<CachedChapterEntry>, CacheError> {
        let conn = self.conn.lock().map_err(|_| CacheError::LockPoisoned)?;
        let now = now_unix_secs();
        let row = conn
            .query_row(
                "SELECT server_origin, account_fingerprint, source, work_id, chapter_idx, title, \
                 parsed_json, etag, cached_at \
                 FROM chapter_cache \
                 WHERE server_origin = ?1 AND account_fingerprint = ?2 AND source = ?3 \
                   AND work_id = ?4 AND chapter_idx = ?5",
                params![
                    scope.server_origin,
                    scope.account_fingerprint,
                    source,
                    work_id,
                    chapter_idx
                ],
                |r| {
                    Ok(CachedChapterEntry {
                        server_origin: r.get(0)?,
                        account_fingerprint: r.get(1)?,
                        source: r.get(2)?,
                        work_id: r.get(3)?,
                        chapter_idx: r.get(4)?,
                        title: r.get(5)?,
                        parsed_json: r.get(6)?,
                        etag: r.get(7)?,
                        cached_at: r.get(8)?,
                    })
                },
            )
            .optional()?;
        if row.is_some() {
            let _ = conn.execute(
                "UPDATE chapter_cache SET last_accessed = ?1
                 WHERE server_origin = ?2 AND account_fingerprint = ?3 AND source = ?4
                   AND work_id = ?5 AND chapter_idx = ?6 AND last_accessed < ?7",
                params![
                    now,
                    scope.server_origin,
                    scope.account_fingerprint,
                    source,
                    work_id,
                    chapter_idx,
                    now - 300
                ],
            );
        }
        Ok(row)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "chapter cache key mirrors the SQLite composite primary key; scope + key columns are passed explicitly"
    )]
    pub fn put_chapter(
        &self,
        scope: &CacheScope,
        source: &str,
        work_id: &str,
        chapter_idx: i32,
        title: &str,
        parsed_json: &str,
        etag: Option<&str>,
    ) -> Result<(), CacheError> {
        let conn = self.conn.lock().map_err(|_| CacheError::LockPoisoned)?;
        let now = now_unix_secs();
        let size_bytes = (parsed_json.len() + title.len()) as i64;
        conn.execute(
            "INSERT INTO chapter_cache (server_origin, account_fingerprint, source, work_id, chapter_idx,
                 title, parsed_json, etag, cached_at, last_accessed, size_bytes)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9, ?10)
             ON CONFLICT(server_origin, account_fingerprint, source, work_id, chapter_idx) DO UPDATE SET
               title = excluded.title,
               parsed_json = excluded.parsed_json,
               etag = COALESCE(excluded.etag, chapter_cache.etag),
               cached_at = excluded.cached_at,
               last_accessed = excluded.last_accessed,
               size_bytes = excluded.size_bytes",
            params![
                scope.server_origin,
                scope.account_fingerprint,
                source,
                work_id,
                chapter_idx,
                title,
                parsed_json,
                etag,
                now,
                size_bytes
            ],
        )?;
        Ok(())
    }

    pub fn stats(&self) -> Result<CacheStats, CacheError> {
        let conn = self.conn.lock().map_err(|_| CacheError::LockPoisoned)?;
        let (http_entries, http_bytes): (i64, i64) = conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(size_bytes), 0) FROM http_cache",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let (chapter_entries, chapter_bytes): (i64, i64) = conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(size_bytes), 0) FROM chapter_cache",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(CacheStats {
            http_entries,
            chapter_entries,
            total_bytes: http_bytes + chapter_bytes,
            http_bytes,
            chapter_bytes,
        })
    }

    pub fn clear(&self, category: &str) -> Result<usize, CacheError> {
        let conn = self.conn.lock().map_err(|_| CacheError::LockPoisoned)?;
        let deleted = match category {
            "all" | "" => {
                let a = conn.execute("DELETE FROM http_cache", [])?;
                let b = conn.execute("DELETE FROM chapter_cache", [])?;
                a + b
            }
            "chapters" => conn.execute("DELETE FROM chapter_cache", [])?,
            cat => conn.execute("DELETE FROM http_cache WHERE category = ?1", params![cat])?,
        };
        Ok(deleted)
    }

    pub fn prune(&self) -> Result<usize, CacheError> {
        let conn = self.conn.lock().map_err(|_| CacheError::LockPoisoned)?;
        let now = now_unix_secs();
        // Prune HTTP entries older than 7 days past expiry
        let mut removed = conn.execute(
            "DELETE FROM http_cache WHERE (cached_at + ttl_secs + 604800) < ?1",
            params![now],
        )?;

        let total: i64 = conn.query_row(
            "SELECT COALESCE((SELECT SUM(size_bytes) FROM http_cache), 0) +
                    COALESCE((SELECT SUM(size_bytes) FROM chapter_cache), 0)",
            [],
            |r| r.get(0),
        )?;
        if total > self.max_bytes {
            // Evict oldest 25% of http_cache then chapter_cache
            removed += conn.execute(
                "DELETE FROM http_cache WHERE cache_key IN (
                    SELECT cache_key FROM http_cache ORDER BY last_accessed ASC LIMIT (
                        SELECT MAX(1, COUNT(*) / 4) FROM http_cache
                    )
                )",
                [],
            )?;
            removed += conn.execute(
                "DELETE FROM chapter_cache WHERE rowid IN (
                    SELECT rowid FROM chapter_cache ORDER BY last_accessed ASC LIMIT (
                        SELECT MAX(1, COUNT(*) / 4) FROM chapter_cache
                    )
                )",
                [],
            )?;
        }
        Ok(removed)
    }
}

/// Escapes `LIKE` metacharacters (`\`, `%`, `_`) so a prefix is matched literally with
/// `ESCAPE '\'`.
fn escape_like_pattern(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 8);
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '%' => out.push_str("\\%"),
            '_' => out.push_str("\\_"),
            other => out.push(other),
        }
    }
    out
}

/// Returns whether `chapter_cache` already has the account-scoped schema (or does not
/// exist yet). Legacy pre-scoping tables lack `account_fingerprint` and are dropped.
fn chapter_cache_has_scope(conn: &Connection) -> Result<bool, CacheError> {
    let mut stmt = conn.prepare("PRAGMA table_info(chapter_cache)")?;
    let columns: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(columns.is_empty() || columns.iter().any(|name| name == "account_fingerprint"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope(origin: &str, account: &str) -> CacheScope {
        CacheScope {
            server_origin: origin.to_string(),
            account_fingerprint: account.to_string(),
        }
    }

    #[test]
    fn chapter_cache_is_scoped_by_origin_and_account() {
        let db = CacheDb::open_in_memory().expect("open memory db");
        let alice = scope("https://books.example", "fp-alice");
        let bob = scope("https://books.example", "fp-bob");
        let other_server = scope("https://other.example", "fp-alice");

        db.put_chapter(
            &alice,
            "local",
            "w1",
            1,
            "Ch 1",
            r#"{"title":"Ch 1"}"#,
            None,
        )
        .expect("put chapter");
        assert!(db
            .get_chapter(&alice, "local", "w1", 1)
            .expect("get")
            .is_some());
        assert!(db
            .get_chapter(&bob, "local", "w1", 1)
            .expect("get")
            .is_none());
        assert!(db
            .get_chapter(&other_server, "local", "w1", 1)
            .expect("get")
            .is_none());
        // Source remains part of the key (`local` vs `local_orig` never collide).
        assert!(db
            .get_chapter(&alice, "local_orig", "w1", 1)
            .expect("get")
            .is_none());
    }

    #[test]
    fn active_scope_change_clears_both_caches() {
        let db = CacheDb::open_in_memory().expect("open memory db");
        let alice = scope("https://books.example", "fp-alice");
        db.set_active_scope(&alice).expect("set scope");
        db.put_http(
            "https://books.example|fp-alice|/api/v1/works",
            "catalog",
            "{}",
            None,
            60,
        )
        .expect("put http");
        db.put_chapter(&alice, "local", "w1", 1, "Ch 1", "{}", None)
            .expect("put chapter");

        // Same scope again: no clear.
        assert!(!db.set_active_scope(&alice).expect("same scope"));
        assert_eq!(db.stats().expect("stats").http_entries, 1);
        assert_eq!(db.stats().expect("stats").chapter_entries, 1);

        // Account switch clears both SQLite caches.
        let bob = scope("https://books.example", "fp-bob");
        assert!(db.set_active_scope(&bob).expect("scope switch"));
        let stats = db.stats().expect("stats");
        assert_eq!(stats.http_entries, 0);
        assert_eq!(stats.chapter_entries, 0);
    }

    #[test]
    fn invalidate_prefix_escapes_like_wildcards() {
        let db = CacheDb::open_in_memory().expect("open memory db");
        let base = "https://books.example|fp|";
        db.put_http(&format!("{base}/api/v1/works/a_b"), "work", "1", None, 60)
            .expect("put 1");
        db.put_http(&format!("{base}/api/v1/works/aXb"), "work", "2", None, 60)
            .expect("put 2");
        db.put_http(&format!("{base}/api/v1/works/a%b"), "work", "3", None, 60)
            .expect("put 3");
        db.put_http(&format!("{base}/api/v1/works/aZZb"), "work", "4", None, 60)
            .expect("put 4");
        db.put_http(
            &format!("{base}/api/v1/works/a_b?cursor=2"),
            "work",
            "5",
            None,
            60,
        )
        .expect("put 5");

        // `_` must be literal: only the `a_b` rows go.
        let removed = db
            .invalidate_prefix("/api/v1/works/a_b")
            .expect("invalidate");
        assert_eq!(removed, 2);
        assert!(db
            .get_http(&format!("{base}/api/v1/works/aXb"))
            .expect("get")
            .is_some());
        assert!(db
            .get_http(&format!("{base}/api/v1/works/a%b"))
            .expect("get")
            .is_some());
        assert!(db
            .get_http(&format!("{base}/api/v1/works/aZZb"))
            .expect("get")
            .is_some());

        // `%` must be literal: only the `a%b` row goes.
        let removed = db
            .invalidate_prefix("/api/v1/works/a%b")
            .expect("invalidate");
        assert_eq!(removed, 1);
        assert!(db
            .get_http(&format!("{base}/api/v1/works/aXb"))
            .expect("get")
            .is_some());
    }

    #[test]
    fn legacy_chapter_cache_schema_is_migrated() {
        let conn = Connection::open_in_memory().expect("open");
        conn.execute_batch(
            "CREATE TABLE chapter_cache (
                source TEXT NOT NULL, work_id TEXT NOT NULL, chapter_idx INTEGER NOT NULL,
                title TEXT NOT NULL, parsed_json TEXT NOT NULL, etag TEXT,
                cached_at INTEGER NOT NULL, last_accessed INTEGER NOT NULL, size_bytes INTEGER NOT NULL,
                PRIMARY KEY (source, work_id, chapter_idx)
            );",
        )
        .expect("legacy table");
        let db = CacheDb::init_connection(conn).expect("init");
        let alice = scope("https://books.example", "fp-alice");
        db.put_chapter(&alice, "local", "w1", 1, "Ch 1", "{}", None)
            .expect("scoped put works after migration");
        assert!(db
            .get_chapter(&alice, "local", "w1", 1)
            .expect("get")
            .is_some());
    }
}
