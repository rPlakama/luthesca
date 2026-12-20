//! Content payloads returned by adapters: client capabilities, encoded pages and
//! sanitized chapters.
//!
//! Re-exported from [`crate::formats`].

use super::types::{MIME_AVIF, MIME_GIF, MIME_JPEG, MIME_JXL, MIME_PNG, MIME_WEBP};
/// Canonical `max_edge` quantization buckets for HTTP caching and transcode reuse.
pub const EDGE_BUCKETS: &[u32] = &[640, 1080, 1440, 1920, 2400];

/// Snaps a numeric `max_edge` hint upward to the smallest bucket `>= edge`
/// (clamped to the largest bucket `2400`).
#[must_use]
pub fn snap_edge(edge: u32) -> u32 {
    for &bucket in EDGE_BUCKETS {
        if edge <= bucket {
            return bucket;
        }
    }
    2400
}

/// Client capabilities extracted from the HTTP `Accept` header.
///
/// [`FormatAdapter::read_page`] uses this to pick the encoded page MIME:
/// serve WebP when [`Self::webp`] is true, otherwise PNG/JPEG. `max_edge` is the
/// client canvas/GPU texture limit hint (default 8192 px, matching the cover
/// pipeline `MAX_SOURCE_EDGE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AcceptCaps {
    /// Client accepts `image/webp`.
    pub webp: bool,
    /// Client accepts `image/avif`.
    pub avif: bool,
    /// Client accepts `image/jxl`.
    pub jxl: bool,
    /// Client accepts `image/gif`.
    pub gif: bool,
    /// Client accepts `image/png`.
    pub png: bool,
    /// Client accepts `image/jpeg`.
    pub jpeg: bool,
    /// Client-side maximum usable edge in pixels.
    pub max_edge: u32,
    /// Bypass downscaling for crisp zoomed viewing (`?max_edge=raw`).
    pub raw: bool,
}

impl AcceptCaps {
    /// Default maximum client edge (same bound as the cover pre-decode guard).
    pub const DEFAULT_MAX_EDGE: u32 = 8192;

    /// Conservative browser baseline: WebP/PNG/JPEG/GIF, no AVIF/JXL.
    #[must_use]
    pub fn browser() -> Self {
        Self {
            webp: true,
            avif: false,
            jxl: false,
            gif: true,
            png: true,
            jpeg: true,
            max_edge: Self::DEFAULT_MAX_EDGE,
            raw: false,
        }
    }

    /// Parse an HTTP `Accept` header. `None` (or a header with no image ranges)
    /// falls back to [`Self::browser`].
    #[must_use]
    pub fn parse(header: Option<&str>) -> Self {
        let Some(header) = header else {
            return Self::browser();
        };
        let mut caps = Self {
            webp: false,
            avif: false,
            jxl: false,
            gif: false,
            png: false,
            jpeg: false,
            max_edge: Self::DEFAULT_MAX_EDGE,
            raw: false,
        };
        let mut seen_image = false;
        for part in header.split(',') {
            let mut segments = part.split(';');
            let media = segments
                .next()
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase();
            let mut quality_ok = true;
            for parameter in segments {
                if let Some((name, value)) = parameter.split_once('=')
                    && name.trim().eq_ignore_ascii_case("q")
                    && let Ok(quality) = value.trim().parse::<f32>()
                {
                    quality_ok = quality > 0.0;
                }
            }
            if !quality_ok {
                continue;
            }
            match media.as_str() {
                "*/*" | "image/*" => {
                    caps.webp = true;
                    caps.avif = true;
                    caps.jxl = true;
                    caps.gif = true;
                    caps.png = true;
                    caps.jpeg = true;
                    seen_image = true;
                }
                MIME_WEBP => {
                    caps.webp = true;
                    seen_image = true;
                }
                MIME_AVIF => {
                    caps.avif = true;
                    seen_image = true;
                }
                MIME_JXL => {
                    caps.jxl = true;
                    seen_image = true;
                }
                MIME_GIF => {
                    caps.gif = true;
                    seen_image = true;
                }
                MIME_PNG => {
                    caps.png = true;
                    seen_image = true;
                }
                MIME_JPEG | "image/jpg" => {
                    caps.jpeg = true;
                    seen_image = true;
                }
                _ => {}
            }
        }
        if seen_image { caps } else { Self::browser() }
    }

    /// Whether the client can render `mime` as-is.
    ///
    /// Unknown `image/*` types are rejected (so adapters transcode) while
    /// non-image types are passed through (text routes do not negotiate images).
    #[must_use]
    pub fn supports(&self, mime: &str) -> bool {
        let base = mime
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        match base.as_str() {
            MIME_WEBP => self.webp,
            MIME_AVIF => self.avif,
            MIME_JXL => self.jxl,
            MIME_GIF => self.gif,
            MIME_PNG => self.png,
            MIME_JPEG | "image/jpg" => self.jpeg,
            _ if base.starts_with("image/") => false,
            _ => true,
        }
    }

    /// Preferred lossy-capable output MIME for transcoded raster pages.
    #[must_use]
    pub fn preferred_image_mime(&self) -> &'static str {
        if self.webp {
            MIME_WEBP
        } else if self.png {
            MIME_PNG
        } else {
            MIME_JPEG
        }
    }
}

impl Default for AcceptCaps {
    fn default() -> Self {
        Self::browser()
    }
}

/// One encoded page returned by [`FormatAdapter::read_page`].
///
/// `bytes` are already in a MIME type the requesting client accepts (the
/// adapter transcodes when needed); `mime` reports what was actually produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PagePayload {
    /// 0-based page index (`works.page_count` space).
    pub page_idx: u32,
    /// Encoded page bytes.
    pub bytes: Vec<u8>,
    /// MIME type of [`Self::bytes`].
    pub mime: String,
    /// Decoded pixel width.
    pub width: u32,
    /// Decoded pixel height.
    pub height: u32,
    /// Total pages in the work (for client progress/paging).
    pub page_count: u32,
}

impl PagePayload {
    /// Build a page payload.
    #[must_use]
    pub fn new(
        page_idx: u32,
        bytes: Vec<u8>,
        mime: impl Into<String>,
        width: u32,
        height: u32,
        page_count: u32,
    ) -> Self {
        Self {
            page_idx,
            bytes,
            mime: mime.into(),
            width,
            height,
            page_count,
        }
    }
}

/// Deterministic anchor for one top-level HTML block of a sanitized chapter.
///
/// Block indices are assigned `0..` over the top-level block elements of
/// [`SanitizedChapter::html`]; `char_offset` is the **UTF-8 byte offset** of the
/// block's opening tag inside that HTML string (0 for the first block). The
/// client uses `(chapter_idx, block_idx, char_offset)`-compatible progress
/// anchors (ao3instance parity, InitialIMPL.md §A.1.3 `reading_progress`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockRef {
    /// 0-based top-level block index.
    pub block_idx: u32,
    /// UTF-8 byte offset of the block start within the chapter HTML.
    pub char_offset: u32,
}

impl BlockRef {
    /// Build a block anchor.
    #[must_use]
    pub fn new(block_idx: u32, char_offset: u32) -> Self {
        Self {
            block_idx,
            char_offset,
        }
    }
}

/// One sanitized, reflowable chapter returned by
/// [`FormatAdapter::read_chapter`].
///
/// `html` **must already be sanitized** (strict `ammonia` allowlist: no
/// `<script>`, no event attributes, no `javascript:` URLs). Adapters re-read
/// the chapter from [`WorkRecord::fs_path`] on every call (possibly through a
/// bounded, container-version keyed parse cache).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SanitizedChapter {
    /// 1-based chapter index (`chapters.idx`).
    pub chapter_idx: u32,
    /// Display title (never empty; adapters fall back to `"Chapter {idx}"`).
    pub title: String,
    /// Sanitized HTML fragment for the chapter body.
    pub html: String,
    /// Scoped, sanitized CSS rules for the chapter (empty if none).
    pub css: String,
    /// Approximate word count, used for `chapters.word_count`.
    pub word_count: u32,
    /// Deterministic top-level block anchors for progress restoration.
    pub blocks: Vec<BlockRef>,
}

impl SanitizedChapter {
    /// Build a sanitized chapter with no block anchors yet.
    #[must_use]
    pub fn new(chapter_idx: u32, title: impl Into<String>, html: impl Into<String>) -> Self {
        Self {
            chapter_idx,
            title: title.into(),
            html: html.into(),
            css: String::new(),
            word_count: 0,
            blocks: Vec::new(),
        }
    }
}
