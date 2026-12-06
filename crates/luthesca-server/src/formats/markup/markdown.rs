//! `.md`/`.markdown` reflowable adapter: CommonMark via `pulldown-cmark`,
//! converted to HTML and split by headings through the shared HTML pipeline.

use std::path::Path;

use pulldown_cmark::{Options, Parser, html};

use super::html::{book_from_document, parse_html_document};
use super::{FORMAT_MD, MAX_TEXT_BYTES, TextBook, decode_text, file_stem_title, read_file_capped};
use super::{inspect_text, read_text_chapter};
use crate::formats::{
    FormatAdapter, FormatResult, InspectedWork, RenderPipeline, SanitizedChapter, WorkRecord,
};

/// Renders CommonMark to HTML, then reuses the HTML chapter splitter/sanitizer.
fn book_from_markdown(source: &str, format_id: &'static str) -> FormatResult<TextBook> {
    let mut rendered = String::with_capacity(source.len() + source.len() / 4);
    html::push_html(&mut rendered, Parser::new_ext(source, Options::empty()));
    let document = parse_html_document(&rendered);
    book_from_document(&document, format_id, None)
}

/// Parses Markdown bytes: CommonMark → HTML → same chapter splitter/sanitizer.
pub(crate) fn parse_markdown_bytes(
    bytes: &[u8],
    format_id: &'static str,
) -> FormatResult<TextBook> {
    book_from_markdown(&decode_text(bytes), format_id)
}

/// Parses a `.md`/`.markdown` file.
pub(crate) fn parse_markdown_file(path: &Path) -> FormatResult<TextBook> {
    let bytes = read_file_capped(path, MAX_TEXT_BYTES)?;
    let mut book = parse_markdown_bytes(&bytes, FORMAT_MD)?;
    if book.title.is_none() {
        book.title = file_stem_title(path);
    }
    Ok(book)
}

/// Reflowable `.md`/`.markdown` adapter (CommonMark via `pulldown-cmark`).
#[derive(Debug, Default, Clone, Copy)]
pub struct MarkdownAdapter;

#[async_trait::async_trait]
impl FormatAdapter for MarkdownAdapter {
    fn format_id(&self) -> &'static str {
        FORMAT_MD
    }

    fn pipeline(&self) -> RenderPipeline {
        RenderPipeline::Text
    }

    async fn inspect(&self, path: &Path) -> FormatResult<InspectedWork> {
        inspect_text(path, parse_markdown_file).await
    }

    async fn read_chapter(
        &self,
        work: &WorkRecord,
        chapter_idx: u32,
    ) -> FormatResult<SanitizedChapter> {
        read_text_chapter(work, chapter_idx, parse_markdown_file).await
    }
}
