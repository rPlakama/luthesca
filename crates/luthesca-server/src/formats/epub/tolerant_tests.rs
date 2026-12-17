//! Tolerance and metadata tests for the reflowable EPUB adapter.
//!
//! Split out of `tests.rs` to keep every source file under the 800-LOC
//! modularity budget. Covers Kobo-style self-closing `<script/>` heads,
//! image-only spine pages, raw-spine `chapter_count`, the first-image cover
//! fallback, cleaned filename fallback titles and nested OPF descriptions.

use std::io::{Cursor, Write};

use ::zip::ZipWriter;
use ::zip::write::SimpleFileOptions;

use super::{CHAPTER_ONE, CONTAINER, build_epub, owned, png_bytes};
use crate::formats::epub::{EpubAdapter, parse_epub_book};
use crate::formats::{FormatAdapter, FormatError, RenderPipeline, WorkRecord};

// ---------------------------------------------------------------------------
// Kobo-style tolerance: self-closing `<script/>` in head, image-only spine
// pages, raw spine chapter_count and the first-image cover fallback.
// ---------------------------------------------------------------------------

/// Writes an EPUB fixture under a caller-chosen file name (fallback-title tests
/// need a predictable stem) and returns its path.
fn named_epub(
    dir: &std::path::Path,
    name: &str,
    entries: Vec<(String, Vec<u8>)>,
) -> std::path::PathBuf {
    let mut buffer = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut buffer);
        let options = SimpleFileOptions::default();
        for (entry, contents) in &entries {
            writer
                .start_file(entry.as_str(), options)
                .expect("start zip entry");
            writer.write_all(contents).expect("write zip entry");
        }
        writer.finish().expect("finish zip");
    }
    let path = dir.join(name);
    std::fs::write(&path, buffer.into_inner()).expect("write named epub");
    path
}

fn kobo_page(image: Option<&str>, text: Option<&str>) -> Vec<u8> {
    let body = match (image, text) {
        (Some(image), _) => format!(r#"<div class="pc"><img src="images/{image}"/></div>"#),
        (None, Some(text)) => format!("<h1>Heading</h1><p>{text}</p>"),
        (None, None) => String::new(),
    };
    format!(
        r##"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>x</title><script type="text/javascript" src="../js/kobo.js"/></head><body>{body}</body></html>"##
    )
    .into_bytes()
}

fn kobo_style_entries() -> Vec<(String, Vec<u8>)> {
    let opf = r##"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="bookid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>Kobo Style</dc:title>
    <dc:creator>Kobo Author</dc:creator>
    <dc:language>en</dc:language>
    <meta property="belongs-to-collection">Kobo Series</meta>
    <meta property="group-position">2</meta>
  </metadata>
  <manifest>
    <item id="cover-img" href="images/cover.png" media-type="image/png" properties="cover-image"/>
    <item id="front" href="text/front.xhtml" media-type="application/xhtml+xml"/>
    <item id="ch1" href="text/ch1.xhtml" media-type="application/xhtml+xml"/>
    <item id="ch2" href="text/ch2.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine>
    <itemref idref="front"/>
    <itemref idref="ch1"/>
    <itemref idref="ch2"/>
  </spine>
</package>"##;
    vec![
        (
            "META-INF/container.xml".to_string(),
            CONTAINER.as_bytes().to_vec(),
        ),
        ("OEBPS/content.opf".to_string(), opf.as_bytes().to_vec()),
        ("OEBPS/images/cover.png".to_string(), png_bytes()),
        (
            "OEBPS/text/front.xhtml".to_string(),
            kobo_page(Some("cover.png"), None),
        ),
        (
            "OEBPS/text/ch1.xhtml".to_string(),
            kobo_page(None, Some("Readable chapter one text.")),
        ),
        (
            "OEBPS/text/ch2.xhtml".to_string(),
            kobo_page(None, Some("Readable chapter two text.")),
        ),
    ]
}

#[test]
fn kobo_self_closing_scripts_and_image_only_spine_pages_are_tolerated() {
    let file = build_epub(kobo_style_entries());
    let book = parse_epub_book(file.path()).expect("kobo-style EPUB must parse");
    // Image-only spine page is retained (T3.4) so chapter_count and chapters match 1:1.
    assert_eq!(book.chapters.len(), 3);
    assert!(book.chapters[0].html.contains("<img"));
    assert!(book.chapters[1].html.contains("Readable chapter one"));
    assert!(book.chapters[2].html.contains("Readable chapter two"));
    assert_eq!(
        book.cover.as_ref().expect("declared cover").mime,
        "image/png"
    );

    let adapter = EpubAdapter::default();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let inspected = runtime
        .block_on(adapter.inspect(file.path()))
        .expect("inspect kobo-style");
    assert_eq!(inspected.chapter_count, 3, "contiguous chapter_count");
    assert_eq!(
        inspected.chapters.len(),
        3,
        "image-only + readable chapters retained"
    );
    assert_eq!(inspected.title, "Kobo Style");
    assert_eq!(inspected.series_title.as_deref(), Some("Kobo Series"));
    assert_eq!(inspected.series_order, Some(2.0));
    assert!(inspected.cover.is_some());
    let record = WorkRecord::new("w", "epub", RenderPipeline::Text, file.path());
    let ch1 = runtime
        .block_on(adapter.read_chapter(&record, 1))
        .expect("image-only chapter 1");
    assert!(ch1.html.contains("<img"));
    let ch2 = runtime
        .block_on(adapter.read_chapter(&record, 2))
        .expect("readable chapter 2");
    assert!(ch2.html.contains("Readable chapter one"));
    // Row indices are contiguous over readable chapters, not raw spine slots.
    assert!(matches!(
        runtime.block_on(adapter.read_chapter(&record, 4)),
        Err(FormatError::ChapterOutOfRange { .. })
    ));
}

#[test]
fn epub_without_declared_cover_falls_back_to_first_image() {
    let opf = r##"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="bookid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>No Declared Cover</dc:title>
  </metadata>
  <manifest>
    <item id="pic1" href="images/pic1.png" media-type="image/png"/>
    <item id="pic2" href="images/pic2.png" media-type="image/png"/>
    <item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine><itemref idref="ch1"/></spine>
</package>"##;
    let first = png_bytes();
    let other = {
        let mut bytes = png_bytes();
        bytes.push(0);
        bytes
    };
    let file = build_epub(owned(vec![
        ("META-INF/container.xml", CONTAINER.as_bytes().to_vec()),
        ("OEBPS/content.opf", opf.as_bytes().to_vec()),
        ("OEBPS/ch1.xhtml", CHAPTER_ONE.as_bytes().to_vec()),
        ("OEBPS/images/pic1.png", first.clone()),
        ("OEBPS/images/pic2.png", other),
    ]));
    let book = parse_epub_book(file.path()).expect("parse fallback cover");
    let cover = book.cover.expect("first-image cover fallback");
    assert_eq!(cover.bytes, first);
    assert_eq!(cover.mime, "image/png");
}

#[test]
fn epub_declared_cover_wins_over_first_image_fallback() {
    let opf = r##"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0" unique-identifier="bookid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>Declared Cover</dc:title>
    <meta name="cover" content="declared"/>
  </metadata>
  <manifest>
    <item id="pic1" href="images/pic1.png" media-type="image/png"/>
    <item id="declared" href="images/declared.png" media-type="image/png"/>
    <item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine><itemref idref="ch1"/></spine>
</package>"##;
    let declared = png_bytes();
    let first_image = {
        let mut bytes = png_bytes();
        bytes.push(7);
        bytes
    };
    let file = build_epub(owned(vec![
        ("META-INF/container.xml", CONTAINER.as_bytes().to_vec()),
        ("OEBPS/content.opf", opf.as_bytes().to_vec()),
        ("OEBPS/ch1.xhtml", CHAPTER_ONE.as_bytes().to_vec()),
        ("OEBPS/images/pic1.png", first_image),
        ("OEBPS/images/declared.png", declared.clone()),
    ]));
    let book = parse_epub_book(file.path()).expect("parse declared cover");
    assert_eq!(book.cover.expect("declared cover").bytes, declared);
}

#[test]
fn epub_without_title_uses_cleaned_filename_fallback() {
    let opf = r##"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="bookid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:language>en</dc:language>
  </metadata>
  <manifest>
    <item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine><itemref idref="ch1"/></spine>
</package>"##;
    let dir = tempfile::TempDir::new().expect("tempdir");
    let path = named_epub(
        dir.path(),
        "Some Novel v01 (2020) (Digital).epub",
        vec![
            (
                "META-INF/container.xml".to_string(),
                CONTAINER.as_bytes().to_vec(),
            ),
            ("OEBPS/content.opf".to_string(), opf.as_bytes().to_vec()),
            (
                "OEBPS/ch1.xhtml".to_string(),
                CHAPTER_ONE.as_bytes().to_vec(),
            ),
        ],
    );
    let adapter = EpubAdapter::default();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let inspected = runtime
        .block_on(adapter.inspect(&path))
        .expect("inspect untitled epub");
    assert_eq!(inspected.title, "Some Novel v01");
}

#[test]
fn opf_description_keeps_text_after_nested_markup() {
    let opf = r##"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="bookid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>Nested Description</dc:title>
    <dc:description><p>First paragraph text.</p><p>Second paragraph text.</p></dc:description>
  </metadata>
  <manifest>
    <item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine><itemref idref="ch1"/></spine>
</package>"##;
    let file = build_epub(owned(vec![
        ("META-INF/container.xml", CONTAINER.as_bytes().to_vec()),
        ("OEBPS/content.opf", opf.as_bytes().to_vec()),
        ("OEBPS/ch1.xhtml", CHAPTER_ONE.as_bytes().to_vec()),
    ]));
    let book = parse_epub_book(file.path()).expect("parse nested description");
    let summary = book.summary.expect("summary");
    assert!(
        summary.contains("First paragraph text."),
        "summary={summary}"
    );
    assert!(
        summary.contains("Second paragraph text."),
        "summary={summary}"
    );
}

#[test]
fn epub_groups_continuation_and_illustration_spine_items_under_toc_chapters() {
    let opf = r##"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="bookid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Arc 8 Vol</dc:title></metadata>
  <manifest>
    <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
    <item id="front" href="front.xhtml" media-type="application/xhtml+xml"/>
    <item id="c16" href="c16.xhtml" media-type="application/xhtml+xml"/>
    <item id="ill" href="ill.xhtml" media-type="application/xhtml+xml"/>
    <item id="c17a" href="c17a.xhtml" media-type="application/xhtml+xml"/>
    <item id="c17b" href="c17b.xhtml" media-type="application/xhtml+xml"/>
    <item id="img1" href="img1.png" media-type="image/png"/>
  </manifest>
  <spine>
    <itemref idref="front"/>
    <itemref idref="c16"/>
    <itemref idref="ill"/>
    <itemref idref="c17a"/>
    <itemref idref="c17b"/>
  </spine>
</package>"##;
    let nav = r##"<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
<body><nav epub:type="toc"><ol>
  <li><a href="c16.xhtml">Arc 8 Chapter 16</a></li>
  <li><a href="c17a.xhtml">Arc 8 Chapter 17</a></li>
</ol></nav></body></html>"##;
    let file = build_epub(owned(vec![
        ("META-INF/container.xml", CONTAINER.as_bytes().to_vec()),
        ("OEBPS/content.opf", opf.as_bytes().to_vec()),
        ("OEBPS/nav.xhtml", nav.as_bytes().to_vec()),
        ("OEBPS/front.xhtml", b"<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><p>Credits page.</p></body></html>".to_vec()),
        ("OEBPS/c16.xhtml", b"<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><p>Chapter 16 prose.</p></body></html>".to_vec()),
        ("OEBPS/ill.xhtml", b"<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><p><img src=\"img1.png\" alt=\"art\"/></p></body></html>".to_vec()),
        ("OEBPS/c17a.xhtml", b"<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><p>Chapter 17 part one.</p></body></html>".to_vec()),
        ("OEBPS/c17b.xhtml", b"<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><p>Chapter 17 part two.</p></body></html>".to_vec()),
        ("OEBPS/img1.png", b"\x89PNG\r\n\x1a\n".to_vec()),
    ]));

    let book = parse_epub_book(file.path()).expect("parse grouped epub");
    assert_eq!(
        book.chapters.len(),
        2,
        "only the 2 real TOC chapters should be listed"
    );
    assert_eq!(book.chapters[0].title.as_deref(), Some("Arc 8 Chapter 16"));
    assert!(book.chapters[0].html.contains("Chapter 16 prose."));
    assert!(
        book.chapters[0].html.contains("<img"),
        "trailing illustration merged into ch 16"
    );
    assert_eq!(book.chapters[1].title.as_deref(), Some("Arc 8 Chapter 17"));
    assert!(book.chapters[1].html.contains("Chapter 17 part one."));
    assert!(book.chapters[1].html.contains("Chapter 17 part two."));

    let adapter = EpubAdapter::default();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let inspected = runtime
        .block_on(adapter.inspect(file.path()))
        .expect("inspect");
    assert_eq!(inspected.chapter_count, 2);
    let record = WorkRecord::new("w", "epub", RenderPipeline::Text, file.path());
    let cached_ch2 = runtime
        .block_on(adapter.read_chapter(&record, 2))
        .expect("cached skeleton read of merged ch 17");
    assert!(cached_ch2.html.contains("Chapter 17 part one."));
    assert!(cached_ch2.html.contains("Chapter 17 part two."));
}
