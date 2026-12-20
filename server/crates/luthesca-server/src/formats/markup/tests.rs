//! Unit tests for the shared text pipeline and the HTML/Markdown adapters.

use crate::formats::{FormatAdapter, FormatError, RenderPipeline, WorkRecord};

use super::*;
use std::io::Write;

fn temp_file(name: &str, bytes: &[u8]) -> tempfile::NamedTempFile {
    let mut file = tempfile::Builder::new()
        .suffix(name)
        .tempfile()
        .expect("create temp file");
    file.write_all(bytes).expect("write temp fixture");
    file
}

#[test]
fn sanitizer_strips_scripts_handlers_and_javascript_urls() {
    let dirty = r##"<p>hi<script>alert(1)</script></p><img src="x" onerror="alert(1)"><a href="javascript:alert(1)">x</a><div onload="alert(2)">y</div>"##;
    let clean = sanitize_html(dirty);
    assert!(!clean.contains("<script"), "script tag survived: {clean}");
    assert!(!clean.contains("onerror"), "onerror survived: {clean}");
    assert!(!clean.contains("onload"), "onload survived: {clean}");
    assert!(!clean.contains("javascript:"), "js url survived: {clean}");
    assert!(clean.contains("<p>"), "prose dropped: {clean}");
}

#[test]
fn sanitizer_keeps_only_typographic_inline_styles() {
    let clean = sanitize_html(
        r#"<p style="text-align: center; position: fixed; background: url(x)">△▼△</p><p align="CENTER">x</p><p align="evil">y</p>"#,
    );
    assert!(clean.contains(r#"style="text-align:center;""#), "{clean}");
    let rich = sanitize_html(
        r#"<p style="text-indent:0;margin:1em 0;color:#00b0f0;font-size:1.5em;text-transform:uppercase">x</p>"#,
    );
    for needle in [
        "text-indent:0",
        "margin:1em 0",
        "color:#00b0f0",
        "font-size:1.5em",
        "text-transform:uppercase",
    ] {
        assert!(rich.contains(needle), "{needle} dropped: {rich}");
    }
    assert!(!clean.contains("position"), "{clean}");
    assert!(!clean.contains("url("), "{clean}");
    assert!(clean.contains(r#"align="center""#), "{clean}");
    assert!(!clean.contains("evil"), "{clean}");
}

#[test]
fn sanitizer_denies_relative_and_data_urls_but_keeps_http_links() {
    let clean =
        sanitize_html(r##"<a href="https://example.org/x">ok</a><img src="data:image/png,">"##);
    assert!(clean.contains("https://example.org/x"));
    assert!(!clean.contains("data:"));
    let relative = sanitize_html(r##"<a href="/steal">no</a><img src="pics/a.png">"##);
    assert!(!relative.contains("/steal"));
    assert!(!relative.contains("pics/a.png"));
}

#[test]
fn block_refs_are_deterministic_byte_offsets_of_leaf_blocks() {
    let html = "<p>one</p><div><p>two</p></div><h2>three</h2>";
    let refs = block_refs(html);
    assert_eq!(refs.len(), 3);
    assert_eq!(refs[0], BlockRef::new(0, 0));
    assert_eq!(refs[1], BlockRef::new(1, 15)); // unwrapped <p>two</p> after "<p>one</p><div>"
    assert_eq!(refs[2], BlockRef::new(2, 31));
    // Wrapper containers unwrap down to individual paragraphs; leaf divs stay blocks.
    let wrapped = block_refs("<section><div><p>a</p><p>b</p></div><div>c</div></section>");
    assert_eq!(wrapped.len(), 3);
    assert_eq!(wrapped[0], BlockRef::new(0, 14)); // <p>a</p>
    assert_eq!(wrapped[1], BlockRef::new(1, 22)); // <p>b</p>
    assert_eq!(wrapped[2], BlockRef::new(2, 36)); // <div>c</div>
    // Byte offsets: "é" is two bytes, so paragraph two starts at byte 9.
    let unicode = block_refs("<p>é</p><p>x</p>");
    assert_eq!(unicode[1], BlockRef::new(1, 9));
    // Text-only fragments still yield one anchor.
    assert_eq!(block_refs("just prose"), vec![BlockRef::new(0, 0)]);
}

#[test]
fn plain_text_decodes_entities_and_spaces_out_blocks() {
    let text = plain_text("<p>a &amp; b</p><p>c</p><br>d");
    assert_eq!(
        text.split_whitespace().collect::<Vec<_>>(),
        ["a", "&", "b", "c", "d"]
    );
}

#[test]
fn decode_text_handles_utf16le_bom_and_bomless() {
    let with_bom = [0xFF, 0xFE, b'h', 0, b'i', 0];
    assert_eq!(decode_text(&with_bom), "hi");
    let bomless = [b'h', 0, b'i', 0, b'!', 0];
    assert_eq!(decode_text(&bomless), "hi!");
    assert_eq!(decode_text("héllo".as_bytes()), "héllo");
}

#[test]
fn html_adapter_extracts_title_author_toc_and_sanitizes() {
    let html = r##"<html><head><title>  My   Novel </title>
            <meta name="author" content="A. Writer"></head><body>
            <h1>Chapter One</h1><p>First <b>para</b>.</p>
            <script>alert('x')</script><p onclick="alert(2)">Second para <a href="javascript:alert(3)">bad</a>.</p>
            <h2>Chapter Two</h2><p>Third</p>
            </body></html>"##;
    let file = temp_file(".html", html.as_bytes());
    let book = parse_html_file(file.path()).expect("parse html");
    assert_eq!(book.format_id, "html");
    assert_eq!(book.title.as_deref(), Some("My Novel"));
    assert_eq!(book.author.as_deref(), Some("A. Writer"));
    assert_eq!(book.chapters.len(), 2);
    assert_eq!(book.chapters[0].title.as_deref(), Some("Chapter One"));
    assert_eq!(book.toc.len(), 2);
    assert_eq!(book.toc[1].chapter_idx, 2);
    let joined = book
        .chapters
        .iter()
        .map(|chapter| chapter.html.clone())
        .collect::<String>();
    assert!(!joined.contains("<script"));
    assert!(!joined.contains("onclick"));
    assert!(!joined.contains("javascript:"));
    assert!(joined.contains("<b>para</b>"));
    assert!(!book.chapters[0].blocks.is_empty());
}

#[test]
fn html_adapter_handles_plain_prose_and_xhtml_namespace() {
    let xhtml = b"<?xml version=\"1.0\"?><html xmlns=\"http://www.w3.org/1999/xhtml\"><body><p>only prose</p></body></html>";
    let file = temp_file(".xhtml", xhtml);
    let book = parse_html_file(file.path()).expect("parse xhtml");
    assert_eq!(book.format_id, "html");
    assert_eq!(book.chapters.len(), 1);
    assert!(book.chapters[0].html.contains("only prose"));
}

#[test]
fn markdown_adapter_builds_chapters_from_headings_and_strips_raw_html() {
    let markdown = "# One\n\nHello *world*.\n\n<script>alert(1)</script>\n\n## Two\n\n- a\n- b\n";
    let file = temp_file(".md", markdown.as_bytes());
    let book = parse_markdown_file(file.path()).expect("parse markdown");
    assert_eq!(book.format_id, "md");
    assert_eq!(book.title.as_deref(), Some("One"));
    assert_eq!(book.chapters.len(), 2);
    assert_eq!(book.toc[1].title, "Two");
    assert!(book.chapters[0].html.contains("<em>world</em>"));
    let joined = book
        .chapters
        .iter()
        .map(|chapter| chapter.html.clone())
        .collect::<String>();
    assert!(!joined.contains("<script"));
    assert!(!joined.contains("alert(1)"));
    assert!(
        book.chapters
            .iter()
            .all(|chapter| !chapter.blocks.is_empty())
    );
}

#[test]
fn chapter_lookup_is_one_based_and_rejects_out_of_range() {
    let markdown = "# A\n\nalpha\n\n# B\n\nbeta\n";
    let book = parse_markdown_bytes(markdown.as_bytes(), FORMAT_MD).expect("parse");
    assert!(book.chapter(1).is_ok());
    assert!(book.chapter(2).is_ok());
    assert!(matches!(
        book.chapter(0),
        Err(FormatError::ChapterOutOfRange { .. })
    ));
    assert!(book.chapter(3).is_err());
    assert_eq!(
        book.chapter(2).expect("chapter 2").title.as_deref(),
        Some("B")
    );
}

#[test]
fn empty_document_is_rejected() {
    let file = temp_file(".html", b"<html><body>   </body></html>");
    assert!(parse_html_file(file.path()).is_err());
}

#[test]
fn sniff_image_media_type_recognizes_common_covers() {
    assert_eq!(
        sniff_image_media_type(&[0xFF, 0xD8, 0xFF, 0xE0]),
        Some("image/jpeg")
    );
    assert_eq!(
        sniff_image_media_type(b"\x89PNG\r\n\x1a\nrest"),
        Some("image/png")
    );
    assert_eq!(sniff_image_media_type(b"GIF89a...."), Some("image/gif"));
    assert_eq!(
        sniff_image_media_type(b"RIFF\0\0\0\0WEBPVP8 "),
        Some("image/webp")
    );
    assert_eq!(sniff_image_media_type(b"not an image"), None);
}

#[tokio::test]
async fn adapter_inspect_and_read_chapter_work_end_to_end() {
    let markdown = "# First\n\nalpha beta\n\n# Second\n\ngamma\n";
    let file = temp_file(".md", markdown.as_bytes());
    let adapter = MarkdownAdapter;
    let work = adapter.inspect(file.path()).await.expect("inspect");
    assert_eq!(work.format_id, "md");
    assert_eq!(work.pipeline, RenderPipeline::Text);
    assert_eq!(work.chapter_count, 2);
    assert_eq!(work.chapters[1].idx, 2);
    let record = WorkRecord::new("w1", "md", RenderPipeline::Text, file.path());
    let chapter = adapter.read_chapter(&record, 2).await.expect("chapter");
    assert_eq!(chapter.chapter_idx, 2);
    assert_eq!(chapter.title, "Second");
    assert!(chapter.html.contains("gamma"));
    assert!(chapter.blocks.is_empty() || chapter.blocks[0].block_idx == 0);
    assert!(matches!(
        adapter.read_chapter(&record, 9).await,
        Err(FormatError::ChapterOutOfRange { .. })
    ));
}

// ---------------------------------------------------------------------------
// Retained-payload caps (T2 heap-bomb guard)
// ---------------------------------------------------------------------------

fn tiny_chapter(html: String) -> TextChapter {
    TextChapter {
        chapter_idx: 0,
        title: Some("t".to_string()),
        href: None,
        html,
        css: String::new(),
        word_count: 1,
        has_media: false,
        blocks: Vec::new(),
    }
}

#[test]
fn finalize_enforces_chapter_count_cap() {
    let mut book = TextBook::new(FORMAT_MD);
    // Clamped so a fault-injected cap fails gracefully; the production cap is 10_000.
    let chapter_count = MAX_TEXT_CHAPTERS.min(20_000) + 1;
    book.chapters = (0..chapter_count)
        .map(|_| tiny_chapter("<p>x</p>".to_string()))
        .collect();
    match book.finalize() {
        Err(FormatError::TooLarge(message)) => assert!(message.contains("chapter")),
        other => panic!("expected chapter-cap TooLarge, got: {other:?}"),
    }
}

#[test]
fn finalize_enforces_sanitized_html_cap() {
    let mut book = TextBook::new(FORMAT_MD);
    // Clamped (70 MiB) so a fault-injected cap fails gracefully instead of OOMing;
    // the production cap is 64 MiB.
    let cap = usize::try_from(MAX_TOTAL_SANITIZED_HTML_BYTES)
        .unwrap_or(0)
        .min(70 * 1024 * 1024);
    let oversized = "x".repeat(cap + 1);
    book.chapters = vec![tiny_chapter(oversized)];
    match book.finalize() {
        Err(FormatError::TooLarge(message)) => assert!(message.contains("sanitized")),
        other => panic!("expected sanitized-cap TooLarge, got: {other:?}"),
    }
}
