//! Fixed-layout (`pre-paginated`) EPUB classification and page serving.
//!
//! Fixed-layout books are reported as `epub_fxl` on the Pages pipeline
//! (InitialIMPL.md §A.1.6); a page is a raster image spine item or the first
//! raster image referenced by a full-page XHTML wrapper.
//!
//! Limitation (reviewed, non-blocking): pages are served in their embedded
//! raster MIME without re-encoding, so [`AcceptCaps::max_edge`] downscaling and
//! MIME transcoding are not applied here; clients that cannot render the
//! declared MIME get `Unsupported`. The generic page/cover transcode pipeline
//! belongs to T3.3/T3.5.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::Path;

use scraper::Selector;

use super::FORMAT_EPUB_FXL;
use super::book::{extract_cover, spine_entries, titles_by_path};
use super::nav::toc_entries;
use super::opf::{Package, open_package};
use super::zip::{Archive, ReadBudget, open_pages_archive, parent_dir, resolve_path};
use crate::formats::markup::{
    MAX_IMAGE_BYTES, MAX_TEXT_BYTES, clean_meta, decode_text, sniff_image_media_type,
};
use crate::formats::{
    AcceptCaps, ChapterInfo, FormatError, FormatResult, InspectedWork, PagePayload, RenderPipeline,
    TocEntry,
};

/// Fixed-layout EPUB → Pages-pipeline [`InspectedWork`].
pub(super) fn inspect_fixed_layout(
    path: &Path,
    fallback_title: &str,
) -> FormatResult<InspectedWork> {
    let (mut zip, mut budget) = open_pages_archive(path)?;
    let package = open_package(&mut zip, &mut budget)?;
    let toc = toc_entries(&mut zip, &package, &mut budget);
    let titles = titles_by_path(&toc);
    let spine = spine_entries(&package);
    let title = package
        .title
        .clone()
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| fallback_title.to_string());
    let mut work = InspectedWork::new(FORMAT_EPUB_FXL, RenderPipeline::Pages, title);
    work.author = clean_meta(&package.authors.join(", "));
    work.language = package.language.clone();
    work.summary = package.description.clone();
    work.series_title = package.series.clone();
    work.series_order = package.series_index;
    work.page_count = u32::try_from(spine.len()).unwrap_or(u32::MAX);
    work.cover = extract_cover(&mut zip, &package, &mut budget)?;
    let mut path_to_page: HashMap<String, u32> = HashMap::new();
    for (position, entry) in spine.iter().enumerate() {
        let Ok(page_idx) = u32::try_from(position + 1) else {
            break;
        };
        path_to_page.insert(entry.href.clone(), page_idx);
        let label = titles
            .get(&entry.href)
            .cloned()
            .unwrap_or_else(|| format!("Page {page_idx}"));
        work.chapters
            .push(ChapterInfo::pages(page_idx, label, entry.href.clone(), 1));
    }
    work.chapter_count = u32::try_from(work.chapters.len()).unwrap_or(u32::MAX);
    work.toc = toc
        .iter()
        .filter_map(|(title, path)| {
            path_to_page
                .get(path)
                .map(|page_idx| TocEntry::new(title.clone(), *page_idx))
        })
        .collect();
    Ok(work)
}

/// Serves one fixed-layout page: a raster spine image or the first image of a
/// full-page XHTML wrapper (`<img src>` / `<svg><image href>`).
pub(super) fn read_fixed_layout_page(
    path: &Path,
    page_idx: u32,
    accept: &AcceptCaps,
) -> FormatResult<PagePayload> {
    let (mut zip, mut budget) = open_pages_archive(path)?;
    let package = open_package(&mut zip, &mut budget)?;
    let spine = spine_entries(&package);
    let page_count = u32::try_from(spine.len()).unwrap_or(u32::MAX);
    let Some(entry) = spine.get(page_idx as usize) else {
        return Err(FormatError::PageOutOfRange {
            page_idx,
            page_count,
        });
    };
    let direct = fixed_layout_image_from_entry(&mut zip, &package, &entry.href, &mut budget)?;
    let (bytes, declared_mime) = if let Some(direct) = direct {
        direct
    } else {
        // Full-page XHTML wrapper: pull the first referenced raster image out.
        let html_bytes = budget.read_entry(&mut zip, &entry.href, MAX_TEXT_BYTES)?;
        let page_html = decode_text(&html_bytes);
        let (image_href, declared) = fixed_layout_image_href(&page_html, &entry.href, &package)
            .ok_or_else(|| {
                FormatError::Unsupported(format!(
                    "fixed-layout EPUB page {} has no raster image (SVG needs a rasterizer)",
                    page_idx + 1
                ))
            })?;
        let image_bytes = budget.read_entry(&mut zip, &image_href, MAX_IMAGE_BYTES)?;
        (image_bytes, declared)
    };
    let mime = sniff_image_media_type(&bytes)
        .map(str::to_string)
        .or(declared_mime)
        .ok_or_else(|| FormatError::Unsupported("unsupported fixed-layout page image".into()))?;
    if !accept.supports(&mime) {
        return Err(FormatError::Unsupported(format!(
            "client does not accept {mime} for fixed-layout EPUB pages"
        )));
    }
    let (width, height) = image_dimensions(&bytes);
    Ok(PagePayload::new(
        page_idx, bytes, mime, width, height, page_count,
    ))
}

/// Reads a spine entry when it is itself a raster image.
fn fixed_layout_image_from_entry(
    zip: &mut Archive,
    package: &Package,
    href: &str,
    budget: &mut ReadBudget,
) -> FormatResult<Option<(Vec<u8>, Option<String>)>> {
    let declared = package
        .manifest
        .iter()
        .find(|item| package.resolved(&item.href).ok().as_deref() == Some(href))
        .filter(|item| item.is_image())
        .map(|item| item.media_type.clone());
    let Some(declared) = declared else {
        return Ok(None);
    };
    let Some(bytes) = budget.try_read_entry(zip, href, MAX_IMAGE_BYTES)? else {
        return Ok(None);
    };
    Ok(Some((bytes, Some(declared))))
}

/// Finds the first raster image referenced by a fixed-layout XHTML wrapper page.
fn fixed_layout_image_href(
    page_html: &str,
    page_href: &str,
    package: &Package,
) -> Option<(String, Option<String>)> {
    let document = crate::formats::markup::parse_html_document(page_html);
    let selector = Selector::parse("img, image").ok()?;
    let base = parent_dir(page_href);
    for element in document.select(&selector) {
        // SVG `<image xlink:href>` keeps a namespaced attribute that
        // `Element::attr` cannot address; match on the local name instead.
        let Some(raw) = element
            .value()
            .attrs()
            .find(|(name, _)| name.eq_ignore_ascii_case("src") || name.eq_ignore_ascii_case("href"))
            .map(|(_, value)| value.to_string())
        else {
            continue;
        };
        let Ok(resolved) = resolve_path(&base, &raw) else {
            continue;
        };
        let declared = package
            .manifest
            .iter()
            .find(|item| package.resolved(&item.href).ok().as_deref() == Some(&resolved))
            .map(|item| item.media_type.clone());
        return Some((resolved, declared));
    }
    None
}

fn image_dimensions(bytes: &[u8]) -> (u32, u32) {
    image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()
        .and_then(|reader| reader.into_dimensions().ok())
        .unwrap_or((0, 0))
}
