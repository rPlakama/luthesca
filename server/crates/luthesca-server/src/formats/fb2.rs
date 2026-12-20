//! FictionBook 2 (`.fb2` and `.fb2.zip`) reflowable adapter.
//!
//! Parses the FictionBook 2 XML (`<description><title-info>`, embedded
//! `<binary>` cover art, `<section>` chapters and `<body name="notes">`
//! footnotes) into sanitized chapter HTML (threat T1 via [`super::markup`]).
//!
//! This module also hosts the small namespace-agnostic XML tree used by the
//! OOXML/ODF adapter (`quick-xml` events → light DOM, bounded depth/node count)
//! because FB2 is the canonical XML book format of this task; `office.rs` reuses
//! it for `word/document.xml` and `content.xml`.

use std::path::Path;

use base64::Engine as _;
use quick_xml::XmlVersion;
use quick_xml::events::{BytesStart, Event};
use quick_xml::reader::Reader as XmlReader;

use super::epub::{entry_names, open_text_archive};
use super::markup::{
    self, MAX_TEXT_BYTES, TextBook, clean_meta, decode_text, escape_html, make_chapter,
    normalize_text, sniff_image_media_type, text_error,
};
use super::{
    CoverImage, FormatAdapter, FormatResult, InspectedWork, RenderPipeline, SanitizedChapter,
    WorkRecord,
};

/// `works.format` id for FictionBook 2 works.
pub(crate) const FORMAT_FB2: &str = "fb2";

/// Maximum XML element nesting accepted from an untrusted book.
const MAX_XML_DEPTH: usize = 128;
/// Maximum number of XML nodes built from one document (memory bound).
const MAX_XML_NODES: usize = 200_000;
/// Maximum number of extracted cover bytes (threat T2/T4).
const MAX_COVER_BYTES: u64 = 64 * 1024 * 1024;

// ---------------------------------------------------------------------------
// Lightweight XML tree (shared with office.rs).
// ---------------------------------------------------------------------------

/// One XML node: local (namespace-stripped) lowercase name, attributes and
/// ordered children. Text runs are kept in document order.
#[derive(Debug)]
pub(crate) struct XmlNode {
    /// Lowercase local element name (`title-info`, `p`, `section`, …).
    pub name: String,
    /// Attribute name/value pairs, local-namespace-stripped.
    pub attrs: Vec<(String, String)>,
    /// Ordered children (elements and text).
    pub children: Vec<XmlChild>,
}

/// Child of an [`XmlNode`].
#[derive(Debug)]
pub(crate) enum XmlChild {
    /// A nested element.
    Element(XmlNode),
    /// A text run (already entity-unescaped).
    Text(String),
}

impl XmlNode {
    fn empty() -> Self {
        XmlNode {
            name: String::new(),
            attrs: Vec::new(),
            children: Vec::new(),
        }
    }

    /// Attribute lookup by lowercase local name.
    pub(crate) fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// First direct child with `name`.
    pub(crate) fn child(&self, name: &str) -> Option<&XmlNode> {
        self.children.iter().find_map(|child| match child {
            XmlChild::Element(element) if element.name == name => Some(element),
            _ => None,
        })
    }

    /// All direct children named `name`.
    pub(crate) fn children_named<'a>(
        &'a self,
        name: &'a str,
    ) -> impl Iterator<Item = &'a XmlNode> + 'a {
        self.children.iter().filter_map(move |child| match child {
            XmlChild::Element(element) if element.name == name => Some(element),
            _ => None,
        })
    }

    /// Exact descendant text without whitespace normalization (OOXML runs
    /// preserve spaces via `xml:space="preserve"`).
    pub(crate) fn raw_text(&self) -> String {
        let mut out = String::new();
        fn collect(node: &XmlNode, out: &mut String) {
            for child in &node.children {
                match child {
                    XmlChild::Text(text) => out.push_str(text),
                    XmlChild::Element(element) => collect(element, out),
                }
            }
        }
        collect(self, &mut out);
        out
    }

    /// Concatenated descendant text, normalized to single spaces.
    pub(crate) fn text(&self) -> String {
        let mut out = String::new();
        self.collect_text(&mut out);
        normalize_text(&out)
    }

    fn collect_text(&self, out: &mut String) {
        for child in &self.children {
            match child {
                XmlChild::Text(text) => {
                    out.push_str(text);
                    out.push(' ');
                }
                XmlChild::Element(element) => element.collect_text(out),
            }
        }
    }
}

/// Parses an XML document into a bounded [`XmlNode`] tree.
///
/// `format_id` is used for error messages; the DOM is namespace-agnostic
/// (local names only) which is exactly what OPF/FB2/OOXML/ODF parsing needs.
pub(crate) fn parse_xml_tree(source: &str, format_id: &'static str) -> FormatResult<XmlNode> {
    let mut reader = XmlReader::from_str(source);
    reader.config_mut().trim_text(true);
    let mut stack: Vec<XmlNode> = Vec::new();
    let mut root: Option<XmlNode> = None;
    let mut nodes = 0usize;

    fn build_node(element: &BytesStart<'_>) -> XmlNode {
        let mut node = XmlNode::empty();
        node.name = element.local_name().into_inner().to_ascii_lowercase();
        for attribute in element.attributes().flatten() {
            let name = attribute.key.local_name().into_inner().to_ascii_lowercase();
            let value = attribute
                .normalized_value(XmlVersion::Implicit1_0)
                .map(|value| value.into_owned())
                .unwrap_or_default();
            node.attrs.push((name, value));
        }
        node
    }

    loop {
        let event = reader
            .read_event()
            .map_err(|err| text_error(format_id, format!("invalid XML: {err}")))?;
        match event {
            Event::Eof => break,
            Event::Start(start) => {
                nodes += 1;
                if nodes > MAX_XML_NODES {
                    return Err(text_error(format_id, "XML document has too many nodes"));
                }
                if stack.len() >= MAX_XML_DEPTH {
                    return Err(text_error(format_id, "XML document nests too deeply"));
                }
                stack.push(build_node(&start));
            }
            Event::Empty(start) => {
                nodes += 1;
                if nodes > MAX_XML_NODES {
                    return Err(text_error(format_id, "XML document has too many nodes"));
                }
                let node = build_node(&start);
                match stack.last_mut() {
                    Some(parent) => parent.children.push(XmlChild::Element(node)),
                    None => root = Some(node),
                }
            }
            Event::Text(text) => {
                if let Some(parent) = stack.last_mut() {
                    let content = text.xml_content(XmlVersion::Implicit1_0).into_owned();
                    if !content.trim().is_empty() {
                        parent.children.push(XmlChild::Text(content));
                    }
                }
            }
            Event::CData(cdata) => {
                if let Some(parent) = stack.last_mut() {
                    parent
                        .children
                        .push(XmlChild::Text(cdata.into_inner().into_owned()));
                }
            }
            Event::GeneralRef(reference) => {
                if let Some(parent) = stack.last_mut()
                    && let Some(replacement) =
                        crate::formats::epub::resolve_xml_reference(&reference)
                {
                    parent.children.push(XmlChild::Text(replacement));
                }
            }
            Event::End(_) => {
                let Some(node) = stack.pop() else {
                    return Err(text_error(format_id, "unbalanced XML end tag"));
                };
                match stack.last_mut() {
                    Some(parent) => parent.children.push(XmlChild::Element(node)),
                    None => root = Some(node),
                }
            }
            _ => {}
        }
    }
    root.ok_or_else(|| text_error(format_id, "XML document has no root element"))
}

// ---------------------------------------------------------------------------
// FB2 parsing.
// ---------------------------------------------------------------------------

fn author_name(author: &XmlNode) -> Option<String> {
    let part = |name: &str| {
        author
            .child(name)
            .map(XmlNode::text)
            .filter(|v| !v.is_empty())
    };
    let mut parts: Vec<String> = ["first-name", "middle-name", "last-name"]
        .iter()
        .filter_map(|name| part(name))
        .collect();
    if parts.is_empty() {
        parts.extend(part("nickname"));
    }
    clean_meta(&parts.join(" "))
}

/// Renders inline FB2 elements (`emphasis`, `strong`, …) into HTML.
fn render_inline(element: &XmlNode, out: &mut String) {
    match element.name.as_str() {
        "p" => {
            out.push_str("<p>");
            render_children(element, out);
            out.push_str("</p>");
        }
        "emphasis" => wrap("em", element, out),
        "strong" => wrap("strong", element, out),
        "code" => wrap("code", element, out),
        "strikethrough" => wrap("s", element, out),
        "sub" => wrap("sub", element, out),
        "sup" => wrap("sup", element, out),
        "a" => render_link(element, out),
        "empty-line" => out.push_str("<br>"),
        "subtitle" => wrap("h3", element, out),
        "epigraph" | "cite" => wrap("blockquote", element, out),
        "poem" | "stanza" => wrap("div", element, out),
        "v" | "text-author" => {
            out.push_str("<p>");
            render_children(element, out);
            out.push_str("</p>");
        }
        "image" => {}
        "date" => {}
        _ => render_children(element, out),
    }
}

fn wrap(tag: &str, element: &XmlNode, out: &mut String) {
    out.push('<');
    out.push_str(tag);
    out.push('>');
    render_children(element, out);
    out.push_str("</");
    out.push_str(tag);
    out.push('>');
}

fn render_link(element: &XmlNode, out: &mut String) {
    if let Some(href) = element.attr("href") {
        if href.starts_with('#') {
            // Footnote / in-document anchor: keep the visible marker as a sup.
            out.push_str("<sup>");
            render_children(element, out);
            out.push_str("</sup>");
        } else if href.starts_with("http://") || href.starts_with("https://") {
            out.push_str("<a href=\"");
            out.push_str(&escape_html(href));
            out.push_str("\">");
            render_children(element, out);
            out.push_str("</a>");
        } else {
            render_children(element, out);
        }
    } else {
        render_children(element, out);
    }
}

fn render_children(element: &XmlNode, out: &mut String) {
    for child in &element.children {
        match child {
            XmlChild::Text(text) => out.push_str(&escape_html(text)),
            XmlChild::Element(element) => render_inline(element, out),
        }
    }
}

fn render_title(title: &XmlNode, level: u8, out: &mut String) {
    out.push_str("<h");
    out.push(char::from_digit(u32::from(level), 10).unwrap_or('3'));
    out.push('>');
    for paragraph in title.children_named("p") {
        render_children(paragraph, out);
        out.push(' ');
    }
    out.push_str("</h");
    out.push(char::from_digit(u32::from(level), 10).unwrap_or('3'));
    out.push('>');
}

fn render_section(section: &XmlNode, is_chapter: bool, out: &mut String) {
    if !is_chapter && let Some(title) = section.child("title") {
        render_title(title, 3, out);
    }
    for child in &section.children {
        match child {
            XmlChild::Text(text) => out.push_str(&escape_html(text)),
            XmlChild::Element(element) => match element.name.as_str() {
                "title" => {}
                "section" => render_section(element, false, out),
                _ => render_inline(element, out),
            },
        }
    }
}

fn chapter_from_section(section: &XmlNode, chapters: &mut Vec<super::markup::TextChapter>) {
    let title = section
        .child("title")
        .map(XmlNode::text)
        .and_then(|title| clean_meta(&title));
    let mut html = String::new();
    render_section(section, true, &mut html);
    chapters.push(make_chapter(title, None, &html));
}

fn footnotes_chapter(notes_body: &XmlNode) -> Option<super::markup::TextChapter> {
    let mut html = String::new();
    let mut any = false;
    for section in notes_body.children_named("section") {
        any = true;
        render_section(section, false, &mut html);
    }
    if !any {
        render_children(notes_body, &mut html);
        any = !html.trim().is_empty();
    }
    any.then(|| make_chapter(Some("Notes".to_string()), None, &html))
}

fn decode_cover(binary: &XmlNode) -> Option<CoverImage> {
    let content_type = binary.attr("content-type").unwrap_or_default().to_string();
    let encoded: String = binary
        .text()
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    if encoded.is_empty() {
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded.as_bytes())
        .ok()?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_COVER_BYTES {
        return None;
    }
    let mime = sniff_image_media_type(&bytes)
        .map(str::to_string)
        .or_else(|| content_type.starts_with("image/").then_some(content_type))?;
    Some(CoverImage::new(bytes, mime))
}

fn find_binary<'a>(root: &'a XmlNode, id: &str) -> Option<&'a XmlNode> {
    root.children_named("binary")
        .find(|binary| binary.attr("id").is_some_and(|binary_id| binary_id == id))
}

fn render_cover_reference(book: &mut TextBook, root: &XmlNode, title_info: &XmlNode) {
    let Some(coverpage) = title_info.child("coverpage") else {
        return;
    };
    let Some(image) = coverpage.child("image") else {
        return;
    };
    let Some(href) = image.attr("href") else {
        return;
    };
    let id = href.trim_start_matches('#');
    if let Some(binary) = find_binary(root, id) {
        book.cover = decode_cover(binary);
    }
}

fn apply_series(book: &mut TextBook, title_info: &XmlNode) {
    let Some(sequence) = title_info.child("sequence") else {
        return;
    };
    book.series = sequence.attr("name").and_then(clean_meta);
    book.series_index = sequence
        .attr("number")
        .and_then(|number| number.trim().parse().ok());
}

/// Parses FictionBook 2 XML source into the intermediate model.
pub(crate) fn parse_fb2_source(source: &str) -> FormatResult<TextBook> {
    let root = parse_xml_tree(source, FORMAT_FB2)?;
    if root.name != "fictionbook" {
        return Err(text_error(FORMAT_FB2, "root element is not <FictionBook>"));
    }
    let mut book = TextBook::new(FORMAT_FB2);
    if let Some(description) = root.child("description")
        && let Some(title_info) = description.child("title-info")
    {
        book.title = title_info
            .child("book-title")
            .map(XmlNode::text)
            .and_then(|title| clean_meta(&title));
        let authors: Vec<String> = title_info
            .children_named("author")
            .filter_map(author_name)
            .collect();
        book.author = clean_meta(&authors.join(", "));
        book.language = title_info
            .child("lang")
            .map(XmlNode::text)
            .and_then(|language| clean_meta(&language.to_ascii_lowercase()));
        book.summary = title_info.child("annotation").and_then(|annotation| {
            let plain = normalize_text(&annotation.text());
            let capped: String = plain.chars().take(2000).collect();
            clean_meta(&capped)
        });
        book.tags = title_info
            .children_named("genre")
            .filter_map(|genre| clean_meta(&genre.text()))
            .collect();
        apply_series(&mut book, title_info);
        render_cover_reference(&mut book, &root, title_info);
    }

    let mut main_body: Option<&XmlNode> = None;
    let mut notes_body: Option<&XmlNode> = None;
    for body in root.children_named("body") {
        match body.attr("name") {
            Some(name) if name.eq_ignore_ascii_case("notes") => notes_body = Some(body),
            Some(name) if !name.is_empty() => {}
            _ => {
                if main_body.is_none() {
                    main_body = Some(body);
                }
            }
        }
    }
    let Some(main_body) = main_body else {
        return Err(text_error(FORMAT_FB2, "no <body> section found"));
    };

    let mut chapters: Vec<super::markup::TextChapter> = Vec::new();
    for section in main_body.children_named("section") {
        chapter_from_section(section, &mut chapters);
    }
    if chapters.is_empty() {
        let mut html = String::new();
        for child in &main_body.children {
            match child {
                XmlChild::Text(text) => html.push_str(&escape_html(text)),
                XmlChild::Element(element) if element.name != "title" => {
                    render_inline(element, &mut html);
                }
                XmlChild::Element(_) => {}
            }
        }
        chapters.push(make_chapter(None, None, &html));
    }
    if let Some(notes) = notes_body
        && let Some(notes_chapter) = footnotes_chapter(notes)
    {
        chapters.push(notes_chapter);
    }
    book.chapters = chapters;
    book.finalize()
}

fn is_zip_container(path: &Path) -> bool {
    if let Ok(mut file) = std::fs::File::open(path) {
        let mut magic = [0u8; 4];
        if std::io::Read::read_exact(&mut file, &mut magic).is_ok()
            && matches!(&magic, b"PK\x03\x04" | b"PK\x05\x06" | b"PK\x07\x08")
        {
            return true;
        }
    }
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"))
}

/// Parses `.fb2` / `.fb2.zip` files.
pub(crate) fn parse_fb2_file(path: &Path) -> FormatResult<TextBook> {
    let mut book = if is_zip_container(path) {
        let (mut zip, mut budget) = open_text_archive(path)?;
        let entry = entry_names(&zip)
            .into_iter()
            .find(|name| name.to_ascii_lowercase().ends_with(".fb2"))
            .ok_or_else(|| text_error(FORMAT_FB2, "zip container has no .fb2 entry"))?;
        let bytes = budget.read_entry(&mut zip, &entry, MAX_TEXT_BYTES)?;
        parse_fb2_source(&decode_text(&bytes))?
    } else {
        let bytes = markup::read_file_capped(path, MAX_TEXT_BYTES)?;
        parse_fb2_source(&decode_text(&bytes))?
    };
    if book.title.is_none() {
        book.title = path
            .file_stem()
            .map(|stem| {
                let text = stem.to_string_lossy().into_owned();
                if text.len() > 4 && text[text.len() - 4..].eq_ignore_ascii_case(".fb2") {
                    text[..text.len() - 4].to_owned()
                } else {
                    text
                }
            })
            .and_then(|stem| clean_meta(&stem));
    }
    Ok(book)
}

// ---------------------------------------------------------------------------
// The adapter.
// ---------------------------------------------------------------------------

/// FictionBook 2 (`.fb2`, `.fb2.zip`) reflowable adapter.
#[derive(Debug, Default, Clone, Copy)]
pub struct Fb2Adapter;

#[async_trait::async_trait]
impl FormatAdapter for Fb2Adapter {
    fn format_id(&self) -> &'static str {
        FORMAT_FB2
    }

    fn pipeline(&self) -> RenderPipeline {
        RenderPipeline::Text
    }

    async fn inspect(&self, path: &Path) -> FormatResult<InspectedWork> {
        markup::inspect_text(path, parse_fb2_file).await
    }

    async fn read_chapter(
        &self,
        work: &WorkRecord,
        chapter_idx: u32,
    ) -> FormatResult<SanitizedChapter> {
        markup::read_text_chapter(work, chapter_idx, parse_fb2_file).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::FormatError;
    use std::io::Write;

    const PNG_BASE64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAACklEQVR4nGNgAAAAAgABSK+kcQAAAABJRU5ErkJggg==";

    fn fb2_source() -> String {
        format!(
            r##"<?xml version="1.0" encoding="utf-8"?>
<FictionBook xmlns="http://www.gribuser.ru/xml/fictionbook/2.0" xmlns:l="http://www.w3.org/1999/xlink">
  <description>
    <title-info>
      <genre>sf</genre>
      <author><first-name>Ivan</first-name><last-name>Petrov</last-name></author>
      <book-title>FB2 Test Book</book-title>
      <annotation><p>A short <emphasis>annotation</emphasis>.</p></annotation>
      <date value="2024-01-01"/>
      <coverpage><image l:href="#cover.png"/></coverpage>
      <lang>ru</lang>
      <src-lang>ru</src-lang>
      <sequence name="Test Cycle" number="3"/>
    </title-info>
  </description>
  <body>
    <title><p>FB2 Test Book</p></title>
    <section>
      <title><p>Chapter One</p></title>
      <p>Hello <emphasis>world</emphasis> and <strong>friends</strong>.</p>
      <p>Inline note<sup><a l:href="#n1" type="note">[1]</a></sup>.</p>
      <section><title><p>Sub One</p></title><p>Nested text.</p></section>
    </section>
    <section>
      <title><p>Chapter Two</p></title>
      <p>Second <code>code</code> chapter.</p>
      <p>&lt;script&gt;alert(1)&lt;/script&gt;</p>
      <p><a l:href="javascript:alert(2)">bad link</a></p>
    </section>
  </body>
  <body name="notes">
    <section id="n1"><title><p>[1]</p></title><p>The note text.</p></section>
  </body>
  <binary id="cover.png" content-type="image/png">{PNG_BASE64}</binary>
</FictionBook>"##
        )
    }

    fn temp_fb2(name: &str, contents: &[u8]) -> tempfile::NamedTempFile {
        let mut file = tempfile::Builder::new()
            .suffix(name)
            .tempfile()
            .expect("temp file");
        file.write_all(contents).expect("write fixture");
        file
    }

    #[test]
    fn fb2_extracts_metadata_cover_sections_and_footnotes() {
        let file = temp_fb2(".fb2", fb2_source().as_bytes());
        let book = parse_fb2_file(file.path()).expect("parse fb2");
        assert_eq!(book.format_id, "fb2");
        assert_eq!(book.title.as_deref(), Some("FB2 Test Book"));
        assert_eq!(book.author.as_deref(), Some("Ivan Petrov"));
        assert_eq!(book.language.as_deref(), Some("ru"));
        assert_eq!(book.series.as_deref(), Some("Test Cycle"));
        assert_eq!(book.series_index, Some(3.0));
        assert_eq!(book.tags, vec!["sf".to_string()]);
        assert!(
            book.summary
                .as_deref()
                .unwrap_or_default()
                .contains("annotation")
        );
        let cover = book.cover.as_ref().expect("cover");
        assert_eq!(cover.mime, "image/png");
        assert!(cover.bytes.starts_with(b"\x89PNG"));
        // Two body sections + one footnotes chapter.
        assert_eq!(book.chapters.len(), 3);
        assert_eq!(book.chapters[0].title.as_deref(), Some("Chapter One"));
        assert_eq!(book.chapters[2].title.as_deref(), Some("Notes"));
        assert!(book.chapters[0].html.contains("<em>world</em>"));
        assert!(book.chapters[0].html.contains("<strong>friends</strong>"));
        assert!(book.chapters[0].html.contains("Nested text."));
        assert!(book.chapters[2].html.contains("The note text."));
        assert!(!book.chapters[1].html.contains("<script"));
        assert!(!book.chapters[1].html.contains("javascript:"));
        // Escaped script text stays inert literal text.
        assert!(book.chapters[1].html.contains("&lt;script&gt;"));
    }

    #[test]
    fn fb2_zip_container_is_supported() {
        let mut buffer = std::io::Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut buffer);
            writer
                .start_file("book.fb2", zip::write::SimpleFileOptions::default())
                .expect("start entry");
            writer
                .write_all(fb2_source().as_bytes())
                .expect("write entry");
            writer.finish().expect("finish zip");
        }
        let file = temp_fb2(".zip", &buffer.into_inner());
        let book = parse_fb2_file(file.path()).expect("parse fb2.zip");
        assert_eq!(book.title.as_deref(), Some("FB2 Test Book"));
        assert_eq!(book.chapters.len(), 3);
    }

    #[test]
    fn fb2_rejects_non_fictionbook_roots_and_bad_zip() {
        let file = temp_fb2(".fb2", b"<root><p>nope</p></root>");
        assert!(parse_fb2_file(file.path()).is_err());
        let empty_zip = temp_fb2(".zip", b"not a zip");
        assert!(parse_fb2_file(empty_zip.path()).is_err());
    }

    #[test]
    fn xml_tree_rejects_excessive_depth() {
        let mut source = String::from("<a>");
        for _ in 0..MAX_XML_DEPTH + 4 {
            source.push_str("<b>");
        }
        for _ in 0..MAX_XML_DEPTH + 4 {
            source.push_str("</b>");
        }
        source.push_str("</a>");
        assert!(parse_xml_tree(&source, FORMAT_FB2).is_err());
    }

    #[test]
    fn xml_tree_keeps_local_names_and_unescapes_text() {
        let tree =
            parse_xml_tree(r##"<r><x:a>t &amp; u</x:a></r>"##, FORMAT_FB2).expect("xml tree");
        assert_eq!(tree.name, "r");
        assert_eq!(tree.child("a").map(XmlNode::text).as_deref(), Some("t & u"));
    }

    #[test]
    fn adapter_end_to_end_reads_chapter_and_reports_range_errors() {
        let file = temp_fb2(".fb2", fb2_source().as_bytes());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let adapter = Fb2Adapter;
        let inspected = runtime
            .block_on(adapter.inspect(file.path()))
            .expect("inspect");
        assert_eq!(inspected.format_id, "fb2");
        assert_eq!(inspected.chapter_count, 3);
        assert!(inspected.cover.is_some());
        let work = WorkRecord::new("w", "fb2", RenderPipeline::Text, file.path());
        let chapter = runtime
            .block_on(adapter.read_chapter(&work, 2))
            .expect("chapter 2");
        assert_eq!(chapter.title, "Chapter Two");
        assert!(matches!(
            runtime.block_on(adapter.read_chapter(&work, 99)),
            Err(FormatError::ChapterOutOfRange { .. })
        ));
    }
}
#[cfg(test)]
mod sanitizer_tests {
    use super::*;

    /// Sanitizer-only vector: exercises the ammonia stage directly (bypassing the
    /// FB2 renderer's own escaping), so removing the sanitizer makes this fail.
    #[test]
    fn fb2_pipeline_stage_strips_scripts_handlers_and_js_urls() {
        let dirty = r##"<p>ok</p><img src="x" onerror="alert(1)"><a href="javascript:alert(2)">bad</a><script>alert(3)</script><div onload="alert(4)">y</div>"##;
        let clean = crate::formats::markup::sanitize_html(dirty);
        assert!(clean.contains("<p>ok</p>"), "prose dropped: {clean}");
        assert!(!clean.contains("<script"), "script survived: {clean}");
        assert!(!clean.contains("onerror"), "onerror survived: {clean}");
        assert!(!clean.contains("onload"), "onload survived: {clean}");
        assert!(!clean.contains("javascript:"), "js url survived: {clean}");
        // The sanitizer is also the stage that runs inside the FB2 adapter.
        let chapter = make_chapter(None, None, dirty);
        assert!(!chapter.html.contains("<script"));
        assert!(!chapter.html.contains("onerror"));
        assert!(!chapter.html.contains("javascript:"));
    }
}
