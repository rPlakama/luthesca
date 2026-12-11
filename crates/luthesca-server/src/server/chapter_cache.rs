//! Pre-indexed, zstd-compressed sanitized chapter store in `media.db`.
//!
//! Reflowable book formats (EPUB, FB2, MOBI, AZW3, DOCX, ODT, RTF, HTML, TXT,
//! Markdown) are parsed and sanitized through `ammonia` once during library
//! scan — or lazily on first open for previously scanned works — and persisted
//! here compressed with zstd level 3 (~4–6× ratio, >1 GB/s decode).
//!
//! Every `GET /api/v1/works/{id}/chapters/{idx}` becomes a single SQLite PK
//! lookup (< 1 ms) validated against `(fs_mtime_ns, fs_size)`, avoiding zip
//! opens, full-book re-parses, `ammonia` sanitization and `block_refs` scans.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use sqlx::sqlite::SqlitePool;

use crate::formats::{BlockRef, SanitizedChapter};
use crate::server::services::{content_hash, now_ms};

/// Fast zstd compression level: strong HTML ratio (~5×) with minimal scan CPU.
const ZSTD_LEVEL: i32 = 3;

/// Compact on-disk representation of [`BlockRef`] inside `blocks_json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredBlock {
    i: u32,
    o: u32,
}

/// One pre-indexed chapter fetched from `media.db:chapter_cache`.
#[derive(Debug, Clone)]
pub(crate) struct CachedChapter {
    /// Decompressed sanitized chapter ready for HTTP serialization.
    pub chapter: SanitizedChapter,
    /// Pre-computed strong ETag (`"chapter-<sha256>"`).
    pub etag: String,
}

/// Strong ETag over the sanitized chapter (title + HTML).
#[must_use]
pub(crate) fn chapter_etag(chapter: &SanitizedChapter) -> String {
    let mut material = Vec::with_capacity(chapter.html.len() + chapter.title.len() + 1);
    material.extend_from_slice(chapter.title.as_bytes());
    material.push(0);
    material.extend_from_slice(chapter.html.as_bytes());
    format!("\"chapter-{}\"", content_hash(&material))
}

/// Fast-path ETag check for `If-None-Match` (`304 Not Modified`) without
/// decompressing the chapter HTML blob.
pub(crate) async fn get_etag(
    pool: &SqlitePool,
    work_id: &str,
    chapter_idx: u32,
    fs_mtime_ns: i64,
    fs_size: i64,
) -> Result<Option<String>> {
    let etag: Option<String> = sqlx::query_scalar(
        "SELECT etag FROM chapter_cache \
         WHERE work_id = ?1 AND chapter_idx = ?2 AND fs_mtime_ns = ?3 AND fs_size = ?4",
    )
    .bind(work_id)
    .bind(i64::from(chapter_idx))
    .bind(fs_mtime_ns)
    .bind(fs_size)
    .fetch_optional(pool)
    .await
    .context("chapter_cache: lookup etag")?;
    Ok(etag)
}

/// Fetches and decompresses one pre-indexed chapter when its version matches
/// `(fs_mtime_ns, fs_size)`.
pub(crate) async fn get_chapter(
    pool: &SqlitePool,
    work_id: &str,
    chapter_idx: u32,
    fs_mtime_ns: i64,
    fs_size: i64,
) -> Result<Option<CachedChapter>> {
    let row = sqlx::query(
        "SELECT title, word_count, etag, blocks_json, html_zstd FROM chapter_cache \
         WHERE work_id = ?1 AND chapter_idx = ?2 AND fs_mtime_ns = ?3 AND fs_size = ?4",
    )
    .bind(work_id)
    .bind(i64::from(chapter_idx))
    .bind(fs_mtime_ns)
    .bind(fs_size)
    .fetch_optional(pool)
    .await
    .context("chapter_cache: lookup chapter")?;
    let Some(row) = row else {
        return Ok(None);
    };
    let title: String = row.try_get("title")?;
    let word_count_raw: i64 = row.try_get("word_count")?;
    let etag: String = row.try_get("etag")?;
    let blocks_json: String = row.try_get("blocks_json")?;
    let compressed: Vec<u8> = row.try_get("html_zstd")?;

    let html_bytes = zstd::stream::decode_all(compressed.as_slice())
        .context("chapter_cache: zstd decompress failed")?;
    let html = String::from_utf8(html_bytes).context("chapter_cache: non-utf8 chapter html")?;
    let stored_blocks: Vec<StoredBlock> =
        serde_json::from_str(&blocks_json).context("chapter_cache: decode blocks_json")?;
    let mut chapter = SanitizedChapter::new(chapter_idx, title, html);
    chapter.word_count = u32::try_from(word_count_raw).unwrap_or(0);
    chapter.blocks = stored_blocks
        .into_iter()
        .map(|block| BlockRef::new(block.i, block.o))
        .collect();
    Ok(Some(CachedChapter { chapter, etag }))
}

/// Replaces all cached chapters for `work_id` in one micro-transaction.
pub(crate) async fn put_chapters(
    pool: &SqlitePool,
    work_id: &str,
    fs_mtime_ns: i64,
    fs_size: i64,
    chapters: &[SanitizedChapter],
) -> Result<()> {
    if chapters.is_empty() {
        return Ok(());
    }
    let prepared = encode_chapters(chapters)?;
    let cached_at = now_ms();
    let mut tx = pool.begin().await.context("chapter_cache: begin tx")?;
    sqlx::query("DELETE FROM chapter_cache WHERE work_id = ?1")
        .bind(work_id)
        .execute(&mut *tx)
        .await
        .context("chapter_cache: delete stale rows")?;
    for entry in &prepared {
        sqlx::query(
            "INSERT OR REPLACE INTO chapter_cache \
             (work_id, chapter_idx, fs_mtime_ns, fs_size, title, word_count, etag, blocks_json, html_zstd, cached_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        )
        .bind(work_id)
        .bind(i64::from(entry.chapter_idx))
        .bind(fs_mtime_ns)
        .bind(fs_size)
        .bind(&entry.title)
        .bind(i64::from(entry.word_count))
        .bind(&entry.etag)
        .bind(&entry.blocks_json)
        .bind(&entry.html_zstd)
        .bind(cached_at)
        .execute(&mut *tx)
        .await
        .context("chapter_cache: insert chapter")?;
    }
    tx.commit().await.context("chapter_cache: commit tx")?;
    Ok(())
}

/// Upserts a single chapter row (used on single-chapter cache misses).
pub(crate) async fn put_chapter(
    pool: &SqlitePool,
    work_id: &str,
    fs_mtime_ns: i64,
    fs_size: i64,
    chapter: &SanitizedChapter,
) -> Result<()> {
    let encoded = encode_one(chapter)?;
    let cached_at = now_ms();
    sqlx::query(
        "INSERT OR REPLACE INTO chapter_cache \
         (work_id, chapter_idx, fs_mtime_ns, fs_size, title, word_count, etag, blocks_json, html_zstd, cached_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
    )
    .bind(work_id)
    .bind(i64::from(encoded.chapter_idx))
    .bind(fs_mtime_ns)
    .bind(fs_size)
    .bind(&encoded.title)
    .bind(i64::from(encoded.word_count))
    .bind(&encoded.etag)
    .bind(&encoded.blocks_json)
    .bind(&encoded.html_zstd)
    .bind(cached_at)
    .execute(pool)
    .await
    .context("chapter_cache: upsert chapter")?;
    Ok(())
}

/// Lazily populates `media.db:chapter_cache` with all chapters of a work on its
/// first cache-miss open (so previously scanned books self-index automatically).
pub(crate) fn spawn_backfill(
    media_pool: SqlitePool,
    adapter: std::sync::Arc<dyn crate::formats::FormatAdapter>,
    work_id: String,
    fs_path: std::path::PathBuf,
    fs_mtime_ns: i64,
    fs_size: i64,
) {
    drop(tokio::spawn(async move {
        let Ok(inspected) = adapter.inspect(&fs_path).await else {
            return;
        };
        if inspected.chapter_payloads.is_empty() {
            return;
        }
        if let Err(error) = put_chapters(
            &media_pool,
            &work_id,
            fs_mtime_ns,
            fs_size,
            &inspected.chapter_payloads,
        )
        .await
        {
            tracing::debug!(%error, work_id, "background chapter_cache backfill failed");
        }
    }));
}

/// Loads one chapter from `chapter_cache` or falls back to `adapter` + backfill.
pub(crate) async fn load_or_read(
    media_pool: &SqlitePool,
    adapter: &std::sync::Arc<dyn crate::formats::FormatAdapter>,
    record: &crate::formats::WorkRecord,
    chapter_idx: u32,
    fs_mtime_ns: i64,
    fs_size: i64,
) -> crate::formats::FormatResult<CachedChapter> {
    if let Ok(Some(cached)) =
        get_chapter(media_pool, &record.id, chapter_idx, fs_mtime_ns, fs_size).await
    {
        return Ok(cached);
    }
    let chapter = adapter.read_chapter(record, chapter_idx).await?;
    let etag = chapter_etag(&chapter);
    let _ = put_chapter(media_pool, &record.id, fs_mtime_ns, fs_size, &chapter).await;
    spawn_backfill(
        media_pool.clone(),
        std::sync::Arc::clone(adapter),
        record.id.clone(),
        record.fs_path.clone(),
        fs_mtime_ns,
        fs_size,
    );
    Ok(CachedChapter { chapter, etag })
}

/// Wire response payload for `GET /api/v1/works/{id}/chapters/{idx}`.
#[derive(Debug, Serialize)]
pub(crate) struct ChapterResponse {
    pub chapter: ChapterView,
}

#[derive(Debug, Serialize)]
pub(crate) struct ChapterView {
    pub work_id: String,
    pub chapter_idx: u32,
    pub title: String,
    pub html: String,
    pub word_count: u32,
    pub blocks: Vec<BlockView>,
}

#[derive(Debug, Serialize)]
pub(crate) struct BlockView {
    pub block_idx: u32,
    pub char_offset: u32,
}

/// Builds the JSON wire payload from a [`SanitizedChapter`].
#[must_use]
pub(crate) fn chapter_response(work_id: String, chapter: SanitizedChapter) -> ChapterResponse {
    ChapterResponse {
        chapter: ChapterView {
            work_id,
            chapter_idx: chapter.chapter_idx,
            title: chapter.title,
            html: chapter.html,
            word_count: chapter.word_count,
            blocks: chapter
                .blocks
                .into_iter()
                .map(|block| BlockView {
                    block_idx: block.block_idx,
                    char_offset: block.char_offset,
                })
                .collect(),
        },
    }
}

struct EncodedChapter {
    chapter_idx: u32,
    title: String,
    word_count: u32,
    etag: String,
    blocks_json: String,
    html_zstd: Vec<u8>,
}

fn encode_chapters(chapters: &[SanitizedChapter]) -> Result<Vec<EncodedChapter>> {
    let mut out = Vec::with_capacity(chapters.len());
    for chapter in chapters {
        out.push(encode_one(chapter)?);
    }
    Ok(out)
}

fn encode_one(chapter: &SanitizedChapter) -> Result<EncodedChapter> {
    let etag = chapter_etag(chapter);
    let stored: Vec<StoredBlock> = chapter
        .blocks
        .iter()
        .map(|block| StoredBlock {
            i: block.block_idx,
            o: block.char_offset,
        })
        .collect();
    let blocks_json =
        serde_json::to_string(&stored).context("chapter_cache: serialize blocks_json")?;
    let html_zstd = zstd::stream::encode_all(chapter.html.as_bytes(), ZSTD_LEVEL)
        .context("chapter_cache: zstd compress failed")?;
    Ok(EncodedChapter {
        chapter_idx: chapter.chapter_idx,
        title: chapter.title.clone(),
        word_count: chapter.word_count,
        etag,
        blocks_json,
        html_zstd,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Databases, DbPaths};
    use tempfile::TempDir;

    #[tokio::test]
    async fn round_trip_and_version_invalidation() {
        let dir = TempDir::new().expect("tempdir");
        let dbs = Databases::open(DbPaths {
            library: dir.path().join("library.db"),
            media: dir.path().join("media.db"),
        })
        .await
        .expect("open dbs");

        let mut chapter = SanitizedChapter::new(1, "Chapter 1", "<p>Hello world</p><p>Two</p>");
        chapter.word_count = 3;
        chapter.blocks = vec![BlockRef::new(0, 0), BlockRef::new(1, 18)];

        put_chapters(&dbs.media, "work-1", 1000, 512, &[chapter.clone()])
            .await
            .expect("put chapters");

        let etag = get_etag(&dbs.media, "work-1", 1, 1000, 512)
            .await
            .expect("get etag");
        assert_eq!(etag.as_deref(), Some(chapter_etag(&chapter).as_str()));

        let hit = get_chapter(&dbs.media, "work-1", 1, 1000, 512)
            .await
            .expect("get chapter")
            .expect("cache hit");
        assert_eq!(hit.chapter.title, "Chapter 1");
        assert_eq!(hit.chapter.html, chapter.html);
        assert_eq!(hit.chapter.word_count, 3);
        assert_eq!(hit.chapter.blocks, chapter.blocks);

        // Changed mtime or size invalidates the cache entry cleanly.
        assert!(
            get_chapter(&dbs.media, "work-1", 1, 2000, 512)
                .await
                .expect("stale mtime")
                .is_none()
        );
        assert!(
            get_chapter(&dbs.media, "work-1", 1, 1000, 999)
                .await
                .expect("stale size")
                .is_none()
        );
    }
}
