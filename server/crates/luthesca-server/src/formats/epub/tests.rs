//! Synthetic EPUB 2/3 fixtures (built at test time) and adapter tests.

use std::io::{Cursor, Write};

use ::zip::ZipWriter;
use ::zip::write::SimpleFileOptions;

use super::*;
use crate::formats::{AcceptCaps, FormatAdapter, FormatError, RenderPipeline, WorkRecord};

#[cfg(test)]
#[path = "tolerant_tests.rs"]
mod tolerant_tests;

#[cfg(test)]
#[path = "cache_tests.rs"]
mod cache_tests;
const CONTAINER: &str = r##"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"##;

const CHAPTER_ONE: &str = r##"<html xmlns="http://www.w3.org/1999/xhtml"><head><title>One</title></head><body><h1>Chapter One</h1><p>Hello <b>world</b>.</p></body></html>"##;
const CHAPTER_TWO: &str = r##"<html xmlns="http://www.w3.org/1999/xhtml"><head><title>Two</title></head><body><h2>Chapter Two</h2><p>Second <script>alert(1)</script><a href="javascript:alert(2)">x</a></p></body></html>"##;

fn png_bytes() -> Vec<u8> {
    // 1x1 transparent PNG.
    vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0x0D, b'I', b'H', b'D', b'R', 0,
        0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 0x1F, 0x15, 0xC4, 0x89, 0, 0, 0, 0x0A, b'I', b'D',
        b'A', b'T', 0x78, 0x9C, 0x63, 0, 0, 0, 2, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ]
}

fn build_zip(entries: &[(&str, &[u8])]) -> tempfile::NamedTempFile {
    let mut buffer = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut buffer);
        let options = SimpleFileOptions::default();
        for (name, contents) in entries {
            writer.start_file(*name, options).expect("start zip entry");
            writer.write_all(contents).expect("write zip entry");
        }
        writer.finish().expect("finish zip");
    }
    let mut file = tempfile::Builder::new()
        .suffix(".epub")
        .tempfile()
        .expect("temp epub");
    file.write_all(&buffer.into_inner()).expect("write epub");
    file
}

fn epub2_entries() -> Vec<(&'static str, Vec<u8>)> {
    let opf = r##"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0" unique-identifier="bookid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>Test Novel</dc:title>
    <dc:creator>Jane Doe</dc:creator>
    <dc:language>en</dc:language>
    <dc:description>A &lt;b&gt;great&lt;/b&gt; story.</dc:description>
    <dc:subject>Fantasy</dc:subject>
    <meta name="cover" content="cover-img"/>
    <meta name="calibre:series" content="Test Series"/>
    <meta name="calibre:series_index" content="2"/>
  </metadata>
  <manifest>
    <item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>
    <item id="ch1" href="text/ch1.xhtml" media-type="application/xhtml+xml"/>
    <item id="ch2" href="text/ch2.xhtml" media-type="application/xhtml+xml"/>
    <item id="cover-img" href="images/cover.png" media-type="image/png"/>
  </manifest>
  <spine toc="ncx">
    <itemref idref="ch1"/>
    <itemref idref="ch2"/>
  </spine>
</package>"##;
    let ncx = r##"<?xml version="1.0" encoding="utf-8"?>
<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1">
  <navMap>
    <navPoint id="n1" playOrder="1"><navLabel><text>Chapter One</text></navLabel><content src="text/ch1.xhtml"/></navPoint>
    <navPoint id="n2" playOrder="2"><navLabel><text>Chapter Two</text></navLabel><content src="text/ch2.xhtml"/></navPoint>
  </navMap>
</ncx>"##;
    vec![
        ("META-INF/container.xml", CONTAINER.as_bytes().to_vec()),
        ("OEBPS/content.opf", opf.as_bytes().to_vec()),
        ("OEBPS/toc.ncx", ncx.as_bytes().to_vec()),
        ("OEBPS/text/ch1.xhtml", CHAPTER_ONE.as_bytes().to_vec()),
        ("OEBPS/text/ch2.xhtml", CHAPTER_TWO.as_bytes().to_vec()),
        ("OEBPS/images/cover.png", png_bytes()),
    ]
}

fn epub3_entries() -> Vec<(&'static str, Vec<u8>)> {
    let opf = r##"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="bookid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>EPUB Three</dc:title>
    <dc:creator>Ann Author</dc:creator>
    <dc:language>fr</dc:language>
    <meta property="belongs-to-collection" id="series">Three Series</meta>
    <meta refines="#series" property="group-position">1</meta>
    <meta property="dcterms:modified">2024-01-01T00:00:00Z</meta>
  </metadata>
  <manifest>
    <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
    <item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/>
    <item id="cover" href="cover.png" media-type="image/png" properties="cover-image"/>
  </manifest>
  <spine>
    <itemref idref="ch1"/>
  </spine>
</package>"##;
    let nav = r##"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
<body><nav epub:type="toc"><ol><li><a href="ch1.xhtml">Chapter One</a></li></ol></nav></body></html>"##;
    vec![
        ("META-INF/container.xml", CONTAINER.as_bytes().to_vec()),
        ("OEBPS/content.opf", opf.as_bytes().to_vec()),
        ("OEBPS/nav.xhtml", nav.as_bytes().to_vec()),
        ("OEBPS/ch1.xhtml", CHAPTER_ONE.as_bytes().to_vec()),
        ("OEBPS/cover.png", png_bytes()),
    ]
}

fn fxl_entries() -> Vec<(&'static str, Vec<u8>)> {
    let opf = r##"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="bookid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>Fixed Book</dc:title>
    <meta property="rendition:layout">pre-paginated</meta>
  </metadata>
  <manifest>
    <item id="p1" href="page1.xhtml" media-type="application/xhtml+xml"/>
    <item id="p2" href="page2.xhtml" media-type="application/xhtml+xml"/>
    <item id="img1" href="page1.png" media-type="image/png"/>
    <item id="img2" href="page2.png" media-type="image/png"/>
  </manifest>
  <spine>
    <itemref idref="p1"/>
    <itemref idref="p2"/>
  </spine>
</package>"##;
    let page = |image: &str| {
        format!(
                r##"<html xmlns="http://www.w3.org/1999/xhtml"><body><svg><image xlink:href="{image}" xmlns:xlink="http://www.w3.org/1999/xlink" width="100%" height="100%"/></svg></body></html>"##
            )
            .into_bytes()
    };
    vec![
        ("META-INF/container.xml", CONTAINER.as_bytes().to_vec()),
        ("OEBPS/content.opf", opf.as_bytes().to_vec()),
        ("OEBPS/page1.xhtml", page("page1.png")),
        ("OEBPS/page2.xhtml", page("page2.png")),
        ("OEBPS/page1.png", png_bytes()),
        ("OEBPS/page2.png", png_bytes()),
    ]
}

fn owned(entries: Vec<(&'static str, Vec<u8>)>) -> Vec<(String, Vec<u8>)> {
    entries
        .into_iter()
        .map(|(name, bytes)| (name.to_string(), bytes))
        .collect()
}

fn build_epub(entries: Vec<(String, Vec<u8>)>) -> tempfile::NamedTempFile {
    let refs: Vec<(&str, &[u8])> = entries
        .iter()
        .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
        .collect();
    build_zip(&refs)
}

#[test]
fn epub2_extracts_metadata_spine_ncx_cover_and_chapters() {
    let file = build_epub(owned(epub2_entries()));
    let book = parse_epub_book(file.path()).expect("parse epub2");
    assert_eq!(book.format_id, "epub");
    assert_eq!(book.title.as_deref(), Some("Test Novel"));
    assert_eq!(book.author.as_deref(), Some("Jane Doe"));
    assert_eq!(book.language.as_deref(), Some("en"));
    assert_eq!(book.series.as_deref(), Some("Test Series"));
    assert_eq!(book.series_index, Some(2.0));
    assert!(
        book.summary
            .as_deref()
            .unwrap_or_default()
            .contains("great")
    );
    assert_eq!(book.tags, vec!["Fantasy".to_string()]);
    let cover = book.cover.as_ref().expect("cover");
    assert_eq!(cover.mime, "image/png");
    assert_eq!(book.chapters.len(), 2);
    assert_eq!(book.toc.len(), 2);
    assert_eq!(book.toc[0].title, "Chapter One");
    assert_eq!(book.toc[1].chapter_idx, 2);
    assert!(book.chapters[0].html.contains("<b>world</b>"));
    // XSS from chapter two is stripped by ammonia.
    let joined = format!("{}{}", book.chapters[0].html, book.chapters[1].html);
    assert!(!joined.contains("<script"));
    assert!(!joined.contains("javascript:"));
    assert!(!book.chapters[0].blocks.is_empty());
}

#[test]
fn epub3_extracts_nav_toc_and_belongs_to_collection_series() {
    let file = build_epub(owned(epub3_entries()));
    let book = parse_epub_book(file.path()).expect("parse epub3");
    assert_eq!(book.title.as_deref(), Some("EPUB Three"));
    assert_eq!(book.author.as_deref(), Some("Ann Author"));
    assert_eq!(book.series.as_deref(), Some("Three Series"));
    assert_eq!(book.series_index, Some(1.0));
    assert!(book.cover.is_some());
    assert_eq!(book.chapters.len(), 1);
    assert_eq!(book.toc.len(), 1);
    assert_eq!(book.toc[0].chapter_idx, 1);
}

#[test]
fn epub3_detects_and_classifies_fixed_layout() {
    let file = build_epub(owned(fxl_entries()));
    assert!(parse_epub_book(file.path()).is_err());
    let adapter = EpubAdapter::default();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let inspected = runtime
        .block_on(adapter.inspect(file.path()))
        .expect("inspect fxl");
    assert_eq!(inspected.format_id, "epub_fxl");
    assert_eq!(inspected.pipeline, RenderPipeline::Pages);
    assert_eq!(inspected.page_count, 2);
    assert_eq!(inspected.title, "Fixed Book");
    assert_eq!(inspected.chapters.len(), 2);
    assert_eq!(
        inspected.chapters[0].href.as_deref(),
        Some("OEBPS/page1.xhtml")
    );
}

#[test]
fn epub_fxl_pages_are_served_as_raster_images() {
    let file = build_epub(owned(fxl_entries()));
    let adapter = EpubAdapter::default();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let work = WorkRecord::new("w", "epub_fxl", RenderPipeline::Pages, file.path());
    let page = runtime
        .block_on(adapter.read_page(&work, 0, &AcceptCaps::browser()))
        .expect("page 0");
    assert_eq!(page.page_idx, 0);
    assert_eq!(page.page_count, 2);
    assert_eq!(page.mime, "image/png");
    assert_eq!((page.width, page.height), (1, 1));
    assert!(page.bytes.starts_with(b"\x89PNG"));
    assert!(matches!(
        runtime.block_on(adapter.read_page(&work, 9, &AcceptCaps::browser())),
        Err(FormatError::PageOutOfRange { .. })
    ));
    // A Text-pipeline work must not be served through read_page.
    let text = WorkRecord::new("w", "epub", RenderPipeline::Text, file.path());
    assert!(matches!(
        runtime.block_on(adapter.read_page(&text, 0, &AcceptCaps::browser())),
        Err(FormatError::WrongPipeline { .. })
    ));
}

#[test]
fn epub_reader_end_to_end_reports_chapters_and_sanitizes() {
    let file = build_epub(owned(epub2_entries()));
    let adapter = EpubAdapter::default();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let inspected = runtime
        .block_on(adapter.inspect(file.path()))
        .expect("inspect epub");
    assert_eq!(inspected.format_id, "epub");
    assert_eq!(inspected.pipeline, RenderPipeline::Text);
    assert_eq!(inspected.chapter_count, 2);
    assert_eq!(inspected.toc.len(), 2);
    let work = WorkRecord::new("w", "epub", RenderPipeline::Text, file.path());
    let chapter = runtime
        .block_on(adapter.read_chapter(&work, 1))
        .expect("chapter 1");
    assert_eq!(chapter.chapter_idx, 1);
    assert_eq!(chapter.title, "Chapter One");
    assert!(chapter.html.contains("Hello"));
    assert!(!chapter.blocks.is_empty());
    assert!(matches!(
        runtime.block_on(adapter.read_chapter(&work, 7)),
        Err(FormatError::ChapterOutOfRange { .. })
    ));
}

#[test]
fn zip_entry_traversal_is_rejected() {
    assert!(!safe_entry_name("../etc/passwd"));
    assert!(!safe_entry_name("/etc/passwd"));
    assert!(!safe_entry_name("a/../../b"));
    assert!(safe_entry_name("OEBPS/ch1.xhtml"));
    assert!(
        resolve_path("", "../evil").is_err(),
        "escaping the archive root"
    );
    assert_eq!(
        resolve_path("OEBPS", "../evil").expect("resolves inside archive"),
        "evil"
    );
    assert_eq!(
        resolve_path("OEBPS", "text/ch1.xhtml#frag").expect("resolve"),
        "OEBPS/text/ch1.xhtml"
    );
    assert_eq!(
        resolve_path("", "ch%201.xhtml").expect("percent decode"),
        "ch 1.xhtml"
    );
}

#[test]
fn missing_mandatory_files_is_an_error() {
    let file = build_zip(&[("META-INF/container.xml", b"not xml at all")]);
    assert!(parse_epub_book(file.path()).is_err());
}

// ---------------------------------------------------------------------------
// T2 decompression-bomb / expansion-cap fixtures
// ---------------------------------------------------------------------------

/// Deterministic pseudo-random bytes (deflate ratio ~1: not compressible), so
/// the archive-vetting ratio guard cannot mask a size-cap assertion.
fn incompressible(len: usize, seed: u64) -> Vec<u8> {
    let mut state = seed | 1;
    let mut out = Vec::with_capacity(len);
    for _ in 0..len {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        out.push((state >> 24) as u8);
    }
    out
}

/// EPUB 3 package with one spine item per supplied `(entry name, bytes)`.
fn spine_epub(items: Vec<(String, Vec<u8>)>) -> tempfile::NamedTempFile {
    let mut manifest = String::new();
    let mut spine = String::new();
    for (index, (name, _)) in items.iter().enumerate() {
        let href = name.strip_prefix("OEBPS/").unwrap_or(name);
        manifest.push_str(&format!(
            "<item id=\"ch{index}\" href=\"{href}\" media-type=\"application/xhtml+xml\"/>"
        ));
        spine.push_str(&format!("<itemref idref=\"ch{index}\"/>"));
    }
    let opf = format!(
        r##"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="bookid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Bomb Test</dc:title></metadata>
  <manifest>{manifest}</manifest>
  <spine>{spine}</spine>
</package>"##
    );
    let mut entries = vec![
        (
            "META-INF/container.xml".to_string(),
            CONTAINER.as_bytes().to_vec(),
        ),
        ("OEBPS/content.opf".to_string(), opf.into_bytes()),
    ];
    entries.extend(items);
    build_epub(entries)
}

/// EPUB 2 package whose declared cover image is `cover_bytes`.
fn cover_epub(cover_bytes: Vec<u8>) -> tempfile::NamedTempFile {
    let opf = r##"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0" unique-identifier="bookid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>Cover Bomb</dc:title>
    <meta name="cover" content="cover-img"/>
  </metadata>
  <manifest>
    <item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/>
    <item id="cover-img" href="cover.png" media-type="image/png"/>
  </manifest>
  <spine><itemref idref="ch1"/></spine>
</package>"##;
    build_epub(vec![
        (
            "META-INF/container.xml".to_string(),
            CONTAINER.as_bytes().to_vec(),
        ),
        ("OEBPS/content.opf".to_string(), opf.as_bytes().to_vec()),
        (
            "OEBPS/ch1.xhtml".to_string(),
            CHAPTER_ONE.as_bytes().to_vec(),
        ),
        ("OEBPS/cover.png".to_string(), cover_bytes),
    ])
}

fn expected_too_large<T: std::fmt::Debug>(result: crate::formats::FormatResult<T>, needle: &str) {
    match result {
        Err(FormatError::TooLarge(message)) => {
            assert!(
                message.contains(needle),
                "expected {needle:?} in TooLarge message, got: {message}"
            );
        }
        other => panic!("expected FormatError::TooLarge, got: {other:?}"),
    }
}

#[test]
fn oversize_xhtml_entry_is_rejected_by_the_read_cap() {
    let mut items = vec![(
        "OEBPS/ch1.xhtml".to_string(),
        CHAPTER_ONE.as_bytes().to_vec(),
    )];
    items.push((
        "OEBPS/ch2.xhtml".to_string(),
        incompressible(16 * 1024 * 1024 + 1, 0x5EED),
    ));
    let file = spine_epub(items);
    expected_too_large(parse_epub_book(file.path()), "byte cap");
}

#[test]
fn oversize_cover_image_is_rejected() {
    // Declared 64 MiB + 1: the hard per-entry archive cap rejects it from the
    // central directory, before any decompression work happens.
    let file = cover_epub(vec![0u8; 64 * 1024 * 1024 + 1]);
    expected_too_large(parse_epub_book(file.path()), "byte cap");
}

#[test]
fn compression_ratio_bomb_is_rejected_before_expansion() {
    // ~1 MiB of spaces compresses ~1000:1, far above the 400:1 entry cap.
    let file = spine_epub(vec![(
        "OEBPS/bomb.xhtml".to_string(),
        vec![b' '; 1024 * 1024],
    )]);
    expected_too_large(parse_epub_book(file.path()), "compression ratio");
}

/// Rewrites the uncompressed/compressed sizes of every central-directory entry.
///
/// The archive-vetting pass trusts the central directory (it is the cheap
/// pre-decompression T2 gate), so this builds a cheap *declared* expansion bomb
/// without materializing hundreds of MiB in the test process.
fn forge_central_sizes(mut bytes: Vec<u8>, declared: u32, compressed: u32) -> Vec<u8> {
    const CENTRAL_SIGNATURE: &[u8] = b"PK\x01\x02";
    let mut search_from = 0usize;
    while search_from + 4 <= bytes.len() {
        let Some(relative) = bytes[search_from..]
            .windows(4)
            .position(|window| window == CENTRAL_SIGNATURE)
        else {
            break;
        };
        let header = search_from + relative;
        // Central header: compressed size at +20, uncompressed size at +24.
        bytes[header + 20..header + 24].copy_from_slice(&compressed.to_le_bytes());
        bytes[header + 24..header + 28].copy_from_slice(&declared.to_le_bytes());
        search_from = header + 4;
    }
    bytes
}

#[test]
fn total_expansion_bomb_is_rejected_by_the_text_budget() {
    // Two dozen tiny spine entries plus container/OPF, then forge each
    // central-directory entry to declare 6 MiB expanded / 32 KiB compressed
    // (ratio 192:1, under both ratio caps). The declared total (~156 MiB) busts
    // the 128 MiB text budget, so the work is rejected from the central
    // directory before any decompression.
    let items: Vec<(String, Vec<u8>)> = (0..24)
        .map(|index| {
            (
                format!("OEBPS/ch{index}.xhtml"),
                b"<html><body><p>x</p></body></html>".to_vec(),
            )
        })
        .collect();
    let fixture = spine_epub(items);
    let bytes = std::fs::read(fixture.path()).expect("read built epub");
    let patched = forge_central_sizes(bytes, 6 * 1024 * 1024, 32 * 1024);
    std::fs::write(fixture.path(), patched).expect("write forged epub");
    expected_too_large(parse_epub_book(fixture.path()), "text budget");
}

#[test]
fn chapter_count_cap_is_enforced() {
    // Clamped so a fault-injected (disabled) cap fails this assertion instead of
    // trying to allocate an enormous fixture; the real cap is 10_000.
    let chapter_count = crate::formats::markup::MAX_TEXT_CHAPTERS.min(20_000) + 1;
    let items: Vec<(String, Vec<u8>)> = (0..chapter_count)
        .map(|index| {
            (
                format!("OEBPS/ch{index}.xhtml"),
                b"<html><body><p>x</p></body></html>".to_vec(),
            )
        })
        .collect();
    let file = spine_epub(items);
    expected_too_large(parse_epub_book(file.path()), "chapter");
}

/// Builds an N-page fixed-layout EPUB (XHTML wrappers + raster pages) and forges
/// every central-directory entry to declare 1 MiB expanded / 400 KiB compressed.
fn forged_large_fixed_layout_epub(page_count: usize) -> tempfile::NamedTempFile {
    let mut manifest = String::new();
    let mut spine = String::new();
    let mut entries = vec![(
        "META-INF/container.xml".to_string(),
        CONTAINER.as_bytes().to_vec(),
    )];
    for index in 0..page_count {
        manifest.push_str(&format!(
            "<item id=\"p{index}\" href=\"page{index}.xhtml\" media-type=\"application/xhtml+xml\"/>"
        ));
        manifest.push_str(&format!(
            "<item id=\"i{index}\" href=\"page{index}.png\" media-type=\"image/png\"/>"
        ));
        spine.push_str(&format!("<itemref idref=\"p{index}\"/>"));
        let page = format!(
            "<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><svg><image xlink:href=\"page{index}.png\" xmlns:xlink=\"http://www.w3.org/1999/xlink\"/></svg></body></html>"
        );
        entries.push((format!("OEBPS/page{index}.xhtml"), page.into_bytes()));
        entries.push((format!("OEBPS/page{index}.png"), png_bytes()));
    }
    let opf = format!(
        r##"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="bookid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>Large Fixed Book</dc:title>
    <meta property="rendition:layout">pre-paginated</meta>
  </metadata>
  <manifest>{manifest}</manifest>
  <spine>{spine}</spine>
</package>"##
    );
    entries.push(("OEBPS/content.opf".to_string(), opf.into_bytes()));
    let fixture = build_epub(entries);
    let bytes = std::fs::read(fixture.path()).expect("read built fxl epub");
    let patched = forge_central_sizes(bytes, 1024 * 1024, 400 * 1024);
    std::fs::write(fixture.path(), patched).expect("write forged fxl epub");
    fixture
}

#[test]
fn forged_large_fixed_layout_epub_is_still_indexed() {
    // 160 pages x 1 MiB declared = 160 MiB: over the 128 MiB *text* budget, but
    // legal for the fixed-page pipeline (4 GiB / ratio 500). The pages-policy
    // vetting must accept it so the work is indexed.
    let file = forged_large_fixed_layout_epub(160);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let inspected = runtime
        .block_on(EpubAdapter::default().inspect(file.path()))
        .expect("large fixed-layout EPUB must be indexed");
    assert_eq!(inspected.format_id, "epub_fxl");
    assert_eq!(inspected.pipeline, RenderPipeline::Pages);
    assert_eq!(inspected.page_count, 160);
}

#[test]
fn reflowable_epub_with_large_unread_illustrations_parses() {
    // A normal novel plus 160 forged 1 MiB illustration entries: the text
    // pipeline never reads them, so they must not count against the 128 MiB
    // text budget (vetting is a structural guard only).
    let mut entries = owned(epub2_entries());
    for index in 0..160 {
        entries.push((format!("OEBPS/illustration{index}.png"), png_bytes()));
    }
    let fixture = build_epub(entries);
    let bytes = std::fs::read(fixture.path()).expect("read illustrated epub");
    let patched = forge_central_sizes(bytes, 1024 * 1024, 400 * 1024);
    std::fs::write(fixture.path(), patched).expect("write forged illustrated epub");
    let book = parse_epub_book(fixture.path()).expect("illustrated reflowable EPUB must parse");
    assert_eq!(book.chapters.len(), 2);
    assert!(book.cover.is_some());
}
