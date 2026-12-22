//! In-process MuPDF fixed-page adapter for `.pdf` / `.xps` / `.oxps`
//! (InitialIMPL.md §A.1.6, task T3.3).
//!
//! MuPDF types (`Document`) are not `Send`, so every FFI call runs on one
//! dedicated worker thread that owns the open-document LRU (bounded by count
//! and by source bytes) and answers async requests over a channel. Rendered
//! pages are cached in the shared 256 MiB byte-accounted [`TileCache`] and
//! encoded as WebP (or PNG/JPEG when the client does not accept WebP).
//!
//! Besides the [`FormatAdapter`] surface, [`MupdfAdapter::page_text_boxes`]
//! exposes selectable-text box JSON for the client reader's text overlay (the
//! shared trait has no payload slot for it yet; T3.6/T5.2 can call the
//! inherent method on a concrete `Arc<MupdfAdapter>`).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;

use mupdf::{Colorspace, Document, Matrix, TextExtractOptions};
use tokio::sync::{Mutex, mpsc, oneshot};

use super::images::{Tile, TileCache, encode_dynamic};
use super::markup::{block_refs, count_words, escape_html, plain_text, sanitize_html};
use super::types::MIME_PNG;
use super::{
    AcceptCaps, CoverImage, FormatAdapter, FormatError, FormatResult, InspectedWork, PagePayload,
    Registry, RenderPipeline, SanitizedChapter, TocEntry, WorkRecord, filename_title_fallback,
};
use crate::util::Singleflight;

/// Long-edge render target in pixels (client DPR/zoom is honoured up to this).
const RENDER_TARGET_EDGE: u32 = 2400;
/// Lower bound for an explicitly small `AcceptCaps::max_edge`.
const RENDER_MIN_EDGE: u32 = 256;
/// Largest edge rendered for an `inspect` cover.
const COVER_TARGET_EDGE: u32 = 1600;
/// Upper bound for an explicit client-requested render edge.
const MAX_REQUESTED_EDGE: u32 = 4096;
/// Maximum open documents held by the worker LRU.
const MAX_OPEN_DOCS: usize = 8;
/// Maximum total source bytes of the open-document LRU.
const MAX_OPEN_DOC_BYTES: u64 = 512 * 1024 * 1024;

/// One request answered by the MuPDF worker thread.
enum Request {
    Inspect {
        path: PathBuf,
        reply: Reply<InspectedWork>,
    },
    Render {
        path: PathBuf,
        page_idx: u32,
        accept: AcceptCaps,
        edge: Option<u32>,
        reply: Reply<PagePayload>,
    },
    TextBoxes {
        path: PathBuf,
        page_idx: u32,
        reply: Reply<String>,
    },
    /// Probes page media boxes (width/height in points) without rasterizing.
    Probe {
        path: PathBuf,
        page_count: u32,
        reply: Reply<Vec<(u32, u32)>>,
    },
    ReadChapter {
        path: PathBuf,
        work_id: String,
        chapter_idx: u32,
        reply: Reply<SanitizedChapter>,
    },
}

/// Pages grouped into one reflowable chapter when a PDF has no outline.
const PDF_PAGES_PER_CHAPTER: u32 = 15;

type Reply<T> = oneshot::Sender<FormatResult<T>>;

/// Bounded queue capacity for MuPDF interactive and inspect channels.
const MUPDF_QUEUE_CAP: usize = 64;

/// Fixed-page adapter backed by the in-process MuPDF library.
#[derive(Debug)]
pub struct MupdfAdapter {
    interactive: mpsc::Sender<Request>,
    inspect: mpsc::Sender<Request>,
    render_flight: Singleflight<String, Result<PagePayload, Arc<FormatError>>>,
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "tile cache is inspected by tests")
    )]
    tiles: Arc<TileCache>,
}

impl MupdfAdapter {
    /// Start the MuPDF worker pool and return the adapter.
    pub fn new() -> FormatResult<Self> {
        Self::with_tile_cache(Arc::new(TileCache::with_default_budget()))
    }

    /// Start the adapter with a caller-provided rendered-tile cache.
    ///
    /// Passing one `Arc<TileCache>` to both `MupdfAdapter` and
    /// `DjvuAdapter::with_tools_and_cache` gives them the single shared
    /// 256 MiB raster tile cache from InitialIMPL.md §A.1.6.
    pub fn with_tile_cache(tiles: Arc<TileCache>) -> FormatResult<Self> {
        let (interactive, interactive_rx) = mpsc::channel::<Request>(MUPDF_QUEUE_CAP);
        let (inspect, mut inspect_rx) = mpsc::channel::<Request>(MUPDF_QUEUE_CAP);
        let shared_rx = Arc::new(Mutex::new(interactive_rx));
        let n_interactive = thread::available_parallelism()
            .map_or(2, |n| n.get())
            .clamp(2, 4);
        for idx in 0..n_interactive {
            let worker_tiles = Arc::clone(&tiles);
            let rx = Arc::clone(&shared_rx);
            thread::Builder::new()
                .name(format!("luthesca-mupdf-{idx}"))
                .spawn(move || {
                    let mut worker = Worker::new(worker_tiles);
                    loop {
                        let req = {
                            let mut guard = rx.blocking_lock();
                            guard.blocking_recv()
                        };
                        let Some(request) = req else { break };
                        worker.handle(request);
                    }
                })
                .map_err(|error| FormatError::Other(anyhow::Error::new(error)))?;
        }
        let inspect_tiles = Arc::clone(&tiles);
        thread::Builder::new()
            .name("luthesca-mupdf-inspect".to_owned())
            .spawn(move || {
                let mut worker = Worker::new(inspect_tiles);
                while let Some(request) = inspect_rx.blocking_recv() {
                    worker.handle(request);
                }
            })
            .map_err(|error| FormatError::Other(anyhow::Error::new(error)))?;
        Ok(Self {
            interactive,
            inspect,
            render_flight: Singleflight::new(),
            tiles,
        })
    }

    /// Shared rendered-tile cache (telemetry/tests).
    #[cfg(test)]
    #[must_use]
    pub(crate) fn tile_cache(&self) -> &TileCache {
        &self.tiles
    }

    /// Render one page at an explicit long-edge pixel target (client DPR/zoom),
    /// bypassing the `AcceptCaps::max_edge`-derived default density.
    pub async fn render_page_at(
        &self,
        path: &Path,
        page_idx: u32,
        long_edge: u32,
        accept: &AcceptCaps,
    ) -> FormatResult<PagePayload> {
        let edge = Some(long_edge.clamp(RENDER_MIN_EDGE, MAX_REQUESTED_EDGE));
        self.render_coalesced(path, page_idx, accept, edge).await
    }

    /// Selectable-text boxes for one page as JSON (PDF-point coordinates).
    ///
    /// Payload shape: `{"page_idx", "page_width", "page_height", "boxes":
    /// [{"text","x","y","w","h"}]}`; clients scale points to rendered pixels
    /// with the returned `PagePayload` dimensions.
    pub async fn page_text_boxes(&self, path: &Path, page_idx: u32) -> FormatResult<String> {
        let path = path.to_path_buf();
        self.send_interactive(move |reply| Request::TextBoxes {
            path,
            page_idx,
            reply,
        })
        .await
    }

    async fn send_interactive<T>(&self, make: impl FnOnce(Reply<T>) -> Request) -> FormatResult<T> {
        let (reply, answer) = oneshot::channel();
        self.interactive
            .send(make(reply))
            .await
            .map_err(|_| worker_unavailable())?;
        answer.await.map_err(|_| worker_unavailable())?
    }

    async fn send_inspect<T>(&self, make: impl FnOnce(Reply<T>) -> Request) -> FormatResult<T> {
        let (reply, answer) = oneshot::channel();
        self.inspect
            .send(make(reply))
            .await
            .map_err(|_| worker_unavailable())?;
        answer.await.map_err(|_| worker_unavailable())?
    }

    async fn render_coalesced(
        &self,
        path: &Path,
        page_idx: u32,
        accept: &AcceptCaps,
        edge_override: Option<u32>,
    ) -> FormatResult<PagePayload> {
        let mime = accept.preferred_image_mime();
        let edge = edge_override
            .unwrap_or_else(|| accept.max_edge.clamp(RENDER_MIN_EDGE, RENDER_TARGET_EDGE));
        let flight_key = format!("{}#{page_idx}#{mime}#{edge}", path.display());
        let path_owned = path.to_path_buf();
        let accept_copy = *accept;
        let outcome = self
            .render_flight
            .do_work(flight_key, || async move {
                let res = self
                    .send_interactive(move |reply| Request::Render {
                        path: path_owned,
                        page_idx,
                        accept: accept_copy,
                        edge: edge_override,
                        reply,
                    })
                    .await;
                Ok::<Result<PagePayload, Arc<FormatError>>, std::convert::Infallible>(
                    res.map_err(Arc::new),
                )
            })
            .await;
        match outcome {
            Ok(Ok(payload)) => Ok(payload),
            Ok(Err(err)) => Err(clone_format_error(&err)),
            Err(err) => Err(FormatError::Other(anyhow::anyhow!("{err}"))),
        }
    }
}

#[async_trait::async_trait]
impl FormatAdapter for MupdfAdapter {
    fn format_id(&self) -> &'static str {
        "pdf"
    }

    fn pipeline(&self) -> RenderPipeline {
        RenderPipeline::Pages
    }

    async fn inspect(&self, path: &Path) -> FormatResult<InspectedWork> {
        let path = path.to_path_buf();
        self.send_inspect(move |reply| Request::Inspect { path, reply })
            .await
    }

    async fn read_page(
        &self,
        work: &WorkRecord,
        page_idx: u32,
        accept: &AcceptCaps,
    ) -> FormatResult<PagePayload> {
        self.render_coalesced(&work.fs_path, page_idx, accept, None)
            .await
    }

    async fn read_chapter(
        &self,
        work: &WorkRecord,
        chapter_idx: u32,
    ) -> FormatResult<SanitizedChapter> {
        let path = work.fs_path.clone();
        let work_id = work.id.clone();
        self.send_interactive(move |reply| Request::ReadChapter {
            path,
            work_id,
            chapter_idx,
            reply,
        })
        .await
    }
}

/// Register the MuPDF adapter for `pdf` and alias it for `xps`/`oxps`.
pub fn register_mupdf_adapters(registry: &Registry) -> FormatResult<()> {
    register_mupdf_adapters_with_cache(registry, Arc::new(TileCache::with_default_budget()))
}

/// Register the MuPDF adapter with a shared (MuPDF + DjVu) tile cache.
pub fn register_mupdf_adapters_with_cache(
    registry: &Registry,
    tiles: Arc<TileCache>,
) -> FormatResult<()> {
    let adapter: Arc<dyn FormatAdapter> = Arc::new(MupdfAdapter::with_tile_cache(tiles)?);
    registry.register(Arc::clone(&adapter));
    registry.register_alias("xps", Arc::clone(&adapter));
    registry.register_extension("xps", Arc::clone(&adapter));
    registry.register_extension("oxps", adapter);
    Ok(())
}

fn worker_unavailable() -> FormatError {
    FormatError::Other(anyhow::anyhow!("MuPDF worker thread is not running"))
}

fn map_mupdf(error: mupdf::Error) -> FormatError {
    FormatError::invalid(format!("mupdf: {error}"))
}

fn clone_format_error(err: &FormatError) -> FormatError {
    match err {
        FormatError::PageOutOfRange {
            page_idx,
            page_count,
        } => FormatError::PageOutOfRange {
            page_idx: *page_idx,
            page_count: *page_count,
        },
        FormatError::ChapterOutOfRange {
            chapter_idx,
            chapter_count,
        } => FormatError::ChapterOutOfRange {
            chapter_idx: *chapter_idx,
            chapter_count: *chapter_count,
        },
        FormatError::InvalidData(msg) => FormatError::InvalidData(msg.clone()),
        FormatError::Unsupported(msg) => FormatError::Unsupported(msg.clone()),
        FormatError::TooLarge(msg) => FormatError::TooLarge(msg.clone()),
        FormatError::PathTraversal(msg) => FormatError::PathTraversal(msg.clone()),
        _ => FormatError::Other(anyhow::anyhow!("{err}")),
    }
}

/// Open-document LRU entry owned by the worker thread.
struct OpenDocument {
    key: String,
    document: Document,
    bytes: u64,
    tick: u64,
}

/// Worker thread state: document LRU + shared tile cache.
struct Worker {
    tiles: Arc<TileCache>,
    documents: Vec<OpenDocument>,
    open_bytes: u64,
    tick: u64,
}

impl Worker {
    fn new(tiles: Arc<TileCache>) -> Self {
        Self {
            tiles,
            documents: Vec::new(),
            open_bytes: 0,
            tick: 0,
        }
    }

    fn handle(&mut self, request: Request) {
        match request {
            Request::Inspect { path, reply } => {
                if reply.is_closed() {
                    return;
                }
                let _ = reply.send(self.inspect(&path));
            }
            Request::Render {
                path,
                page_idx,
                accept,
                edge,
                reply,
            } => {
                if reply.is_closed() {
                    return;
                }
                let _ = reply.send(self.render(&path, page_idx, &accept, edge));
            }
            Request::TextBoxes {
                path,
                page_idx,
                reply,
            } => {
                if reply.is_closed() {
                    return;
                }
                let _ = reply.send(self.text_boxes(&path, page_idx));
            }
            Request::Probe {
                path,
                page_count,
                reply,
            } => {
                if reply.is_closed() {
                    return;
                }
                let _ = reply.send(self.probe_dimensions(&path, page_count));
            }
            Request::ReadChapter {
                path,
                work_id,
                chapter_idx,
                reply,
            } => {
                if reply.is_closed() {
                    return;
                }
                let _ = reply.send(self.read_chapter(&path, &work_id, chapter_idx));
            }
        }
    }

    fn document(&mut self, path: &Path) -> FormatResult<&Document> {
        let key = document_key(path)?;
        self.tick = self.tick.wrapping_add(1);
        let tick = self.tick;
        if let Some(index) = self.documents.iter().position(|open| open.key == key) {
            self.documents[index].tick = tick;
            return Ok(&self.documents[index].document);
        }
        let document = Document::open(path).map_err(map_mupdf)?;
        if document.needs_password().map_err(map_mupdf)? {
            return Err(FormatError::Unsupported(format!(
                "password-protected document: {}",
                path.display()
            )));
        }
        let bytes = fs::metadata(path).map_or(0, |metadata| metadata.len());
        self.documents.push(OpenDocument {
            key,
            document,
            bytes,
            tick,
        });
        self.open_bytes = self.open_bytes.saturating_add(bytes);
        self.evict_documents();
        let index = self
            .documents
            .iter()
            .position(|open| open.tick == tick)
            .ok_or_else(worker_unavailable)?;
        Ok(&self.documents[index].document)
    }

    fn evict_documents(&mut self) {
        while self.documents.len() > MAX_OPEN_DOCS
            || (self.open_bytes > MAX_OPEN_DOC_BYTES && self.documents.len() > 1)
        {
            let victim = self
                .documents
                .iter()
                .enumerate()
                .min_by_key(|(_, open)| open.tick)
                .map(|(index, _)| index);
            let Some(victim) = victim else {
                break;
            };
            let removed = self.documents.remove(victim);
            self.open_bytes = self.open_bytes.saturating_sub(removed.bytes);
        }
    }

    fn inspect(&mut self, path: &Path) -> FormatResult<InspectedWork> {
        let fallback_title = filename_title_fallback(path);
        let (page_count, title, author, toc, cover) = {
            let document = self.document(path)?;
            let page_count = u32::try_from(document.page_count().map_err(map_mupdf)?).unwrap_or(0);
            if page_count == 0 {
                return Err(FormatError::invalid(format!(
                    "document has no pages: {}",
                    path.display()
                )));
            }
            let title = document
                .metadata(mupdf::MetadataName::Title)
                .unwrap_or_default()
                .trim()
                .to_owned();
            let author = document
                .metadata(mupdf::MetadataName::Author)
                .unwrap_or_default()
                .trim()
                .to_owned();
            let toc = document
                .outlines()
                .map(|outlines| collect_toc(&outlines))
                .unwrap_or_default();
            let cover = document
                .load_page(0)
                .map_err(map_mupdf)
                .and_then(|page| render_png(&page, COVER_TARGET_EDGE))
                .ok();
            (page_count, title, author, toc, cover)
        };
        let format_id = format_id_for_path(path);
        let mut work = InspectedWork::new(
            format_id,
            RenderPipeline::Pages,
            if title.is_empty() {
                fallback_title
            } else {
                title
            },
        );
        work.page_count = page_count;
        work.author = (!author.is_empty()).then_some(author);
        work.toc = toc;
        work.cover = cover.map(|bytes| CoverImage::new(bytes, MIME_PNG));
        Ok(work)
    }

    fn render(
        &mut self,
        path: &Path,
        page_idx: u32,
        accept: &AcceptCaps,
        edge_override: Option<u32>,
    ) -> FormatResult<PagePayload> {
        let key = document_key(path)?;
        let mime = accept.preferred_image_mime();
        let edge = edge_override
            .unwrap_or_else(|| accept.max_edge.clamp(RENDER_MIN_EDGE, RENDER_TARGET_EDGE));
        let tile_key = format!("{key}#{page_idx}#{mime}#{edge}");
        let page_count = {
            let document = self.document(path)?;
            u32::try_from(document.page_count().map_err(map_mupdf)?).unwrap_or(0)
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
        let (width, height, bytes) = {
            let document = self.document(path)?;
            let page = document.load_page(page_idx as i32).map_err(map_mupdf)?;
            render_encoded(&page, edge, mime)?
        };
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

    fn text_boxes(&mut self, path: &Path, page_idx: u32) -> FormatResult<String> {
        let (page_width, page_height, words) = {
            let document = self.document(path)?;
            let page_count = u32::try_from(document.page_count().map_err(map_mupdf)?).unwrap_or(0);
            if page_idx >= page_count {
                return Err(FormatError::PageOutOfRange {
                    page_idx,
                    page_count,
                });
            }
            let page = document.load_page(page_idx as i32).map_err(map_mupdf)?;
            let bounds = page.bounds().map_err(map_mupdf)?;
            let words = page
                .words(TextExtractOptions::default())
                .map_err(map_mupdf)?;
            (bounds.width(), bounds.height(), words)
        };
        let boxes: Vec<serde_json::Value> = words
            .iter()
            .map(|word| {
                serde_json::json!({
                    "text": word.text,
                    "x": word.bounds.x0,
                    "y": word.bounds.y0,
                    "w": word.bounds.width(),
                    "h": word.bounds.height(),
                })
            })
            .collect();
        serde_json::to_string(&serde_json::json!({
            "page_idx": page_idx,
            "page_width": page_width,
            "page_height": page_height,
            "boxes": boxes,
        }))
        .map_err(|error| FormatError::Other(anyhow::Error::new(error)))
    }

    fn read_chapter(
        &mut self,
        path: &Path,
        work_id: &str,
        chapter_idx: u32,
    ) -> FormatResult<SanitizedChapter> {
        let document = self.document(path)?;
        let page_count = u32::try_from(document.page_count().map_err(map_mupdf)?).unwrap_or(0);
        if page_count == 0 {
            return Err(FormatError::ChapterOutOfRange {
                chapter_idx,
                chapter_count: 0,
            });
        }
        let chapter_count = page_count.div_ceil(PDF_PAGES_PER_CHAPTER);
        if chapter_idx == 0 || chapter_idx > chapter_count {
            return Err(FormatError::ChapterOutOfRange {
                chapter_idx,
                chapter_count,
            });
        }
        let start_page = (chapter_idx - 1) * PDF_PAGES_PER_CHAPTER;
        let end_page = (start_page + PDF_PAGES_PER_CHAPTER).min(page_count);
        let mut raw_html = String::new();
        for p in start_page..end_page {
            let page = document.load_page(p as i32).map_err(map_mupdf)?;
            let text = page.text(TextExtractOptions::default()).unwrap_or_default();
            let trimmed = text.trim();
            if trimmed.is_empty() {
                raw_html.push_str(&format!(
                    "<figure><img src=\"/api/v1/works/{work_id}/pages/{p}?max_edge=1920\" alt=\"Page {}\" /></figure>",
                    p + 1
                ));
            } else {
                for para in trimmed.split("\n\n") {
                    let clean = para.trim();
                    if !clean.is_empty() {
                        raw_html.push_str("<p>");
                        raw_html.push_str(&escape_html(clean));
                        raw_html.push_str("</p>");
                    }
                }
            }
        }
        let html = sanitize_html(&raw_html);
        let words = count_words(&plain_text(&html));
        let blocks = block_refs(&html);
        let title = if chapter_count == 1 {
            format!("Pages 1–{end_page}")
        } else {
            format!("Pages {}–{end_page}", start_page + 1)
        };
        Ok(SanitizedChapter {
            chapter_idx,
            title,
            html,
            css: String::new(),
            word_count: words,
            blocks,
        })
    }
}

fn collect_toc(outlines: &[mupdf::Outline]) -> Vec<TocEntry> {
    let mut toc = Vec::new();
    for outline in outlines {
        if let Some(destination) = &outline.dest {
            toc.push(TocEntry::new(
                outline.title.clone(),
                destination.loc.page_number.saturating_add(1),
            ));
        }
        toc.extend(collect_toc(&outline.down));
    }
    toc
}

fn format_id_for_path(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("xps" | "oxps") => "xps",
        _ => "pdf",
    }
}

fn document_key(path: &Path) -> FormatResult<String> {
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

/// Render one page to encoded bytes, its MIME and pixel dimensions.
fn render_encoded(
    page: &mupdf::Page,
    target_edge: u32,
    mime: &'static str,
) -> FormatResult<(u32, u32, Vec<u8>)> {
    let bounds = page.bounds().map_err(map_mupdf)?;
    let longest = bounds.width().max(bounds.height()).max(1.0);
    let scale = (target_edge as f32 / longest).clamp(0.1, 3.0);
    let matrix = Matrix::new_scale(scale, scale);
    let pixmap = page
        .to_pixmap(&matrix, &Colorspace::device_rgb(), false, false)
        .map_err(map_mupdf)?;
    let image = pixmap_to_rgb_image(&pixmap)?;
    let (width, height) = (image.width(), image.height());
    let bytes = encode_dynamic(&image::DynamicImage::ImageRgb8(image), mime)?;
    Ok((width, height, bytes))
}

fn render_png(page: &mupdf::Page, target_edge: u32) -> FormatResult<Vec<u8>> {
    let (_, _, bytes) = render_encoded(page, target_edge, MIME_PNG)?;
    Ok(bytes)
}

fn pixmap_to_rgb_image(pixmap: &mupdf::Pixmap) -> FormatResult<image::RgbImage> {
    let width = pixmap.width();
    let height = pixmap.height();
    if width == 0 || height == 0 || pixmap.n() < 3 {
        return Err(FormatError::invalid(
            "MuPDF returned an empty/incompatible pixmap",
        ));
    }
    let stride = usize::try_from(pixmap.stride())
        .map_err(|_| FormatError::invalid("MuPDF pixmap stride is negative"))?;
    let row_bytes = usize::try_from(width).unwrap_or(0).saturating_mul(3);
    let samples = pixmap.samples();
    let image = if stride == row_bytes {
        image::RgbImage::from_raw(width, height, samples.to_vec())
    } else {
        let mut packed = Vec::with_capacity(row_bytes.saturating_mul(height as usize));
        for row in samples.chunks(stride.max(1)) {
            let end = row.len().min(row_bytes);
            packed.extend_from_slice(&row[..end]);
            if end < row_bytes {
                packed.resize(packed.len() + (row_bytes - end), 0);
            }
        }
        image::RgbImage::from_raw(width, height, packed)
    };
    image.ok_or_else(|| FormatError::invalid("MuPDF pixmap buffer size mismatch"))
}

mod probe;

#[cfg(test)]
mod tests;
