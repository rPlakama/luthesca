//! Synthetic DOCX/ODT fixtures (built at test time) and adapter tests.

use crate::formats::{FormatAdapter, RenderPipeline, WorkRecord};

use super::*;
use std::io::Write;

const PNG: &[u8] = &[
    0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0x0D, b'I', b'H', b'D', b'R', 0, 0, 0,
    1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 0x1F, 0x15, 0xC4, 0x89, 0, 0, 0, 0x0A, b'I', b'D', b'A', b'T',
    0x78, 0x9C, 0x63, 0, 0, 0, 2, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];

fn build_office_zip(entries: &[(&str, &[u8])], suffix: &str) -> tempfile::NamedTempFile {
    let mut buffer = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buffer);
        let options = zip::write::SimpleFileOptions::default();
        for (name, bytes) in entries {
            writer.start_file(*name, options).expect("start entry");
            writer.write_all(bytes).expect("write entry");
        }
        writer.finish().expect("finish zip");
    }
    let mut file = tempfile::Builder::new()
        .suffix(suffix)
        .tempfile()
        .expect("temp file");
    file.write_all(&buffer.into_inner()).expect("write zip");
    file
}

fn docx_fixture() -> tempfile::NamedTempFile {
    let document = r##"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Chapter One</w:t></w:r></w:p>
    <w:p><w:r><w:t>Plain </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>bold</w:t></w:r><w:r><w:t xml:space="preserve"> and </w:t></w:r><w:r><w:rPr><w:i/></w:rPr><w:t>italic</w:t></w:r><w:r><w:tab/><w:t>tabbed</w:t></w:r></w:p>
    <w:tbl><w:tr><w:tc><w:p><w:r><w:t>cell a</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>cell b</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
    <w:p><w:pPr><w:outlineLvl w:val="1"/></w:pPr><w:r><w:t>Chapter Two</w:t></w:r></w:p>
    <w:p><w:r><w:t>&lt;script&gt;alert(1)&lt;/script&gt;</w:t></w:r></w:p>
  </w:body>
</w:document>"##;
    let core = r##"<?xml version="1.0" encoding="UTF-8"?>
<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/">
  <dc:title>DOCX Test</dc:title><dc:creator>D. Writer</dc:creator><dc:language>en</dc:language>
  <dc:description>A test document.</dc:description>
</cp:coreProperties>"##;
    build_office_zip(
        &[
            ("word/document.xml", document.as_bytes()),
            ("docProps/core.xml", core.as_bytes()),
            ("word/media/image1.png", PNG),
        ],
        ".docx",
    )
}

fn odt_fixture() -> tempfile::NamedTempFile {
    let content = r##"<?xml version="1.0" encoding="UTF-8"?>
<office:document-content
  xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"
  xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0"
  xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0"
  xmlns:xlink="http://www.w3.org/1999/xlink">
  <office:automatic-styles>
    <style:style style:name="T1" style:family="text"><style:text-properties fo:font-weight="bold"/></style:style>
  </office:automatic-styles>
  <office:body><office:text>
    <text:h text:outline-level="1">Chapter One</text:h>
    <text:p>Plain <text:span text:style-name="T1">bold</text:span> text<text:s c="2"/>spaced.</text:p>
    <text:list><text:list-item><text:p>item one</text:p></text:list-item></text:list>
    <text:h text:outline-level="2">Chapter Two</text:h>
    <text:p>Second <text:span>plain</text:span> chapter.</text:p>
  </office:text></office:body>
</office:document-content>"##;
    let meta = r##"<?xml version="1.0" encoding="UTF-8"?>
<office:document-meta xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:dc="http://purl.org/dc/elements/1.1/">
  <office:meta><dc:title>ODT Test</dc:title><dc:creator>O. Writer</dc:creator><dc:language>de</dc:language></office:meta>
</office:document-meta>"##;
    build_office_zip(
        &[
            ("content.xml", content.as_bytes()),
            ("meta.xml", meta.as_bytes()),
            ("Pictures/cover.png", PNG),
        ],
        ".odt",
    )
}

#[test]
fn docx_parses_metadata_cover_headings_emphasis_and_tables() {
    let file = docx_fixture();
    let book = parse_docx_file(file.path()).expect("parse docx");
    assert_eq!(book.format_id, "docx");
    assert_eq!(book.title.as_deref(), Some("DOCX Test"));
    assert_eq!(book.author.as_deref(), Some("D. Writer"));
    assert_eq!(book.language.as_deref(), Some("en"));
    assert_eq!(book.chapters.len(), 2);
    assert_eq!(book.chapters[0].title.as_deref(), Some("Chapter One"));
    let first = &book.chapters[0].html;
    assert!(first.contains("<strong>bold</strong>"));
    assert!(first.contains("<em>italic</em>"));
    assert!(first.contains("<table>"));
    assert!(first.contains("cell a"));
    let second = &book.chapters[1].html;
    assert!(!second.contains("<script"));
    assert!(second.contains("&lt;script&gt;"));
    let cover = book.cover.as_ref().expect("cover");
    assert_eq!(cover.mime, "image/png");
}

#[test]
fn odt_parses_metadata_styles_lists_and_cover() {
    let file = odt_fixture();
    let book = parse_odt_file(file.path()).expect("parse odt");
    assert_eq!(book.format_id, "odt");
    assert_eq!(book.title.as_deref(), Some("ODT Test"));
    assert_eq!(book.author.as_deref(), Some("O. Writer"));
    assert_eq!(book.language.as_deref(), Some("de"));
    assert_eq!(book.chapters.len(), 2);
    assert_eq!(book.chapters[0].title.as_deref(), Some("Chapter One"));
    let first = &book.chapters[0].html;
    assert!(first.contains("<strong>bold</strong>"), "html: {first}");
    assert!(first.contains("<li>item one</li>"));
    assert!(book.chapters[1].html.contains("Second"));
    assert!(book.cover.is_some());
}

#[test]
fn docx_and_odt_reject_broken_containers() {
    let bad = build_office_zip(&[("word/document.xml", b"<not-xml")], ".docx");
    assert!(parse_docx_file(bad.path()).is_err());
    let empty = build_office_zip(&[("meta.xml", b"<x/>")], ".odt");
    assert!(parse_odt_file(empty.path()).is_err());
}

#[test]
fn adapters_report_expected_format_ids() {
    let docx = docx_fixture();
    let odt = odt_fixture();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let docx_work = runtime
        .block_on(DocxAdapter.inspect(docx.path()))
        .expect("docx inspect");
    assert_eq!(docx_work.format_id, "docx");
    assert_eq!(docx_work.chapter_count, 2);
    let odt_work = runtime
        .block_on(OdtAdapter.inspect(odt.path()))
        .expect("odt inspect");
    assert_eq!(odt_work.format_id, "odt");
    let record = WorkRecord::new("w", "odt", RenderPipeline::Text, odt.path());
    let chapter = runtime
        .block_on(OdtAdapter.read_chapter(&record, 2))
        .expect("odt chapter");
    assert_eq!(chapter.title, "Chapter Two");
}
