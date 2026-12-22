//! Pre-indexed page manifest (`GET /api/v1/works/{id}/page-manifest`, T1.1).
//!
//! Probes page dimensions from image headers (without decoding full RGBA pixel
//! buffers), computes Kavita-compatible double-page spread pairs, and caches
//! the result in `media.db:archive_entries` keyed by `(work_id, fs_mtime_ns, fs_size)`.

use std::fs::File;
use std::io::Read;
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::sync::{Arc, LazyLock};

use axum::extract::{Extension, Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Json, Response};
use flate2::read::DeflateDecoder;
use serde::Serialize;
use sqlx::Row;

use super::ApiError;
use super::AppState;
use super::auth::Authenticated;
use super::catalog::load_work;
use super::reader_extra::set_header;
use super::services::{Services, if_none_match_matches};
use crate::formats::RenderPipeline;
use crate::formats::archives::{ArchiveKind, EntryCompression, probe as probe_archive};
use crate::formats::images::{ImageDirAdapter, probe_dimensions, sniff_image_mime};
use crate::util::Singleflight;

/// Maximum header bytes read per page when probing dimensions.
const HEADER_PROBE_BYTES: usize = 64 * 1024;

static MANIFEST_FLIGHT: LazyLock<Singleflight<(String, i64, i64), ManifestCached>> =
    LazyLock::new(Singleflight::new);

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct PageDim {
    pub idx: u32,
    pub width: u32,
    pub height: u32,
    pub is_wide: bool,
    pub mime: String,
}

#[derive(Debug, Clone)]
struct ManifestCached {
    pages: Vec<PageDim>,
    reading_direction: String,
}

#[derive(Debug, Serialize)]
struct PageManifestResponse {
    work_id: String,
    page_count: u32,
    reading_direction: String,
    pages: Vec<PageDim>,
    double_pairs_cover_alone: Vec<Vec<u32>>,
    double_pairs_no_cover: Vec<Vec<u32>>,
}

/// Returns `true` when a page is a wide double-page spread (`width > height * 1.15`).
#[must_use]
pub fn is_wide_page(width: u32, height: u32) -> bool {
    width > 0 && height > 0 && f64::from(width) > f64::from(height) * 1.15
}

/// Computes double-page spread pairings mirroring Kavita's `ReaderService.GetPairs`.
#[must_use]
pub fn compute_double_pairs(dims: &[PageDim], cover_alone: bool) -> Vec<Vec<u32>> {
    if dims.is_empty() {
        return Vec::new();
    }
    let mut pairs = Vec::with_capacity(dims.len());
    let mut idx = 0usize;
    if cover_alone {
        pairs.push(vec![dims[0].idx]);
        idx = 1;
    }
    while idx < dims.len() {
        if dims[idx].is_wide {
            pairs.push(vec![dims[idx].idx]);
            idx += 1;
        } else if idx + 1 < dims.len() && !dims[idx + 1].is_wide {
            pairs.push(vec![dims[idx].idx, dims[idx + 1].idx]);
            idx += 2;
        } else {
            pairs.push(vec![dims[idx].idx]);
            idx += 1;
        }
    }
    pairs
}

/// `GET /api/v1/works/{id}/page-manifest`.
pub(crate) async fn work_page_manifest(
    State(state): State<AppState>,
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    AxumPath(work_id): AxumPath<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let started = std::time::Instant::now();
    let work = load_work(&state, &session.account, &work_id).await?;
    if work.pipeline != RenderPipeline::Pages {
        return Err(ApiError::BadRequest("work is not a fixed-page document"));
    }
    let etag = format!(
        "\"pm-{}-{}-{}\"",
        work.fs_mtime_ns, work.fs_size, work.page_count
    );
    let cache_control = "private, max-age=86400";
    if if_none_match_matches(&headers, &etag) {
        let mut resp = StatusCode::NOT_MODIFIED.into_response();
        set_header(resp.headers_mut(), header::ETAG, &etag);
        set_header(resp.headers_mut(), header::CACHE_CONTROL, cache_control);
        return Ok(resp);
    }

    let cached = load_or_probe_manifest(
        &state.databases,
        &services,
        &work_id,
        &work.format,
        &work.fs_path,
        work.fs_mtime_ns,
        work.fs_size,
        work.page_count,
    )
    .await?;

    let double_pairs_cover_alone = compute_double_pairs(&cached.pages, true);
    let double_pairs_no_cover = compute_double_pairs(&cached.pages, false);
    let page_count = u32::try_from(cached.pages.len()).unwrap_or(work.page_count);

    let mut resp = Json(PageManifestResponse {
        work_id,
        page_count,
        reading_direction: cached.reading_direction,
        pages: cached.pages,
        double_pairs_cover_alone,
        double_pairs_no_cover,
    })
    .into_response();
    set_header(resp.headers_mut(), header::ETAG, &etag);
    set_header(resp.headers_mut(), header::CACHE_CONTROL, cache_control);
    set_header(
        resp.headers_mut(),
        header::HeaderName::from_static("server-timing"),
        &format!("total;dur={:.2}", started.elapsed().as_secs_f64() * 1000.0),
    );
    Ok(resp)
}

#[expect(
    clippy::too_many_arguments,
    reason = "manifest loader needs pool, services, work metadata and version"
)]
async fn load_or_probe_manifest(
    databases: &crate::db::Databases,
    services: &Arc<Services>,
    work_id: &str,
    format: &str,
    fs_path: &Path,
    fs_mtime_ns: i64,
    fs_size: i64,
    expected_pages: u32,
) -> Result<ManifestCached, ApiError> {
    if let Ok(Some(hit)) = load_from_db(
        &databases.media,
        work_id,
        fs_mtime_ns,
        fs_size,
        expected_pages,
    )
    .await
    {
        return Ok(hit);
    }

    let key = (work_id.to_owned(), fs_mtime_ns, fs_size);
    let databases = databases.clone();
    let services = Arc::clone(services);
    let work_id_owned = work_id.to_owned();
    let format_owned = format.to_owned();
    let path_owned = fs_path.to_path_buf();

    MANIFEST_FLIGHT
        .do_work(key, move || async move {
            if let Ok(Some(hit)) = load_from_db(
                &databases.media,
                &work_id_owned,
                fs_mtime_ns,
                fs_size,
                expected_pages,
            )
            .await
            {
                return Ok::<_, String>(hit);
            }
            let manifest = if matches!(format_owned.as_str(), "pdf" | "xps" | "oxps") {
                probe_mupdf_manifest(&services, &path_owned, expected_pages).await
            } else {
                let path_for_probe = path_owned.clone();
                let fmt_for_probe = format_owned.clone();
                tokio::task::spawn_blocking(move || {
                    probe_manifest_blocking(&path_for_probe, &fmt_for_probe, expected_pages)
                })
                .await
                .map_err(|e| e.to_string())??
            };
            match save_to_db(
                &databases.media,
                &work_id_owned,
                fs_mtime_ns,
                fs_size,
                &manifest,
            )
            .await
            {
                Ok(()) => {
                    // The manifest cache is a committed media.db write; advance
                    // the write epoch so the batched fsync checkpointer covers it.
                    databases.bump_write_epoch();
                }
                Err(error) => {
                    tracing::warn!(
                        %error,
                        work_id = %work_id_owned,
                        "failed to persist page manifest cache"
                    );
                }
            }
            Ok(manifest)
        })
        .await
        .map_err(|err| {
            tracing::warn!(%err, work_id, "page manifest probe failed");
            ApiError::Internal
        })
}

/// Builds page entries from MuPDF media-box dimensions.
///
/// Pages beyond the probed list (or with a missing media box) fall back to
/// zero-sized placeholders so the manifest still matches `work.page_count`.
fn pages_from_dimensions(dims: &[(u32, u32)], expected_pages: u32) -> Vec<PageDim> {
    let total = if expected_pages > 0 {
        expected_pages
    } else {
        u32::try_from(dims.len()).unwrap_or(u32::MAX)
    };
    (0..total)
        .map(|idx| {
            let (width, height) = dims.get(idx as usize).copied().unwrap_or((0, 0));
            PageDim {
                idx,
                width,
                height,
                is_wide: is_wide_page(width, height),
                mime: if width > 0 && height > 0 {
                    "image/webp".to_owned()
                } else {
                    String::new()
                },
            }
        })
        .collect()
}

/// Probes PDF/XPS page boxes through the MuPDF worker without rasterizing.
///
/// Falls back to placeholder entries when MuPDF is unavailable or the document
/// cannot be opened, preserving the old "manifest still answers" behavior for
/// malformed files.
async fn probe_mupdf_manifest(
    services: &Arc<Services>,
    path: &Path,
    expected_pages: u32,
) -> ManifestCached {
    let mut dims = Vec::new();
    if let Some(mupdf) = services.mupdf.as_ref() {
        match mupdf.page_dimensions(path, expected_pages).await {
            Ok(probed) => dims = probed,
            Err(error) => tracing::warn!(
                %error,
                path = %path.display(),
                "mupdf page box probe failed; using placeholder manifest dimensions"
            ),
        }
    }
    ManifestCached {
        pages: pages_from_dimensions(&dims, expected_pages),
        reading_direction: "ltr".to_owned(),
    }
}

fn probe_manifest_blocking(
    path: &Path,
    format: &str,
    expected_pages: u32,
) -> Result<ManifestCached, String> {
    match format {
        "cbz" | "cbt" | "cbr" | "cb7" => probe_archive_dimensions(path),
        "img_dir" => probe_img_dir_dimensions(path),
        _ => Ok(ManifestCached {
            pages: pages_from_dimensions(&[], expected_pages),
            reading_direction: "ltr".to_owned(),
        }),
    }
}

fn probe_archive_dimensions(path: &Path) -> Result<ManifestCached, String> {
    let probed = probe_archive(path).map_err(|e| e.to_string())?;
    let reading_direction = if probed
        .comic_info
        .as_ref()
        .is_some_and(crate::formats::archives::ComicInfo::is_rtl_manga)
    {
        "rtl".to_owned()
    } else {
        "ltr".to_owned()
    };

    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut pages = Vec::with_capacity(probed.pages.len());
    let mut header_buf = vec![0u8; HEADER_PROBE_BYTES];

    for (pos, entry) in probed.pages.iter().enumerate() {
        let idx = u32::try_from(pos).unwrap_or(u32::MAX);
        let (width, height, mime) = match (probed.kind, entry.compression) {
            (ArchiveKind::Zip | ArchiveKind::Tar, EntryCompression::Stored)
                if entry.data_start > 0 =>
            {
                let to_read = usize::try_from(entry.uncompressed)
                    .unwrap_or(HEADER_PROBE_BYTES)
                    .min(HEADER_PROBE_BYTES);
                if to_read > 0
                    && file
                        .read_exact_at(&mut header_buf[..to_read], entry.data_start)
                        .is_ok()
                {
                    let mime = sniff_image_mime(&header_buf[..to_read], &entry.name);
                    let (w, h) = probe_dimensions(&header_buf[..to_read], mime).unwrap_or((0, 0));
                    (w, h, mime.to_owned())
                } else {
                    (0, 0, String::new())
                }
            }
            (ArchiveKind::Zip, EntryCompression::Deflated) if entry.data_start > 0 => {
                struct PreadSlice<'a> {
                    file: &'a std::fs::File,
                    offset: u64,
                    remaining: u64,
                }
                impl std::io::Read for PreadSlice<'_> {
                    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                        if self.remaining == 0 || buf.is_empty() {
                            return Ok(0);
                        }
                        let cap = usize::try_from(self.remaining).unwrap_or(usize::MAX);
                        let want = buf.len().min(cap);
                        let n = self.file.read_at(&mut buf[..want], self.offset)?;
                        self.offset = self.offset.saturating_add(n as u64);
                        self.remaining = self.remaining.saturating_sub(n as u64);
                        Ok(n)
                    }
                }
                if entry.compressed > 0 && entry.compressed <= 64 * 1024 * 1024 {
                    let reader = std::io::BufReader::with_capacity(
                        8192,
                        PreadSlice {
                            file: &file,
                            offset: entry.data_start,
                            remaining: entry.compressed,
                        },
                    );
                    let mut decoder = DeflateDecoder::new(reader);
                    let mut filled = 0;
                    while filled < HEADER_PROBE_BYTES {
                        match decoder.read(&mut header_buf[filled..]) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => filled += n,
                        }
                    }
                    let mime = sniff_image_mime(&header_buf[..filled], &entry.name);
                    let (w, h) = probe_dimensions(&header_buf[..filled], mime).unwrap_or((0, 0));
                    (w, h, mime.to_owned())
                } else {
                    (0, 0, String::new())
                }
            }
            _ => (0, 0, String::new()),
        };
        pages.push(PageDim {
            idx,
            width,
            height,
            is_wide: is_wide_page(width, height),
            mime,
        });
    }

    Ok(ManifestCached {
        pages,
        reading_direction,
    })
}

fn probe_img_dir_dimensions(path: &Path) -> Result<ManifestCached, String> {
    let dir = ImageDirAdapter::new()
        .scan(path)
        .map_err(|e| e.to_string())?;
    let mut pages = Vec::with_capacity(dir.pages.len());
    let mut header_buf = vec![0u8; HEADER_PROBE_BYTES];
    for (pos, page_path) in dir.pages.iter().enumerate() {
        let idx = u32::try_from(pos).unwrap_or(u32::MAX);
        let name = page_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("page.jpg");
        let (width, height, mime) = if let Ok(mut f) = File::open(page_path) {
            let n = f.read(&mut header_buf).unwrap_or(0);
            let mime = sniff_image_mime(&header_buf[..n], name);
            let (w, h) = probe_dimensions(&header_buf[..n], mime).unwrap_or((0, 0));
            (w, h, mime.to_owned())
        } else {
            (0, 0, String::new())
        };
        pages.push(PageDim {
            idx,
            width,
            height,
            is_wide: is_wide_page(width, height),
            mime,
        });
    }
    Ok(ManifestCached {
        pages,
        reading_direction: "ltr".to_owned(),
    })
}

async fn load_from_db(
    pool: &sqlx::sqlite::SqlitePool,
    work_id: &str,
    fs_mtime_ns: i64,
    fs_size: i64,
    expected_pages: u32,
) -> anyhow::Result<Option<ManifestCached>> {
    let rows = sqlx::query(
        "SELECT page_idx, width, height, mime, is_wide \
         FROM archive_entries \
         WHERE work_id = ?1 AND fs_mtime_ns = ?2 AND fs_size = ?3 \
         ORDER BY page_idx ASC",
    )
    .bind(work_id)
    .bind(fs_mtime_ns)
    .bind(fs_size)
    .fetch_all(pool)
    .await?;

    if rows.is_empty() || (expected_pages > 0 && rows.len() != expected_pages as usize) {
        return Ok(None);
    }

    let mut pages = Vec::with_capacity(rows.len());
    for row in rows {
        let idx = u32::try_from(row.try_get::<i64, _>("page_idx")?).unwrap_or(0);
        let width =
            u32::try_from(row.try_get::<Option<i64>, _>("width")?.unwrap_or(0)).unwrap_or(0);
        let height =
            u32::try_from(row.try_get::<Option<i64>, _>("height")?.unwrap_or(0)).unwrap_or(0);
        let mime: String = row.try_get("mime")?;
        let is_wide = row.try_get::<i64, _>("is_wide")? != 0;
        pages.push(PageDim {
            idx,
            width,
            height,
            is_wide,
            mime,
        });
    }

    let meta_key = format!("dir:{work_id}:{fs_mtime_ns}:{fs_size}");
    let reading_direction: String =
        sqlx::query_scalar::<_, String>("SELECT value FROM media_meta WHERE key = ?1")
            .bind(&meta_key)
            .fetch_optional(pool)
            .await?
            .unwrap_or_else(|| "ltr".to_owned());

    Ok(Some(ManifestCached {
        pages,
        reading_direction,
    }))
}

async fn save_to_db(
    pool: &sqlx::sqlite::SqlitePool,
    work_id: &str,
    fs_mtime_ns: i64,
    fs_size: i64,
    manifest: &ManifestCached,
) -> anyhow::Result<()> {
    let mut tx = pool.begin().await?;
    const INSERT: &str = "INSERT OR REPLACE INTO archive_entries \
         (work_id, page_idx, chapter_idx, entry_name, width, height, byte_size, fs_mtime_ns, fs_size, mime, is_wide) ";
    for chunk in manifest.pages.chunks(crate::db::INSERT_BATCH) {
        let mut query = sqlx::QueryBuilder::<sqlx::Sqlite>::new(INSERT);
        query.push_values(chunk, |mut values, page| {
            values
                .push_bind(work_id)
                .push_bind(i64::from(page.idx))
                .push_bind(1_i64)
                .push_bind("")
                .push_bind(i64::from(page.width))
                .push_bind(i64::from(page.height))
                .push_bind(0_i64)
                .push_bind(fs_mtime_ns)
                .push_bind(fs_size)
                .push_bind(&page.mime)
                .push_bind(i64::from(u8::from(page.is_wide)));
        });
        query.build().execute(&mut *tx).await?;
    }
    let meta_key = format!("dir:{work_id}:{fs_mtime_ns}:{fs_size}");
    sqlx::query("INSERT OR REPLACE INTO media_meta (key, value) VALUES (?1, ?2)")
        .bind(&meta_key)
        .bind(&manifest.reading_direction)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dim(idx: u32, w: u32, h: u32) -> PageDim {
        PageDim {
            idx,
            width: w,
            height: h,
            is_wide: is_wide_page(w, h),
            mime: "image/jpeg".to_owned(),
        }
    }

    #[test]
    fn pages_from_dimensions_preserves_spreads_and_pads_to_expected_count() {
        let pages = pages_from_dimensions(&[(612, 792), (2000, 1000)], 3);
        assert_eq!(pages.len(), 3);
        assert_eq!((pages[0].width, pages[0].height), (612, 792));
        assert!(!pages[0].is_wide);
        assert_eq!(pages[0].mime, "image/webp");
        assert!(pages[1].is_wide, "wide media box is detected");
        assert_eq!(pages[2].idx, 2);
        assert_eq!((pages[2].width, pages[2].height), (0, 0));
        assert!(pages[2].mime.is_empty());

        // A zero expected count uses the probed length; an empty probe pads.
        assert_eq!(pages_from_dimensions(&[(100, 200)], 0).len(), 1);
        let padded = pages_from_dimensions(&[], 4);
        assert_eq!(padded.len(), 4);
        assert!(
            padded
                .iter()
                .all(|page| page.width == 0 && page.height == 0)
        );
        assert!(padded.iter().all(|page| !page.is_wide));
    }

    #[test]
    fn compute_double_pairs_handles_cover_wide_and_odd_pages() {
        let dims = vec![
            dim(0, 1000, 1500),
            dim(1, 1000, 1500),
            dim(2, 1000, 1500),
            dim(3, 2200, 1500), // wide spread
            dim(4, 2200, 1500), // consecutive wide spread
            dim(5, 1000, 1500),
            dim(6, 1000, 1500),
            dim(7, 1000, 1500), // trailing odd page
        ];
        assert_eq!(
            compute_double_pairs(&dims, true),
            vec![vec![0], vec![1, 2], vec![3], vec![4], vec![5, 6], vec![7],]
        );
        assert_eq!(
            compute_double_pairs(&dims, false),
            vec![vec![0, 1], vec![2], vec![3], vec![4], vec![5, 6], vec![7],]
        );
        assert_eq!(
            compute_double_pairs(&[dim(0, 1000, 1500)], true),
            vec![vec![0]]
        );
        assert!(compute_double_pairs(&[], true).is_empty());
    }

    async fn manifest_test_pool() -> sqlx::SqlitePool {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("in-memory media db");
        sqlx::query(
            "CREATE TABLE archive_entries (work_id TEXT NOT NULL, page_idx INTEGER NOT NULL, \
             chapter_idx INTEGER NOT NULL DEFAULT 1, entry_name TEXT NOT NULL, width INTEGER, \
             height INTEGER, byte_size INTEGER, fs_mtime_ns INTEGER NOT NULL DEFAULT 0, \
             fs_size INTEGER NOT NULL DEFAULT 0, mime TEXT NOT NULL DEFAULT '', \
             is_wide INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (work_id, page_idx))",
        )
        .execute(&pool)
        .await
        .expect("archive_entries schema");
        sqlx::query("CREATE TABLE media_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
            .execute(&pool)
            .await
            .expect("media_meta schema");
        pool
    }

    #[tokio::test]
    async fn save_and_load_manifest_batches_pages_beyond_one_insert_chunk() {
        let pool = manifest_test_pool().await;
        let dims: Vec<(u32, u32)> = (0..70)
            .map(|idx| {
                if idx % 10 == 3 {
                    (2000, 1000)
                } else {
                    (1000, 1500)
                }
            })
            .collect();
        let manifest = ManifestCached {
            pages: pages_from_dimensions(&dims, 70),
            reading_direction: "rtl".to_owned(),
        };
        save_to_db(&pool, "work-batch", 111, 222, &manifest)
            .await
            .expect("save manifest");
        let loaded = load_from_db(&pool, "work-batch", 111, 222, 70)
            .await
            .expect("load manifest")
            .expect("cached manifest");
        assert_eq!(loaded.pages.len(), 70);
        assert_eq!(loaded.reading_direction, "rtl");
        assert_eq!(
            (loaded.pages[3].width, loaded.pages[3].height),
            (2000, 1000)
        );
        assert!(loaded.pages[3].is_wide);
        assert_eq!(loaded.pages[3].mime, "image/webp");
        assert_eq!(loaded.pages[69].idx, 69);
        // Version and page-count mismatches must be treated as cache misses.
        assert!(
            load_from_db(&pool, "work-batch", 999, 222, 70)
                .await
                .expect("version miss")
                .is_none()
        );
        assert!(
            load_from_db(&pool, "work-batch", 111, 222, 71)
                .await
                .expect("count miss")
                .is_none()
        );
    }
}
