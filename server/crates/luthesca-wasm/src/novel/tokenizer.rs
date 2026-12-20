//! Deterministic sanitized-chapter block tokenizer (§A.1.7).
//!
//! The server (`luthesca-server::formats::markup::block_refs`) numbers the
//! **top-level block elements** of a sanitized chapter and reports the UTF-8
//! byte offset of each block's opening tag (`BlockRef`). This module re-derives
//! the same numbering client-side, byte-for-byte, so a saved
//! `(block_idx, char_offset)` anchor means the same thing on both sides:
//!
//! * [`Block::html_start`] is the server `BlockRef::char_offset` (the byte
//!   offset of the block's opening tag inside the chapter HTML);
//! * [`Block::text`] is the block's plain text, equal to the rendered DOM
//!   `element.textContent` for the same fragment (the reader maps search hits
//!   and anchors onto DOM ranges with it);
//! * [`Block::pct`] is the cumulative **character** fraction of the chapter at
//!   the block start (`0.0..=1.0`), the coarse fallback of the progress anchor.
//!
//! The scanner intentionally mirrors the server's byte scanner (first `>` wins,
//! block nesting depth, void/self-closing tags) instead of using a full HTML
//! parser: parity matters more than tolerance for malformed input, and the
//! input has already passed the strict `ammonia` allowlist.

/// Semantic leaf block tags that always form a single anchorable block (their
/// nested children are not split into separate blocks).
///
/// Kept identical to `luthesca-server`'s `formats::markup::LEAF_BLOCK_TAGS`.
const LEAF_BLOCK_TAGS: &[&str] = &[
    "address",
    "blockquote",
    "dl",
    "figcaption",
    "figure",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "ol",
    "p",
    "pre",
    "summary",
    "table",
    "ul",
];

/// Structural container tags that unwrap when they hold child blocks (e.g. an
/// EPUB chapter wrapped in `<div class="chapter">` or `<section>`), and only
/// emit as a leaf block when they contain no nested block elements.
///
/// Kept identical to `luthesca-server`'s `formats::markup::CONTAINER_TAGS`.
const CONTAINER_TAGS: &[&str] = &[
    "article", "aside", "details", "div", "fieldset", "footer", "form", "header", "hgroup", "main",
    "nav", "section",
];

/// Void HTML elements that never increase the block nesting depth.
const VOID_TAGS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

/// Coarse block classification used by the paginator and reader CSS hook.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockKind {
    /// `<h1>`–`<h6>` heading; the payload is the 1-based level.
    Heading(u8),
    /// `<p>` paragraph (the common prose case).
    Paragraph,
    /// `<blockquote>` quotation.
    Quote,
    /// `<ul>`/`<ol>`/`<dl>` list.
    List,
    /// `<pre>` preformatted text.
    Preformatted,
    /// `<table>` and its sections/rows/cells.
    Table,
    /// Other block container (`div`, `section`, `article`, …).
    Other,
}

impl BlockKind {
    /// Lower-case tag name this kind was derived from.
    #[must_use]
    pub const fn tag_name(self) -> &'static str {
        match self {
            Self::Heading(1) => "h1",
            Self::Heading(2) => "h2",
            Self::Heading(3) => "h3",
            Self::Heading(4) => "h4",
            Self::Heading(5) => "h5",
            Self::Heading(_) => "h6",
            Self::Paragraph => "p",
            Self::Quote => "blockquote",
            Self::List => "ul",
            Self::Preformatted => "pre",
            Self::Table => "table",
            Self::Other => "div",
        }
    }

    /// `true` for headings (the paginator gives them a larger line box).
    #[must_use]
    pub const fn is_heading(self) -> bool {
        matches!(self, Self::Heading(_))
    }

    fn from_tag(name: &str) -> Self {
        match name {
            "h1" => Self::Heading(1),
            "h2" => Self::Heading(2),
            "h3" => Self::Heading(3),
            "h4" => Self::Heading(4),
            "h5" => Self::Heading(5),
            "h6" => Self::Heading(6),
            "p" => Self::Paragraph,
            "blockquote" => Self::Quote,
            "ul" | "ol" | "dl" => Self::List,
            "pre" => Self::Preformatted,
            "table" | "tbody" | "td" | "tfoot" | "th" | "thead" | "tr" => Self::Table,
            _ => Self::Other,
        }
    }
}

/// One deterministic top-level block of a sanitized chapter.
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    /// 0-based top-level block index (`BlockRef::block_idx`).
    pub block_idx: u32,
    /// UTF-8 byte offset of the block's opening tag in the chapter HTML
    /// (`BlockRef::char_offset`, server parity; `0` for text-only chapters).
    pub html_start: u32,
    /// Exclusive UTF-8 byte end of the block's outer HTML span.
    pub html_end: u32,
    /// Coarse classification (heading level, paragraph, …).
    pub kind: BlockKind,
    /// Plain-text content, equal to the DOM `textContent` of the same fragment.
    pub text: String,
    /// UTF-8 byte length of [`Self::text`].
    pub text_bytes: u32,
    /// Unicode scalar count of [`Self::text`].
    pub chars: u32,
    /// Cumulative character fraction of the chapter at the block start.
    pub pct: f64,
}

impl Block {
    /// Fraction into the chapter at `char_index` (Unicode scalar) of this block.
    #[must_use]
    pub fn pct_at_char(&self, char_index: u32, chapter: &ChapterBlocks) -> f64 {
        let end = chapter.block_pct_end(self.block_idx);
        if self.chars == 0 {
            return self.pct;
        }
        let ratio = f64::from(char_index.min(self.chars)) / f64::from(self.chars);
        self.pct + ratio * (end - self.pct)
    }
}

/// A fully tokenized chapter.
#[derive(Debug, Clone, PartialEq)]
pub struct ChapterBlocks {
    /// 1-based chapter index from the server (`chapters.idx`).
    pub chapter_idx: u32,
    /// UTF-8 byte length of the tokenized HTML.
    pub html_len: u32,
    /// Top-level blocks in document order.
    pub blocks: Vec<Block>,
    /// Sum of [`Block::chars`] over the chapter.
    pub total_chars: u32,
}

impl ChapterBlocks {
    /// Total plain-text UTF-8 bytes over all blocks.
    #[must_use]
    pub fn total_text_bytes(&self) -> u32 {
        self.blocks
            .iter()
            .fold(0u32, |sum, block| sum.saturating_add(block.text_bytes))
    }

    /// Character fraction where block `block_idx` ends (`next` block start or 1).
    #[must_use]
    pub fn block_pct_end(&self, block_idx: u32) -> f64 {
        let next = usize::try_from(block_idx)
            .unwrap_or(usize::MAX)
            .saturating_add(1);
        self.blocks.get(next).map_or(1.0, |block| block.pct)
    }

    /// Block accessor that never panics on hostile indices.
    #[must_use]
    pub fn block(&self, block_idx: u32) -> Option<&Block> {
        self.blocks.get(usize::try_from(block_idx).ok()?)
    }

    /// Average plain-text bytes per character (used by the estimated geometry).
    #[must_use]
    pub fn bytes_per_char(&self) -> f64 {
        if self.total_chars == 0 {
            return 1.0;
        }
        f64::from(self.total_text_bytes()) / f64::from(self.total_chars)
    }
}

/// Tokenizes sanitized chapter HTML into deterministic leaf blocks.
///
/// Structural wrapper containers (`<div>`, `<section>`, `<article>`, `<main>`,
/// …) unwrap down to their semantic child blocks (`<p>`, `<h1>`–`<h6>`,
/// `<blockquote>`, `<ul>`, `<pre>`, `<table>`, `<figure>`, …) so an EPUB that
/// wraps an entire chapter in one `<div>` still produces per-paragraph anchors.
/// A container with no nested blocks (e.g. `<div>Paragraph</div>`) is emitted
/// as a single leaf block. Never fails: malformed fragments degrade to a single
/// text-only block and unbalanced tags are closed at the end of the fragment.
#[must_use]
pub fn tokenize(chapter_idx: u32, html: &str) -> ChapterBlocks {
    let html_len = u32::try_from(html.len()).unwrap_or(u32::MAX);
    let mut raw: Vec<RawBlock> = Vec::new();
    let bytes = html.as_bytes();
    let mut leaf_depth: u32 = 0;
    let mut open_leaf: Option<RawBlock> = None;
    let mut containers: Vec<OpenContainer> = Vec::new();
    let mut cursor = 0usize;
    while cursor < bytes.len() {
        if bytes[cursor] != b'<' {
            cursor += utf8_char_len(bytes[cursor]);
            continue;
        }
        let Some(relative_end) = bytes[cursor + 1..].iter().position(|byte| *byte == b'>') else {
            break;
        };
        let tag_end = cursor + 1 + relative_end;
        let mut name_cursor = cursor + 1;
        let closing = bytes.get(name_cursor) == Some(&b'/');
        if closing {
            name_cursor += 1;
        }
        let name_start = name_cursor;
        while name_cursor < tag_end
            && !bytes[name_cursor].is_ascii_whitespace()
            && bytes[name_cursor] != b'/'
            && bytes[name_cursor] != b'>'
        {
            name_cursor += 1;
        }
        let name = html[name_start..name_cursor].to_ascii_lowercase();
        let self_closing = html[cursor..=tag_end]
            .trim_end_matches('>')
            .trim_end()
            .ends_with('/');
        if leaf_depth > 0 {
            if closing {
                if is_any_block_tag(&name) {
                    leaf_depth -= 1;
                    if leaf_depth == 0
                        && let Some(mut block) = open_leaf.take()
                    {
                        block.end = u32::try_from(tag_end + 1).unwrap_or(html_len);
                        raw.push(block);
                    }
                }
            } else if !self_closing && !is_void_tag(&name) && is_any_block_tag(&name) {
                leaf_depth += 1;
            }
        } else if closing {
            if is_container_tag(&name)
                && let Some(container) = containers.pop()
                && !container.has_child_block
            {
                for parent in &mut containers {
                    parent.has_child_block = true;
                }
                raw.push(RawBlock {
                    start: container.start,
                    end: u32::try_from(tag_end + 1).unwrap_or(html_len),
                    kind: BlockKind::Other,
                });
            }
        } else if is_leaf_block_tag(&name) {
            for parent in &mut containers {
                parent.has_child_block = true;
            }
            let start = u32::try_from(cursor).unwrap_or(html_len);
            let kind = BlockKind::from_tag(&name);
            if self_closing || is_void_tag(&name) {
                raw.push(RawBlock {
                    start,
                    end: u32::try_from(tag_end + 1).unwrap_or(html_len),
                    kind,
                });
            } else {
                open_leaf = Some(RawBlock {
                    start,
                    end: html_len,
                    kind,
                });
                leaf_depth = 1;
            }
        } else if is_container_tag(&name) && !self_closing && !is_void_tag(&name) {
            containers.push(OpenContainer {
                start: u32::try_from(cursor).unwrap_or(html_len),
                has_child_block: false,
            });
        }
        cursor = tag_end + 1;
    }
    if let Some(block) = open_leaf.take() {
        raw.push(block);
    }
    while let Some(container) = containers.pop() {
        if !container.has_child_block {
            for parent in &mut containers {
                parent.has_child_block = true;
            }
            raw.push(RawBlock {
                start: container.start,
                end: html_len,
                kind: BlockKind::Other,
            });
        }
    }
    if raw.is_empty() && !html.trim().is_empty() {
        raw.push(RawBlock {
            start: 0,
            end: html_len,
            kind: BlockKind::Paragraph,
        });
    }
    let mut blocks = Vec::with_capacity(raw.len());
    let mut total_chars: u32 = 0;
    for (index, raw_block) in raw.iter().enumerate() {
        let start = usize::try_from(raw_block.start).unwrap_or(html.len());
        let end = usize::try_from(raw_block.end)
            .unwrap_or(html.len())
            .max(start);
        let text = extract_text(html.get(start..end).unwrap_or_default());
        let text_bytes = u32::try_from(text.len()).unwrap_or(u32::MAX);
        let chars = u32::try_from(text.chars().count()).unwrap_or(u32::MAX);
        blocks.push(Block {
            block_idx: u32::try_from(index).unwrap_or(u32::MAX),
            html_start: raw_block.start,
            html_end: raw_block.end,
            kind: raw_block.kind,
            text,
            text_bytes,
            chars,
            pct: 0.0,
        });
        total_chars = total_chars.saturating_add(chars);
    }
    let mut cumulative: u32 = 0;
    let denominator = f64::from(total_chars.max(1));
    for block in &mut blocks {
        block.pct = f64::from(cumulative) / denominator;
        cumulative = cumulative.saturating_add(block.chars);
    }
    ChapterBlocks {
        chapter_idx,
        html_len,
        blocks,
        total_chars,
    }
}

struct RawBlock {
    start: u32,
    end: u32,
    kind: BlockKind,
}

struct OpenContainer {
    start: u32,
    has_child_block: bool,
}

fn is_leaf_block_tag(name: &str) -> bool {
    LEAF_BLOCK_TAGS.contains(&name)
}

fn is_container_tag(name: &str) -> bool {
    CONTAINER_TAGS.contains(&name)
}

fn is_any_block_tag(name: &str) -> bool {
    is_leaf_block_tag(name) || is_container_tag(name)
}

fn is_void_tag(name: &str) -> bool {
    VOID_TAGS.contains(&name)
}

/// Extracts the plain text of an HTML fragment, matching DOM `textContent`.
///
/// Tags are skipped, the entities an `ammonia`/html5ever serializer can emit
/// (plus numeric references and `nbsp`) are decoded, and `<script>` / `<style>`
/// bodies are skipped defensively even though the sanitizer removes them.
/// Block boundaries are **not** padded with whitespace: `textContent`
/// concatenates text nodes directly, and search/anchor DOM mapping depends on
/// exact equality.
#[must_use]
pub fn extract_text(fragment: &str) -> String {
    let bytes = fragment.as_bytes();
    let mut out = String::with_capacity(fragment.len());
    let mut cursor = 0usize;
    while cursor < bytes.len() {
        if bytes[cursor] != b'<' {
            let start = cursor;
            while cursor < bytes.len() && bytes[cursor] != b'<' {
                cursor += 1;
            }
            if let Some(run) = fragment.get(start..cursor) {
                decode_entities(run, &mut out);
            }
            continue;
        }
        if fragment
            .get(cursor..)
            .is_some_and(|tail| tail.starts_with("<!--"))
        {
            cursor = fragment[cursor + 4..]
                .find("-->")
                .map_or(bytes.len(), |offset| cursor + 4 + offset + 3);
            continue;
        }
        let Some(relative_end) = bytes[cursor + 1..].iter().position(|byte| *byte == b'>') else {
            break;
        };
        let tag_end = cursor + 1 + relative_end;
        let mut name_cursor = cursor + 1;
        let closing = bytes.get(name_cursor) == Some(&b'/');
        if closing {
            name_cursor += 1;
        }
        let name_start = name_cursor;
        while name_cursor < tag_end
            && !bytes[name_cursor].is_ascii_whitespace()
            && bytes[name_cursor] != b'/'
            && bytes[name_cursor] != b'>'
        {
            name_cursor += 1;
        }
        let name = fragment[name_start..name_cursor].to_ascii_lowercase();
        cursor = tag_end + 1;
        if !closing && (name == "script" || name == "style") {
            let needle = format!("</{name}");
            if let Some(offset) = find_ascii_ignore_case(&fragment[cursor..], &needle) {
                let after = cursor + offset + needle.len();
                cursor = fragment[after..]
                    .find('>')
                    .map_or(bytes.len(), |close| after + close + 1);
            } else {
                cursor = bytes.len();
            }
        }
    }
    out
}

fn find_ascii_ignore_case(haystack: &str, needle: &str) -> Option<usize> {
    let haystack = haystack.as_bytes();
    let needle = needle.as_bytes();
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window.eq_ignore_ascii_case(needle))
}

/// Decodes the entity subset an `ammonia` serializer can leave in text.
pub fn decode_entities(text: &str, out: &mut String) {
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(rest.get(..amp).unwrap_or_default());
        let tail = rest.get(amp..).unwrap_or_default();
        let Some(semicolon) = tail
            .get(1..)
            .and_then(|body| body.find(';').map(|pos| pos + 1))
        else {
            out.push('&');
            rest = tail.get(1..).unwrap_or_default();
            continue;
        };
        let entity = tail.get(1..semicolon).unwrap_or_default();
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "nbsp" => Some('\u{a0}'),
            _ => decode_numeric_entity(entity),
        };
        if let Some(ch) = decoded {
            out.push(ch);
            rest = tail.get(semicolon + 1..).unwrap_or_default();
        } else {
            out.push('&');
            rest = tail.get(1..).unwrap_or_default();
        }
    }
    out.push_str(rest);
}

fn decode_numeric_entity(entity: &str) -> Option<char> {
    let body = entity.strip_prefix('#')?;
    let code = if let Some(hex) = body.strip_prefix(['x', 'X']) {
        u32::from_str_radix(hex, 16).ok()?
    } else {
        body.parse::<u32>().ok()?
    };
    char::from_u32(code)
}

fn utf8_char_len(lead: u8) -> usize {
    match lead {
        0x00..=0x7F => 1,
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        _ => 4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_block_ref_offsets_match() {
        // Same fixture as `luthesca-server`'s markup tests: the client must
        // number and offset blocks identically or anchors are not portable.
        let chapter = tokenize(1, "<p>one</p><div><p>two</p></div><h2>three</h2>");
        assert_eq!(chapter.blocks.len(), 3);
        let starts: Vec<u32> = chapter
            .blocks
            .iter()
            .map(|block| block.html_start)
            .collect();
        assert_eq!(starts, [0, 15, 31]);
        assert_eq!(
            chapter
                .blocks
                .iter()
                .map(|block| block.block_idx)
                .collect::<Vec<_>>(),
            [0, 1, 2]
        );
        // Unicode byte offsets: "é" is two bytes.
        let unicode = tokenize(2, "<p>é</p><p>x</p>");
        assert_eq!(unicode.blocks[1].html_start, 9);
        assert_eq!(unicode.blocks[0].text, "é");
        // Text-only fragments still yield one anchor at offset 0.
        let prose = tokenize(3, "just prose");
        assert_eq!(prose.blocks.len(), 1);
        assert_eq!(prose.blocks[0].html_start, 0);
        assert_eq!(prose.blocks[0].text, "just prose");
        assert_eq!(prose.blocks[0].html_end, 10);
        // Empty chapters have no blocks and no anchors.
        assert!(tokenize(4, "   ").blocks.is_empty());
    }

    #[test]
    fn container_wrappers_unwrap_into_leaf_blocks() {
        let chapter = tokenize(1, "<div><h1>a</h1><p>b</p></div><p>c</p>");
        assert_eq!(chapter.blocks.len(), 3);
        assert_eq!(chapter.blocks[0].kind, BlockKind::Heading(1));
        assert_eq!(chapter.blocks[0].text, "a");
        assert_eq!(chapter.blocks[1].kind, BlockKind::Paragraph);
        assert_eq!(chapter.blocks[1].text, "b");
        assert_eq!(chapter.blocks[2].kind, BlockKind::Paragraph);
        assert_eq!(chapter.blocks[2].text, "c");
        // Leaf containers without nested blocks stay single blocks.
        let leaf_divs = tokenize(2, "<section><div>first</div><div>second</div></section>");
        assert_eq!(leaf_divs.blocks.len(), 2);
        assert_eq!(leaf_divs.blocks[0].kind, BlockKind::Other);
        assert_eq!(leaf_divs.blocks[0].text, "first");
        assert_eq!(leaf_divs.blocks[1].text, "second");
    }

    #[test]
    fn tokenizer_is_deterministic() {
        let html = "<h1>Chapter</h1><p>One &amp; two.</p><blockquote><p>quote</p></blockquote><ul><li>a</li><li>b</li></ul>";
        let first = tokenize(7, html);
        let second = tokenize(7, html);
        assert_eq!(first, second);
        assert_eq!(first.blocks.len(), 4);
        assert_eq!(first.blocks[0].kind, BlockKind::Heading(1));
        assert_eq!(first.blocks[2].kind, BlockKind::Quote);
        assert_eq!(first.blocks[2].text, "quote");
        assert_eq!(first.blocks[3].kind, BlockKind::List);
        assert_eq!(first.blocks[3].text, "ab");
        // Percent anchors are monotonic and start at 0.
        assert!(first.blocks[0].pct.abs() < f64::EPSILON);
        assert!(
            first
                .blocks
                .windows(2)
                .all(|pair| pair[0].pct <= pair[1].pct)
        );
    }

    #[test]
    fn entity_decoding_matches_text_content() {
        assert_eq!(extract_text("a &amp; b"), "a & b");
        assert_eq!(extract_text("&lt;tag&gt; &quot;q&quot;"), "<tag> \"q\"");
        assert_eq!(extract_text("x&nbsp;y"), "x\u{a0}y");
        assert_eq!(extract_text("&#65;&#x42;"), "AB");
        // Unknown/unsupported named entities stay literal, like the DOM.
        assert_eq!(extract_text("&bogus; &apos;"), "&bogus; &apos;");
        // Tags are skipped; script/style bodies defensively so.
        assert_eq!(extract_text("<b>bold</b> plain"), "bold plain");
        assert_eq!(extract_text("<script>alert(1)</script>ok"), "ok");
    }

    #[test]
    fn offsets_are_byte_offsets_not_chars() {
        let html = "<p>こんにちは</p><p>x</p>";
        let chapter = tokenize(1, html);
        // <p> is 3 bytes, こんにちは is 15 bytes, </p> is 4 bytes.
        assert_eq!(chapter.blocks[1].html_start, 22);
        assert_eq!(chapter.blocks[0].chars, 5);
        assert_eq!(chapter.blocks[0].text_bytes, 15);
    }

    #[test]
    fn unbalanced_fragments_are_closed_at_eof() {
        let chapter = tokenize(1, "<p>unclosed");
        assert_eq!(chapter.blocks.len(), 1);
        assert_eq!(chapter.blocks[0].html_end, 11);
        let chapter = tokenize(2, "<div><p>x</div>");
        assert_eq!(chapter.blocks.len(), 1);
        assert_eq!(chapter.blocks[0].html_end, 15);
    }
}
