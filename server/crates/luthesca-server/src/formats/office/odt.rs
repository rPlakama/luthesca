//! ODF (`.odt`) `content.xml` parser: paragraphs, headings, lists and tables.

use std::collections::HashMap;
use std::path::Path;

use super::super::epub::{entry_names, open_text_archive};
use super::super::fb2::{XmlChild, XmlNode, parse_xml_tree};
use super::super::markup::{TextBook, clean_meta, decode_text, escape_html};
use super::{
    FORMAT_ODT, MAX_DOCUMENT_XML_BYTES, MAX_META_XML_BYTES, OfficeBlock, chapters_from_blocks,
    embedded_cover, normalize_and_cap, wrap_run,
};
use crate::formats::FormatResult;

// ---------------------------------------------------------------------------
// ODT (OpenDocument).
// ---------------------------------------------------------------------------

/// Inline text style resolved from `office:automatic-styles`.
#[derive(Debug, Clone, Copy, Default)]
struct TextStyle {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
}

fn odt_text_style(node: &XmlNode) -> TextStyle {
    let mut style = TextStyle::default();
    let mut stack = vec![node];
    while let Some(current) = stack.pop() {
        for child in &current.children {
            let XmlChild::Element(element) = child else {
                continue;
            };
            if element.name == "text-properties" {
                style.bold |= element
                    .attr("font-weight")
                    .is_some_and(|weight| weight.eq_ignore_ascii_case("bold"));
                style.italic |= element
                    .attr("font-style")
                    .is_some_and(|font| font.eq_ignore_ascii_case("italic"));
                style.underline |= element.attr("text-underline-style").is_some();
                style.strike |= element
                    .attr("text-line-through-style")
                    .is_some_and(|line| line != "none");
            } else {
                stack.push(element);
            }
        }
    }
    style
}

fn odt_collect_styles(root: &XmlNode, styles: &mut HashMap<String, TextStyle>) {
    let mut stack = vec![root];
    while let Some(current) = stack.pop() {
        for child in &current.children {
            let XmlChild::Element(element) = child else {
                continue;
            };
            if element.name == "style" {
                let family = element.attr("family").unwrap_or_default();
                if (family.eq_ignore_ascii_case("text") || family.eq_ignore_ascii_case("paragraph"))
                    && let Some(name) = element.attr("name")
                {
                    styles.insert(name.to_string(), odt_text_style(element));
                }
                continue;
            }
            stack.push(element);
        }
    }
}

fn odt_style_lookup(styles: &HashMap<String, TextStyle>, name: Option<&str>) -> TextStyle {
    name.and_then(|name| styles.get(name))
        .copied()
        .unwrap_or_default()
}

fn odt_inline(parent: &XmlNode, styles: &HashMap<String, TextStyle>, out: &mut String, depth: u32) {
    if depth > 32 {
        return;
    }
    for child in &parent.children {
        match child {
            XmlChild::Text(text) => out.push_str(&escape_html(text)),
            XmlChild::Element(element) => match element.name.as_str() {
                "s" => {
                    let count = element
                        .attr("c")
                        .and_then(|count| count.parse::<usize>().ok())
                        .unwrap_or(1)
                        .min(64);
                    for _ in 0..count {
                        out.push(' ');
                    }
                }
                "tab" => out.push(' '),
                "line-break" => out.push_str("<br>"),
                "span" => {
                    let style = odt_style_lookup(styles, element.attr("style-name"));
                    let mut inner = String::new();
                    odt_inline(element, styles, &mut inner, depth + 1);
                    out.push_str(&wrap_run(
                        inner,
                        style.bold,
                        style.italic,
                        style.underline,
                        style.strike,
                    ));
                }
                "a" => {
                    let mut inner = String::new();
                    odt_inline(element, styles, &mut inner, depth + 1);
                    match element.attr("href") {
                        Some(href)
                            if href.starts_with("http://") || href.starts_with("https://") =>
                        {
                            out.push_str("<a href=\"");
                            out.push_str(&escape_html(href));
                            out.push_str("\">");
                            out.push_str(&inner);
                            out.push_str("</a>");
                        }
                        _ => out.push_str(&inner),
                    }
                }
                "note" => {
                    let text = element.text();
                    if !text.is_empty() {
                        out.push_str("<sup>");
                        out.push_str(&escape_html(&text));
                        out.push_str("</sup>");
                    }
                }
                _ => odt_inline(element, styles, out, depth + 1),
            },
        }
    }
}

fn odt_list(element: &XmlNode, styles: &HashMap<String, TextStyle>, out: &mut String) {
    out.push_str("<ul>");
    for item in element.children_named("list-item") {
        out.push_str("<li>");
        for child in &item.children {
            let XmlChild::Element(child_element) = child else {
                continue;
            };
            if child_element.name == "p" {
                odt_inline(child_element, styles, out, 0);
            }
        }
        out.push_str("</li>");
    }
    out.push_str("</ul>");
}

fn odt_blocks(
    parent: &XmlNode,
    styles: &HashMap<String, TextStyle>,
    blocks: &mut Vec<OfficeBlock>,
    depth: u32,
) {
    if depth > 32 {
        return;
    }
    for child in &parent.children {
        let XmlChild::Element(element) = child else {
            continue;
        };
        match element.name.as_str() {
            "h" => {
                let level = element
                    .attr("outline-level")
                    .and_then(|level| level.parse::<u8>().ok())
                    .unwrap_or(1)
                    .clamp(1, 6);
                let style = odt_style_lookup(styles, element.attr("style-name"));
                let mut inline = String::new();
                odt_inline(element, styles, &mut inline, 0);
                let inline = wrap_run(
                    inline,
                    style.bold,
                    style.italic,
                    style.underline,
                    style.strike,
                );
                blocks.push(OfficeBlock::Heading(level, inline));
            }
            "p" => {
                let style = odt_style_lookup(styles, element.attr("style-name"));
                let mut inline = String::new();
                odt_inline(element, styles, &mut inline, 0);
                blocks.push(OfficeBlock::Paragraph(wrap_run(
                    inline,
                    style.bold,
                    style.italic,
                    style.underline,
                    style.strike,
                )));
            }
            "list" => {
                let mut html = String::new();
                odt_list(element, styles, &mut html);
                blocks.push(OfficeBlock::Table(html));
            }
            "table" => blocks.push(OfficeBlock::Table(odt_table(element, styles, 0))),
            "section" | "text-body" | "index-body" => {
                odt_blocks(element, styles, blocks, depth + 1)
            }
            _ => {}
        }
    }
}

fn odt_table(table: &XmlNode, styles: &HashMap<String, TextStyle>, depth: u32) -> String {
    if depth > 8 {
        return String::new();
    }
    let mut html = String::from("<table><tbody>");
    for row in table.children_named("table-row") {
        html.push_str("<tr>");
        for cell in row.children_named("table-cell") {
            html.push_str("<td>");
            let mut blocks = Vec::new();
            odt_blocks(cell, styles, &mut blocks, depth + 1);
            for block in blocks {
                match block {
                    OfficeBlock::Heading(level, inline) => {
                        html.push_str(&format!("<h{level}>{inline}</h{level}>"));
                    }
                    OfficeBlock::Paragraph(inline) => {
                        html.push_str("<p>");
                        html.push_str(&inline);
                        html.push_str("</p>");
                    }
                    OfficeBlock::Table(table) => html.push_str(&table),
                }
            }
            html.push_str("</td>");
        }
        html.push_str("</tr>");
    }
    html.push_str("</tbody></table>");
    html
}

fn apply_odt_metadata(book: &mut TextBook, meta: &XmlNode) {
    let meta_root = meta.child("meta").unwrap_or(meta);
    book.title = book.title.take().or_else(|| {
        meta_root
            .child("title")
            .map(XmlNode::text)
            .and_then(|title| clean_meta(&title))
    });
    book.author = book.author.take().or_else(|| {
        meta_root
            .child("creator")
            .map(XmlNode::text)
            .and_then(|creator| clean_meta(&creator))
    });
    book.language = book.language.take().or_else(|| {
        meta_root
            .child("language")
            .map(XmlNode::text)
            .and_then(|language| clean_meta(&language.to_ascii_lowercase()))
    });
    book.summary = book.summary.take().or_else(|| {
        meta_root
            .child("description")
            .map(XmlNode::text)
            .and_then(|description| clean_meta(&normalize_and_cap(&description, 2000)))
    });
}

/// Parses an `.odt` container.
pub(crate) fn parse_odt_file(path: &Path) -> FormatResult<TextBook> {
    let (mut zip, mut budget) = open_text_archive(path)?;
    let entries = entry_names(&zip);
    let content_xml = budget.read_entry(&mut zip, "content.xml", MAX_DOCUMENT_XML_BYTES)?;
    let root = parse_xml_tree(&decode_text(&content_xml), FORMAT_ODT)?;
    let mut styles: HashMap<String, TextStyle> = HashMap::new();
    if let Some(automatic) = root.child("automatic-styles") {
        odt_collect_styles(automatic, &mut styles);
    }
    let mut book = TextBook::new(FORMAT_ODT);
    if let Some(meta_bytes) = budget.try_read_entry(&mut zip, "meta.xml", MAX_META_XML_BYTES)?
        && let Ok(meta) = parse_xml_tree(&decode_text(&meta_bytes), FORMAT_ODT)
    {
        apply_odt_metadata(&mut book, &meta);
    }
    book.cover = embedded_cover(&entries, "Pictures/", &mut zip, &mut budget)?;
    let mut blocks = Vec::new();
    if let Some(body) = root.child("body")
        && let Some(text) = body.child("text")
    {
        odt_blocks(text, &styles, &mut blocks, 0);
    }
    book.chapters = chapters_from_blocks(blocks);
    book.finalize()
}
