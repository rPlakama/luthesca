//! Fixed-page comic archive adapters: `.cbz`/`.zip`, `.cbr`/`.rar`,
//! `.cb7`/`.7z`, `.cbt`/`.tar` (InitialIMPL.md §A.1.6, task T3.3).
//!
//! Threat T2 (Zip-Slip & decompression bomb) is enforced at listing time:
//! every entry name is validated (NUL, absolute, Windows drive, `..`) for the
//! whole archive, page entries are capped at [`MAX_PAGE_ENTRY_BYTES`] (64 MiB),
//! metadata parts at [`MAX_META_ENTRY_BYTES`] (16 MiB), and per-entry /
//! whole-archive compression ratios are capped before any decompression.
//!
//! `.zip` pages are read directly from the central directory; `.tar` pages by a
//! bounded sequential header scan. Solid `.rar`/`.7z` archives are unpacked
//! once into a caller-provided [`HotUnpackCache`] (512 MiB LRU) so later pages
//! are plain page-cache reads.
//!
//! Reader page reads reuse a bounded in-process [`FileCache`] of validated
//! [`ArchiveProbe`]s keyed by the container version (path + size + mtime), so
//! opening the second, tenth, ... page of a work skips the central-directory
//! listing/validation pass entirely; a rewritten container is a miss (see
//! [`PROBE_CACHE_MAX_ENTRIES`] / [`PROBE_CACHE_MAX_BYTES`]).
//!
//! Layout: `probes` (listing backends), `cache` (hot-unpack LRU), `unpack`
//! (solid-archive streaming extraction), `comic_info` (ComicInfo.xml parser).

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::images::{
    join_error, read_file_capped, read_stream_capped, render_page_bytes, sniff_image_mime,
};
use super::parse_cache::{FileCache, FileVersion};
use super::{
    AcceptCaps, CoverImage, FormatAdapter, FormatError, FormatResult, InspectedWork, PagePayload,
    Registry, RenderPipeline, WorkRecord, filename_title_fallback, natural_cmp,
};
use unpack::ensure_unpacked;

mod cache;
mod comic_info;
mod probes;
#[cfg(test)]
mod tests;
mod unpack;

pub use cache::HotUnpackCache;
pub use comic_info::{ComicInfo, parse_comic_info};
pub use probes::probe;

/// Uncompressed cap for one raster page (T2: `<= 64 MiB` image).
pub const MAX_PAGE_ENTRY_BYTES: u64 = 64 * 1024 * 1024;
/// Uncompressed cap for one metadata part (T2: `<= 16 MiB` XHTML).
pub const MAX_META_ENTRY_BYTES: u64 = 16 * 1024 * 1024;
/// Per-entry decompression-ratio cap (bomb guard, T2).
pub const MAX_ENTRY_RATIO: u64 = 400;
/// Whole-archive decompression-ratio cap (bomb guard, T2).
pub const MAX_TOTAL_RATIO: u64 = 500;
/// Whole-archive uncompressed cap (defensive resource cap).
pub const MAX_TOTAL_UNCOMPRESSED: u64 = 4 * 1024 * 1024 * 1024;
/// Default hot-unpack cache budget (blueprint: 512 MiB).
pub const HOT_UNPACK_BUDGET_BYTES: u64 = 512 * 1024 * 1024;

/// Default entry cap of the archive probe cache (reader page reads).
///
/// One probe is the validated entry listing of one container; the reference
/// collection's largest CBZ probe is well under 1 MiB, so 128 entries cover a
/// comfortable reader working set (a series binge) without pinning whole
/// libraries in memory.
pub const PROBE_CACHE_MAX_ENTRIES: usize = 128;
/// Default approximate-byte cap of the archive probe cache (32 MiB).
///
/// Both caps are enforced independently; least-recently-used probes are evicted
/// first and the most recently inserted probe is never evicted.
pub const PROBE_CACHE_MAX_BYTES: u64 = 32 * 1024 * 1024;

/// Bounded LRU of version-keyed archive probes shared by reader page reads.
type ProbeCache = FileCache<Arc<ArchiveProbe>>;

pub(crate) const PAGE_DIR: &str = "pages";
pub(crate) const CACHE_MARKER: &str = ".complete";
pub(crate) const STREAM_CHUNK: usize = 64 * 1024;
/// Bytes read for container-magic detection (matches the scanner classifier).
pub(crate) const MAX_MAGIC_PROBE_BYTES: usize = 512;

/// Archive container backend serving one concrete comic format id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArchiveKind {
    /// `.cbz` / generic `.zip` (pure-Rust `zip`).
    Zip,
    /// `.cbr` / generic `.rar` (in-process `libunrar`).
    Rar,
    /// `.cb7` / generic `.7z` (`sevenz-rust2`).
    SevenZ,
    /// `.cbt` / generic `.tar` (`tar`).
    Tar,
}

impl ArchiveKind {
    /// Detect the backend from a path extension.
    #[must_use]
    pub fn from_path(path: &Path) -> Option<Self> {
        Self::from_extension(&path.extension()?.to_str()?.to_ascii_lowercase())
    }

    /// Detect the backend from an extension without the leading dot.
    #[must_use]
    pub fn from_extension(extension: &str) -> Option<Self> {
        Some(match extension.to_ascii_lowercase().as_str() {
            "cbz" | "zip" => Self::Zip,
            "cbr" | "rar" => Self::Rar,
            "cb7" | "7z" => Self::SevenZ,
            "cbt" | "tar" => Self::Tar,
            _ => return None,
        })
    }

    /// Detect the backend from container magic bytes.
    ///
    /// Mirrors the scanner classifier (`scanner/fd/classify.rs`): the magic
    /// wins over the extension so a `.zip`/`.cbz` whose bytes are RAR/7z/tar
    /// is still served by the correct backend (§A.1.6 content detection).
    #[must_use]
    pub fn from_magic(head: &[u8]) -> Option<Self> {
        if head.starts_with(b"PK\x03\x04")
            || head.starts_with(b"PK\x05\x06")
            || head.starts_with(b"PK\x07\x08")
        {
            return Some(Self::Zip);
        }
        if head.starts_with(b"Rar!\x1a\x07") {
            return Some(Self::Rar);
        }
        if head.starts_with(b"7z\xbc\xaf\x27\x1c") {
            return Some(Self::SevenZ);
        }
        if head.len() > 262 && &head[257..262] == b"ustar" {
            return Some(Self::Tar);
        }
        None
    }

    /// Canonical `works.format` id served by this backend.
    #[must_use]
    pub fn format_id(self) -> &'static str {
        match self {
            Self::Zip => "cbz",
            Self::Rar => "cbr",
            Self::SevenZ => "cb7",
            Self::Tar => "cbt",
        }
    }
}

/// One archive file entry tracked during inspection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveEntryInfo {
    /// Entry path inside the archive (validated, never used as an fs path).
    pub name: String,
    /// Backend raw entry index (`zip`/`tar` random access).
    pub raw_index: usize,
    /// Declared uncompressed size.
    pub uncompressed: u64,
    /// Declared compressed size (`0` if the backend does not expose it).
    pub compressed: u64,
}

/// Result of listing and validating one archive without decompressing pages.
#[derive(Debug, Clone, PartialEq)]
pub struct ArchiveProbe {
    /// Backend that listed the container.
    pub kind: ArchiveKind,
    /// Raster page entries in natural order (page index space).
    pub pages: Vec<ArchiveEntryInfo>,
    /// Every file entry name (scanner media-vs-nonmedia classification input).
    pub entry_names: Vec<String>,
    /// Root `ComicInfo.xml` metadata (zip/tar backends).
    pub comic_info: Option<ComicInfo>,
    /// Sum of declared uncompressed sizes of all file entries.
    pub total_uncompressed: u64,
    /// Sum of declared compressed sizes of all file entries.
    pub total_compressed: u64,
}

impl ArchiveProbe {
    fn new(kind: ArchiveKind) -> Self {
        Self {
            kind,
            pages: Vec::new(),
            entry_names: Vec::new(),
            comic_info: None,
            total_uncompressed: 0,
            total_compressed: 0,
        }
    }

    fn note(&mut self, name: String, raw_index: usize, uncompressed: u64, compressed: u64) {
        self.total_uncompressed = self.total_uncompressed.saturating_add(uncompressed);
        self.total_compressed = self.total_compressed.saturating_add(compressed);
        if is_page_image_name(&name) {
            self.pages.push(ArchiveEntryInfo {
                name: name.clone(),
                raw_index,
                uncompressed,
                compressed,
            });
        }
        self.entry_names.push(name);
    }

    fn finish(&mut self) -> FormatResult<()> {
        self.pages.sort_by(|left, right| {
            natural_cmp(&left.name, &right.name).then_with(|| left.raw_index.cmp(&right.raw_index))
        });
        if self.pages.is_empty() {
            return Err(FormatError::invalid(
                "archive contains no raster image pages",
            ));
        }
        if self.total_uncompressed > MAX_TOTAL_UNCOMPRESSED {
            return Err(FormatError::too_large(format!(
                "archive declares {} uncompressed bytes above the {} byte cap",
                self.total_uncompressed, MAX_TOTAL_UNCOMPRESSED
            )));
        }
        if self.total_compressed > 0
            && self.total_uncompressed > self.total_compressed.saturating_mul(MAX_TOTAL_RATIO)
        {
            return Err(FormatError::too_large(format!(
                "archive compression ratio above the {MAX_TOTAL_RATIO}:1 cap"
            )));
        }
        Ok(())
    }

    /// Number of pages discovered.
    #[must_use]
    pub fn page_count(&self) -> u32 {
        u32::try_from(self.pages.len()).unwrap_or(u32::MAX)
    }
}

/// Archive adapter serving `cbz`/`cbr`/`cb7`/`cbt` through one shared cache.
#[derive(Debug)]
pub struct ArchiveAdapter {
    cache: Arc<HotUnpackCache>,
    probes: Arc<ProbeCache>,
}

impl ArchiveAdapter {
    /// Create the adapter with the blueprint 512 MiB hot-unpack budget.
    pub fn new(cache_root: impl Into<PathBuf>) -> FormatResult<Self> {
        Self::with_budget(cache_root, HOT_UNPACK_BUDGET_BYTES)
    }

    /// Create the adapter with an explicit hot-unpack budget (small hosts/tests).
    pub fn with_budget(cache_root: impl Into<PathBuf>, budget: u64) -> FormatResult<Self> {
        Self::with_probe_cache_caps(
            cache_root,
            budget,
            PROBE_CACHE_MAX_ENTRIES,
            PROBE_CACHE_MAX_BYTES,
        )
    }

    /// Create the adapter with explicit hot-unpack and probe-cache caps.
    pub(crate) fn with_probe_cache_caps(
        cache_root: impl Into<PathBuf>,
        budget: u64,
        probe_entries: usize,
        probe_bytes: u64,
    ) -> FormatResult<Self> {
        Ok(Self {
            cache: Arc::new(HotUnpackCache::new(cache_root, budget)?),
            probes: Arc::new(FileCache::new("archive-probe", probe_entries, probe_bytes)),
        })
    }

    /// Shared hot-unpack cache (telemetry/tests).
    #[must_use]
    pub fn cache(&self) -> &HotUnpackCache {
        &self.cache
    }

    /// Probe-cache counters (tests).
    #[cfg(test)]
    #[must_use]
    pub(crate) fn probe_cache_stats(&self) -> super::parse_cache::CacheStats {
        self.probes.stats()
    }
}

/// Register one archive adapter under all four comic archive format ids.
///
/// The integration layer calls this once at startup with the configured cache
/// directory; aliases route `cbr`/`cb7`/`cbt` works to the same instance.
pub fn register_archive_adapters(
    registry: &Registry,
    cache_root: impl Into<PathBuf>,
) -> FormatResult<()> {
    let adapter: Arc<dyn FormatAdapter> = Arc::new(ArchiveAdapter::new(cache_root)?);
    registry.register(Arc::clone(&adapter));
    for alias in ["cbr", "cb7", "cbt"] {
        registry.register_alias(alias, Arc::clone(&adapter));
    }
    for extension in ["zip", "rar", "7z", "tar"] {
        registry.register_extension(extension, Arc::clone(&adapter));
    }
    Ok(())
}

#[async_trait::async_trait]
impl FormatAdapter for ArchiveAdapter {
    fn format_id(&self) -> &'static str {
        "cbz"
    }

    fn pipeline(&self) -> RenderPipeline {
        RenderPipeline::Pages
    }

    async fn inspect(&self, path: &Path) -> FormatResult<InspectedWork> {
        let path = path.to_path_buf();
        let probes = Arc::clone(&self.probes);
        tokio::task::spawn_blocking(move || inspect_archive(&path, &probes))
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
        let cache = Arc::clone(&self.cache);
        let probes = Arc::clone(&self.probes);
        let accept = *accept;
        tokio::task::spawn_blocking(move || {
            read_archive_page(&path, page_idx, &accept, &cache, &probes)
        })
        .await
        .map_err(join_error)?
    }
}

fn inspect_archive(path: &Path, probes: &ProbeCache) -> FormatResult<InspectedWork> {
    let probe = cached_probe(path, probes)?;
    // Solid RAR backends can only be read sequentially and the listing pass
    // cannot see inside the entries, so ComicInfo metadata + the first-page
    // cover are extracted here in one bounded, best-effort streaming pass.
    // A failure only costs the cover/metadata, never the work itself.
    let mut solid_extras = probes::RarExtras::default();
    if matches!(probe.kind, ArchiveKind::Rar | ArchiveKind::SevenZ) {
        let cover_target = probe.pages.first().map(|page| page.name.as_str());
        let info_target = probe
            .entry_names
            .iter()
            .find(|name| is_comic_info_name(name))
            .map(String::as_str);
        let extracted = match probe.kind {
            ArchiveKind::Rar => probes::extract_rar_extras(path, cover_target, info_target),
            ArchiveKind::SevenZ => probes::extract_sevenz_extras(path, cover_target, info_target),
            ArchiveKind::Zip | ArchiveKind::Tar => Ok(probes::RarExtras::default()),
        };
        match extracted {
            Ok(extras) => solid_extras = extras,
            Err(error) => {
                tracing::debug!(path = %path.display(), %error, "solid archive extras pass skipped");
            }
        }
    }
    let comic_info = probe
        .comic_info
        .as_ref()
        .or(solid_extras.comic_info.as_ref());
    let title = comic_info
        .and_then(|info| info.title.clone())
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| filename_title_fallback(path));
    let mut work = InspectedWork::new(probe.kind.format_id(), RenderPipeline::Pages, title);
    work.page_count = probe.page_count();
    if let Some(info) = comic_info {
        work.author = info.writer.clone().filter(|author| !author.is_empty());
        work.series_title = info.series.clone().filter(|series| !series.is_empty());
        work.series_order = info
            .number
            .as_deref()
            .or(info.volume.as_deref())
            .and_then(|number| number.trim().parse::<f32>().ok());
        work.summary = info.summary.clone().filter(|summary| !summary.is_empty());
        work.tags = info.tag_list();
        work.language = info.language_tag();
    }
    if let Some(cover) = solid_extras.cover {
        let mime = sniff_image_mime(&cover, "");
        work.cover = Some(CoverImage::new(cover, mime));
    } else if matches!(probe.kind, ArchiveKind::Zip | ArchiveKind::Tar)
        && let Some(first) = probe.pages.first()
        && let Ok(cover) = read_direct_page(path, probe.kind, first)
    {
        // A broken first page must not make the whole work un-indexable.
        let mime = sniff_image_mime(&cover, &first.name);
        work.cover = Some(CoverImage::new(cover, mime));
    }
    Ok(work)
}

// ---------------------------------------------------------------------------
// Page reads.
// ---------------------------------------------------------------------------

fn read_archive_page(
    path: &Path,
    page_idx: u32,
    accept: &AcceptCaps,
    cache: &HotUnpackCache,
    probes: &ProbeCache,
) -> FormatResult<PagePayload> {
    let probe = cached_probe(path, probes)?;
    let page_count = probe.page_count();
    let Some(page) = probe.pages.get(page_idx as usize) else {
        return Err(FormatError::PageOutOfRange {
            page_idx,
            page_count,
        });
    };
    let bytes = match probe.kind {
        ArchiveKind::Zip | ArchiveKind::Tar => read_direct_page(path, probe.kind, page)?,
        ArchiveKind::Rar | ArchiveKind::SevenZ => {
            // A concurrent reader can evict the work between `ensure_unpacked`
            // and the page open; re-unpack once on ENOENT instead of failing.
            let mut directory = ensure_unpacked(path, probe.kind, &probe.pages, cache)?;
            let mut retried = false;
            loop {
                let page_path = directory.join(PAGE_DIR).join(page_file_name(page_idx));
                match read_file_capped(&page_path, MAX_PAGE_ENTRY_BYTES) {
                    Ok(bytes) => break bytes,
                    Err(FormatError::Io(error))
                        if error.kind() == std::io::ErrorKind::NotFound && !retried =>
                    {
                        retried = true;
                        directory = ensure_unpacked(path, probe.kind, &probe.pages, cache)?;
                    }
                    Err(error) => return Err(error),
                }
            }
        }
    };
    let rendered = render_page_bytes(&bytes, &page.name, accept)?;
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
// Probe cache.
// ---------------------------------------------------------------------------

/// Return the validated listing of `path`, reusing a cached probe when the
/// container version (path + size + mtime) is unchanged.
///
/// A miss runs the exact same [`probe`] the reader always ran, so behavior is
/// identical when the cache is cold; the entry is only inserted when the
/// container did not change while it was being listed. Errors are never cached.
fn cached_probe(path: &Path, cache: &ProbeCache) -> FormatResult<Arc<ArchiveProbe>> {
    let version = FileVersion::capture(path).ok();
    if let Some(version) = version.as_ref()
        && let Some(probe) = cache.get(version)
    {
        return Ok(probe);
    }
    let probe = Arc::new(probe(path)?);
    if let Some(version) = version
        && FileVersion::capture(path).ok().as_ref() == Some(&version)
    {
        cache.insert(version, Arc::clone(&probe), probe_weight_bytes(&probe));
    }
    Ok(probe)
}

/// Approximate resident bytes of one probe, for the cache's byte budget.
fn probe_weight_bytes(probe: &ArchiveProbe) -> u64 {
    let mut bytes = 256_u64
        .saturating_add(weight_of_len(probe.entry_names.len(), 40))
        .saturating_add(weight_of_len(probe.pages.len(), 64));
    for name in &probe.entry_names {
        bytes = bytes.saturating_add(u64::try_from(name.len()).unwrap_or(u64::MAX));
    }
    for page in &probe.pages {
        bytes = bytes.saturating_add(u64::try_from(page.name.len()).unwrap_or(u64::MAX));
    }
    if let Some(info) = &probe.comic_info {
        for field in [
            &info.title,
            &info.series,
            &info.number,
            &info.volume,
            &info.writer,
            &info.summary,
            &info.genre,
            &info.tags,
            &info.language,
        ] {
            if let Some(value) = field.as_deref() {
                bytes = bytes.saturating_add(u64::try_from(value.len()).unwrap_or(u64::MAX));
            }
        }
    }
    bytes
}

fn weight_of_len(count: usize, per_entry: u64) -> u64 {
    u64::try_from(count)
        .unwrap_or(u64::MAX)
        .saturating_mul(per_entry)
}

fn read_direct_page(
    path: &Path,
    kind: ArchiveKind,
    page: &ArchiveEntryInfo,
) -> FormatResult<Vec<u8>> {
    match kind {
        ArchiveKind::Zip => {
            let file = File::open(path).map_err(FormatError::Io)?;
            let mut archive = zip::ZipArchive::new(file)
                .map_err(|error| FormatError::invalid(format!("{}: {error}", path.display())))?;
            let mut entry = archive
                .by_index(page.raw_index)
                .map_err(|error| FormatError::invalid(format!("{}: {error}", path.display())))?;
            read_stream_capped(&mut entry, MAX_PAGE_ENTRY_BYTES, path)
        }
        ArchiveKind::Tar => {
            let file = File::open(path).map_err(FormatError::Io)?;
            let mut archive = tar::Archive::new(file);
            for (index, entry) in archive.entries().map_err(FormatError::Io)?.enumerate() {
                if index != page.raw_index {
                    continue;
                }
                let mut entry = entry.map_err(FormatError::Io)?;
                return read_stream_capped(&mut entry, MAX_PAGE_ENTRY_BYTES, path);
            }
            Err(FormatError::invalid(format!(
                "tar entry {} disappeared between listing and read",
                page.name
            )))
        }
        ArchiveKind::Rar | ArchiveKind::SevenZ => Err(FormatError::Unsupported(
            "solid backend has no random access".to_owned(),
        )),
    }
}

// ---------------------------------------------------------------------------
// Validation / metadata.
// ---------------------------------------------------------------------------

/// Reject archive entry names that escape the archive root (T2 Zip-Slip).
///
/// Rejected: NUL bytes, absolute paths, Windows drive prefixes, and `..`
/// components under either separator.
pub fn validate_entry_name(name: &str) -> FormatResult<()> {
    if name.is_empty() {
        return Err(FormatError::PathTraversal(
            "empty archive entry name".to_owned(),
        ));
    }
    if name.contains('\0') {
        return Err(FormatError::PathTraversal(format!(
            "NUL in entry name {name:?}"
        )));
    }
    if name.starts_with('/') || name.starts_with('\\') {
        return Err(FormatError::PathTraversal(format!(
            "absolute entry path {name}"
        )));
    }
    let bytes = name.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return Err(FormatError::PathTraversal(format!(
            "drive-prefixed entry path {name}"
        )));
    }
    if name.split(['/', '\\']).any(|component| component == "..") {
        return Err(FormatError::PathTraversal(format!(
            "parent traversal in entry path {name}"
        )));
    }
    Ok(())
}

fn check_entry_limits(name: &str, uncompressed: u64, compressed: u64) -> FormatResult<()> {
    let page = is_page_image_name(name);
    let cap = if page {
        MAX_PAGE_ENTRY_BYTES
    } else {
        MAX_META_ENTRY_BYTES
    };
    if uncompressed > cap && (page || is_meta_name(name)) {
        return Err(FormatError::too_large(format!(
            "entry {name} declares {uncompressed} bytes above the {cap} byte cap"
        )));
    }
    if page
        && compressed > 0
        && uncompressed > 1024 * 1024
        && uncompressed > compressed.saturating_mul(MAX_ENTRY_RATIO)
    {
        return Err(FormatError::too_large(format!(
            "entry {name} compression ratio above the {MAX_ENTRY_RATIO}:1 cap"
        )));
    }
    Ok(())
}

fn is_page_image_name(name: &str) -> bool {
    super::images::is_page_image_name(name)
}

fn is_meta_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".xml") || lower.ends_with(".xhtml") || lower.ends_with(".fb2")
}

fn is_comic_info_name(name: &str) -> bool {
    name.rsplit(['/', '\\'])
        .next()
        .is_some_and(|basename| basename.eq_ignore_ascii_case("ComicInfo.xml"))
}

fn page_file_name(ordinal: u32) -> String {
    format!("{ordinal:06}.bin")
}

fn map_unrar_error(error: unrar::error::UnrarError) -> FormatError {
    FormatError::invalid(format!("unrar: {error}"))
}
