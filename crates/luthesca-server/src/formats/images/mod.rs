//! Fixed-page raster adapters: loose image files and `img_dir` directories.
//!
//! The `img_dir` grouping heuristic is: a directory whose files contain at
//! least [`MIN_SEQUENTIAL_IMAGES`] raster images (natural-sorted) is a work;
//! `Cover.*` files are cover candidates and never pages (blueprint §A.1.6).
//!
//! Layout: `raster` (MIME sniffing, decode/transcode, capped reads),
//! `cache` (byte-accounted 256 MiB rendered-tile LRU shared with MuPDF/DjVu).
//! The raster helpers are re-exported for the sibling fixed-page adapters.

use std::fs;
use std::path::{Path, PathBuf};

use std::sync::Arc;

use super::parse_cache::{FileCache, FileVersion};
use super::{
    AcceptCaps, CoverImage, FormatAdapter, FormatError, FormatResult, InspectedWork, PagePayload,
    Registry, RenderPipeline, WorkRecord, natural_cmp,
};

mod cache;
mod raster;
#[cfg(test)]
mod tests;

pub use cache::{Tile, TileCache};
#[cfg(test)]
pub(crate) use raster::render_page_bytes;
pub(crate) use raster::{
    decode_jxl, encode_dynamic, is_jxl_bytes, is_page_image_name, jxl_dimensions, probe_dimensions,
    read_file_capped, read_stream_capped, render_page_bytes_cached, rendered_page_key,
    sniff_image_mime,
};

use raster::MAX_SOURCE_BYTES;

/// Minimum raster files before a directory is treated as an `img_dir` work.
pub const MIN_SEQUENTIAL_IMAGES: usize = 2;

/// Largest cover file surfaced through [`super::CoverImage`] during `inspect`.
pub const MAX_COVER_BYTES: u64 = 64 * 1024 * 1024;

/// Prefix of cover files excluded from `img_dir` pages (`Cover.jpg`, `cover.png`).
const COVER_PREFIX: &str = "cover";

/// A directory (or single file) of raster pages, natural-sorted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageDir {
    /// Root directory (`fs_path` of an `img_dir` work).
    pub root: PathBuf,
    /// Raster pages in natural order; `Cover.*` files are excluded.
    pub pages: Vec<PathBuf>,
    /// Cover candidate (`Cover.*` preferred, else the first page).
    pub cover: Option<PathBuf>,
}

impl ImageDir {
    /// Total page count.
    #[must_use]
    pub fn page_count(&self) -> u32 {
        u32::try_from(self.pages.len()).unwrap_or(u32::MAX)
    }
}

/// `img_dir` adapter: a directory of ==2 raster pages, or a single image file.
///
/// The scanner classifies parent directories/paths before this adapter is
/// reached; `inspect` merely re-reads the directory to build the page list and
/// the cover.
const DIR_CACHE_MAX_ENTRIES: usize = 64;
const DIR_CACHE_MAX_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Debug)]
pub struct ImageDirAdapter {
    dir_cache: Arc<FileCache<Arc<ImageDir>>>,
}

impl Default for ImageDirAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl ImageDirAdapter {
    /// Create the adapter.
    #[must_use]
    pub fn new() -> Self {
        Self {
            dir_cache: Arc::new(FileCache::new(
                "img_dir",
                DIR_CACHE_MAX_ENTRIES,
                DIR_CACHE_MAX_BYTES,
            )),
        }
    }

    /// Build the natural-sorted page list of one `img_dir` work (synchronous).
    pub fn scan(&self, path: &Path) -> FormatResult<ImageDir> {
        if path.is_dir() {
            scan_image_dir(path)
        } else {
            scan_single_image(path)
        }
    }
}

/// Convert a `spawn_blocking` join error into a format error.
pub(crate) fn join_error(error: tokio::task::JoinError) -> FormatError {
    FormatError::Other(anyhow::Error::new(error))
}

/// Register the content-detected `img_dir` adapter.
pub fn register_image_dir_adapter(registry: &Registry) -> FormatResult<()> {
    registry.register(Arc::new(ImageDirAdapter::new()));
    Ok(())
}

#[async_trait::async_trait]
impl FormatAdapter for ImageDirAdapter {
    fn format_id(&self) -> &'static str {
        "img_dir"
    }

    fn pipeline(&self) -> RenderPipeline {
        RenderPipeline::Pages
    }

    async fn inspect(&self, path: &Path) -> FormatResult<InspectedWork> {
        let path = path.to_path_buf();
        tokio::task::spawn_blocking(move || inspect_images(&path))
            .await
            .map_err(join_error)?
    }

    async fn read_page(
        &self,
        work: &WorkRecord,
        page_idx: u32,
        accept: &AcceptCaps,
    ) -> FormatResult<PagePayload> {
        let path = work.fs_path.clone();
        let accept = *accept;
        let dir_cache = Arc::clone(&self.dir_cache);
        tokio::task::spawn_blocking(move || read_image_page(&path, page_idx, &accept, &dir_cache))
            .await
            .map_err(join_error)?
    }
}

// ---------------------------------------------------------------------------
// Directory / file scanning.
// ---------------------------------------------------------------------------

fn scan_image_dir(dir: &Path) -> FormatResult<ImageDir> {
    let metadata = fs::metadata(dir).map_err(FormatError::Io)?;
    if !metadata.is_dir() {
        return Err(FormatError::invalid(format!(
            "{} is not an image directory",
            dir.display()
        )));
    }
    let mut pages = Vec::new();
    let mut covers = Vec::new();
    for entry in fs::read_dir(dir).map_err(FormatError::Io)? {
        let entry = entry.map_err(FormatError::Io)?;
        let file_type = entry.file_type().map_err(FormatError::Io)?;
        if !file_type.is_file() {
            continue;
        }
        let path = entry.path();
        let name = file_name_lossy(&path);
        if !is_page_image_name(&name) {
            continue;
        }
        if is_cover_name(&name) {
            covers.push(path);
        } else {
            pages.push(path);
        }
    }
    sort_paths_naturally(&mut pages);
    sort_paths_naturally(&mut covers);
    if pages.len() < MIN_SEQUENTIAL_IMAGES {
        return Err(FormatError::invalid(format!(
            "image directory {} contains {} page image(s); at least {} sequential images required",
            dir.display(),
            pages.len(),
            MIN_SEQUENTIAL_IMAGES
        )));
    }
    let cover = covers.into_iter().next().or_else(|| pages.first().cloned());
    Ok(ImageDir {
        root: dir.to_path_buf(),
        pages,
        cover,
    })
}

fn scan_single_image(path: &Path) -> FormatResult<ImageDir> {
    let metadata = fs::metadata(path).map_err(FormatError::Io)?;
    if !metadata.is_file() {
        return Err(FormatError::invalid(format!(
            "{} is neither an image file nor an image directory",
            path.display()
        )));
    }
    let name = file_name_lossy(path);
    if !is_page_image_name(&name) {
        return Err(FormatError::Unsupported(format!(
            "not a raster image: {name}"
        )));
    }
    Ok(ImageDir {
        root: path.to_path_buf(),
        pages: vec![path.to_path_buf()],
        cover: Some(path.to_path_buf()),
    })
}

fn inspect_images(path: &Path) -> FormatResult<InspectedWork> {
    let images = ImageDirAdapter::new().scan(path)?;
    let title = if path.is_dir() {
        file_name_lossy(path)
    } else {
        file_stem_lossy(path)
    };
    let mut work = InspectedWork::new("img_dir", RenderPipeline::Pages, title);
    work.page_count = images.page_count();
    if let Some(cover_path) = images.cover.as_deref() {
        let bytes = read_file_capped(cover_path, MAX_COVER_BYTES)?;
        let name = file_name_lossy(cover_path);
        let mime = sniff_image_mime(&bytes, &name);
        work.cover = Some(CoverImage::new(bytes, mime));
    }
    Ok(work)
}

fn read_image_page(
    path: &Path,
    page_idx: u32,
    accept: &AcceptCaps,
    dir_cache: &FileCache<Arc<ImageDir>>,
) -> FormatResult<PagePayload> {
    let version = FileVersion::capture(path)?;
    let images = if let Some(hit) = dir_cache.get(&version) {
        hit
    } else {
        let scanned = Arc::new(ImageDirAdapter::new().scan(path)?);
        let approx_bytes = u64::try_from(scanned.pages.len())
            .unwrap_or(0)
            .saturating_mul(128);
        dir_cache.insert(version, Arc::clone(&scanned), approx_bytes);
        scanned
    };
    let page_count = images.page_count();
    let Some(page_path) = images.pages.get(page_idx as usize) else {
        return Err(FormatError::PageOutOfRange {
            page_idx,
            page_count,
        });
    };
    let bytes = read_file_capped(page_path, MAX_SOURCE_BYTES)?;
    let name = file_name_lossy(page_path);
    let key = rendered_page_key(page_path, page_idx, accept);
    let rendered = render_page_bytes_cached(key.as_deref(), &bytes, &name, accept)?;
    Ok(PagePayload::new(
        page_idx,
        rendered.bytes,
        rendered.mime,
        rendered.width,
        rendered.height,
        page_count,
    ))
}

// ---------------------------------------------------------------------------
// Small path helpers.
// ---------------------------------------------------------------------------

fn is_cover_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == COVER_PREFIX || lower.starts_with("cover.")
}

fn file_name_lossy(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

fn file_stem_lossy(path: &Path) -> String {
    path.file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .filter(|stem| !stem.is_empty())
        .unwrap_or_else(|| "Untitled".to_owned())
}

fn sort_paths_naturally(paths: &mut [PathBuf]) {
    paths.sort_by(|left, right| {
        natural_cmp(&file_name_lossy(left), &file_name_lossy(right)).then_with(|| left.cmp(right))
    });
}

// `ErrorKind` is only used by tests that build broken fixture files.
