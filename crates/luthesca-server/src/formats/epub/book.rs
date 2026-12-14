//! Reflowable EPUB 2/3 book extraction: chapters, TOC mapping and cover.
//!
//! One chapter per readable spine item; TOC labels come from the nav/NCX
//! documents and every chapter body is sanitized by [`crate::formats::markup`]
//! (threat T1).
//!
//! Tolerance contract: spine items that carry no readable text (image-only
//! front matter, blank wrapper pages) or that cannot be sanitized are skipped
//! instead of failing the whole book, while real resource-limit errors (T2
//! read caps, compression bombs) still propagate. The persisted
//! `chapter_count` is the raw number of HTML spine items (the oracle's
//! `spine_html` semantics) so reader navigation remains comparable with
//! container ground truth; `chapters` rows only cover the readable ones.

use std::collections::HashMap;
use std::path::Path;

use super::FORMAT_EPUB;
use super::nav::{RawToc, toc_entries};
use super::opf::{Package, SpineEntry, open_package};
use super::skeleton::{ChapterSource, EpubSkeleton};
use super::zip::{Archive, ReadBudget, open_text_archive};
use crate::formats::markup::{
    self, MAX_IMAGE_BYTES, MAX_TEXT_BYTES, TextBook, TextChapter, clean_meta, decode_text,
    sniff_image_media_type, text_error,
};
use crate::formats::{CoverImage, FormatResult, TocEntry};

/// Reads and sanitizes the embedded cover, when the container has one.
///
/// Precedence: declared cover (`cover-image` property / `<meta name="cover">` /
/// guide reference / `*cover*` image), then — only when nothing is declared —
/// the first raster manifest item, so an illustrated book without a cover
/// declaration still gets one (§G10 of the metadata analysis).
pub(super) fn extract_cover(
    zip: &mut Archive,
    package: &Package,
    budget: &mut ReadBudget,
) -> FormatResult<Option<CoverImage>> {
    if let Some((href, declared_mime)) = package.cover_href() {
        return read_cover_entry(zip, budget, &href, declared_mime.as_deref());
    }
    // Fallback: no declared cover. Use the first raster manifest entry (one
    // bounded attempt only: the fallback must not eat the chapter read budget).
    let first_image = package
        .manifest
        .iter()
        .find(|item| item.is_image() && !item.href.is_empty());
    if let Some(item) = first_image
        && let Ok(href) = package.resolved(&item.href)
        && let Ok(Some(cover)) =
            read_cover_entry(zip, budget, &href, Some(item.media_type.as_str()))
    {
        return Ok(Some(cover));
    }
    Ok(None)
}

fn read_cover_entry(
    zip: &mut Archive,
    budget: &mut ReadBudget,
    href: &str,
    declared_mime: Option<&str>,
) -> FormatResult<Option<CoverImage>> {
    let Some(bytes) = budget.try_read_entry(zip, href, MAX_IMAGE_BYTES)? else {
        return Ok(None);
    };
    let sniffed = sniff_image_media_type(&bytes);
    let mime = sniffed.map(str::to_string).or_else(|| {
        declared_mime
            .filter(|mime| mime.starts_with("image/"))
            .map(str::to_string)
    });
    Ok(mime.map(|mime| CoverImage::new(bytes, mime)))
}

pub(super) fn spine_entries(package: &Package) -> Vec<&SpineEntry> {
    let linear: Vec<&SpineEntry> = package
        .spine
        .iter()
        .filter(|entry| entry.linear && !entry.href.is_empty())
        .collect();
    if linear.is_empty() {
        package
            .spine
            .iter()
            .filter(|entry| !entry.href.is_empty())
            .collect()
    } else {
        linear
    }
}

pub(super) fn titles_by_path(toc: &[RawToc]) -> HashMap<String, String> {
    let mut titles = HashMap::new();
    for (title, path) in toc {
        titles.entry(path.clone()).or_insert_with(|| title.clone());
    }
    titles
}

fn media_type_is_html(media_type: &str, href: &str) -> bool {
    media_type.contains("html")
        || href.to_ascii_lowercase().ends_with(".xhtml")
        || href.to_ascii_lowercase().ends_with(".html")
        || href.to_ascii_lowercase().ends_with(".htm")
}

/// Parses a reflowable EPUB into the intermediate [`TextBook`] model.
#[cfg(test)]
pub(crate) fn parse_epub_book(path: &Path) -> FormatResult<TextBook> {
    parse_epub_book_with_skeleton(path).map(|(book, _skeleton)| book)
}

/// Parses a reflowable EPUB and collects the reader cache skeleton.
///
/// The skeleton records, for every readable chapter, the spine href, the raw
/// TOC title handed to the sanitizer and the sanitized word count — exactly the
/// inputs a later single-chapter read needs to reproduce the chapter without
/// re-reading the book (see [`super::skeleton`]).
pub(crate) fn parse_epub_book_with_skeleton(path: &Path) -> FormatResult<(TextBook, EpubSkeleton)> {
    let (mut zip, mut budget) = open_text_archive(path)?;
    let package = open_package(&mut zip, &mut budget)?;
    if package.fixed_layout {
        return Err(text_error(
            FORMAT_EPUB,
            "fixed-layout EPUB must use the epub_fxl pages pipeline",
        ));
    }
    let mut book = TextBook::new(FORMAT_EPUB);
    book.title = package.title.clone();
    book.author = clean_meta(&package.authors.join(", "));
    book.language = package.language.clone();
    book.summary = package.description.clone();
    book.series = package.series.clone();
    book.series_index = package.series_index;
    book.tags = package.subjects.clone();
    book.cover = extract_cover(&mut zip, &package, &mut budget)?;

    let toc = toc_entries(&mut zip, &package, &mut budget);
    let titles = titles_by_path(&toc);
    let allowed_css: std::collections::HashSet<String> = package
        .manifest
        .iter()
        .filter(|item| item.media_type.eq_ignore_ascii_case("text/css"))
        .filter_map(|item| package.resolved(&item.href).ok())
        .collect();
    let spine_list = spine_entries(&package);
    let mut spine_map: HashMap<String, u32> = HashMap::new();
    let mut chapters: Vec<TextChapter> = Vec::new();
    let mut chapter_sources: Vec<ChapterSource> = Vec::new();
    let mut path_to_chapter: HashMap<String, u32> = HashMap::new();
    let mut raw_chapters: Vec<(String, Option<String>, String, String)> = Vec::new();

    for entry in spine_list {
        if !media_type_is_html(&entry.media_type, &entry.href) {
            continue;
        }
        let Some(bytes) = budget.try_read_entry(&mut zip, &entry.href, MAX_TEXT_BYTES)? else {
            continue;
        };
        let source = decode_text(&bytes);
        let title = titles.get(&entry.href).cloned();
        let css = super::css::collect_chapter_css(
            &mut zip,
            &mut budget,
            &entry.href,
            &source,
            &allowed_css,
        );
        raw_chapters.push((entry.href.clone(), title, source, css));
    }

    // Count how many spine items match a TOC entry. When an EPUB ships a real
    // Table of Contents (2+ matched spine items), spine items without a TOC
    // entry are continuation chunks or mid-chapter illustrations and merge into
    // their parent TOC chapter instead of creating synthetic "Chapter N" rows.
    let toc_spine_matches = raw_chapters
        .iter()
        .filter(|(_, title, _, _)| title.is_some())
        .count();
    let group_by_toc = toc_spine_matches >= 2;

    // Pre-assign logical chapter indices for cross-chapter link rewriting so
    // links targeting merged continuation files resolve to the parent chapter.
    let mut provisional_idx = 0u32;
    for (href, title, _, _) in &raw_chapters {
        if group_by_toc {
            if title.is_some() || provisional_idx == 0 {
                if title.is_some() {
                    provisional_idx = provisional_idx.saturating_add(1);
                }
            }
            if provisional_idx > 0 {
                spine_map.insert(href.clone(), provisional_idx);
            }
        } else {
            provisional_idx = provisional_idx.saturating_add(1);
            spine_map.insert(href.clone(), provisional_idx);
        }
    }

    for (href, title, source, css) in raw_chapters {
        let rewritten = super::rewrite::rewrite_epub_html(&source, &href, &spine_map);
        let Ok(mut chapter) =
            markup::chapter_from_html_source(&rewritten, title.clone(), Some(href.clone()))
        else {
            tracing::debug!(href = %href, "epub: skipping unparsable spine item");
            continue;
        };
        if chapter.word_count == 0 && !chapter.has_media {
            continue;
        }

        if group_by_toc && title.is_none() {
            if let (Some(parent), Some(parent_src)) =
                (chapters.last_mut(), chapter_sources.last_mut())
            {
                if !chapter.html.is_empty() {
                    if !parent.html.is_empty() {
                        parent.html.push('\n');
                    }
                    parent.html.push_str(&chapter.html);
                    parent.blocks = markup::block_refs(&parent.html);
                }
                if !css.is_empty() {
                    if !parent.css.is_empty() {
                        parent.css.push('\n');
                    }
                    parent.css.push_str(&css);
                }
                parent.word_count = parent.word_count.saturating_add(chapter.word_count);
                parent.has_media |= chapter.has_media;
                parent_src.word_count = parent.word_count;
                parent_src.has_media = parent.has_media;
                parent_src.extra_hrefs.push(href.clone());
                path_to_chapter.insert(href, parent_src.chapter_idx);
                continue;
            }
            // Pre-TOC front matter (cover/credits/blurb < 300 words): skip so
            // Chapter 1 matches the EPUB's real Table of Contents.
            if chapter.word_count < 300 {
                continue;
            }
        }

        chapter.css = css;
        let Ok(chapter_idx) = u32::try_from(chapters.len() + 1) else {
            break;
        };
        path_to_chapter.insert(href.clone(), chapter_idx);
        chapter_sources.push(ChapterSource {
            chapter_idx,
            href,
            extra_hrefs: Vec::new(),
            toc_title: title,
            word_count: chapter.word_count,
            has_media: chapter.has_media,
        });
        chapters.push(chapter);
    }
    book.chapters = chapters;
    book.toc = toc
        .iter()
        .filter_map(|(title, path)| {
            path_to_chapter
                .get(path)
                .map(|chapter_idx| TocEntry::new(title.clone(), *chapter_idx))
        })
        .collect();
    let book = book.finalize()?;
    Ok((book, EpubSkeleton::from_sources(chapter_sources)))
}
