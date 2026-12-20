//! `.docx` (OOXML) and `.odt` (ODF) reflowable adapters: zip + `quick-xml`.
//!
//! Both formats are zipped XML: DOCX streams `word/document.xml` (plus
//! `docProps/core.xml` and `word/media/*`), ODT streams `content.xml` (plus
//! `meta.xml` and `Pictures/*`). Paragraphs, headings, inline emphasis and
//! embedded cover images become clean semantic HTML and are strictly sanitized
//! by [`crate::formats::markup`] (threat T1).
//!
//! The two container parsers live in [`docx`] and [`odt`]; the adapters and the
//! shared block→chapter grouping live here.

use std::path::Path;

mod docx;
mod odt;

#[cfg(test)]
mod tests;

pub(crate) use docx::parse_docx_file;
pub(crate) use odt::parse_odt_file;

use crate::formats::markup::{
    self, MAX_IMAGE_BYTES, clean_meta, make_chapter, sniff_image_media_type,
};
use crate::formats::{
    CoverImage, FormatAdapter, FormatResult, InspectedWork, RenderPipeline, SanitizedChapter,
    WorkRecord,
};

use super::epub::ReadBudget;

/// `works.format` id for Word documents.
pub(crate) const FORMAT_DOCX: &str = "docx";
/// `works.format` id for OpenDocument text documents.
pub(crate) const FORMAT_ODT: &str = "odt";
/// Cap for the main document XML stream.
const MAX_DOCUMENT_XML_BYTES: u64 = 16 * 1024 * 1024;
/// Cap for auxiliary metadata XML documents.
const MAX_META_XML_BYTES: u64 = 1024 * 1024;

/// One rendered semantic block of an office document.
#[derive(Debug)]
pub(super) enum OfficeBlock {
    /// Heading with level in `1..=6` and sanitized inline HTML.
    Heading(u8, String),
    /// Body paragraph inline HTML.
    Paragraph(String),
    /// Pre-rendered table HTML.
    Table(String),
}

pub(super) fn flush_chapter(
    title: Option<String>,
    html: &mut String,
    chapters: &mut Vec<super::markup::TextChapter>,
) {
    if html.trim().is_empty() {
        html.clear();
        return;
    }
    let raw = std::mem::take(html);
    chapters.push(make_chapter(title, None, &raw));
}

/// Groups blocks into chapters at level 1-2 headings (deeper headings stay
/// inline in the chapter body).
pub(super) fn chapters_from_blocks(blocks: Vec<OfficeBlock>) -> Vec<super::markup::TextChapter> {
    let mut chapters = Vec::new();
    let mut title: Option<String> = None;
    let mut html = String::new();
    for block in blocks {
        match block {
            OfficeBlock::Heading(level, inline) if level <= 2 => {
                flush_chapter(title.take(), &mut html, &mut chapters);
                let text = markup::plain_text(&inline);
                title = clean_meta(&text);
            }
            OfficeBlock::Heading(level, inline) => {
                html.push_str(&format!("<h{level}>{inline}</h{level}>"));
            }
            OfficeBlock::Paragraph(inline) => {
                if inline.trim().is_empty() {
                    continue;
                }
                html.push_str("<p>");
                html.push_str(&inline);
                html.push_str("</p>");
            }
            OfficeBlock::Table(table) => html.push_str(&table),
        }
    }
    flush_chapter(title, &mut html, &mut chapters);
    chapters
}

/// Extracts the first embedded image entry under `prefix/` as the cover.
pub(super) fn embedded_cover(
    entries: &[String],
    prefix: &str,
    zip: &mut super::epub::Archive,
    budget: &mut ReadBudget,
) -> FormatResult<Option<CoverImage>> {
    let lower_prefix = prefix.to_ascii_lowercase();
    let candidate = entries
        .iter()
        .filter(|name| {
            let lower = name.to_ascii_lowercase();
            lower.starts_with(&lower_prefix)
                && [".jpg", ".jpeg", ".png", ".webp", ".gif", ".bmp"]
                    .iter()
                    .any(|extension| lower.ends_with(extension))
        })
        .min_by_key(|name| {
            let lower = name.to_ascii_lowercase();
            let named_cover = lower.contains("cover") || lower.contains("thumb");
            usize::from(!named_cover) * 1000 + name.len()
        });
    let Some(name) = candidate else {
        return Ok(None);
    };
    let Some(bytes) = budget.try_read_entry(zip, name, MAX_IMAGE_BYTES)? else {
        return Ok(None);
    };
    let Some(mime) = sniff_image_media_type(&bytes) else {
        return Ok(None);
    };
    Ok(Some(CoverImage::new(bytes, mime)))
}

/// Wraps already-escaped inline HTML in the active character-format tags.
///
/// Shared with the RTF adapter, which tracks the same bold/italic/underline
/// state machine over control words.
pub(crate) fn wrap_run(
    inner: String,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
) -> String {
    if inner.is_empty() {
        return inner;
    }
    let mut html = inner;
    if strike {
        html = format!("<s>{html}</s>");
    }
    if underline {
        html = format!("<u>{html}</u>");
    }
    if italic {
        html = format!("<em>{html}</em>");
    }
    if bold {
        html = format!("<strong>{html}</strong>");
    }
    html
}

fn normalize_and_cap(raw: &str, cap: usize) -> String {
    let normalized = markup::normalize_text(raw);
    normalized.chars().take(cap).collect()
}

// ---------------------------------------------------------------------------
// Adapters.
// ---------------------------------------------------------------------------

/// `.docx` reflowable adapter.
#[derive(Debug, Default, Clone, Copy)]
pub struct DocxAdapter;

#[async_trait::async_trait]
impl FormatAdapter for DocxAdapter {
    fn format_id(&self) -> &'static str {
        FORMAT_DOCX
    }

    fn pipeline(&self) -> RenderPipeline {
        RenderPipeline::Text
    }

    async fn inspect(&self, path: &Path) -> FormatResult<InspectedWork> {
        markup::inspect_text(path, parse_docx_file).await
    }

    async fn read_chapter(
        &self,
        work: &WorkRecord,
        chapter_idx: u32,
    ) -> FormatResult<SanitizedChapter> {
        markup::read_text_chapter(work, chapter_idx, parse_docx_file).await
    }
}

/// `.odt` reflowable adapter.
#[derive(Debug, Default, Clone, Copy)]
pub struct OdtAdapter;

#[async_trait::async_trait]
impl FormatAdapter for OdtAdapter {
    fn format_id(&self) -> &'static str {
        FORMAT_ODT
    }

    fn pipeline(&self) -> RenderPipeline {
        RenderPipeline::Text
    }

    async fn inspect(&self, path: &Path) -> FormatResult<InspectedWork> {
        markup::inspect_text(path, parse_odt_file).await
    }

    async fn read_chapter(
        &self,
        work: &WorkRecord,
        chapter_idx: u32,
    ) -> FormatResult<SanitizedChapter> {
        markup::read_text_chapter(work, chapter_idx, parse_odt_file).await
    }
}
