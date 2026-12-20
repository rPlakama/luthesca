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
                source TEXT NOT NULL,
                work_id TEXT NOT NULL,
                chapter_idx INTEGER NOT NULL,
                title TEXT NOT NULL,
                parsed_json TEXT NOT NULL,
                etag TEXT,
                cached_at INTEGER NOT NULL,
                last_accessed INTEGER NOT NULL,
                size_bytes INTEGER NOT NULL,
                PRIMARY KEY (source, work_id, chapter_idx)
            );
            CREATE INDEX IF NOT EXISTS idx_chapter_cache_lru ON chapter_cache(last_accessed);
            ",
        )?;

        Ok(Self {
            conn: Mutex::new(conn),
            max_bytes: 128 * 1024 * 1024, // 128 MiB systematic cache budget
        })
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

    pub fn invalidate_prefix(&self, prefix: &str) -> Result<usize, CacheError> {
        let conn = self.conn.lock().map_err(|_| CacheError::LockPoisoned)?;
        let pattern = format!("%|{prefix}%");
        let n = conn.execute("DELETE FROM http_cache WHERE cache_key LIKE ?1", params![pattern])?;
        Ok(n)
    }

    pub fn get_chapter(
        &self,
        source: &str,
        work_id: &str,
        chapter_idx: i32,
    ) -> Result<Option<CachedChapterEntry>, CacheError> {
        let conn = self.conn.lock().map_err(|_| CacheError::LockPoisoned)?;
        let now = now_unix_secs();
        let row = conn
            .query_row(
                "SELECT source, work_id, chapter_idx, title, parsed_json, etag, cached_at
                 FROM chapter_cache WHERE source = ?1 AND work_id = ?2 AND chapter_idx = ?3",
                params![source, work_id, chapter_idx],
                |r| {
                    Ok(CachedChapterEntry {
                        source: r.get(0)?,
                        work_id: r.get(1)?,
                        chapter_idx: r.get(2)?,
                        title: r.get(3)?,
                        parsed_json: r.get(4)?,
                        etag: r.get(5)?,
                        cached_at: r.get(6)?,
                    })
                },
            )
            .optional()?;
        if row.is_some() {
            let _ = conn.execute(
                "UPDATE chapter_cache SET last_accessed = ?1
                 WHERE source = ?2 AND work_id = ?3 AND chapter_idx = ?4 AND last_accessed < ?5",
                params![now, source, work_id, chapter_idx, now - 300],
            );
        }
        Ok(row)
    }

    pub fn put_chapter(
        &self,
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
            "INSERT INTO chapter_cache (source, work_id, chapter_idx, title, parsed_json, etag, cached_at, last_accessed, size_bytes)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8)
             ON CONFLICT(source, work_id, chapter_idx) DO UPDATE SET
               title = excluded.title,
               parsed_json = excluded.parsed_json,
               etag = COALESCE(excluded.etag, chapter_cache.etag),
               cached_at = excluded.cached_at,
               last_accessed = excluded.last_accessed,
               size_bytes = excluded.size_bytes",
            params![source, work_id, chapter_idx, title, parsed_json, etag, now, size_bytes],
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
