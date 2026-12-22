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

use std::sync::LazyLock;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use sqlx::sqlite::SqlitePool;

use crate::db::Databases;
use crate::formats::{BlockRef, SanitizedChapter};
use crate::server::services::{content_hash, now_ms};
use crate::util::Singleflight;

/// Fast zstd compression level: strong HTML ratio (~5×) with minimal scan CPU.
const ZSTD_LEVEL: i32 = 3;

/// Deduplicates background `chapter_cache` backfills per `(work_id, fs_mtime_ns, fs_size)`.
static BACKFILL_FLIGHT: LazyLock<Singleflight<(String, i64, i64), ()>> =
    LazyLock::new(Singleflight::new);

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
    let mut material =
        Vec::with_capacity(chapter.html.len() + chapter.title.len() + chapter.css.len() + 2);
    material.extend_from_slice(chapter.title.as_bytes());
    material.push(0);
    material.extend_from_slice(chapter.html.as_bytes());
    if !chapter.css.is_empty() {
        material.push(0);
        material.extend_from_slice(chapter.css.as_bytes());
    }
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
        "SELECT title, word_count, etag, blocks_json, html_zstd, css_zstd FROM chapter_cache \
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
    let css_compressed: Vec<u8> = row.try_get("css_zstd")?;

    let chapter = tokio::task::spawn_blocking(move || -> Result<SanitizedChapter> {
        let html_bytes = zstd::stream::decode_all(compressed.as_slice())
            .context("chapter_cache: zstd decompress failed")?;
        let html = String::from_utf8(html_bytes).context("chapter_cache: non-utf8 chapter html")?;
        let css = if css_compressed.is_empty() {
            String::new()
        } else {
            let css_bytes = zstd::stream::decode_all(css_compressed.as_slice())
                .context("chapter_cache: zstd css decompress failed")?;
            String::from_utf8(css_bytes).context("chapter_cache: non-utf8 chapter css")?
        };
        let stored_blocks: Vec<StoredBlock> =
            serde_json::from_str(&blocks_json).context("chapter_cache: decode blocks_json")?;
        let mut chapter = SanitizedChapter::new(chapter_idx, title, html);
        chapter.css = css;
        chapter.word_count = u32::try_from(word_count_raw).unwrap_or(0);
        chapter.blocks = stored_blocks
            .into_iter()
            .map(|block| BlockRef::new(block.i, block.o))
            .collect();
        Ok(chapter)
    })
    .await
    .context("chapter_cache: decode task panicked")??;
    Ok(Some(CachedChapter { chapter, etag }))
}

/// Replaces all cached chapters for `work_id` in one micro-transaction.
pub(crate) async fn put_chapters(
    databases: &Databases,
    work_id: &str,
    fs_mtime_ns: i64,
    fs_size: i64,
    chapters: &[SanitizedChapter],
) -> Result<()> {
    if chapters.is_empty() {
        return Ok(());
    }
    let chapters_owned = chapters.to_vec();
    let prepared = tokio::task::spawn_blocking(move || encode_chapters(&chapters_owned))
        .await
        .context("chapter_cache: encode chapters task panicked")??;
    let cached_at = now_ms();
    let max_idx = prepared
        .iter()
        .map(|entry| i64::from(entry.chapter_idx))
        .max()
        .unwrap_or(0);
    let mut tx = databases
        .media
        .begin()
        .await
        .context("chapter_cache: begin tx")?;
    for entry in &prepared {
        sqlx::query(
            "INSERT OR REPLACE INTO chapter_cache \
             (work_id, chapter_idx, fs_mtime_ns, fs_size, title, word_count, etag, blocks_json, html_zstd, css_zstd, cached_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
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
        .bind(&entry.css_zstd)
        .bind(cached_at)
        .execute(&mut *tx)
        .await
        .context("chapter_cache: insert chapter")?;
    }
    sqlx::query(
        "DELETE FROM chapter_cache \
         WHERE work_id = ?1 AND (fs_mtime_ns != ?2 OR fs_size != ?3 OR chapter_idx > ?4)",
    )
    .bind(work_id)
    .bind(fs_mtime_ns)
    .bind(fs_size)
    .bind(max_idx)
    .execute(&mut *tx)
    .await
    .context("chapter_cache: prune stale rows")?;
    tx.commit().await.context("chapter_cache: commit tx")?;
    databases.bump_write_epoch();
    Ok(())
}

/// Upserts a single chapter row (used on single-chapter cache misses).
pub(crate) async fn put_chapter(
    databases: &Databases,
    work_id: &str,
    fs_mtime_ns: i64,
    fs_size: i64,
    chapter: &SanitizedChapter,
) -> Result<()> {
    let chapter_owned = chapter.clone();
    let encoded = tokio::task::spawn_blocking(move || encode_one(&chapter_owned))
        .await
        .context("chapter_cache: encode chapter task panicked")??;
    let cached_at = now_ms();
    sqlx::query(
        "INSERT OR REPLACE INTO chapter_cache \
         (work_id, chapter_idx, fs_mtime_ns, fs_size, title, word_count, etag, blocks_json, html_zstd, css_zstd, cached_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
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
    .bind(&encoded.css_zstd)
    .bind(cached_at)
    .execute(&databases.media)
    .await
    .context("chapter_cache: upsert chapter")?;
    databases.bump_write_epoch();
    Ok(())
}

/// Lazily populates `media.db:chapter_cache` with all chapters of a work on its
/// first cache-miss open (so previously scanned books self-index automatically).
pub(crate) fn spawn_backfill(
    databases: Databases,
    adapter: std::sync::Arc<dyn crate::formats::FormatAdapter>,
    work_id: String,
    fs_path: std::path::PathBuf,
    fs_mtime_ns: i64,
    fs_size: i64,
) {
    let Some(claim) = BACKFILL_FLIGHT.try_claim((work_id.clone(), fs_mtime_ns, fs_size)) else {
        return;
    };
    drop(tokio::spawn(async move {
        let _claim = claim;
        let Ok(inspected) = adapter.inspect(&fs_path).await else {
            return;
        };
        if inspected.chapter_payloads.is_empty() {
            return;
        }
        if let Err(error) = put_chapters(
            &databases,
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
    databases: &Databases,
    adapter: &std::sync::Arc<dyn crate::formats::FormatAdapter>,
    record: &crate::formats::WorkRecord,
    chapter_idx: u32,
    fs_mtime_ns: i64,
    fs_size: i64,
) -> crate::formats::FormatResult<CachedChapter> {
    if let Ok(Some(cached)) = get_chapter(
        &databases.media,
        &record.id,
        chapter_idx,
        fs_mtime_ns,
        fs_size,
    )
    .await
    {
        return Ok(cached);
    }
    let chapter = adapter.read_chapter(record, chapter_idx).await?;
    let etag = chapter_etag(&chapter);
    if let Err(error) = put_chapter(databases, &record.id, fs_mtime_ns, fs_size, &chapter).await {
        tracing::warn!(%error, work_id = %record.id, chapter_idx, "failed to cache a chapter");
    }
    spawn_backfill(
        databases.clone(),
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub translation: Option<ChapterTranslationView>,
}

#[derive(Debug, Serialize)]
pub(crate) struct ChapterTranslationView {
    pub body_html: String,
    pub target_lang: String,
    pub status: &'static str,
}

#[derive(Debug, Serialize)]
pub(crate) struct ChapterView {
    pub work_id: String,
    pub chapter_idx: u32,
    pub title: String,
    pub html: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub css: String,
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
    let has_res_html = chapter.html.contains("__LUTHESCA_RES__/");
    let has_res_css = chapter.css.contains("__LUTHESCA_RES__/");
    let (html, css) = if has_res_html || has_res_css {
        let prefix = format!("/api/v1/works/{work_id}/resources/");
        let html = if has_res_html {
            chapter.html.replace("__LUTHESCA_RES__/", &prefix)
        } else {
            chapter.html
        };
        let css = if has_res_css {
            chapter.css.replace("__LUTHESCA_RES__/", &prefix)
        } else {
            chapter.css
        };
        (html, css)
    } else {
        (chapter.html, chapter.css)
    };
    ChapterResponse {
        chapter: ChapterView {
            work_id,
            chapter_idx: chapter.chapter_idx,
            title: chapter.title,
            html,
            css,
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
        translation: None,
    }
}

struct EncodedChapter {
    chapter_idx: u32,
    title: String,
    word_count: u32,
    etag: String,
    blocks_json: String,
    html_zstd: Vec<u8>,
    css_zstd: Vec<u8>,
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
    let css_zstd = if chapter.css.is_empty() {
        Vec::new()
    } else {
        zstd::stream::encode_all(chapter.css.as_bytes(), ZSTD_LEVEL)
            .context("chapter_cache: zstd css compress failed")?
    };
    Ok(EncodedChapter {
        chapter_idx: chapter.chapter_idx,
        title: chapter.title.clone(),
        word_count: chapter.word_count,
        etag,
        blocks_json,
        html_zstd,
        css_zstd,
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

        put_chapters(&dbs, "work-1", 1000, 512, &[chapter.clone()])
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

    #[tokio::test]
    async fn concurrent_load_or_read_deduplicates_backfill_inspect() {
        use std::path::Path;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        use async_trait::async_trait;

        use crate::formats::{
            AcceptCaps, FormatAdapter, FormatResult, InspectedWork, PagePayload, RenderPipeline,
            WorkRecord,
        };

        struct SpyAdapter {
            inspects: AtomicUsize,
            reads: AtomicUsize,
        }

        #[async_trait]
        impl FormatAdapter for SpyAdapter {
            fn format_id(&self) -> &'static str {
                "epub"
            }

            fn pipeline(&self) -> RenderPipeline {
                RenderPipeline::Text
            }

            async fn inspect(&self, _path: &Path) -> FormatResult<InspectedWork> {
                self.inspects.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(std::time::Duration::from_millis(40)).await;
                let chapters = (1..=5)
                    .map(|idx| SanitizedChapter::new(idx, format!("Ch {idx}"), "<p>Hello</p>"))
                    .collect();
                let mut work = InspectedWork::new("epub", RenderPipeline::Text, "Book");
                work.chapter_count = 5;
                work.chapter_payloads = chapters;
                Ok(work)
            }

            async fn read_page(
                &self,
                _work: &WorkRecord,
                _page: u32,
                _accept: &AcceptCaps,
            ) -> FormatResult<PagePayload> {
                unreachable!("text work")
            }

            async fn read_chapter(
                &self,
                _work: &WorkRecord,
                chapter: u32,
            ) -> FormatResult<SanitizedChapter> {
                self.reads.fetch_add(1, Ordering::SeqCst);
                Ok(SanitizedChapter::new(
                    chapter,
                    format!("Ch {chapter}"),
                    "<p>Hello</p>",
                ))
            }
        }

        let dir = TempDir::new().expect("tempdir");
        let dbs = Databases::open(DbPaths {
            library: dir.path().join("library.db"),
            media: dir.path().join("media.db"),
        })
        .await
        .expect("open dbs");

        let spy = Arc::new(SpyAdapter {
            inspects: AtomicUsize::new(0),
            reads: AtomicUsize::new(0),
        });
        let adapter: Arc<dyn FormatAdapter> = spy.clone();
        let record = WorkRecord::new(
            "work-backfill",
            "epub",
            RenderPipeline::Text,
            dir.path().join("book.epub"),
        );

        let mut joins = Vec::new();
        for ch in 1..=5 {
            let databases = dbs.clone();
            let adapter = Arc::clone(&adapter);
            let record = record.clone();
            joins.push(tokio::spawn(async move {
                load_or_read(&databases, &adapter, &record, ch, 12345, 67890).await
            }));
        }
        for join in joins {
            assert!(join.await.expect("join").is_ok());
        }
        // Wait for the single background backfill task to finish.
        for _ in 0..40 {
            if spy.inspects.load(Ordering::SeqCst) == 1
                && get_chapter(&dbs.media, "work-backfill", 5, 12345, 67890)
                    .await
                    .expect("check cached")
                    .is_some()
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(15)).await;
        }
        assert_eq!(spy.inspects.load(Ordering::SeqCst), 1);
    }
}
