//! Reflowable EPUB 2/3 book extraction: chapters, TOC mapping and cover.
//!
//! One chapter per spine item; TOC labels come from the nav/NCX documents and
//! every chapter body is sanitized by [`crate::formats::markup`] (threat T1).

use std::collections::HashMap;
use std::path::Path;

use super::FORMAT_EPUB;
use super::nav::{RawToc, toc_entries};
use super::opf::{Package, SpineEntry, open_package};
use super::zip::{Archive, ReadBudget, open_text_archive};
use crate::formats::markup::{
    self, MAX_IMAGE_BYTES, MAX_TEXT_BYTES, TextBook, TextChapter, clean_meta, decode_text,
    sniff_image_media_type, text_error,
};
use crate::formats::{CoverImage, FormatResult, TocEntry};

/// Reads and sanitizes the embedded cover, when the package declares one.
pub(super) fn extract_cover(
    zip: &mut Archive,
    package: &Package,
    budget: &mut ReadBudget,
) -> FormatResult<Option<CoverImage>> {
    let Some((href, declared_mime)) = package.cover_href() else {
        return Ok(None);
    };
    let Some(bytes) = budget.try_read_entry(zip, &href, MAX_IMAGE_BYTES)? else {
        return Ok(None);
    };
    let sniffed = sniff_image_media_type(&bytes);
    let mime = sniffed
        .map(str::to_string)
        .or_else(|| declared_mime.filter(|mime| mime.starts_with("image/")));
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
pub(crate) fn parse_epub_book(path: &Path) -> FormatResult<TextBook> {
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
    let mut chapters: Vec<TextChapter> = Vec::new();
    let mut path_to_chapter: HashMap<String, u32> = HashMap::new();
    for entry in spine_entries(&package) {
        if !media_type_is_html(&entry.media_type, &entry.href) {
            continue;
        }
        let Some(bytes) = budget.try_read_entry(&mut zip, &entry.href, MAX_TEXT_BYTES)? else {
            continue;
        };
        let source = decode_text(&bytes);
        let title = titles.get(&entry.href).cloned();
        let chapter = markup::chapter_from_html_source(&source, title, Some(entry.href.clone()))?;
        let Ok(chapter_idx) = u32::try_from(chapters.len() + 1) else {
            break;
        };
        path_to_chapter.insert(entry.href.clone(), chapter_idx);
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
    book.finalize()
}
