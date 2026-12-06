//! `.html`/`.htm`/`.xhtml` reflowable adapter: `scraper` document extraction,
//! `<h1>`–`<h3>` chapter/TOC splitting and the shared `ammonia` sanitizer.

use std::collections::HashSet;
use std::path::Path;

use scraper::{ElementRef, Html, Selector};

use super::{
    BLOCK_TAGS, FORMAT_HTML, MAX_TEXT_BYTES, TextBook, TextChapter, clean_meta, decode_text,
    file_stem_title, make_chapter, normalize_text, read_file_capped, text_error,
};
use super::{inspect_text, read_text_chapter};
use crate::formats::{
    FormatAdapter, FormatResult, InspectedWork, RenderPipeline, SanitizedChapter, WorkRecord,
};

fn parse_selector(css: &str) -> FormatResult<Selector> {
    Selector::parse(css)
        .map_err(|err| text_error(FORMAT_HTML, format!("bad static selector {css:?}: {err}")))
}

/// Extracts the first `<title>` text of a parsed document.
fn document_title(document: &Html) -> Option<String> {
    let selector = Selector::parse("title").ok()?;
    document
        .select(&selector)
        .next()
        .map(|element| normalize_text(&element.text().collect::<String>()))
        .and_then(|text| clean_meta(&text))
}

/// Extracts a document author from the usual `<meta>` spellings.
fn document_author(document: &Html) -> Option<String> {
    let selector = Selector::parse("meta").ok()?;
    for element in document.select(&selector) {
        let attr = |name: &str| element.value().attr(name);
        let key = attr("name")
            .or_else(|| attr("property"))
            .unwrap_or_default()
            .to_ascii_lowercase();
        if matches!(
            key.as_str(),
            "author" | "dc.creator" | "dcterms.creator" | "article:author"
        ) && let Some(content) = attr("content")
            && let Some(author) = clean_meta(content)
        {
            return Some(author);
        }
    }
    None
}

/// Body children of a parsed document, flattened to top-level block elements.
fn top_level_blocks<'a>(document: &'a Html) -> FormatResult<Vec<ElementRef<'a>>> {
    let selector = parse_selector(
        "address, article, aside, blockquote, details, div, dl, fieldset, figcaption, figure, \
         footer, form, h1, h2, h3, h4, h5, h6, header, hgroup, main, nav, ol, p, pre, section, \
         summary, table, ul, hr",
    )?;
    let block_set: HashSet<&str> = BLOCK_TAGS.iter().copied().collect();
    let mut blocks = Vec::new();
    for element in document.select(&selector) {
        let nested = element
            .ancestors()
            .skip(1)
            .filter_map(ElementRef::wrap)
            .any(|ancestor| block_set.contains(ancestor.value().name()));
        if !nested {
            blocks.push(element);
        }
    }
    Ok(blocks)
}

/// Splits a parsed HTML/XHTML/Markdown-rendered document into sanitized chapters
/// at `<h1>`–`<h3>` boundaries (InitialIMPL.md §A.1.6: `.html` TOC is built from
/// `h1`–`h3`).
fn chapters_from_document(document: &Html) -> FormatResult<Vec<TextChapter>> {
    let blocks = top_level_blocks(document)?;
    let mut chapters = Vec::new();
    let mut current_title: Option<String> = None;
    let mut current_html = String::new();

    fn flush(title: Option<String>, buffer: &mut String, out: &mut Vec<TextChapter>) {
        if buffer.trim().is_empty() {
            buffer.clear();
            return;
        }
        let raw = std::mem::take(buffer);
        out.push(make_chapter(title, None, &raw));
    }

    for block in blocks {
        let tag = block.value().name().to_ascii_lowercase();
        if matches!(tag.as_str(), "h1" | "h2" | "h3") {
            flush(current_title.take(), &mut current_html, &mut chapters);
            let heading = normalize_text(&block.text().collect::<String>());
            current_title = clean_meta(&heading);
            continue;
        }
        current_html.push_str(&block.html());
    }
    flush(current_title.take(), &mut current_html, &mut chapters);
    chapters.retain(|chapter| !chapter.html.trim().is_empty());

    if chapters.is_empty() {
        // A document without any block-level markup: keep a single sanitized
        // body chapter so plain prose pages still render.
        let body_html = document
            .select(&parse_selector("body")?)
            .next()
            .map_or_else(
                || document.root_element().inner_html(),
                |body| body.inner_html(),
            );
        let fallback = make_chapter(None, None, &body_html);
        if fallback.html.trim().is_empty() {
            return Err(text_error(
                FORMAT_HTML,
                "document has no readable body content",
            ));
        }
        chapters = vec![fallback];
    }
    Ok(chapters)
}

/// Extracts the sanitized body HTML of one XHTML/HTML document as a single
/// [`TextChapter`] (used by EPUB spine items, DOCX/ODT and MOBI).
///
/// The chapter title is the caller-supplied TOC label, else the document's
/// first `h1`–`h3` heading, else `None` (the reader falls back to
/// `"Chapter {idx}"`).
pub(crate) fn chapter_from_html_source(
    source: &str,
    title: Option<String>,
    href: Option<String>,
) -> FormatResult<TextChapter> {
    let document = Html::parse_document(source);
    let heading = first_heading_title(&document);
    let body_html = document
        .select(&parse_selector("body")?)
        .next()
        .map_or_else(
            || document.root_element().inner_html(),
            |body| body.inner_html(),
        );
    let resolved_title = title.or(heading);
    Ok(make_chapter(resolved_title, href, &body_html))
}

/// Splits one HTML/XHTML source document into sanitized chapters at `h1`–`h3`
/// boundaries (used by MOBI/RTF/FB2-style single-stream HTML).
pub(crate) fn html_chapters_from_source(source: &str) -> FormatResult<Vec<TextChapter>> {
    let document = Html::parse_document(source);
    chapters_from_document(&document)
}

/// First `<h1>`–`<h3>` heading text of a parsed document.
pub(crate) fn first_heading_title(document: &Html) -> Option<String> {
    let selector = Selector::parse("h1, h2, h3").ok()?;
    document
        .select(&selector)
        .next()
        .map(|heading| normalize_text(&heading.text().collect::<String>()))
        .and_then(|text| clean_meta(&text))
}

/// Shared HTML document → [`TextBook`] conversion.
pub(super) fn book_from_document(
    document: &Html,
    format_id: &'static str,
    fallback_title: Option<String>,
) -> FormatResult<TextBook> {
    let heading_title = first_heading_title(document);
    let mut book = TextBook::new(format_id);
    book.title = document_title(document)
        .or(heading_title)
        .or(fallback_title);
    book.author = document_author(document);
    book.chapters = chapters_from_document(document)?;
    book.finalize()
}

/// Parses HTML/XHTML bytes into the intermediate model.
pub(crate) fn parse_html_bytes(bytes: &[u8], format_id: &'static str) -> FormatResult<TextBook> {
    let source = decode_text(bytes);
    let document = Html::parse_document(&source);
    book_from_document(&document, format_id, None)
}

/// Parses a `.html`/`.htm`/`.xhtml` file.
pub(crate) fn parse_html_file(path: &Path) -> FormatResult<TextBook> {
    let bytes = read_file_capped(path, MAX_TEXT_BYTES)?;
    let mut book = parse_html_bytes(&bytes, FORMAT_HTML)?;
    if book.title.is_none() {
        book.title = file_stem_title(path);
    }
    Ok(book)
}

/// Reflowable `.html`/`.htm`/`.xhtml` adapter.
#[derive(Debug, Default, Clone, Copy)]
pub struct HtmlAdapter;

#[async_trait::async_trait]
impl FormatAdapter for HtmlAdapter {
    fn format_id(&self) -> &'static str {
        FORMAT_HTML
    }

    fn pipeline(&self) -> RenderPipeline {
        RenderPipeline::Text
    }

    async fn inspect(&self, path: &Path) -> FormatResult<InspectedWork> {
        inspect_text(path, parse_html_file).await
    }

    async fn read_chapter(
        &self,
        work: &WorkRecord,
        chapter_idx: u32,
    ) -> FormatResult<SanitizedChapter> {
        read_text_chapter(work, chapter_idx, parse_html_file).await
    }
}
