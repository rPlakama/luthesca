use scraper::{ElementRef, Html, Node};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlockAnchor {
    pub block_idx: i32,
    pub char_offset: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TextSpan {
    /// UTF-16 code unit start offset (matches Android/Kotlin String indices directly!)
    pub start: usize,
    /// UTF-16 code unit end offset (exclusive)
    pub end: usize,
    #[serde(default, skip_serializing_if = "is_false")]
    pub bold: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub italic: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub underline: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub strike: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub mono: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub sup: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub sub: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ParsedBlock {
    pub kind: String, // heading, paragraph, blockquote, list_item, image, hr
    pub block_idx: i32,
    #[serde(default)]
    pub level: i32,
    #[serde(default)]
    pub bullet: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub spans: Vec<TextSpan>,
    #[serde(default)]
    pub image_url: String,
    #[serde(default)]
    pub alt: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedChapter {
    pub title: String,
    pub blocks: Vec<ParsedBlock>,
    pub word_count: usize,
}

const BLOCK_TAGS: &[&str] = &[
    "p",
    "div",
    "section",
    "article",
    "main",
    "header",
    "footer",
    "figure",
    "figcaption",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "blockquote",
    "ul",
    "ol",
    "pre",
    "hr",
    "img",
    "table",
    "tr",
];

fn is_block_tag(tag: &str) -> bool {
    BLOCK_TAGS.iter().any(|t| t.eq_ignore_ascii_case(tag))
}

fn resolve_url(src: &str, base_url: &str) -> String {
    let clean = src.trim();
    if clean.starts_with("http://") || clean.starts_with("https://") || clean.starts_with("data:") {
        return clean.to_string();
    }
    let base = base_url.trim_end_matches('/');
    if clean.starts_with('/') {
        format!("{base}{clean}")
    } else {
        format!("{base}/{clean}")
    }
}

#[derive(Default, Clone, Copy)]
struct InlineStyle {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    mono: bool,
    sup: bool,
    sub: bool,
}

impl InlineStyle {
    fn is_styled(self) -> bool {
        self.bold
            || self.italic
            || self.underline
            || self.strike
            || self.mono
            || self.sup
            || self.sub
    }
}

struct InlineBuilder {
    text: String,
    utf16_len: usize,
    spans: Vec<TextSpan>,
}

impl InlineBuilder {
    fn new() -> Self {
        Self {
            text: String::new(),
            utf16_len: 0,
            spans: Vec::new(),
        }
    }

    fn push_str(&mut self, s: &str, style: InlineStyle) {
        if s.is_empty() {
            return;
        }
        let start = self.utf16_len;
        self.text.push_str(s);
        let added = s.encode_utf16().count();
        self.utf16_len += added;
        let end = self.utf16_len;
        if style.is_styled() && end > start {
            self.spans.push(TextSpan {
                start,
                end,
                bold: style.bold,
                italic: style.italic,
                underline: style.underline,
                strike: style.strike,
                mono: style.mono,
                sup: style.sup,
                sub: style.sub,
            });
        }
    }

    fn push_normalized_text(&mut self, raw: &str, style: InlineStyle) {
        let mut normalized = String::with_capacity(raw.len());
        let mut prev_ws = self.text.ends_with(|c: char| c.is_whitespace());
        for ch in raw.chars() {
            if ch.is_whitespace() {
                if !prev_ws {
                    normalized.push(' ');
                    prev_ws = true;
                }
            } else {
                normalized.push(ch);
                prev_ws = false;
            }
        }
        self.push_str(&normalized, style);
    }

    fn walk_element(&mut self, el: ElementRef<'_>, style: InlineStyle) {
        for child in el.children() {
            match child.value() {
                Node::Text(t) => {
                    self.push_normalized_text(&t.text, style);
                }
                Node::Element(child_el) => {
                    let Some(child_ref) = ElementRef::wrap(child) else {
                        continue;
                    };
                    let tag = child_el.name().to_ascii_lowercase();
                    match tag.as_str() {
                        "br" => self.push_str("\n", InlineStyle::default()),
                        "img" | "rp" | "script" | "style" | "svg" => {}
                        "strong" | "b" => {
                            let mut next = style;
                            next.bold = true;
                            self.walk_element(child_ref, next);
                        }
                        "em" | "i" | "cite" => {
                            let mut next = style;
                            next.italic = true;
                            self.walk_element(child_ref, next);
                        }
                        "u" => {
                            let mut next = style;
                            next.underline = true;
                            self.walk_element(child_ref, next);
                        }
                        "s" | "del" | "strike" => {
                            let mut next = style;
                            next.strike = true;
                            self.walk_element(child_ref, next);
                        }
                        "code" | "kbd" | "tt" => {
                            let mut next = style;
                            next.mono = true;
                            self.walk_element(child_ref, next);
                        }
                        "sup" => {
                            let mut next = style;
                            next.sup = true;
                            self.walk_element(child_ref, next);
                        }
                        "sub" => {
                            let mut next = style;
                            next.sub = true;
                            self.walk_element(child_ref, next);
                        }
                        "rt" => {
                            let mut next = style;
                            next.sub = true;
                            self.push_str("(", next);
                            self.walk_element(child_ref, next);
                            self.push_str(")", next);
                        }
                        _ => self.walk_element(child_ref, style),
                    }
                }
                _ => {}
            }
        }
    }

    fn finish(self) -> (String, Vec<TextSpan>) {
        let trimmed_start_bytes = self.text.len() - self.text.trim_start().len();
        let trimmed_end_bytes = self.text.trim_end().len();
        if trimmed_start_bytes >= trimmed_end_bytes {
            return (String::new(), Vec::new());
        }
        let start_u16 = self.text[..trimmed_start_bytes].encode_utf16().count();
        let trimmed = self.text[trimmed_start_bytes..trimmed_end_bytes].to_string();
        let trimmed_u16_len = trimmed.encode_utf16().count();

        let spans = self
            .spans
            .into_iter()
            .filter_map(|mut sp| {
                let s = sp.start.saturating_sub(start_u16).min(trimmed_u16_len);
                let e = sp.end.saturating_sub(start_u16).min(trimmed_u16_len);
                if e > s {
                    sp.start = s;
                    sp.end = e;
                    Some(sp)
                } else {
                    None
                }
            })
            .collect();
        (trimmed, spans)
    }
}

fn collect_descendant_images(el: ElementRef<'_>, base_url: &str, out: &mut Vec<(String, String)>) {
    for child in el.children() {
        if let Some(child_ref) = ElementRef::wrap(child) {
            let tag = child_ref.value().name().to_ascii_lowercase();
            if tag == "img" {
                if let Some(src) = child_ref
                    .value()
                    .attr("src")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let alt = child_ref.value().attr("alt").unwrap_or("").to_string();
                    out.push((resolve_url(src, base_url), alt));
                }
            } else if tag == "image" {
                let href = child_ref
                    .value()
                    .attr("href")
                    .or_else(|| child_ref.value().attr("xlink:href"))
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                if let Some(src) = href {
                    out.push((resolve_url(src, base_url), String::new()));
                }
            } else {
                collect_descendant_images(child_ref, base_url, out);
            }
        }
    }
}

struct ParserState<'a> {
    server_blocks: &'a [BlockAnchor],
    base_url: &'a str,
    next_idx: usize,
    out: Vec<ParsedBlock>,
}

impl<'a> ParserState<'a> {
    fn claim_block_idx(&mut self) -> i32 {
        let idx = self
            .server_blocks
            .get(self.next_idx)
            .map(|b| b.block_idx)
            .unwrap_or(self.next_idx as i32);
        self.next_idx += 1;
        idx
    }

    fn push_paragraph(&mut self, text: String, spans: Vec<TextSpan>) {
        if text.is_empty() {
            return;
        }
        let block_idx = self.claim_block_idx();
        self.out.push(ParsedBlock {
            kind: "paragraph".to_string(),
            block_idx,
            level: 0,
            bullet: String::new(),
            text,
            spans,
            image_url: String::new(),
            alt: String::new(),
        });
    }

    fn visit_element(&mut self, el: ElementRef<'_>) {
        let tag = el.value().name().to_ascii_lowercase();
        match tag.as_str() {
            "script" | "style" | "head" | "meta" | "link" | "title" => {}
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let level = tag[1..].parse::<i32>().unwrap_or(2);
                let mut b = InlineBuilder::new();
                b.walk_element(el, InlineStyle::default());
                let (text, spans) = b.finish();
                if !text.is_empty() {
                    let block_idx = self.claim_block_idx();
                    self.out.push(ParsedBlock {
                        kind: "heading".to_string(),
                        block_idx,
                        level,
                        bullet: String::new(),
                        text,
                        spans,
                        image_url: String::new(),
                        alt: String::new(),
                    });
                }
            }
            "p" | "figcaption" => {
                let mut imgs = Vec::new();
                collect_descendant_images(el, self.base_url, &mut imgs);
                let mut b = InlineBuilder::new();
                b.walk_element(el, InlineStyle::default());
                let (text, spans) = b.finish();
                if !text.is_empty() {
                    self.push_paragraph(text, spans);
                }
                for (url, alt) in imgs {
                    let block_idx = self.claim_block_idx();
                    self.out.push(ParsedBlock {
                        kind: "image".to_string(),
                        block_idx,
                        level: 0,
                        bullet: String::new(),
                        text: String::new(),
                        spans: Vec::new(),
                        image_url: url,
                        alt,
                    });
                }
            }
            "blockquote" => {
                let mut b = InlineBuilder::new();
                b.walk_element(el, InlineStyle::default());
                let (text, spans) = b.finish();
                if !text.is_empty() {
                    let block_idx = self.claim_block_idx();
                    self.out.push(ParsedBlock {
                        kind: "blockquote".to_string(),
                        block_idx,
                        level: 0,
                        bullet: String::new(),
                        text,
                        spans,
                        image_url: String::new(),
                        alt: String::new(),
                    });
                }
            }
            "pre" => {
                let raw: String = el.text().collect();
                let trimmed = raw.trim();
                if !trimmed.is_empty() {
                    let u16_len = trimmed.encode_utf16().count();
                    let span = TextSpan {
                        start: 0,
                        end: u16_len,
                        bold: false,
                        italic: false,
                        underline: false,
                        strike: false,
                        mono: true,
                        sup: false,
                        sub: false,
                    };
                    self.push_paragraph(trimmed.to_string(), vec![span]);
                }
            }
            "ul" | "ol" => {
                let ordered = tag == "ol";
                let mut item_num = 1usize;
                for child in el.children() {
                    if let Some(li) = ElementRef::wrap(child) {
                        if li.value().name().eq_ignore_ascii_case("li") {
                            let mut b = InlineBuilder::new();
                            b.walk_element(li, InlineStyle::default());
                            let (text, spans) = b.finish();
                            if !text.is_empty() {
                                let bullet = if ordered {
                                    format!("{item_num}.")
                                } else {
                                    "•".to_string()
                                };
                                item_num += 1;
                                let block_idx = self.claim_block_idx();
                                self.out.push(ParsedBlock {
                                    kind: "list_item".to_string(),
                                    block_idx,
                                    level: 0,
                                    bullet,
                                    text,
                                    spans,
                                    image_url: String::new(),
                                    alt: String::new(),
                                });
                            }
                        }
                    }
                }
            }
            "hr" => {
                let block_idx = self.claim_block_idx();
                self.out.push(ParsedBlock {
                    kind: "hr".to_string(),
                    block_idx,
                    level: 0,
                    bullet: String::new(),
                    text: String::new(),
                    spans: Vec::new(),
                    image_url: String::new(),
                    alt: String::new(),
                });
            }
            "img" => {
                if let Some(src) = el
                    .value()
                    .attr("src")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let block_idx = self.claim_block_idx();
                    self.out.push(ParsedBlock {
                        kind: "image".to_string(),
                        block_idx,
                        level: 0,
                        bullet: String::new(),
                        text: String::new(),
                        spans: Vec::new(),
                        image_url: resolve_url(src, self.base_url),
                        alt: el.value().attr("alt").unwrap_or("").to_string(),
                    });
                }
            }
            "svg" => {
                let mut imgs = Vec::new();
                collect_descendant_images(el, self.base_url, &mut imgs);
                for (url, alt) in imgs {
                    let block_idx = self.claim_block_idx();
                    self.out.push(ParsedBlock {
                        kind: "image".to_string(),
                        block_idx,
                        level: 0,
                        bullet: String::new(),
                        text: String::new(),
                        spans: Vec::new(),
                        image_url: url,
                        alt,
                    });
                }
            }
            "html" | "body" | "div" | "section" | "article" | "main" | "header" | "footer"
            | "figure" | "table" | "tbody" | "thead" | "tr" | "td" => {
                let has_block_children = el
                    .children()
                    .any(|c| ElementRef::wrap(c).is_some_and(|r| is_block_tag(r.value().name())));
                if has_block_children || tag == "html" || tag == "body" {
                    for child in el.children() {
                        match child.value() {
                            Node::Element(_) => {
                                if let Some(child_ref) = ElementRef::wrap(child) {
                                    self.visit_element(child_ref);
                                }
                            }
                            Node::Text(t) => {
                                let trimmed = t.text.trim();
                                if !trimmed.is_empty() {
                                    self.push_paragraph(trimmed.to_string(), Vec::new());
                                }
                            }
                            _ => {}
                        }
                    }
                } else {
                    let mut imgs = Vec::new();
                    collect_descendant_images(el, self.base_url, &mut imgs);
                    let mut b = InlineBuilder::new();
                    b.walk_element(el, InlineStyle::default());
                    let (text, spans) = b.finish();
                    if !text.is_empty() {
                        self.push_paragraph(text, spans);
                    }
                    for (url, alt) in imgs {
                        let block_idx = self.claim_block_idx();
                        self.out.push(ParsedBlock {
                            kind: "image".to_string(),
                            block_idx,
                            level: 0,
                            bullet: String::new(),
                            text: String::new(),
                            spans: Vec::new(),
                            image_url: url,
                            alt,
                        });
                    }
                }
            }
            _ => {
                let mut imgs = Vec::new();
                collect_descendant_images(el, self.base_url, &mut imgs);
                let mut b = InlineBuilder::new();
                b.walk_element(el, InlineStyle::default());
                let (text, spans) = b.finish();
                if !text.is_empty() {
                    self.push_paragraph(text, spans);
                }
                for (url, alt) in imgs {
                    let block_idx = self.claim_block_idx();
                    self.out.push(ParsedBlock {
                        kind: "image".to_string(),
                        block_idx,
                        level: 0,
                        bullet: String::new(),
                        text: String::new(),
                        spans: Vec::new(),
                        image_url: url,
                        alt,
                    });
                }
            }
        }
    }
}

pub fn parse_chapter_html(
    title: &str,
    html: &str,
    server_blocks: &[BlockAnchor],
    base_url: &str,
) -> ParsedChapter {
    let fragment = Html::parse_fragment(html);
    let mut state = ParserState {
        server_blocks,
        base_url,
        next_idx: 0,
        out: Vec::with_capacity(server_blocks.len().max(16)),
    };

    for child in fragment.root_element().children() {
        match child.value() {
            Node::Element(_) => {
                if let Some(el) = ElementRef::wrap(child) {
                    state.visit_element(el);
                }
            }
            Node::Text(t) => {
                let trimmed = t.text.trim();
                if !trimmed.is_empty() {
                    for para in trimmed.split("\n\n") {
                        let p = para.trim();
                        if !p.is_empty() {
                            state.push_paragraph(p.to_string(), Vec::new());
                        }
                    }
                }
            }
            _ => {}
        }
    }

    let word_count = state
        .out
        .iter()
        .map(|b| b.text.split_whitespace().count())
        .sum();

    ParsedChapter {
        title: title.to_string(),
        blocks: state.out,
        word_count,
    }
}

/// Composes an AO3 chapter (summary + pre-notes + body + post-notes) into one unified ParsedChapter.
pub fn parse_ao3_chapter(
    title: &str,
    summary_html: Option<&str>,
    notes_before_html: Option<&str>,
    body_html: &str,
    notes_after_html: Option<&str>,
    base_url: &str,
) -> ParsedChapter {
    let mut combined = String::with_capacity(body_html.len() + 512);
    if let Some(s) = summary_html.map(str::trim).filter(|s| !s.is_empty()) {
        combined.push_str("<blockquote>");
        combined.push_str(s);
        combined.push_str("</blockquote><hr/>");
    }
    if let Some(nb) = notes_before_html.map(str::trim).filter(|s| !s.is_empty()) {
        combined.push_str("<blockquote>");
        combined.push_str(nb);
        combined.push_str("</blockquote><hr/>");
    }
    combined.push_str(body_html);
    if let Some(na) = notes_after_html.map(str::trim).filter(|s| !s.is_empty()) {
        combined.push_str("<hr/><blockquote>");
        combined.push_str(na);
        combined.push_str("</blockquote>");
    }
    parse_chapter_html(title, &combined, &[], base_url)
}
