//! Bounded parsed-book skeleton cache for EPUB chapter reads.
//!
//! `parse_epub_book` reads and sanitizes *every* spine item, so without a cache
//! each `GET /works/{id}/chapters/{idx}` re-parsed the whole book. The cache
//! here keeps only the immutable skeleton of a successful parse — the readable
//! chapter list with its spine href, raw TOC title and word count — so a cached
//! read fetches exactly one zip entry and sanitizes exactly that chapter.
//!
//! Why the skeleton is enough for behavior equivalence: `TextBook::finalize`
//! assigns 1-based chapter indices after dropping zero-word spine items, so the
//! skeleton records the exact href + raw TOC title that `parse_epub_book` fed to
//! `chapter_from_html_source`. Re-running that same deterministic function on
//! the same entry bytes reproduces the same sanitized HTML, block anchors and
//! word count; the stored word count is re-checked on every hit, so a container
//! that changes while path + size + mtime stay identical is detected and the
//! full parse path (the miss behavior) is used instead.
//!
//! Caps: [`SKELETON_MAX_ENTRIES`] books / [`SKELETON_MAX_BYTES`] approximate
//! bytes, LRU. The per-book weight is chapter hrefs + TOC titles (tens of bytes
//! per chapter); sanitized chapter HTML is never cached.

use std::path::Path;
use std::sync::Arc;

use super::book::parse_epub_book_with_skeleton;
use super::zip::read_text_zip_entry;
use crate::formats::FormatError;
use crate::formats::FormatResult;
use crate::formats::SanitizedChapter;
use crate::formats::markup::{MAX_TEXT_BYTES, chapter_from_html_source, decode_text};
use crate::formats::parse_cache::{FileCache, FileVersion};

/// Default skeleton-cache entry cap (books).
pub(crate) const SKELETON_MAX_ENTRIES: usize = 64;
/// Default skeleton-cache approximate-byte cap.
pub(crate) const SKELETON_MAX_BYTES: u64 = 8 * 1024 * 1024;

/// One readable chapter of a parsed book: everything a cached read needs.
///
/// `chapter_idx` is the 1-based reader index assigned by `TextBook::finalize`;
/// `href` is the resolved spine entry; `toc_title` is the raw title passed to
/// the HTML sanitizer (kept raw, not the cleaned display title, so a replay goes
/// through the identical title/heading fallback); `word_count` guards against a
/// container changing under a matching version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChapterSource {
    pub(crate) chapter_idx: u32,
    pub(crate) href: String,
    pub(crate) extra_hrefs: Vec<String>,
    pub(crate) toc_title: Option<String>,
    pub(crate) word_count: u32,
    pub(crate) has_media: bool,
}

/// Immutable skeleton of one parsed reflowable EPUB.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct EpubSkeleton {
    chapters: Vec<ChapterSource>,
}

impl EpubSkeleton {
    /// Build a skeleton from the chapter sources collected during the parse.
    pub(crate) fn from_sources(chapters: Vec<ChapterSource>) -> Self {
        Self { chapters }
    }

    /// Readable chapter sources, in reader order.
    #[cfg(test)]
    pub(crate) fn chapters(&self) -> &[ChapterSource] {
        &self.chapters
    }

    /// Approximate resident bytes, used for the cache byte budget.
    pub(crate) fn weight_bytes(&self) -> u64 {
        let mut bytes = 64_u64;
        for chapter in &self.chapters {
            bytes = bytes
                .saturating_add(64)
                .saturating_add(u64::try_from(chapter.href.len()).unwrap_or(u64::MAX))
                .saturating_add(
                    chapter
                        .extra_hrefs
                        .iter()
                        .map(|h| u64::try_from(h.len()).unwrap_or(u64::MAX))
                        .sum::<u64>(),
                )
                .saturating_add(
                    chapter
                        .toc_title
                        .as_ref()
                        .map_or(0, |title| u64::try_from(title.len()).unwrap_or(u64::MAX)),
                );
        }
        bytes
    }
}

/// Bounded parsed-book skeleton cache (see the module documentation).
pub(crate) type SkeletonCache = FileCache<Arc<EpubSkeleton>>;

/// Create the default skeleton cache used by [`super::EpubAdapter`].
pub(crate) fn new_cache() -> SkeletonCache {
    FileCache::new("epub-skeleton", SKELETON_MAX_ENTRIES, SKELETON_MAX_BYTES)
}

/// Parses an EPUB for inspection and seeds the skeleton cache on success.
///
/// The cache is only seeded when the container version is unchanged before and
/// after the parse (a file rewritten mid-parse never seeds a mismatched entry).
pub(crate) fn parse_epub_book_cached(
    path: &Path,
    cache: &SkeletonCache,
) -> FormatResult<crate::formats::markup::TextBook> {
    let version = FileVersion::capture(path).ok();
    let (book, skeleton) = parse_epub_book_with_skeleton(path)?;
    if let Some(version) = version
        && FileVersion::capture(path).ok().as_ref() == Some(&version)
    {
        let skeleton = Arc::new(skeleton);
        cache.insert(version, Arc::clone(&skeleton), skeleton.weight_bytes());
    }
    Ok(book)
}

/// Reads one sanitized chapter, using the skeleton cache when possible.
///
/// A cache hit reads exactly that chapter's zip entry (seekable `File` handle,
/// no whole-file read) and sanitizes it. Any disagreement between the cached
/// skeleton and the container (missing entry, unparsable item, word-count
/// mismatch) drops the entry and falls through to the full parse — the exact
/// miss path — so the observable behavior never depends on a hit.
pub(crate) fn read_epub_chapter(
    path: &Path,
    chapter_idx: u32,
    cache: &SkeletonCache,
) -> FormatResult<SanitizedChapter> {
    let version = FileVersion::capture(path).ok();
    if let Some(version) = &version
        && let Some(skeleton) = cache.get(version)
    {
        let chapter_count = u32::try_from(skeleton.chapters.len()).unwrap_or(u32::MAX);
        let Some(reference) = skeleton
            .chapters
            .iter()
            .find(|chapter| chapter.chapter_idx == chapter_idx)
        else {
            return Err(FormatError::ChapterOutOfRange {
                chapter_idx,
                chapter_count,
            });
        };
        if let Ok(chapter) = read_skeleton_chapter(path, reference, &skeleton) {
            return Ok(chapter);
        }
        // Stale/inconsistent skeleton: forget it and take the miss path.
        cache.remove(version);
    }
    let book = parse_epub_book_cached(path, cache)?;
    book.chapter(chapter_idx).map(|chapter| chapter.sanitized())
}

/// Fetch + sanitize one chapter from the container using its cached skeleton.
fn read_skeleton_chapter(
    path: &Path,
    reference: &ChapterSource,
    skeleton: &EpubSkeleton,
) -> FormatResult<SanitizedChapter> {
    let Some(bytes) = read_text_zip_entry(path, &reference.href, MAX_TEXT_BYTES)? else {
        return Err(FormatError::invalid(format!(
            "epub: cached spine entry {:?} is missing",
            reference.href
        )));
    };
    let source = decode_text(&bytes);
    let mut spine_map: std::collections::HashMap<String, u32> = std::collections::HashMap::new();
    for c in &skeleton.chapters {
        spine_map.insert(c.href.clone(), c.chapter_idx);
        for extra in &c.extra_hrefs {
            spine_map.insert(extra.clone(), c.chapter_idx);
        }
    }
    let rewritten = super::rewrite::rewrite_epub_html(&source, &reference.href, &spine_map);
    let mut chapter = chapter_from_html_source(
        &rewritten,
        reference.toc_title.clone(),
        Some(reference.href.clone()),
    )?;
    for extra_href in &reference.extra_hrefs {
        let Some(extra_bytes) = read_text_zip_entry(path, extra_href, MAX_TEXT_BYTES)? else {
            return Err(FormatError::invalid(format!(
                "epub: cached continuation entry {extra_href:?} is missing"
            )));
        };
        let extra_source = decode_text(&extra_bytes);
        let extra_rewritten =
            super::rewrite::rewrite_epub_html(&extra_source, extra_href, &spine_map);
        let extra_ch =
            chapter_from_html_source(&extra_rewritten, None, Some(extra_href.clone()))?;
        if !extra_ch.html.is_empty() {
            if !chapter.html.is_empty() {
                chapter.html.push('\n');
            }
            chapter.html.push_str(&extra_ch.html);
            chapter.blocks = crate::formats::markup::block_refs(&chapter.html);
        }
        chapter.word_count = chapter.word_count.saturating_add(extra_ch.word_count);
        chapter.has_media |= extra_ch.has_media;
    }
    if (chapter.word_count == 0 && !chapter.has_media) || chapter.word_count != reference.word_count
    {
        return Err(FormatError::invalid(format!(
            "epub: cached spine entry {:?} changed",
            reference.href
        )));
    }
    chapter.chapter_idx = reference.chapter_idx;
    Ok(chapter.sanitized())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skeleton_weight_counts_locators_not_payloads() {
        let skeleton = EpubSkeleton::from_sources(vec![
            ChapterSource {
                chapter_idx: 1,
                href: "text/ch1.xhtml".to_owned(),
                extra_hrefs: Vec::new(),
                toc_title: Some("One".to_owned()),
                word_count: 10,
                has_media: false,
            },
            ChapterSource {
                chapter_idx: 2,
                href: "text/ch2.xhtml".to_owned(),
                extra_hrefs: Vec::new(),
                toc_title: None,
                word_count: 20,
                has_media: false,
            },
        ]);
        // 64-byte header + per-chapter overhead + locator bytes.
        let locator_bytes =
            u64::try_from("text/ch1.xhtml".len() + "text/ch2.xhtml".len() + "One".len())
                .expect("fixture lengths");
        assert_eq!(skeleton.weight_bytes(), 64 + 2 * 64 + locator_bytes);
        assert_eq!(skeleton.chapters().len(), 2);
        assert_eq!(skeleton.chapters()[1].chapter_idx, 2);
    }

    #[test]
    fn empty_skeleton_has_only_the_header_weight() {
        assert_eq!(EpubSkeleton::default().weight_bytes(), 64);
        assert!(EpubSkeleton::default().chapters().is_empty());
    }
}
