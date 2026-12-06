//! EPUB 2 NCX and EPUB 3 navigation-document TOC parsers.
//!
//! Both flatten to `(display title, resolved archive path)` pairs so the book
//! parser can map them onto 1-based chapter indices.

use quick_xml::XmlVersion;
use quick_xml::events::Event;
use quick_xml::reader::Reader as XmlReader;
use scraper::Selector;

use super::opf::{Package, resolve_xml_reference, xml_attribute};
use super::zip::{Archive, MAX_XML_BYTES, ReadBudget, parent_dir, resolve_path};
use crate::formats::markup::{clean_meta, decode_text, parse_html_document};

/// One raw TOC entry: display title + resolved archive path.
pub(super) type RawToc = (String, String);

/// Maximum TOC entries accepted from one nav/NCX document (T2 CPU guard).
///
/// Keeps the `Vec::insert` flattening in `ncx_toc_entries` linear-ish instead of
/// O(n^2) on a hostile 16 MiB NCX; legitimate books never approach this.
pub(super) const MAX_TOC_ENTRIES: usize = 4096;
/// Maximum nested `navPoint` depth accepted (T2 depth guard).
const MAX_NAVPOINT_DEPTH: usize = 64;

pub(super) fn toc_entries(
    zip: &mut Archive,
    package: &Package,
    budget: &mut ReadBudget,
) -> Vec<RawToc> {
    if let Some(nav_href) = package.nav_href.as_deref()
        && let Ok(Some(bytes)) = budget.try_read_entry(zip, nav_href, MAX_XML_BYTES)
    {
        let entries = nav_toc_entries(&decode_text(&bytes), nav_href);
        if !entries.is_empty() {
            return entries;
        }
    }
    if let Some(item) = package.ncx_item()
        && let Ok(href) = package.resolved(&item.href)
        && let Ok(Some(bytes)) = budget.try_read_entry(zip, &href, MAX_XML_BYTES)
    {
        return ncx_toc_entries(&decode_text(&bytes), &href);
    }
    Vec::new()
}

fn nav_toc_entries(source: &str, nav_path: &str) -> Vec<RawToc> {
    let document = parse_html_document(source);
    let Ok(nav_selector) = Selector::parse("nav") else {
        return Vec::new();
    };
    let Ok(link_selector) = Selector::parse("a") else {
        return Vec::new();
    };
    let navs: Vec<_> = document.select(&nav_selector).collect();
    let toc_nav = navs
        .iter()
        .find(|nav| {
            nav.value()
                .attr("epub:type")
                .is_some_and(|kind| kind.split_whitespace().any(|part| part == "toc"))
        })
        .or_else(|| {
            navs.iter()
                .find(|nav| nav.select(&link_selector).next().is_some())
        });
    let Some(toc_nav) = toc_nav else {
        return Vec::new();
    };
    let base = parent_dir(nav_path);
    toc_nav
        .select(&link_selector)
        .take(MAX_TOC_ENTRIES)
        .filter_map(|link| {
            let href = link.value().attr("href")?;
            let title = clean_meta(&link.text().collect::<String>())?;
            let path = resolve_path(&base, href).ok()?;
            if path.is_empty() {
                return None;
            }
            Some((title, path))
        })
        .collect()
}

fn ncx_toc_entries(source: &str, ncx_path: &str) -> Vec<RawToc> {
    let mut reader = XmlReader::from_str(source);
    reader.config_mut().trim_text(true);
    let base = parent_dir(ncx_path);
    let mut entries: Vec<RawToc> = Vec::new();
    let mut navpoint_stack: Vec<(usize, Option<String>, Option<String>)> = Vec::new();
    let mut in_nav_map = false;
    let mut text = String::new();
    let mut capturing = false;
    loop {
        let event = match reader.read_event() {
            Ok(event) => event,
            Err(_) => return entries,
        };
        match event {
            Event::Eof => break,
            Event::Start(start) => {
                let local = start.local_name().into_inner().to_ascii_lowercase();
                match local.as_str() {
                    "navmap" => in_nav_map = true,
                    "navpoint" if in_nav_map => {
                        if navpoint_stack.len() >= MAX_NAVPOINT_DEPTH
                            || entries.len() >= MAX_TOC_ENTRIES
                        {
                            return entries;
                        }
                        navpoint_stack.push((entries.len(), None, None));
                    }
                    "text" => {
                        capturing = true;
                        text.clear();
                    }
                    "content" => {
                        if let Some(top) = navpoint_stack.last_mut() {
                            top.2 = xml_attribute(&start, "src");
                        }
                    }
                    _ => {}
                }
            }
            Event::Empty(empty) => {
                if empty
                    .local_name()
                    .into_inner()
                    .eq_ignore_ascii_case("content")
                    && let Some(top) = navpoint_stack.last_mut()
                {
                    top.2 = xml_attribute(&empty, "src");
                }
            }
            Event::Text(contents) => {
                if capturing {
                    text.push_str(&contents.xml_content(XmlVersion::Implicit1_0));
                }
            }
            Event::GeneralRef(reference) => {
                if capturing && let Some(replacement) = resolve_xml_reference(&reference) {
                    text.push_str(&replacement);
                }
            }
            Event::End(end) => {
                let local = end.local_name().into_inner().to_ascii_lowercase();
                match local.as_str() {
                    "text" => {
                        capturing = false;
                        if let Some(top) = navpoint_stack.last_mut() {
                            top.1 = clean_meta(&text);
                        }
                        text.clear();
                    }
                    "navpoint" => {
                        if let Some((position, label, src)) = navpoint_stack.pop()
                            && let (Some(label), Some(src)) = (label, src)
                        {
                            let src = src.split('#').next().unwrap_or_default().to_string();
                            if let Ok(path) = resolve_path(&base, &src)
                                && !path.is_empty()
                            {
                                let position = position.min(entries.len());
                                entries.insert(position, (label, path));
                            }
                        }
                    }
                    "navmap" => in_nav_map = false,
                    _ => {}
                }
            }
            _ => {}
        }
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ncx_with_navpoints(body: &str) -> String {
        format!(
            r##"<?xml version="1.0"?><ncx xmlns="http://www.daisy.org/z3986/2005/ncx/"><navMap>{body}</navMap></ncx>"##
        )
    }

    fn navpoint(index: usize) -> String {
        format!(
            "<navPoint id=\"n{index}\"><navLabel><text>Ch {index}</text></navLabel><content src=\"ch{index}.xhtml\"/></navPoint>"
        )
    }

    #[test]
    fn ncx_flat_navpoint_count_is_capped() {
        let body: String = (0..(MAX_TOC_ENTRIES * 3)).map(navpoint).collect();
        let source = ncx_with_navpoints(&body);
        let entries = ncx_toc_entries(&source, "toc.ncx");
        assert_eq!(entries.len(), MAX_TOC_ENTRIES);
        assert!(entries.len() < MAX_TOC_ENTRIES * 3);
    }

    #[test]
    fn ncx_nested_navpoint_depth_is_capped() {
        let mut body = String::new();
        for index in 0..MAX_NAVPOINT_DEPTH * 4 {
            body.push_str(&format!(
                "<navPoint id=\"n{index}\"><navLabel><text>Ch {index}</text></navLabel><content src=\"ch{index}.xhtml\"/>"
            ));
        }
        for _ in 0..MAX_NAVPOINT_DEPTH * 4 {
            body.push_str("</navPoint>");
        }
        let source = ncx_with_navpoints(&body);
        let entries = ncx_toc_entries(&source, "toc.ncx");
        // No stack overflow, and the depth guard truncates the flattening.
        assert!(entries.len() <= MAX_NAVPOINT_DEPTH);
    }
}
