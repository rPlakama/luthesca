//! DjVu fixed-page adapter (`.djvu` / `.djv`) via the Nix `djvulibre` CLIs
//! (`ddjvu` rasterizer, `djvused` page count / outline), task T3.3.
//!
//! Every subprocess is spawned with an async-signal-safe `pre_exec` hook that
//! marks inherited descriptors close-on-exec (`close_range`) and demotes the
//! child to `SCHED_IDLE` + `IOPRIO_CLASS_IDLE` best effort (InitialIMPL.md
//! §A.1.1, subprocess rules). Missing binaries produce a typed
//! [`FormatError::Unsupported`] instead of an opaque I/O failure.
//!
//! Rasterized pages are encoded to the client-preferred MIME (WebP/PNG/JPEG)
//! and cached in the shared 256 MiB [`TileCache`].

use std::collections::HashMap;
use std::fs;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use parking_lot::Mutex;

use super::images::{Tile, TileCache, encode_dynamic};
use super::types::MIME_PNG;
use super::{
    AcceptCaps, CoverImage, FormatAdapter, FormatError, FormatResult, InspectedWork, PagePayload,
    Registry, RenderPipeline, TocEntry, WorkRecord,
};

/// Long-edge raster target for served DjVu pages.
const RENDER_TARGET_EDGE: u32 = 2400;
/// Lower bound for an explicitly small `AcceptCaps::max_edge`.
const RENDER_MIN_EDGE: u32 = 256;
/// Largest edge rasterized for an `inspect` cover.
const COVER_TARGET_EDGE: u32 = 1600;
/// Hard cap on one `ddjvu` PPM payload (decompression-bomb guard).
const MAX_RASTER_BYTES: u64 = 256 * 1024 * 1024;
/// Hard cap on `djvused` script output (page count / outline).
const MAX_SCRIPT_BYTES: u64 = 4 * 1024 * 1024;
/// Maximum outline entries mapped into the catalog TOC.
const MAX_TOC_ENTRIES: usize = 512;

/// Resolved `djvulibre` executables.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DjvuTools {
    /// `ddjvu` rasterizer.
    pub ddjvu: PathBuf,
    /// `djvused` page/outline inspector.
    pub djvused: PathBuf,
}

impl DjvuTools {
    /// Build explicit tool paths (tests, pinned deployments).
    #[must_use]
    pub fn with_paths(ddjvu: impl Into<PathBuf>, djvused: impl Into<PathBuf>) -> Self {
        Self {
            ddjvu: ddjvu.into(),
            djvused: djvused.into(),
        }
    }

    /// Locate `ddjvu`/`djvused` on `PATH`.
    ///
    /// Returns [`FormatError::Unsupported`] when either binary is missing so
    /// callers can degrade with a typed error instead of an opaque `ENOENT`.
    pub fn discover() -> FormatResult<Self> {
        let ddjvu = which("ddjvu").ok_or_else(missing_djvulibre)?;
        let djvused = which("djvused").ok_or_else(missing_djvulibre)?;
        Ok(Self { ddjvu, djvused })
    }

    /// Whether both configured binaries exist.
    #[must_use]
    pub fn is_available(&self) -> bool {
        self.ddjvu.is_file() && self.djvused.is_file()
    }
}

fn missing_djvulibre() -> FormatError {
    FormatError::Unsupported(
        "DjVuLibre (`ddjvu`/`djvused`) was not found on PATH; install the djvulibre package"
            .to_owned(),
    )
}

fn which(binary: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for directory in std::env::split_paths(&path) {
        let candidate = directory.join(binary);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Maximum cached `(path+mtime+size) -> page_count` entries for DjVu files.
const MAX_PAGE_COUNT_ENTRIES: usize = 2048;

/// Fixed-page DjVu adapter backed by the `djvulibre` command line tools.
#[derive(Debug)]
pub struct DjvuAdapter {
    tools: DjvuTools,
    tiles: Arc<TileCache>,
    page_counts: Mutex<HashMap<String, u32>>,
}

impl DjvuAdapter {
    /// Discover `djvulibre` and create the adapter.
    pub fn new() -> FormatResult<Self> {
        Ok(Self::with_tools(DjvuTools::discover()?))
    }

    /// Create the adapter with explicit tool paths and a private tile cache.
    #[must_use]
    pub fn with_tools(tools: DjvuTools) -> Self {
        Self::with_tools_and_cache(tools, Arc::new(TileCache::with_default_budget()))
    }

    /// Create the adapter with explicit tool paths and a caller-provided tile
    /// cache (share it with `MupdfAdapter::with_tile_cache` for the blueprint's
    /// single 256 MiB raster cache).
    #[must_use]
    pub fn with_tools_and_cache(tools: DjvuTools, tiles: Arc<TileCache>) -> Self {
        Self {
            tools,
            tiles,
            page_counts: Mutex::new(HashMap::new()),
        }
    }

    /// Render one page at an explicit long-edge pixel target.
    pub async fn render_page_at(
        &self,
        path: &Path,
        page_idx: u32,
        long_edge: u32,
        accept: &AcceptCaps,
    ) -> FormatResult<PagePayload> {
        let edge = Some(long_edge.clamp(RENDER_MIN_EDGE, RENDER_TARGET_EDGE));
        self.render_page(path, page_idx, accept, edge).await
    }

    fn tool_present(&self, program: &Path) -> FormatResult<()> {
        if program.is_file() {
            Ok(())
        } else {
            Err(FormatError::Unsupported(format!(
                "DjVuLibre tool not found: {}",
                program.display()
            )))
        }
    }

    async fn run_capture(
        &self,
        program: &Path,
        args: &[String],
        limit: u64,
    ) -> FormatResult<Vec<u8>> {
        self.tool_present(program)?;
        let program = program.to_path_buf();
        let args = args.to_vec();
        tokio::task::spawn_blocking(move || run_capture_blocking(&program, &args, limit))
            .await
            .map_err(super::images::join_error)?
    }

    fn script_args(script: &str, path: &Path) -> Vec<String> {
        vec![
            "-e".to_owned(),
            script.to_owned(),
            path.to_string_lossy().into_owned(),
        ]
    }

    async fn page_count(&self, path: &Path) -> FormatResult<u32> {
        let bytes = self
            .run_capture(
                &self.tools.djvused,
                &Self::script_args("n", path),
                MAX_SCRIPT_BYTES,
            )
            .await?;
        let text = String::from_utf8_lossy(&bytes);
        text.split_whitespace()
            .next()
            .and_then(|token| token.parse::<u32>().ok())
            .filter(|count| *count > 0)
            .ok_or_else(|| FormatError::invalid("djvused did not report a page count"))
    }

    async fn outline(&self, path: &Path) -> FormatResult<Vec<TocEntry>> {
        let bytes = self
            .run_capture(
                &self.tools.djvused,
                &Self::script_args("print-outline", path),
                MAX_SCRIPT_BYTES,
            )
            .await?;
        Ok(parse_outline(&String::from_utf8_lossy(&bytes)))
    }

    async fn cache_key(&self, path: &Path) -> FormatResult<String> {
        let metadata = fs::metadata(path).map_err(FormatError::Io)?;
        let modified = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0u128, |duration| duration.as_nanos());
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for byte in path.as_os_str().as_encoded_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x100_0000_01b3);
        }
        hash ^= metadata.len().rotate_left(17);
        hash = hash.rotate_left(23) ^ (modified as u64);
        Ok(format!("{hash:016x}"))
    }

    async fn rasterize(
        &self,
        path: &Path,
        page_idx: u32,
        edge: u32,
    ) -> FormatResult<image::DynamicImage> {
        let page = page_idx.saturating_add(1).to_string();
        let size = format!("{edge}x{edge}");
        let args = vec![
            "-format=ppm".to_owned(),
            format!("-page={page}"),
            format!("-size={size}"),
            path.to_string_lossy().into_owned(),
            "-".to_owned(),
        ];
        let bytes = self
            .run_capture(&self.tools.ddjvu, &args, MAX_RASTER_BYTES)
            .await?;
        parse_ppm(&bytes)
    }

    async fn render_page(
        &self,
        path: &Path,
        page_idx: u32,
        accept: &AcceptCaps,
        edge_override: Option<u32>,
    ) -> FormatResult<PagePayload> {
        let key = self.cache_key(path).await?;
        let mime = accept.preferred_image_mime();
        let edge = edge_override
            .unwrap_or_else(|| accept.max_edge.clamp(RENDER_MIN_EDGE, RENDER_TARGET_EDGE));
        let tile_key = format!("{key}#{page_idx}#{mime}#{edge}");
        let cached_count = self.page_counts.lock().get(&key).copied();
        if let (Some(page_count), Some(tile)) = (cached_count, self.tiles.get(&tile_key)) {
            return Ok(PagePayload::new(
                page_idx,
                tile.bytes.as_ref().clone(),
                tile.mime,
                tile.width,
                tile.height,
                page_count,
            ));
        }
        let page_count = match cached_count {
            Some(count) => count,
            None => {
                let count = self.page_count(path).await?;
                let mut map = self.page_counts.lock();
                if map.len() >= MAX_PAGE_COUNT_ENTRIES {
                    map.clear();
                }
                map.insert(key.clone(), count);
                count
            }
        };
        if page_idx >= page_count {
            return Err(FormatError::PageOutOfRange {
                page_idx,
                page_count,
            });
        }
        if let Some(tile) = self.tiles.get(&tile_key) {
            return Ok(PagePayload::new(
                page_idx,
                tile.bytes.as_ref().clone(),
                tile.mime,
                tile.width,
                tile.height,
                page_count,
            ));
        }
        let image = self.rasterize(path, page_idx, edge).await?;
        let (width, height) = (image.width(), image.height());
        let bytes = encode_dynamic(&image, mime)?;
        self.tiles.insert(
            tile_key,
            Tile {
                bytes: Arc::new(bytes.clone()),
                mime,
                width,
                height,
            },
        );
        Ok(PagePayload::new(
            page_idx, bytes, mime, width, height, page_count,
        ))
    }
}

/// Register the DjVu adapter (maps the `djvu`/`djv` extensions).
pub fn register_djvu_adapter(registry: &Registry) -> FormatResult<()> {
    register_djvu_adapter_with_cache(registry, Arc::new(TileCache::with_default_budget()))
}

/// Register the DjVu adapter with a shared (MuPDF + DjVu) tile cache.
pub fn register_djvu_adapter_with_cache(
    registry: &Registry,
    tiles: Arc<TileCache>,
) -> FormatResult<()> {
    registry.register(Arc::new(DjvuAdapter::with_tools_and_cache(
        DjvuTools::discover()?,
        tiles,
    )));
    Ok(())
}

#[async_trait::async_trait]
impl FormatAdapter for DjvuAdapter {
    fn format_id(&self) -> &'static str {
        "djvu"
    }

    fn pipeline(&self) -> RenderPipeline {
        RenderPipeline::Pages
    }

    async fn inspect(&self, path: &Path) -> FormatResult<InspectedWork> {
        let page_count = self.page_count(path).await?;
        let toc = self.outline(path).await.unwrap_or_default();
        let cover = self
            .rasterize(path, 0, COVER_TARGET_EDGE)
            .await
            .and_then(|image| encode_dynamic(&image, MIME_PNG))
            .ok();
        let mut work = InspectedWork::new("djvu", RenderPipeline::Pages, file_stem(path));
        work.page_count = page_count;
        work.toc = toc;
        work.cover = cover.map(|bytes| CoverImage::new(bytes, MIME_PNG));
        Ok(work)
    }

    async fn read_page(
        &self,
        work: &WorkRecord,
        page_idx: u32,
        accept: &AcceptCaps,
    ) -> FormatResult<PagePayload> {
        self.render_page(&work.fs_path, page_idx, accept, None)
            .await
    }
}

fn file_stem(path: &Path) -> String {
    path.file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .filter(|stem| !stem.is_empty())
        .unwrap_or_else(|| "Untitled".to_owned())
}

// ---------------------------------------------------------------------------
// Subprocess hardening (InitialIMPL.md §A.1.1).
// ---------------------------------------------------------------------------

/// Mark every inherited descriptor above stdio close-on-exec.
fn close_inherited_fds() -> std::io::Result<()> {
    // SAFETY: close_range only marks descriptor flags in the calling process;
    // the range starts at fd 3 so stdio is untouched, and failure (old
    // kernel/filesystem) is reported through the return value.
    let _ = unsafe { libc::close_range(3, u32::MAX, libc::CLOSE_RANGE_CLOEXEC as std::ffi::c_int) };
    Ok(())
}

/// Best-effort `SCHED_IDLE` + `IOPRIO_CLASS_IDLE` demotion for the child.
fn demote_child() {
    const SCHED_IDLE: std::ffi::c_int = 5;
    const IOPRIO_WHO_PROCESS: std::ffi::c_int = 1;
    const IOPRIO_CLASS_IDLE: std::ffi::c_int = 3;
    let param = libc::sched_param { sched_priority: 0 };
    // SAFETY: `param` is a fully initialised `sched_param`; the call only
    // reads it and reports failure through its return value.
    let _ = unsafe { libc::sched_setscheduler(0, SCHED_IDLE, &param) };
    // SAFETY: raw ioprio_set(2) with integer-only arguments; the kernel
    // validates the target task/class and reports errors via the return value.
    let _ = unsafe {
        libc::syscall(
            libc::SYS_ioprio_set,
            IOPRIO_WHO_PROCESS,
            0,
            IOPRIO_CLASS_IDLE << 13,
        )
    };
}

/// Synchronous capped subprocess runner (runs on the blocking pool).
fn run_capture_blocking(program: &Path, args: &[String], limit: u64) -> FormatResult<Vec<u8>> {
    use std::io::Read;

    let mut command = std::process::Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // SAFETY: `pre_exec` only installs `close_range`/scheduler calls, which are
    // async-signal-safe and allocate nothing between fork and exec.
    unsafe {
        command.pre_exec(|| {
            close_inherited_fds()?;
            demote_child();
            Ok(())
        });
    }
    let mut child = command.spawn().map_err(FormatError::Io)?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| FormatError::Other(anyhow::anyhow!("djvu child has no stdout")))?;
    let stderr_handle = child.stderr.take().map(|stderr| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = std::io::BufReader::new(stderr)
                .take(64 * 1024)
                .read_to_end(&mut buf);
            buf
        })
    });
    let mut bytes = Vec::new();
    std::io::BufReader::new(stdout)
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(FormatError::Io)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > limit {
        let _ = child.kill();
        let _ = child.wait();
        if let Some(handle) = stderr_handle {
            let _ = handle.join();
        }
        return Err(FormatError::too_large(format!(
            "{} produced more than the {limit} byte cap",
            program.display()
        )));
    }
    let error_bytes = stderr_handle
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    let status = child.wait().map_err(FormatError::Io)?;
    if !status.success() {
        return Err(FormatError::invalid(format!(
            "{} failed ({status}): {}",
            program.display(),
            String::from_utf8_lossy(&error_bytes).trim()
        )));
    }
    Ok(bytes)
}

// ---------------------------------------------------------------------------
// Parsers.
// ---------------------------------------------------------------------------

/// Parse `djvused -e print-outline` S-expression output into a flat TOC.
///
/// The grammar is `(bookmarks (("Title" "#page") ...))` with optional nesting;
/// targets may be `"#3"`, `"file.djvu#3"` or `(url "#3")`, so the parser takes
/// every quoted string and pairs each target string starting with `#` with the
/// preceding title string.
#[must_use]
pub fn parse_outline(text: &str) -> Vec<TocEntry> {
    let mut entries = Vec::new();
    let mut pending: Option<String> = None;
    for token in quoted_strings(text) {
        if let Some(page) = token.strip_prefix('#') {
            if let (Some(title), Ok(page)) = (pending.take(), page.parse::<u32>())
                && page > 0
                && entries.len() < MAX_TOC_ENTRIES
            {
                entries.push(TocEntry::new(title, page));
            }
        } else if !token.is_empty() {
            pending = Some(token);
        }
    }
    entries
}

fn quoted_strings(text: &str) -> Vec<String> {
    let mut strings = Vec::new();
    let mut current: Option<String> = None;
    let mut escaped = false;
    for character in text.chars() {
        if let Some(buffer) = current.as_mut() {
            if escaped {
                buffer.push(character);
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == '"' {
                strings.push(std::mem::take(buffer));
                current = None;
            } else {
                buffer.push(character);
            }
        } else if character == '"' {
            current = Some(String::new());
        }
    }
    strings
}

/// Parse a binary PPM (`P6`) or PGM (`P5`) payload produced by `ddjvu`.
pub fn parse_ppm(bytes: &[u8]) -> FormatResult<image::DynamicImage> {
    let mut position = 0usize;
    let magic = next_token(bytes, &mut position)
        .ok_or_else(|| FormatError::invalid("empty ppm payload"))?;
    let width = parse_dimension(bytes, &mut position, "width")?;
    let height = parse_dimension(bytes, &mut position, "height")?;
    let max_value = parse_dimension(bytes, &mut position, "max value")?;
    if max_value == 0 || max_value > 255 {
        return Err(FormatError::invalid(format!(
            "unsupported ppm max value {max_value}"
        )));
    }
    position = position.saturating_add(1); // single whitespace byte after header
    let pixels = usize::try_from(u64::from(width) * u64::from(height))
        .map_err(|_| FormatError::too_large("ppm dimensions overflow"))?;
    match magic {
        b"P6" => {
            let needed = pixels
                .checked_mul(3)
                .ok_or_else(|| FormatError::too_large("ppm payload too large"))?;
            let data = bytes
                .get(position..position.saturating_add(needed))
                .ok_or_else(|| FormatError::invalid("truncated ppm payload"))?;
            let image = image::RgbImage::from_raw(width, height, data.to_vec())
                .ok_or_else(|| FormatError::invalid("ppm raster size mismatch"))?;
            Ok(image::DynamicImage::ImageRgb8(image))
        }
        b"P5" => {
            let data = bytes
                .get(position..position.saturating_add(pixels))
                .ok_or_else(|| FormatError::invalid("truncated pgm payload"))?;
            let image = image::GrayImage::from_raw(width, height, data.to_vec())
                .ok_or_else(|| FormatError::invalid("pgm raster size mismatch"))?;
            Ok(image::DynamicImage::ImageLuma8(image))
        }
        _ => Err(FormatError::invalid(format!(
            "unsupported ppm magic {}",
            String::from_utf8_lossy(magic)
        ))),
    }
}

fn next_token<'a>(bytes: &'a [u8], position: &mut usize) -> Option<&'a [u8]> {
    while *position < bytes.len() {
        let byte = bytes[*position];
        if byte == b'#' {
            while *position < bytes.len() && bytes[*position] != b'\n' {
                *position += 1;
            }
        } else if byte.is_ascii_whitespace() {
            *position += 1;
        } else {
            break;
        }
    }
    let start = *position;
    while *position < bytes.len() && !bytes[*position].is_ascii_whitespace() {
        *position += 1;
    }
    (start < bytes.len()).then(|| &bytes[start..*position])
}

fn parse_dimension(bytes: &[u8], position: &mut usize, name: &str) -> FormatResult<u32> {
    next_token(bytes, position)
        .and_then(|token| std::str::from_utf8(token).ok()?.parse::<u32>().ok())
        .ok_or_else(|| FormatError::invalid(format!("ppm header has no {name}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::types::{MIME_JPEG, MIME_WEBP};

    fn fake_adapter() -> DjvuAdapter {
        DjvuAdapter::with_tools(DjvuTools::with_paths(
            "/nonexistent/ddjvu",
            "/nonexistent/djvused",
        ))
    }

    #[test]
    fn outline_sexpression_is_flattened_to_pages() {
        let text = "(bookmarks\n (\"Chapter One\"\n  \"#1\" )\n (\"Chapter Two\"\n  \"#2\" ) )";
        let toc = parse_outline(text);
        assert_eq!(toc.len(), 2);
        assert_eq!(toc[0], TocEntry::new("Chapter One", 1));
        assert_eq!(toc[1], TocEntry::new("Chapter Two", 2));
        assert!(parse_outline("").is_empty());
        assert!(parse_outline("(bookmarks)").is_empty());
    }

    #[test]
    fn ppm_and_pgm_payloads_decode() {
        let p6 = b"P6\n2 1\n255\n\xff\x00\x00\x00\xff\x00".to_vec();
        let image = parse_ppm(&p6).expect("p6");
        assert_eq!((image.width(), image.height()), (2, 1));
        assert_eq!(image.to_rgb8().get_pixel(0, 0).0, [255, 0, 0]);
        let p5 = b"P5\n1 2\n255\n\x10\x20".to_vec();
        let image = parse_ppm(&p5).expect("p5");
        assert_eq!((image.width(), image.height()), (1, 2));
        assert!(parse_ppm(b"P7\n").is_err());
    }

    #[tokio::test]
    async fn absent_djvulibre_binaries_are_typed_errors() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("scan.djvu");
        std::fs::write(&path, b"AT&TFORM-not-a-real-djvu").unwrap();
        let adapter = fake_adapter();
        let error = adapter.inspect(&path).await.expect_err("missing tools");
        assert!(matches!(error, FormatError::Unsupported(_)), "{error}");
        let record = WorkRecord::new("d1", "djvu", RenderPipeline::Pages, &path);
        let error = adapter
            .read_page(&record, 0, &AcceptCaps::browser())
            .await
            .expect_err("missing tools");
        assert!(matches!(error, FormatError::Unsupported(_)), "{error}");
    }

    fn command_available(binary: &str) -> bool {
        which(binary).is_some()
    }

    #[tokio::test]
    async fn real_djvu_fixture_page_count_render_and_outline() {
        if !command_available("cjb2") {
            eprintln!("skipping DjVu fixture test: cjb2 (djvulibre) not on PATH");
            return;
        }
        let Ok(tools) = DjvuTools::discover() else {
            eprintln!("skipping DjVu fixture test: ddjvu/djvused not on PATH");
            return;
        };
        let dir = tempfile::TempDir::new().unwrap();
        let pbm = dir.path().join("page.pbm");
        let width = 64u32;
        let height = 64u32;
        let mut pbm_bytes = format!("P4\n{width} {height}\n").into_bytes();
        for y in 0..height {
            for _ in 0..width / 8 {
                pbm_bytes.push(u8::try_from(y % 2).unwrap_or(0) * 0xFF);
            }
        }
        std::fs::write(&pbm, &pbm_bytes).unwrap();
        let djvu = dir.path().join("page.djvu");
        let converted = std::process::Command::new("cjb2")
            .arg(&pbm)
            .arg(&djvu)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("run cjb2");
        if !converted.success() {
            eprintln!("skipping DjVu fixture test: cjb2 failed to convert the PBM fixture");
            return;
        }
        if let Ok(djvused) = DjvuTools::discover() {
            let bm = dir.path().join("bookmarks.txt");
            std::fs::write(&bm, "(bookmarks (\"Page One\" \"#1\"))").unwrap();
            let _ = std::process::Command::new(djvused.djvused)
                .arg("-e")
                .arg(format!("set-outline {}", bm.display()))
                .arg("-s")
                .arg(&djvu)
                .status();
        }
        let tiles = Arc::new(TileCache::with_default_budget());
        let adapter = DjvuAdapter::with_tools_and_cache(tools, Arc::clone(&tiles));
        let work = adapter.inspect(&djvu).await.expect("inspect djvu");
        assert_eq!(work.format_id, "djvu");
        assert_eq!(work.page_count, 1);
        assert!(work.cover.is_some_and(|cover| cover.mime == MIME_PNG));
        assert!(work.toc.is_empty() || work.toc[0].title == "Page One");
        let record = WorkRecord::new("djvu-1", "djvu", RenderPipeline::Pages, &djvu);
        let page = adapter
            .read_page(&record, 0, &AcceptCaps::browser())
            .await
            .expect("render djvu page");
        assert_eq!(page.mime, MIME_WEBP);
        assert!(page.width > 0 && page.height > 0);
        image::load_from_memory(&page.bytes).expect("decode rendered djvu page");
        assert!(
            tiles.resident_bytes() > 0,
            "shared tile cache received the render"
        );
        let small = adapter
            .render_page_at(&djvu, 0, 512, &AcceptCaps::browser())
            .await
            .expect("render at 512 px");
        assert!(
            small.width.max(small.height) <= 512,
            "explicit long-edge target"
        );
        let jpeg_accept = AcceptCaps {
            webp: false,
            png: false,
            jpeg: true,
            ..AcceptCaps::browser()
        };
        let jpeg_page = adapter
            .read_page(&record, 0, &jpeg_accept)
            .await
            .expect("render jpeg djvu page");
        assert_eq!(jpeg_page.mime, MIME_JPEG);
        assert!(jpeg_page.bytes.starts_with(&[0xff, 0xd8, 0xff]));
    }
}
