//! OOXML (`.docx`) document stream parser: `word/document.xml` blocks.

use super::super::epub::{entry_names, open_text_archive};
use super::super::fb2::{XmlChild, XmlNode, parse_xml_tree};
use super::super::markup::{TextBook, clean_meta, decode_text, escape_html};
use std::path::Path;

use super::{
    FORMAT_DOCX, MAX_DOCUMENT_XML_BYTES, MAX_META_XML_BYTES, OfficeBlock, chapters_from_blocks,
    embedded_cover, normalize_and_cap, wrap_run,
};
use crate::formats::FormatResult;

// ---------------------------------------------------------------------------
// DOCX (OOXML).
// ---------------------------------------------------------------------------

fn docx_flag(run_properties: Option<&XmlNode>, name: &str) -> bool {
    run_properties
        .and_then(|properties| properties.child(name))
        .is_some_and(|element| {
            element
                .attr("val")
                .is_none_or(|value| value != "0" && !value.eq_ignore_ascii_case("false"))
        })
}

fn docx_run(run: &XmlNode) -> String {
    let properties = run.child("rpr");
    let bold = docx_flag(properties, "b");
    let italic = docx_flag(properties, "i");
    let underline = docx_flag(properties, "u");
    let strike = docx_flag(properties, "strike") || docx_flag(properties, "dstrike");
    let mut inner = String::new();
    for child in &run.children {
        let XmlChild::Element(element) = child else {
            continue;
        };
        match element.name.as_str() {
            "t" => inner.push_str(&escape_html(&element.raw_text())),
            "tab" => inner.push(' '),
            "br" | "cr" => inner.push_str("<br>"),
            "noBreakHyphen" => inner.push('-'),
            _ => {}
        }
    }
    wrap_run(inner, bold, italic, underline, strike)
}

fn docx_inline(parent: &XmlNode, out: &mut String, depth: u32) {
    if depth > 32 {
        return;
    }
    for child in &parent.children {
        let XmlChild::Element(element) = child else {
            continue;
        };
        match element.name.as_str() {
            "r" => out.push_str(&docx_run(element)),
            "hyperlink" | "ins" | "del" | "smarttag" | "sdt" | "sdtcontent" | "fldsimple" => {
                docx_inline(element, out, depth + 1);
            }
            _ => {}
        }
    }
}

fn docx_heading_level(paragraph: &XmlNode) -> Option<u8> {
    let properties = paragraph.child("ppr")?;
    if let Some(style) = properties
        .child("pstyle")
        .and_then(|style| style.attr("val"))
    {
        let lower = style.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("heading") {
            let digits: String = rest.chars().filter(char::is_ascii_digit).collect();
            if !digits.is_empty()
                && let Ok(level) = digits.parse::<u8>()
            {
                return Some(level.clamp(1, 6));
            }
        } else if lower == "title" {
            return Some(1);
        } else if lower == "subtitle" {
            return Some(2);
        }
    }
    let outline = properties.child("outlinelvl")?.attr("val")?;
    outline
        .parse::<u8>()
        .ok()
        .map(|level| level.saturating_add(1).clamp(1, 6))
}

fn docx_paragraph(paragraph: &XmlNode) -> (Option<u8>, String) {
    let level = docx_heading_level(paragraph);
    let mut inline = String::new();
    docx_inline(paragraph, &mut inline, 0);
    (level, inline)
}

fn docx_table(table: &XmlNode, depth: u32) -> String {
    if depth > 8 {
        return String::new();
    }
    let mut html = String::from("<table><tbody>");
    for row in table.children_named("tr") {
        html.push_str("<tr>");
        for cell in row.children_named("tc") {
            html.push_str("<td>");
            for child in &cell.children {
                let XmlChild::Element(element) = child else {
                    continue;
                };
                match element.name.as_str() {
                    "p" => {
                        let (level, inline) = docx_paragraph(element);
                        if inline.trim().is_empty() {
                            continue;
                        }
                        let tag = if level.is_some_and(|level| level <= 3) {
                            "h3"
                        } else {
                            "p"
                        };
                        html.push_str(&format!("<{tag}>{inline}</{tag}>"));
                    }
                    "tbl" => html.push_str(&docx_table(element, depth + 1)),
                    _ => {}
                }
            }
            html.push_str("</td>");
        }
        html.push_str("</tr>");
    }
    html.push_str("</tbody></table>");
    html
}

fn docx_blocks(root: &XmlNode) -> Vec<OfficeBlock> {
    let mut blocks = Vec::new();
    let Some(body) = root.child("body") else {
        return blocks;
    };
    for child in &body.children {
        let XmlChild::Element(element) = child else {
            continue;
        };
        match element.name.as_str() {
            "p" => {
                let (level, inline) = docx_paragraph(element);
                blocks.push(match level {
                    Some(level) => OfficeBlock::Heading(level, inline),
                    None => OfficeBlock::Paragraph(inline),
                });
            }
            "tbl" => blocks.push(OfficeBlock::Table(docx_table(element, 0))),
            "sdt" => {
                // Block-level content control: descend into its content.
                if let Some(content) = element.child("sdtcontent") {
                    blocks.extend(docx_blocks(content));
                }
            }
            _ => {}
        }
    }
    blocks
}

pub(super) fn apply_core_metadata(book: &mut TextBook, core: &XmlNode) {
    book.title = book.title.take().or_else(|| {
        core.child("title")
            .map(XmlNode::text)
            .and_then(|title| clean_meta(&title))
    });
    book.author = book.author.take().or_else(|| {
        core.child("creator")
            .map(XmlNode::text)
            .and_then(|creator| clean_meta(&creator))
    });
    book.language = book.language.take().or_else(|| {
        core.child("language")
            .map(XmlNode::text)
            .and_then(|language| clean_meta(&language.to_ascii_lowercase()))
    });
    book.summary = book.summary.take().or_else(|| {
        core.child("description")
            .map(XmlNode::text)
            .and_then(|description| clean_meta(&normalize_and_cap(&description, 2000)))
    });
}

/// Parses a `.docx` container.
pub(crate) fn parse_docx_file(path: &Path) -> FormatResult<TextBook> {
    let (mut zip, mut budget) = open_text_archive(path)?;
    let entries = entry_names(&zip);
    let document_xml = budget.read_entry(&mut zip, "word/document.xml", MAX_DOCUMENT_XML_BYTES)?;
    let root = parse_xml_tree(&decode_text(&document_xml), FORMAT_DOCX)?;
    let mut book = TextBook::new(FORMAT_DOCX);
    if let Some(core_bytes) =
        budget.try_read_entry(&mut zip, "docProps/core.xml", MAX_META_XML_BYTES)?
        && let Ok(core) = parse_xml_tree(&decode_text(&core_bytes), FORMAT_DOCX)
    {
        apply_core_metadata(&mut book, &core);
    }
    book.cover = embedded_cover(&entries, "word/media/", &mut zip, &mut budget)?;
    book.chapters = chapters_from_blocks(docx_blocks(&root));
    book.finalize()
}
