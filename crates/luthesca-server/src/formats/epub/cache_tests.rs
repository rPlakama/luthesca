//! Bounded EPUB chapter-skeleton cache tests (reader latency).
//!
//! Split out of `tests.rs` to keep every source file under the 800-LOC
//! modularity budget. Covers cache hits/misses, inspect seeding, behavior
//! equivalence with the full parse, rewrite invalidation, LRU eviction and
//! error parity.

use super::{CONTAINER, build_epub};
use crate::formats::epub::{EpubAdapter, parse_epub_book};
use crate::formats::{FormatAdapter, FormatError, RenderPipeline, WorkRecord};

// ---------------------------------------------------------------------------
// Bounded EPUB chapter-skeleton cache (reader latency): caps, eviction, change
// invalidation and behavior equivalence with the full-parse chapter model.
// ---------------------------------------------------------------------------

/// A synthetic reflowable EPUB with `count` readable chapters (no TOC: chapter
/// titles fall back to their headings, like many real single-file novels).
fn many_chapter_epub(count: usize) -> Vec<(String, Vec<u8>)> {
    many_chapter_epub_marked(count, "Body")
}

fn many_chapter_epub_marked(count: usize, marker: &str) -> Vec<(String, Vec<u8>)> {
    let manifest: String = (1..=count)
        .map(|index| {
            format!(
                r#"<item id="ch{index}" href="text/ch{index}.xhtml" media-type="application/xhtml+xml"/>"#
            )
        })
        .collect();
    let spine: String = (1..=count)
        .map(|index| format!(r#"<itemref idref="ch{index}"/>"#))
        .collect();
    let opf = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="uid">urn:uuid:luthesca-multi-chapter</dc:identifier>
    <dc:title>Multi Chapter</dc:title>
    <dc:language>en</dc:language>
  </metadata>
  <manifest>{manifest}</manifest>
  <spine>{spine}</spine>
</package>"#
    );
    let mut entries: Vec<(String, Vec<u8>)> = vec![
        (
            "META-INF/container.xml".to_owned(),
            CONTAINER.as_bytes().to_vec(),
        ),
        ("OEBPS/content.opf".to_owned(), opf.into_bytes()),
    ];
    for index in 1..=count {
        let chapter = format!(
            r#"<html xmlns="http://www.w3.org/1999/xhtml"><body><h1>Chapter {index}</h1><p>{marker} {index} contains enough words for the reader.</p></body></html>"#
        );
        entries.push((format!("OEBPS/text/ch{index}.xhtml"), chapter.into_bytes()));
    }
    entries
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
}

#[test]
fn epub_chapter_cache_serves_repeated_reads() {
    let file = build_epub(many_chapter_epub(4));
    let adapter = EpubAdapter::with_cache_caps(8, 1 << 20);
    let runtime = runtime();
    let work = WorkRecord::new("w", "epub", RenderPipeline::Text, file.path());

    let first = runtime
        .block_on(adapter.read_chapter(&work, 2))
        .expect("chapter 2 cold");
    let cold = adapter.cache_stats();
    assert_eq!((cold.misses, cold.hits), (1, 0), "cold chapter parse");
    assert_eq!(first.title, "Chapter 2");
    assert!(first.html.contains("Body 2"));

    let second = runtime
        .block_on(adapter.read_chapter(&work, 3))
        .expect("chapter 3 warm");
    let warm = adapter.cache_stats();
    assert_eq!((warm.misses, warm.hits), (1, 1), "second chapter hits");
    assert_eq!(second.title, "Chapter 3");
    assert!(second.html.contains("Body 3"));
    assert_eq!(warm.entries, 1);
}

#[test]
fn epub_inspect_seeds_the_skeleton_cache_for_chapter_reads() {
    let file = build_epub(many_chapter_epub(4));
    let adapter = EpubAdapter::with_cache_caps(8, 1 << 20);
    let runtime = runtime();
    let inspected = runtime
        .block_on(adapter.inspect(file.path()))
        .expect("inspect");
    assert_eq!(inspected.chapter_count, 4);
    assert_eq!(adapter.cache_stats().entries, 1, "inspect seeds the cache");

    let work = WorkRecord::new("w", "epub", RenderPipeline::Text, file.path());
    let chapter = runtime
        .block_on(adapter.read_chapter(&work, 2))
        .expect("chapter 2");
    assert_eq!(chapter.title, "Chapter 2");
    let stats = adapter.cache_stats();
    assert_eq!(
        (stats.misses, stats.hits),
        (0, 1),
        "scan-then-read is a hit"
    );
}

#[test]
fn epub_cached_chapter_equals_full_parse_for_every_chapter() {
    let file = build_epub(many_chapter_epub(4));
    let book = parse_epub_book(file.path()).expect("full parse");
    let adapter = EpubAdapter::with_cache_caps(8, 1 << 20);
    let runtime = runtime();
    let work = WorkRecord::new("w", "epub", RenderPipeline::Text, file.path());
    for chapter_idx in 1..=4_u32 {
        let expected = book
            .chapter(chapter_idx)
            .expect("full-parse chapter")
            .sanitized();
        let actual = runtime
            .block_on(adapter.read_chapter(&work, chapter_idx))
            .expect("cached chapter read");
        assert_eq!(
            actual, expected,
            "cache hit/miss must return the identical sanitized chapter {chapter_idx}"
        );
    }
    let stats = adapter.cache_stats();
    assert_eq!(stats.misses, 1, "one full parse for the first chapter");
    assert_eq!(stats.hits, 3, "later chapters are served from the skeleton");
}

#[test]
fn rewritten_epub_invalidates_cached_chapters() {
    let file = build_epub(many_chapter_epub(4));
    let adapter = EpubAdapter::with_cache_caps(8, 1 << 20);
    let runtime = runtime();
    let work = WorkRecord::new("w", "epub", RenderPipeline::Text, file.path());
    let before = runtime
        .block_on(adapter.read_chapter(&work, 2))
        .expect("chapter 2 before rewrite");
    assert!(before.html.contains("Body 2"));

    // Same path, new bytes: the size/mtime version changes, so the cached
    // skeleton must not serve the old chapter.
    let replacement = build_epub(many_chapter_epub_marked(4, "Rewritten"));
    std::fs::write(
        file.path(),
        std::fs::read(replacement.path()).expect("read replacement"),
    )
    .expect("rewrite epub");
    let after = runtime
        .block_on(adapter.read_chapter(&work, 2))
        .expect("chapter 2 after rewrite");
    assert!(
        after.html.contains("Rewritten 2"),
        "the rewritten container is re-parsed: {}",
        after.html
    );
    assert_eq!(after.title, "Chapter 2");
    let stats = adapter.cache_stats();
    assert_eq!(stats.misses, 2, "the rewrite is a cache miss");
    assert_eq!(stats.hits, 0);
    assert_eq!(stats.entries, 1, "the stale skeleton version was dropped");
}

#[test]
fn epub_skeleton_cache_entry_cap_evicts_lru_between_books() {
    let first_file = build_epub(many_chapter_epub(3));
    let second_file = build_epub(many_chapter_epub_marked(3, "Other"));
    let adapter = EpubAdapter::with_cache_caps(1, 1 << 20);
    let runtime = runtime();
    let first_work = WorkRecord::new("a", "epub", RenderPipeline::Text, first_file.path());
    let second_work = WorkRecord::new("b", "epub", RenderPipeline::Text, second_file.path());
    let first = runtime
        .block_on(adapter.read_chapter(&first_work, 1))
        .expect("first book chapter");
    assert!(first.html.contains("Body 1"));
    let other = runtime
        .block_on(adapter.read_chapter(&second_work, 1))
        .expect("second book chapter");
    assert!(other.html.contains("Other 1"));
    assert_eq!(adapter.cache_stats().entries, 1, "entry cap holds");
    // The first book was evicted: this read is a miss but returns the same text.
    let repeated = runtime
        .block_on(adapter.read_chapter(&first_work, 1))
        .expect("first book chapter after eviction");
    assert_eq!(repeated, first);
    let stats = adapter.cache_stats();
    assert_eq!((stats.misses, stats.hits), (3, 0), "evicted book re-parses");
    assert_eq!(stats.entries, 1);
}

#[test]
fn removed_epub_is_a_cache_miss_with_the_original_error() {
    let file = build_epub(many_chapter_epub(3));
    let adapter = EpubAdapter::with_cache_caps(8, 1 << 20);
    let runtime = runtime();
    let work = WorkRecord::new("w", "epub", RenderPipeline::Text, file.path());
    runtime
        .block_on(adapter.read_chapter(&work, 1))
        .expect("chapter read seeds the cache");
    std::fs::remove_file(file.path()).expect("remove fixture");
    let error = runtime
        .block_on(adapter.read_chapter(&work, 1))
        .expect_err("deleted book cannot be served from a stale skeleton");
    assert!(
        matches!(error, FormatError::Io(_)),
        "the miss path reports the same I/O error: {error}"
    );
}

#[test]
fn epub_chapter_cache_preserves_out_of_range_errors() {
    let file = build_epub(many_chapter_epub(4));
    let adapter = EpubAdapter::with_cache_caps(8, 1 << 20);
    let runtime = runtime();
    let work = WorkRecord::new("w", "epub", RenderPipeline::Text, file.path());
    for chapter_idx in [0_u32, 99] {
        let cold = runtime
            .block_on(adapter.read_chapter(&work, chapter_idx))
            .expect_err("out-of-range chapter");
        let warm = runtime
            .block_on(adapter.read_chapter(&work, chapter_idx))
            .expect_err("out-of-range chapter after caching");
        for error in [cold, warm] {
            match error {
                FormatError::ChapterOutOfRange {
                    chapter_idx: reported,
                    chapter_count,
                } => {
                    assert_eq!(reported, chapter_idx);
                    assert_eq!(chapter_count, 4, "readable chapter count");
                }
                other => panic!("expected ChapterOutOfRange, got {other}"),
            }
        }
    }
}
