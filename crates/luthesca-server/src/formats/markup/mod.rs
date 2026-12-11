//! Shared reflowable-text plumbing: strict `ammonia` sanitization, deterministic
//! block anchors, charset decoding, and the text pipeline's intermediate model.
//!
//! Everything that reaches the reader goes through [`sanitize_html`] — a strict
//! `ammonia` allowlist (no `<script>`, no `on*=` handlers, `http(s)`-only URL
//! schemes, relative URLs dropped, `rel="noopener noreferrer"` links) — which is
//! the server-side half of threat **T1** (InitialIMPL.md §A.1.5).
//!
//! The same module owns the [`TextBook`]/[`TextChapter`] intermediate model used
//! by every reflowable adapter (EPUB, FB2, MOBI, HTML, TXT, Markdown, DOCX/ODT,
//! RTF). Each chapter carries deterministic [`BlockRef`] anchors (UTF-8 byte
//! offsets of top-level block start tags, per the T3.2 contract) so T5.3's WASM
//! tokenizer and the `reading_progress` row can address text stably.
//!
//! The `.html`/`.htm`/`.xhtml` and `.md`/`.markdown` adapters live in the
//! [`html`] and [`markdown`] submodules; they are re-exported here so the
//! registry can register them as `formats::markup::HtmlAdapter` /
//! `formats::markup::MarkdownAdapter`.

use std::collections::HashSet;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::LazyLock;

use super::{
    BlockRef, ChapterInfo, CoverImage, FormatError, FormatResult, InspectedWork, RenderPipeline,
    SanitizedChapter, TocEntry, WorkRecord,
};

mod html;
mod markdown;
mod split;

#[cfg(test)]
mod tests;

pub use html::HtmlAdapter;
#[cfg(test)]
pub(crate) use html::parse_html_file;
pub(crate) use html::{chapter_from_html_source, html_chapters_from_source, parse_html_document};
pub use markdown::MarkdownAdapter;
#[cfg(test)]
pub(crate) use markdown::{parse_markdown_bytes, parse_markdown_file};

/// Hard cap on bytes read for any single text/XML entry (threat **T2**).
pub(crate) const MAX_TEXT_BYTES: u64 = 16 * 1024 * 1024;
/// Hard cap on bytes read for an embedded cover image (threat **T2**/T4).
pub(crate) const MAX_IMAGE_BYTES: u64 = 64 * 1024 * 1024;

/// `works.format` id for the HTML adapter.
pub(crate) const FORMAT_HTML: &str = "html";
/// `works.format` id for the Markdown adapter.
pub(crate) const FORMAT_MD: &str = "md";

/// Maximum chapters retained for one reflowable work (heap-bomb guard, T2).
pub(crate) const MAX_TEXT_CHAPTERS: usize = 10_000;
/// Cumulative sanitized chapter-HTML cap for one reflowable work (T2 guard).
///
/// Zip containers additionally enforce [`super::epub`]'s compressed read budget;
/// this cap covers the retained in-memory payload regardless of source format.
pub(crate) const MAX_TOTAL_SANITIZED_HTML_BYTES: u64 = 64 * 1024 * 1024;

/// Builds an [`FormatError::InvalidData`] prefixed with the adapter format id.
pub(crate) fn text_error(format_id: &str, message: impl Into<String>) -> FormatError {
    FormatError::invalid(format!("{format_id}: {}", message.into()))
}

/// An entry/read cap violation with the entry name attached.
pub(crate) fn too_large(name: &str, limit: u64) -> FormatError {
    FormatError::too_large(format!("entry {name:?} exceeds {limit} byte cap"))
}

/// One sanitized chapter of a reflowable work, before index assignment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TextChapter {
    /// 1-based display order, assigned by [`TextBook::finalize`].
    pub chapter_idx: u32,
    /// Chapter title when the format supplies one.
    pub title: Option<String>,
    /// Format-specific locator (spine href, archive entry, …).
    pub href: Option<String>,
    /// Strictly sanitized HTML fragment.
    pub html: String,
    /// Word count over the extracted text.
    pub word_count: u32,
    /// Deterministic block anchors (byte offsets into [`Self::html`]).
    pub blocks: Vec<BlockRef>,
}

impl TextChapter {
    /// Converts to the shared [`SanitizedChapter`] payload, inventing a title
    /// when the format supplied none ("never empty" per the T3.2 contract).
    pub(crate) fn sanitized(&self) -> SanitizedChapter {
        let mut chapter = SanitizedChapter::new(
            self.chapter_idx,
            self.title
                .clone()
                .unwrap_or_else(|| format!("Chapter {}", self.chapter_idx)),
            self.html.clone(),
        );
        chapter.word_count = self.word_count;
        chapter.blocks = self.blocks.clone();
        chapter
    }
}

/// Parsed metadata + chapters of one reflowable work.
#[derive(Debug, Clone, Default)]
pub(crate) struct TextBook {
    /// `works.format` value (`epub`, `fb2`, `mobi`, `azw3`, `html`, `txt`, `md`, …).
    pub format_id: &'static str,
    /// Work title.
    pub title: Option<String>,
    /// Author / creator.
    pub author: Option<String>,
    /// Series title when the format declares one.
    pub series: Option<String>,
    /// Position inside [`Self::series`], when declared.
    pub series_index: Option<f32>,
    /// Language tag (`en`, `ja`, …).
    pub language: Option<String>,
    /// Plain-text summary / description.
    pub summary: Option<String>,
    /// Embedded cover art.
    pub cover: Option<CoverImage>,
    /// Free-form tag strings (genres, subjects).
    pub tags: Vec<String>,
    /// Chapters in display order, before index assignment.
    pub chapters: Vec<TextChapter>,
    /// Container-declared chapter count when it exceeds the number of readable
    /// [`Self::chapters`] (EPUB spine HTML items, including image-only front
    /// matter that sanitizes to no text). `None` means "use `chapters.len()`".
    ///
    /// The catalog persists this raw count (`works.chapter_count`) while the
    /// reader rows stay limited to readable chapters; see the EPUB book parser.
    pub declared_chapter_count: Option<u32>,
    /// Table of contents, pointing at 1-based chapter indices.
    pub toc: Vec<TocEntry>,
}

impl TextBook {
    /// Creates an empty book for `format_id`.
    pub(crate) fn new(format_id: &'static str) -> Self {
        TextBook {
            format_id,
            ..TextBook::default()
        }
    }

    /// Assigns 1-based chapter indices, derives a TOC fallback and rejects
    /// payloads with no readable content.
    ///
    /// Chapters whose sanitized body carries no readable text are dropped: a
    /// blank/image-only front-matter page sanitizes to empty markup (relative
    /// `<img>` URLs are denied) or entity-only whitespace, and persisting it as
    /// a reader row would make the reader open on an empty chapter.
    pub(crate) fn finalize(mut self) -> FormatResult<Self> {
        self.chapters.retain(|chapter| chapter.word_count > 0);
        if self.chapters.is_empty() {
            return Err(text_error(
                self.format_id,
                "no readable chapter content found",
            ));
        }
        if self.chapters.iter().any(split::needs_split) {
            let mut expanded = Vec::with_capacity(self.chapters.len());
            for chapter in self.chapters.drain(..) {
                expanded.extend(split::split_oversized_chapter(chapter));
            }
            self.chapters = expanded;
            self.declared_chapter_count = None;
            self.toc.clear();
        }
        let readable_chapters = u32::try_from(self.chapters.len()).unwrap_or(u32::MAX);
        let declared_chapters = self.declared_chapter_count.unwrap_or(readable_chapters);
        let chapter_cap = u32::try_from(MAX_TEXT_CHAPTERS).unwrap_or(u32::MAX);
        if readable_chapters > chapter_cap || declared_chapters > chapter_cap {
            return Err(FormatError::too_large(format!(
                "{}: {declared_chapters} declared spine chapters ({readable_chapters} readable) exceed the {MAX_TEXT_CHAPTERS}-chapter text cap",
                self.format_id
            )));
        }
        let mut sanitized_bytes: u64 = 0;
        for chapter in &self.chapters {
            let chapter_bytes = u64::try_from(chapter.html.len()).unwrap_or(u64::MAX);
            sanitized_bytes = sanitized_bytes.checked_add(chapter_bytes).ok_or_else(|| {
                FormatError::too_large("sanitized chapter HTML size overflows the budget")
            })?;
            if sanitized_bytes > MAX_TOTAL_SANITIZED_HTML_BYTES {
                return Err(FormatError::too_large(format!(
                    "{}: sanitized chapter HTML exceeds the {MAX_TOTAL_SANITIZED_HTML_BYTES}-byte text cap",
                    self.format_id
                )));
            }
        }
        for (idx, chapter) in self.chapters.iter_mut().enumerate() {
            chapter.chapter_idx = u32::try_from(idx + 1).unwrap_or(u32::MAX);
        }
        if self.toc.is_empty() {
            self.toc = self
                .chapters
                .iter()
                .filter_map(|chapter| {
                    chapter.title.as_ref().map(|title| TocEntry {
                        title: title.clone(),
                        chapter_idx: chapter.chapter_idx,
                    })
                })
                .collect();
        }
        Ok(self)
    }

    /// Per-chapter `media.db:chapters` rows.
    pub(crate) fn chapter_infos(&self) -> Vec<ChapterInfo> {
        self.chapters
            .iter()
            .map(|chapter| ChapterInfo {
                idx: chapter.chapter_idx,
                title: chapter.title.clone(),
                href: chapter.href.clone(),
                page_count: 0,
                word_count: chapter.word_count,
            })
            .collect()
    }

    /// Selects one chapter by its 1-based index.
    pub(crate) fn chapter(&self, chapter_idx: u32) -> FormatResult<TextChapter> {
        self.chapters
            .iter()
            .find(|chapter| chapter.chapter_idx == chapter_idx)
            .cloned()
            .ok_or_else(|| FormatError::ChapterOutOfRange {
                chapter_idx,
                chapter_count: u32::try_from(self.chapters.len()).unwrap_or(u32::MAX),
            })
    }

    /// Converts the inspect-time model into the shared [`InspectedWork`].
    ///
    /// `fallback_title` is the container's file stem (the catalog requires a
    /// non-empty display title).
    pub(crate) fn to_inspected(&self, fallback_title: &str) -> InspectedWork {
        let title = self
            .title
            .clone()
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| fallback_title.to_string());
        let mut work = InspectedWork::new(self.format_id, RenderPipeline::Text, title);
        work.author = self.author.clone();
        work.series_title = self.series.clone();
        work.series_order = self.series_index;
        work.summary = self.summary.clone();
        work.language = self.language.clone();
        work.chapter_count = self
            .declared_chapter_count
            .unwrap_or_else(|| u32::try_from(self.chapters.len()).unwrap_or(u32::MAX));
        work.chapters = self.chapter_infos();
        work.chapter_payloads = self.chapters.iter().map(TextChapter::sanitized).collect();
        work.toc = self.toc.clone();
        work.cover = self.cover.clone();
        work.tags = self.tags.clone();
        work
    }
}

/// Strict `ammonia` sanitizer shared by every reflowable adapter.
static SANITIZER: LazyLock<ammonia::Builder<'static>> = LazyLock::new(|| {
    let mut builder = ammonia::Builder::default();
    builder
        .link_rel(Some("noopener noreferrer"))
        .url_schemes(HashSet::from(["http", "https"]))
        .url_relative(ammonia::UrlRelative::Deny);
    builder
});

/// Sanitizes an untrusted HTML fragment for server-side serving (threat T1).
///
/// The allowlist is `ammonia`'s conservative default minus relative URLs and
/// every scheme except `http`/`https`; `<script>`/`<style>` contents are
/// stripped entirely and event-handler attributes never survive.
pub(crate) fn sanitize_html(fragment: &str) -> String {
    SANITIZER.clean(fragment).to_string()
}

/// Collapses HTML whitespace and trims an untrusted metadata string.
pub(crate) fn normalize_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut pending_space = false;
    for ch in raw.chars() {
        if ch.is_whitespace() {
            pending_space = !out.is_empty();
        } else {
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push(ch);
        }
    }
    out
}

/// Normalizes and caps an untrusted metadata string (title, author, …).
pub(crate) fn clean_meta(raw: &str) -> Option<String> {
    let text = normalize_text(raw);
    if text.is_empty() {
        None
    } else {
        Some(text.chars().take(512).collect())
    }
}

/// Escapes adapter-extracted plain text for embedding in generated HTML.
///
/// The output is still fed through [`sanitize_html`]; escaping keeps literal
/// `<`, `>` and `&` from being interpreted as markup in the first place.
pub(crate) fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Builds a sanitized [`TextChapter`] from an untrusted HTML fragment.
///
/// `chapter_idx` is a placeholder here; [`TextBook::finalize`] assigns the final
/// 1-based order.
pub(crate) fn make_chapter(
    title: Option<String>,
    href: Option<String>,
    raw_html: &str,
) -> TextChapter {
    let html = sanitize_html(raw_html);
    let blocks = block_refs(&html);
    let word_count = count_words(&plain_text(&html));
    TextChapter {
        chapter_idx: 0,
        title: title.and_then(|title| clean_meta(&title)),
        href,
        html,
        word_count,
        blocks,
    }
}

/// Counts words in already-extracted text (`split_whitespace` runs).
pub(crate) fn count_words(text: &str) -> u32 {
    u32::try_from(text.split_whitespace().count()).unwrap_or(u32::MAX)
}

/// Semantic leaf block tags that always form a single anchorable block (their
/// nested children are not split into separate blocks).
const LEAF_BLOCK_TAGS: &[&str] = &[
    "address",
    "blockquote",
    "dl",
    "figcaption",
    "figure",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "ol",
    "p",
    "pre",
    "summary",
    "table",
    "ul",
];

/// Full block-level tag set (used by `html.rs` to detect whether a fragment
/// already contains block markup).
pub(super) const BLOCK_TAGS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "details",
    "div",
    "dl",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "main",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "summary",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "ul",
];

/// Structural container tags that unwrap when they hold child blocks (e.g. an
/// EPUB chapter wrapped in `<div class="chapter">` or `<section>`), and only
/// emit as a leaf block when they contain no nested block elements.
const CONTAINER_TAGS: &[&str] = &[
    "article", "aside", "details", "div", "fieldset", "footer", "form", "header", "hgroup", "main",
    "nav", "section",
];

/// Void HTML elements that never increase the block nesting depth.
const VOID_TAGS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

fn is_leaf_block_tag(name: &str) -> bool {
    LEAF_BLOCK_TAGS.contains(&name)
}

fn is_container_tag(name: &str) -> bool {
    CONTAINER_TAGS.contains(&name)
}

fn is_any_block_tag(name: &str) -> bool {
    is_leaf_block_tag(name) || is_container_tag(name)
}

fn is_void_tag(name: &str) -> bool {
    VOID_TAGS.contains(&name)
}

struct OpenContainer {
    start: usize,
    has_child_block: bool,
}

/// Computes deterministic leaf-block anchors over sanitized chapter HTML.
///
/// Structural wrapper containers (`<div>`, `<section>`, `<article>`, `<main>`,
/// …) unwrap down to their semantic child blocks (`<p>`, `<h1>`–`<h6>`,
/// `<blockquote>`, `<ul>`, `<pre>`, `<table>`, `<figure>`, …) so an EPUB that
/// wraps an entire chapter in one `<div>` still produces per-paragraph anchors.
/// A container with no nested blocks (e.g. `<div>Paragraph</div>`) is emitted
/// as a single leaf block. `char_offset` is the UTF-8 **byte** offset of each
/// block's opening tag inside `html`. Text-only fragments yield one block at 0.
pub(crate) fn block_refs(html: &str) -> Vec<BlockRef> {
    let bytes = html.as_bytes();
    let mut starts: Vec<usize> = Vec::new();
    let mut leaf_depth: u32 = 0;
    let mut containers: Vec<OpenContainer> = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            let Some(tag_end) = bytes[i + 1..].iter().position(|byte| *byte == b'>') else {
                break;
            };
            let tag_end = i + 1 + tag_end;
            let mut cursor = i + 1;
            let closing = bytes.get(cursor) == Some(&b'/');
            if closing {
                cursor += 1;
            }
            let name_start = cursor;
            while cursor < tag_end
                && !bytes[cursor].is_ascii_whitespace()
                && bytes[cursor] != b'/'
                && bytes[cursor] != b'>'
            {
                cursor += 1;
            }
            let name = html[name_start..cursor].to_ascii_lowercase();
            let self_closing = html[i..=tag_end]
                .trim_end_matches('>')
                .trim_end()
                .ends_with('/');
            if leaf_depth > 0 {
                if closing {
                    if is_any_block_tag(&name) {
                        leaf_depth -= 1;
                    }
                } else if !self_closing && !is_void_tag(&name) && is_any_block_tag(&name) {
                    leaf_depth += 1;
                }
            } else if closing {
                if is_container_tag(&name)
                    && let Some(container) = containers.pop()
                    && !container.has_child_block
                {
                    for parent in &mut containers {
                        parent.has_child_block = true;
                    }
                    starts.push(container.start);
                }
            } else if is_leaf_block_tag(&name) {
                for parent in &mut containers {
                    parent.has_child_block = true;
                }
                starts.push(i);
                if !self_closing && !is_void_tag(&name) {
                    leaf_depth = 1;
                }
            } else if is_container_tag(&name) && !self_closing && !is_void_tag(&name) {
                containers.push(OpenContainer {
                    start: i,
                    has_child_block: false,
                });
            }
            i = tag_end + 1;
        } else {
            i += utf8_char_len(bytes[i]);
        }
    }
    while let Some(container) = containers.pop() {
        if !container.has_child_block {
            for parent in &mut containers {
                parent.has_child_block = true;
            }
            starts.push(container.start);
        }
    }
    let mut refs = Vec::with_capacity(starts.len());
    for start in starts {
        let Ok(block_idx) = u32::try_from(refs.len()) else {
            break;
        };
        let Ok(char_offset) = u32::try_from(start) else {
            break;
        };
        refs.push(BlockRef::new(block_idx, char_offset));
    }
    if refs.is_empty() && !html.trim().is_empty() {
        refs.push(BlockRef::new(0, 0));
    }
    refs
}

/// Length in bytes of the UTF-8 scalar starting with `lead`.
fn utf8_char_len(lead: u8) -> usize {
    match lead {
        0x00..=0x7F => 1,
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        _ => 4,
    }
}

/// Strips tags and decodes the handful of entities `ammonia` serializes,
/// inserting whitespace at element boundaries so word counts stay sane.
pub(crate) fn plain_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    let mut push_space = false;
    let mut chars = html.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '<' => {
                in_tag = true;
                push_space = !out.is_empty();
            }
            '>' => {
                in_tag = false;
                if push_space {
                    out.push(' ');
                    push_space = false;
                }
            }
            '&' if !in_tag => {
                let mut entity = String::new();
                while let Some(next) = chars.peek().copied() {
                    entity.push(next);
                    chars.next();
                    if next == ';' || entity.len() > 8 {
                        break;
                    }
                }
                match entity.as_str() {
                    "amp;" => out.push('&'),
                    "lt;" => out.push('<'),
                    "gt;" => out.push('>'),
                    "quot;" => out.push('"'),
                    "#39;" => out.push('\''),
                    "nbsp;" => out.push(' '),
                    _ => {
                        out.push('&');
                        out.push_str(&entity);
                    }
                }
            }
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

/// Decodes raw text bytes to UTF-8.
///
/// Handles UTF-8/UTF-16 BOMs, BOM-less UTF-16 heuristics (very common for
/// Windows-authored `.txt`), passes valid UTF-8 through untouched and otherwise
/// asks `chardetng` (Shift-JIS, GBK, Windows-1252, …), decoding with
/// `encoding_rs`.
pub(crate) fn decode_text(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let (decoded, _, _) = encoding_rs::UTF_16LE.decode(rest);
        return decoded.into_owned();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let (decoded, _, _) = encoding_rs::UTF_16BE.decode(rest);
        return decoded.into_owned();
    }
    if let Some(encoding) = sniff_bomless_utf16(bytes) {
        let (decoded, _, _) = encoding.decode(bytes);
        return decoded.into_owned();
    }
    // Valid UTF-8 is authoritative; `chardetng` never needs to guess it.
    if std::str::from_utf8(bytes).is_ok() {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    let mut detector = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Allow);
    detector.feed(bytes, true);
    let encoding = detector.guess(None, chardetng::Utf8Detection::Allow);
    let (decoded, _, _) = encoding.decode(bytes);
    decoded.into_owned()
}

/// Detects BOM-less UTF-16LE/BE by measuring NUL-byte placement.
fn sniff_bomless_utf16(bytes: &[u8]) -> Option<&'static encoding_rs::Encoding> {
    if bytes.len() < 4 || !bytes.len().is_multiple_of(2) {
        return None;
    }
    let sample = &bytes[..bytes.len().min(4096)];
    let mut even_nul = 0usize;
    let mut odd_nul = 0usize;
    let mut index = 0usize;
    let mut pairs = 0usize;
    while index + 1 < sample.len() {
        pairs += 1;
        if sample[index] == 0 {
            even_nul += 1;
        }
        if sample[index + 1] == 0 {
            odd_nul += 1;
        }
        index += 2;
    }
    if pairs == 0 {
        return None;
    }
    // At least 60% of pair bytes are NUL on one side and at most one tenth on
    // the other: ASCII-heavy UTF-16 text (the common BOM-less case).
    if odd_nul * 10 >= pairs * 6 && even_nul * 10 <= pairs {
        return Some(encoding_rs::UTF_16LE);
    }
    if even_nul * 10 >= pairs * 6 && odd_nul * 10 <= pairs {
        return Some(encoding_rs::UTF_16BE);
    }
    None
}

/// Sniffs an image MIME type from magic bytes.
pub(crate) fn sniff_image_media_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if bytes.len() > 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    None
}

/// Reads at most `cap` bytes from `path`, erroring if the file is larger.
pub(crate) fn read_file_capped(path: &Path, cap: u64) -> FormatResult<Vec<u8>> {
    let file = File::open(path)?;
    let size = file.metadata()?.len();
    if size > cap {
        return Err(too_large(&path.display().to_string(), cap));
    }
    let mut bytes = Vec::with_capacity(usize::try_from(size).unwrap_or(0).saturating_add(1));
    file.take(cap + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > cap {
        return Err(too_large(&path.display().to_string(), cap));
    }
    Ok(bytes)
}

// ---------------------------------------------------------------------------
// Generic async glue shared by every text adapter in this task.
// ---------------------------------------------------------------------------

/// File-stem display title fallback for containers without metadata.
pub(crate) fn file_stem_title(path: &Path) -> Option<String> {
    path.file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .and_then(|stem| clean_meta(&stem))
}

/// Runs `parse` on the blocking pool and converts the result to [`InspectedWork`].
///
/// Adapters are stateless and all file/archive reads are CPU+blocking-IO heavy,
/// so every async entry point offloads the synchronous parser this way.
pub(crate) async fn inspect_text<F>(path: &Path, parse: F) -> FormatResult<InspectedWork>
where
    F: FnOnce(&Path) -> FormatResult<TextBook> + Send + 'static,
{
    let fallback_title = file_stem_title(path).unwrap_or_else(|| "Untitled".to_string());
    let owned = path.to_path_buf();
    let book = tokio::task::spawn_blocking(move || parse(&owned))
        .await
        .map_err(|err| FormatError::invalid(format!("text parser task failed: {err}")))??;
    Ok(book.to_inspected(&fallback_title))
}

/// Re-opens [`WorkRecord::fs_path`], parses it and returns one sanitized chapter.
pub(crate) async fn read_text_chapter<F>(
    work: &WorkRecord,
    chapter_idx: u32,
    parse: F,
) -> FormatResult<SanitizedChapter>
where
    F: FnOnce(&Path) -> FormatResult<TextBook> + Send + 'static,
{
    let path = work.fs_path.clone();
    let book = tokio::task::spawn_blocking(move || parse(&path))
        .await
        .map_err(|err| FormatError::invalid(format!("text parser task failed: {err}")))??;
    book.chapter(chapter_idx).map(|chapter| chapter.sanitized())
}
