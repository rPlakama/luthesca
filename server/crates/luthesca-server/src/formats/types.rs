//! Format matrix, pipelines and work-metadata types (`RenderPipeline`,
//! `InspectedWork`, `WorkRecord`, ...).
//!
//! Re-exported from [`crate::formats`]; adapters should import through that
//! root path so the internal module layout stays free to change.

use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
// ---------------------------------------------------------------------------
// MIME constants shared by adapters and the HTTP media routes.
// ---------------------------------------------------------------------------

/// MIME type for browser-native WebP pages.
pub const MIME_WEBP: &str = "image/webp";
/// MIME type for PNG pages.
pub const MIME_PNG: &str = "image/png";
/// MIME type for JPEG pages.
pub const MIME_JPEG: &str = "image/jpeg";
/// MIME type for GIF pages.
pub const MIME_GIF: &str = "image/gif";
/// MIME type for AVIF pages.
pub const MIME_AVIF: &str = "image/avif";
/// MIME type for JPEG XL pages.
pub const MIME_JXL: &str = "image/jxl";

// ---------------------------------------------------------------------------
// Pipelines and format matrix.
// ---------------------------------------------------------------------------

/// The two uniform render pipelines (mirrors `works.render_pipeline`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RenderPipeline {
    /// Fixed-page canvas: `works.page_count` pages served as encoded images.
    Pages,
    /// Reflowable text: `works.chapter_count` sanitized HTML chapters.
    Text,
}

impl RenderPipeline {
    /// Stable string id used by the database and the HTTP API (`"pages"`/`"text"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pages => "pages",
            Self::Text => "text",
        }
    }
}

impl fmt::Display for RenderPipeline {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One row of the static format-support matrix (InitialIMPL.md §A.1.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormatSpec {
    /// Canonical `works.format` id (the database `CHECK` constraint values).
    pub format_id: &'static str,
    /// Default render pipeline for this format.
    pub pipeline: RenderPipeline,
    /// Lowercase file extensions served by an adapter for this format, without
    /// the leading dot. Empty for formats detected by content instead of
    /// extension (`img_dir`, `epub_fxl`).
    pub extensions: &'static [&'static str],
}

/// The complete `works.format` matrix in display order.
///
/// The id set must stay identical to the `works.format` `CHECK` constraint in
/// `migrations_library/0001_init.sql`; `formats::tests` pins that shape.
pub const FORMAT_MATRIX: &[FormatSpec] = &[
    FormatSpec {
        format_id: "cbz",
        pipeline: RenderPipeline::Pages,
        extensions: &["cbz"],
    },
    FormatSpec {
        format_id: "cbr",
        pipeline: RenderPipeline::Pages,
        extensions: &["cbr", "rar"],
    },
    FormatSpec {
        format_id: "cb7",
        pipeline: RenderPipeline::Pages,
        extensions: &["cb7", "7z"],
    },
    FormatSpec {
        format_id: "cbt",
        pipeline: RenderPipeline::Pages,
        extensions: &["cbt", "tar"],
    },
    FormatSpec {
        format_id: "img_dir",
        pipeline: RenderPipeline::Pages,
        extensions: &[],
    },
    FormatSpec {
        format_id: "pdf",
        pipeline: RenderPipeline::Pages,
        extensions: &["pdf"],
    },
    FormatSpec {
        format_id: "xps",
        pipeline: RenderPipeline::Pages,
        extensions: &["xps", "oxps"],
    },
    FormatSpec {
        format_id: "djvu",
        pipeline: RenderPipeline::Pages,
        extensions: &["djvu", "djv"],
    },
    FormatSpec {
        format_id: "epub",
        pipeline: RenderPipeline::Text,
        extensions: &["epub"],
    },
    FormatSpec {
        format_id: "epub_fxl",
        pipeline: RenderPipeline::Pages,
        extensions: &[],
    },
    FormatSpec {
        format_id: "fb2",
        pipeline: RenderPipeline::Text,
        extensions: &["fb2"],
    },
    FormatSpec {
        format_id: "mobi",
        pipeline: RenderPipeline::Text,
        extensions: &["mobi", "azw", "kf8"],
    },
    FormatSpec {
        format_id: "azw3",
        pipeline: RenderPipeline::Text,
        extensions: &["azw3"],
    },
    FormatSpec {
        format_id: "html",
        pipeline: RenderPipeline::Text,
        extensions: &["html", "htm", "xhtml"],
    },
    FormatSpec {
        format_id: "txt",
        pipeline: RenderPipeline::Text,
        extensions: &["txt"],
    },
    FormatSpec {
        format_id: "md",
        pipeline: RenderPipeline::Text,
        extensions: &["md", "markdown"],
    },
    FormatSpec {
        format_id: "docx",
        pipeline: RenderPipeline::Text,
        extensions: &["docx"],
    },
    FormatSpec {
        format_id: "odt",
        pipeline: RenderPipeline::Text,
        extensions: &["odt"],
    },
    FormatSpec {
        format_id: "rtf",
        pipeline: RenderPipeline::Text,
        extensions: &["rtf"],
    },
];

/// Every extension handed to `fd -e ...` by the scanner, in blueprint order.
///
/// This is the single source of truth for the discovery filter; generic archive
/// extensions are classified into concrete formats afterwards by
/// [`crate::scanner::fd::classify_file`].
pub const SCAN_EXTENSIONS: &[&str] = &[
    "cbz", "zip", "cbr", "rar", "cb7", "7z", "cbt", "tar", "pdf", "xps", "oxps", "djvu", "djv",
    "epub", "fb2", "mobi", "azw", "azw3", "kf8", "html", "htm", "xhtml", "txt", "md", "markdown",
    "docx", "odt", "rtf", "jpg", "jpeg", "png", "webp", "avif", "gif", "jxl", "bmp", "tif", "tiff",
];

/// Raster page extensions that make a parent directory an `img_dir` work.
pub const RASTER_IMAGE_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "png", "webp", "avif", "gif", "jxl", "bmp", "tif", "tiff",
];

/// Look up a [`FormatSpec`] by canonical `works.format` id.
#[must_use]
pub fn format_spec(format_id: &str) -> Option<&'static FormatSpec> {
    FORMAT_MATRIX
        .iter()
        .find(|spec| spec.format_id == format_id)
}

/// Resolve a lowercase extension (no leading dot) to its canonical format id.
///
/// `.zip` maps to `cbz`; the scanner classifier refines generic archives to
/// `fb2`/`cbz`/non-media after inspecting their entries.
#[must_use]
pub fn format_id_for_extension(extension: &str) -> Option<&'static str> {
    let extension = extension.to_ascii_lowercase();
    FORMAT_MATRIX
        .iter()
        .find(|spec| spec.extensions.contains(&extension.as_str()))
        .map(|spec| spec.format_id)
}

/// Default pipeline for a canonical `works.format` id.
#[must_use]
pub fn pipeline_for_format_id(format_id: &str) -> Option<RenderPipeline> {
    format_spec(format_id).map(|spec| spec.pipeline)
}

/// Whether an extension is a raster image page (used for `img_dir` grouping).
#[must_use]
pub fn is_raster_image_extension(extension: &str) -> bool {
    RASTER_IMAGE_EXTENSIONS
        .iter()
        .any(|known| known.eq_ignore_ascii_case(extension))
}

/// Natural (digit-run aware) ordering for chapter/page names.
///
/// `"Ch. 2"` sorts before `"Ch. 10"` and `"001.jpg"` before `"10.jpg"`. Equal
/// numeric runs fall back to the shorter (fewer leading zeros) form and finally
/// to byte order, so the comparator is total.
#[must_use]
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;

    let (ab, bb) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0usize, 0usize);
    while i < ab.len() && j < bb.len() {
        if ab[i].is_ascii_digit() && bb[j].is_ascii_digit() {
            let (start_i, start_j) = (i, j);
            while i < ab.len() && ab[i].is_ascii_digit() {
                i += 1;
            }
            while j < bb.len() && bb[j].is_ascii_digit() {
                j += 1;
            }
            let digits_i = a[start_i..i].trim_start_matches('0');
            let digits_j = b[start_j..j].trim_start_matches('0');
            let ordering = digits_i
                .len()
                .cmp(&digits_j.len())
                .then_with(|| digits_i.cmp(digits_j));
            if ordering != Ordering::Equal {
                return ordering;
            }
            let ordering = (i - start_i).cmp(&(j - start_j));
            if ordering != Ordering::Equal {
                return ordering;
            }
        } else {
            let ordering = ab[i].cmp(&bb[j]);
            if ordering != Ordering::Equal {
                return ordering;
            }
            i += 1;
            j += 1;
        }
    }
    (ab.len() - i).cmp(&(bb.len() - j))
}

/// Removes `[...]` / `(...)` groups from a raw filename part.
///
/// A group is only dropped when its closing bracket appears later in the
/// string: the reference collection has two filenames with an unbalanced `[`
/// (`… Volume 07 [Yen Press][Kob_translated.epub`) whose remainder must survive.
fn strip_bracket_groups(raw: &str) -> String {
    let characters: Vec<char> = raw.chars().collect();
    let mut out = String::with_capacity(raw.len());
    let mut index = 0usize;
    while index < characters.len() {
        let close = match characters[index] {
            '[' => Some(']'),
            '(' => Some(')'),
            _ => None,
        };
        if let Some(close) = close
            && let Some(offset) = characters[index + 1..]
                .iter()
                .position(|character| *character == close)
        {
            index += offset + 2;
            continue;
        }
        out.push(characters[index]);
        index += 1;
    }
    out
}

/// Collapses every whitespace run to a single space (no trim).
fn collapse_whitespace(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut pending_space = false;
    for character in raw.chars() {
        if character.is_whitespace() {
            pending_space = !out.is_empty();
        } else {
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push(character);
        }
    }
    out
}

/// Deterministic filename → display-title cleaning (Moontier expected-metadata
/// §5.3; `docs/moontier/expected-metadata.md`).
///
/// Steps: drop `[...]` release/scanlation tags and `(...)` year/group groups,
/// decode `_` as a space, collapse whitespace and trim `- – — . , _`. The raw
/// stem is returned unchanged when nothing remains. Container metadata titles
/// never pass through this helper: they win verbatim.
#[must_use]
pub fn clean_filename_title(raw: &str) -> String {
    let ungrouped = strip_bracket_groups(raw);
    let spaced = ungrouped.replace('_', " ");
    let collapsed = collapse_whitespace(&spaced);
    let trimmed = collapsed.trim_matches(|character: char| {
        character.is_whitespace() || matches!(character, '-' | '–' | '—' | '.' | ',' | '_')
    });
    if trimmed.is_empty() {
        raw.to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Display-title fallback for a work without container metadata.
///
/// Uses [`clean_filename_title`] on the file stem and never returns an empty
/// string (`"Untitled"` is the catalog's last resort).
#[must_use]
pub fn filename_title_fallback(path: &Path) -> String {
    let stem = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let cleaned = clean_filename_title(&stem);
    if cleaned.trim().is_empty() {
        "Untitled".to_owned()
    } else {
        cleaned
    }
}

/// One chapter (or page group) discovered by [`FormatAdapter::inspect`].
///
/// For [`RenderPipeline::Text`] works `idx`/`title`/`word_count` carry the
/// chapter metadata and `href`/`page_count` stay empty. For
/// [`RenderPipeline::Pages`] works `href` identifies the archive entry (or
/// directory sub-path) and `page_count` is the page span; `title` is optional.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChapterInfo {
    /// 1-based display order (`chapters.idx`).
    pub idx: u32,
    /// Display title; the catalog layer falls back to `"Chapter {idx}"`.
    pub title: Option<String>,
    /// Archive entry path / spine href / directory sub-path, when applicable.
    pub href: Option<String>,
    /// Pages in this chapter (`chapters.page_count`).
    pub page_count: u32,
    /// Words in this chapter (`chapters.word_count`).
    pub word_count: u32,
}

impl ChapterInfo {
    /// Text-pipeline chapter with no page span.
    #[must_use]
    pub fn text(idx: u32, title: impl Into<String>) -> Self {
        Self {
            idx,
            title: Some(title.into()),
            ..Self::default()
        }
    }

    /// Pages-pipeline chapter backed by archive entries (`href`) or a page span.
    #[must_use]
    pub fn pages(
        idx: u32,
        title: impl Into<String>,
        href: impl Into<String>,
        page_count: u32,
    ) -> Self {
        Self {
            idx,
            title: Some(title.into()),
            href: Some(href.into()),
            page_count,
            word_count: 0,
        }
    }
}

/// One table-of-contents entry; `chapter_idx` anchors it to a [`ChapterInfo`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TocEntry {
    /// Display title as shown in the TOC.
    pub title: String,
    /// 1-based chapter index this entry opens.
    pub chapter_idx: u32,
}

impl TocEntry {
    /// Build a TOC entry.
    #[must_use]
    pub fn new(title: impl Into<String>, chapter_idx: u32) -> Self {
        Self {
            title: title.into(),
            chapter_idx,
        }
    }
}

/// Embedded cover bytes surfaced by [`FormatAdapter::inspect`].
///
/// The cover pipeline (T3.5) probes dimensions and enforces the 8192 px
/// pre-decode / 4096 px storage caps before decoding, so adapters only need to
/// hand over the *original* encoded bytes plus their MIME type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverImage {
    /// Original encoded image bytes (JPEG/PNG/WebP/GIF/SVG/...).
    pub bytes: Vec<u8>,
    /// MIME type of [`Self::bytes`] (`"image/jpeg"`, `"image/png"`, ...).
    pub mime: String,
}

impl CoverImage {
    /// Build a cover payload.
    #[must_use]
    pub fn new(bytes: Vec<u8>, mime: impl Into<String>) -> Self {
        Self {
            bytes,
            mime: mime.into(),
        }
    }
}

/// Metadata extracted from a container by [`FormatAdapter::inspect`].
#[derive(Debug, Clone, PartialEq)]
pub struct InspectedWork {
    /// Canonical `works.format` id (must be in [`FORMAT_MATRIX`]); for
    /// content-detected formats the adapter reports the detected concrete id
    /// (e.g. an EPUB adapter returns `"epub_fxl"` for a fixed-layout EPUB and
    /// `"epub"` otherwise).
    pub format_id: &'static str,
    /// Pipeline the work is served through; may refine the adapter default for
    /// content-detected formats (EPUB fixed-layout is `Pages`). Persist this
    /// returned value (and [`Self::format_id`]) verbatim: later reads are routed
    /// by the persisted id, not by the file extension.
    pub pipeline: RenderPipeline,
    /// Display title (required; container filename as fallback).
    pub title: String,
    /// Optional pre-computed sort key; consumers derive it from `title` when
    /// `None`.
    pub sort_title: Option<String>,
    /// Author / creator display name.
    pub author: Option<String>,
    /// Series name when the container declares one.
    pub series_title: Option<String>,
    /// Position within the series (`series_order`), if declared.
    pub series_order: Option<f32>,
    /// Declared series number (ComicInfo `Number`, EPUB/FB2 series index).
    pub series_number: Option<f32>,
    /// Declared volume (ComicInfo `Volume`, when distinct from the number).
    pub series_volume: Option<f32>,
    /// Short description/summary (plain text, not sanitized HTML).
    pub summary: Option<String>,
    /// BCP-47-ish language tag from container metadata.
    pub language: Option<String>,
    /// Total pages for [`RenderPipeline::Pages`] works, `0` otherwise.
    pub page_count: u32,
    /// Total chapters for [`RenderPipeline::Text`] works, `0` otherwise.
    pub chapter_count: u32,
    /// Per-chapter metadata, 1-based `idx`, ordered.
    pub chapters: Vec<ChapterInfo>,
    /// Pre-sanitized reflowable chapters populated by text adapters so the
    /// scanner can persist them directly into `media.db:chapter_cache`.
    pub chapter_payloads: Vec<super::SanitizedChapter>,
    /// Flattened TOC (may be empty; clients fall back to `chapters`).
    pub toc: Vec<TocEntry>,
    /// Embedded cover art, when present.
    pub cover: Option<CoverImage>,
    /// Free-form genre/tag strings from container metadata.
    pub tags: Vec<String>,
    /// Normalized ISBN-10/ISBN-13 extracted from OPF `<dc:identifier>` or ComicInfo `<GTIN>`.
    pub isbn: Option<String>,
    /// External URLs or provider notes extracted from ComicInfo `<Web>`/`<Notes>`.
    pub external_urls: Vec<String>,
}

impl InspectedWork {
    /// Start a minimal work record; adapters then fill the fields they know.
    #[must_use]
    pub fn new(
        format_id: &'static str,
        pipeline: RenderPipeline,
        title: impl Into<String>,
    ) -> Self {
        Self {
            format_id,
            pipeline,
            title: title.into(),
            sort_title: None,
            author: None,
            series_title: None,
            series_order: None,
            series_number: None,
            series_volume: None,
            summary: None,
            language: None,
            page_count: 0,
            chapter_count: 0,
            chapters: Vec::new(),
            chapter_payloads: Vec::new(),
            toc: Vec::new(),
            cover: None,
            tags: Vec::new(),
            isbn: None,
            external_urls: Vec::new(),
        }
    }
}

/// A persisted work row, reconstructed by the catalog layer for content reads.
///
/// Adapters are stateless and receive this record instead of scan-time state.
/// `fs_path` is the canonicalized filesystem path: an archive/document file, or
/// the directory for an `img_dir` work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkRecord {
    /// `works.id` (UUIDv7 string).
    pub id: String,
    /// Canonical `works.format` id.
    pub format_id: String,
    /// `works.render_pipeline`.
    pub pipeline: RenderPipeline,
    /// Canonical filesystem path (file or `img_dir` directory).
    pub fs_path: PathBuf,
    /// `works.page_count`.
    pub page_count: u32,
    /// `works.chapter_count`.
    pub chapter_count: u32,
    /// Chapter rows when the catalog has them loaded; may be empty.
    pub chapters: Vec<ChapterInfo>,
}

impl WorkRecord {
    /// Build a work record for content serving.
    #[must_use]
    pub fn new(
        id: impl Into<String>,
        format_id: impl Into<String>,
        pipeline: RenderPipeline,
        fs_path: impl Into<PathBuf>,
    ) -> Self {
        Self {
            id: id.into(),
            format_id: format_id.into(),
            pipeline,
            fs_path: fs_path.into(),
            page_count: 0,
            chapter_count: 0,
            chapters: Vec::new(),
        }
    }
}
