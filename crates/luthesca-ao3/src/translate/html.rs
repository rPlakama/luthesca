//! Sanitized-HTML block segmentation and strict inline HTML tag validation
//! for translation.

use std::collections::BTreeMap;

use crate::error::{Ao3Error, Result};

const VOID_ELEMENTS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

const BLOCK_ELEMENTS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "dd",
    "details",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "li",
    "main",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "summary",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "ul",
];

/// Inline & formatting tags whose presence and balance are strictly validated.
const TRACKED_INLINE_TAGS: &[&str] = &[
    "em", "i", "strong", "b", "u", "s", "del", "ins", "sub", "sup", "a", "code", "br", "hr",
];

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Text(String),
    Start {
        name: String,
        raw: String,
        self_closing: bool,
    },
    End {
        name: String,
        raw: String,
    },
    Comment(String),
    Declaration(String),
}

/// Partitions sanitized HTML into top-level balanced blocks whose concatenation
/// equals the input.
pub fn blocks(html: &str) -> Vec<String> {
    if html.is_empty() {
        return Vec::new();
    }
    let tokens = tokenize(html);
    let mut parts: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut depth: usize = 0;

    for token in tokens {
        match &token {
            Token::Start {
                name,
                raw,
                self_closing,
            } => {
                if depth == 0 && is_block(name) && has_visible_text(&current) {
                    push_block(&mut parts, &mut current);
                }
                current.push_str(raw);
                if *self_closing || is_void(name) {
                    if depth == 0 && is_block(name) {
                        push_block(&mut parts, &mut current);
                    }
                } else {
                    depth += 1;
                }
            }
            Token::End { name, raw } => {
                current.push_str(raw);
                if !is_void(name) {
                    depth = depth.saturating_sub(1);
                }
                if depth == 0 && is_block(name) {
                    push_block(&mut parts, &mut current);
                }
            }
            Token::Comment(raw) | Token::Declaration(raw) | Token::Text(raw) => {
                current.push_str(raw);
            }
        }
    }
    if !current.is_empty() {
        if parts.is_empty() || has_visible_text(&current) {
            push_block(&mut parts, &mut current);
        } else if let Some(last) = parts.last_mut() {
            last.push_str(&current);
        }
    }
    parts
}

fn push_block(parts: &mut Vec<String>, current: &mut String) {
    if !current.is_empty() {
        parts.push(std::mem::take(current));
    }
}

pub fn text_of(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    for token in tokenize(html) {
        if let Token::Text(raw) = token {
            out.push_str(&decode_entities(&raw));
        }
    }
    out
}

pub fn has_visible_text(html: &str) -> bool {
    text_of(html).chars().any(|ch| !is_invisible_char(ch))
}

fn is_invisible_char(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{feff}')
}

pub(crate) fn is_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3000..=0x303F
            | 0x3040..=0x30FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0xFF00..=0xFFEF
            | 0x20000..=0x2FA1F
    )
}

pub(crate) fn effective_len(text: &str) -> usize {
    let mut cjk = 0usize;
    let mut non_cjk = 0usize;
    for ch in text.chars() {
        if is_cjk(ch) {
            cjk += 1;
        } else {
            non_cjk += 1;
        }
    }
    non_cjk + cjk * 3
}

/// Strict inline HTML tag validator: verifies balanced opening/closing tags
/// and preservation of tracked inline/void tags (`<em>`, `<strong>`, `<br>`, `<hr>`, etc.).
pub fn validate_inline_tags(source_html: &str, output_html: &str) -> Result<()> {
    let source_counts = count_tracked_tags(source_html)?;
    let output_counts = count_tracked_tags(output_html)?;

    // Check output tag balance for all non-void tags.
    check_balanced(output_html)?;

    for (tag, src_count) in &source_counts {
        let out_count = output_counts.get(tag).copied().unwrap_or(0);
        if out_count != *src_count {
            return Err(Ao3Error::TranslationMalformed(format!(
                "inline tag <{tag}> count mismatch (expected {src_count}, got {out_count})"
            )));
        }
    }
    Ok(())
}

fn count_tracked_tags(html: &str) -> Result<BTreeMap<String, usize>> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for token in tokenize(html) {
        if let Token::Start { name, .. } = token
            && TRACKED_INLINE_TAGS.contains(&name.as_str())
        {
            *counts.entry(name).or_insert(0) += 1;
        }
    }
    Ok(counts)
}

fn check_balanced(html: &str) -> Result<()> {
    let mut stack: Vec<String> = Vec::new();
    for token in tokenize(html) {
        match token {
            Token::Start {
                name, self_closing, ..
            } => {
                if !self_closing && !is_void(&name) {
                    stack.push(name);
                }
            }
            Token::End { name, .. } => {
                if is_void(&name) {
                    continue;
                }
                match stack.pop() {
                    Some(open) if open == name => {}
                    Some(open) => {
                        return Err(Ao3Error::TranslationMalformed(format!(
                            "mismatched closing tag </{name}> for <{open}>"
                        )));
                    }
                    None => {
                        return Err(Ao3Error::TranslationMalformed(format!(
                            "unexpected closing tag </{name}>"
                        )));
                    }
                }
            }
            Token::Text(_) | Token::Comment(_) | Token::Declaration(_) => {}
        }
    }
    if let Some(unclosed) = stack.last() {
        return Err(Ao3Error::TranslationMalformed(format!(
            "unclosed HTML tag <{unclosed}>"
        )));
    }
    Ok(())
}

/// Validates translated segment output (length ratio, non-empty, marker echo,
/// links preserved, and strict inline HTML tag preservation).
pub fn accept_translation(source_html: &str, output_html: &str) -> Result<()> {
    let source = text_of(source_html);
    let output = text_of(output_html);
    let source_len = source.chars().count();
    let output_len = output.chars().count();
    let source_eff = effective_len(&source);
    let output_eff = effective_len(&output);

    if output.trim().is_empty() {
        return Err(Ao3Error::TranslationMalformed(
            "the provider returned an empty translation".into(),
        ));
    }
    if super::prompt::contains_segment_marker(&output) {
        return Err(Ao3Error::TranslationMalformed(
            "the provider echoed the batch markers instead of translating".into(),
        ));
    }
    if source_eff >= 20 {
        let ratio = output_eff as f64 / source_eff as f64;
        if !(0.2..=3.5).contains(&ratio) {
            return Err(Ao3Error::TranslationMalformed(format!(
                "implausible translation length ({output_len} vs {source_len} chars)"
            )));
        }
    }
    if source_len >= 40 && output.trim() == source.trim() {
        return Err(Ao3Error::TranslationMalformed(
            "the provider returned the source text unchanged".into(),
        ));
    }
    for href in hrefs(source_html) {
        if !output_html.contains(&href) {
            return Err(Ao3Error::TranslationMalformed(format!(
                "the provider dropped a link (href {href:?})"
            )));
        }
    }
    validate_inline_tags(source_html, output_html)?;
    Ok(())
}

/// Wraps a plain-text fallback translation in the source block's outer block tag.
pub fn plain_fallback(source_html: &str, translated_text: &str) -> String {
    let first = top_level_element_name(source_html);
    let tag = match first.as_deref() {
        Some("blockquote") => "blockquote",
        Some("li") => "li",
        _ => "p",
    };
    format!("<{tag}>{}</{tag}>", escape_text(translated_text.trim()))
}

fn top_level_element_name(html: &str) -> Option<String> {
    for token in tokenize(html) {
        if let Token::Start { name, .. } = token
            && is_block(&name)
        {
            return Some(name);
        }
    }
    None
}

fn escape_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn hrefs(html: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = html.as_bytes();
    let mut index = 0;
    while let Some(found) = html[index..].find("href=") {
        let start = index + found + "href=".len();
        let mut cursor = start;
        while cursor < bytes.len() && matches!(bytes[cursor], b' ' | b'\t') {
            cursor += 1;
        }
        let Some(&quote) = bytes.get(cursor) else {
            break;
        };
        if quote == b'"' || quote == b'\'' {
            cursor += 1;
            if let Some(end) = html[cursor..].find(quote as char) {
                let value = &html[cursor..cursor + end];
                if !value.is_empty() && !value.starts_with('#') {
                    out.push(value.to_string());
                }
                index = cursor + end + 1;
                continue;
            }
            break;
        }
        let end = html[cursor..]
            .find([' ', '\t', '>'])
            .map_or(bytes.len(), |offset| cursor + offset);
        let value = html[cursor..end].trim_matches('/');
        if !value.is_empty() && !value.starts_with('#') {
            out.push(value.to_string());
        }
        index = end;
    }
    out
}

fn is_void(name: &str) -> bool {
    VOID_ELEMENTS.contains(&name)
}

fn is_block(name: &str) -> bool {
    BLOCK_ELEMENTS.contains(&name)
}

fn tokenize(html: &str) -> Vec<Token> {
    let bytes = html.as_bytes();
    let mut tokens = Vec::new();
    let mut index = 0;
    let mut text_start = 0;

    while index < bytes.len() {
        if bytes[index] != b'<' {
            index += 1;
            continue;
        }
        let rest = &html[index..];
        if rest.starts_with("<!--") {
            flush_text(&mut tokens, &html[text_start..index]);
            if let Some(end) = rest.find("-->") {
                let end_index = index + end + "-->".len();
                tokens.push(Token::Comment(html[index..end_index].to_string()));
                index = end_index;
            } else {
                tokens.push(Token::Comment(rest.to_string()));
                index = bytes.len();
            }
            text_start = index;
            continue;
        }
        if rest.starts_with("<!") || rest.starts_with("<?") {
            flush_text(&mut tokens, &html[text_start..index]);
            if let Some(end) = rest.find('>') {
                let end_index = index + end + 1;
                tokens.push(Token::Declaration(html[index..end_index].to_string()));
                index = end_index;
            } else {
                tokens.push(Token::Declaration(rest.to_string()));
                index = bytes.len();
            }
            text_start = index;
            continue;
        }
        let (is_end, name_start) = if rest.starts_with("</") {
            (true, index + 2)
        } else {
            (false, index + 1)
        };
        let Some((name, _name_end)) = parse_tag_name(html, name_start) else {
            index += 1;
            continue;
        };
        let Some(close) = find_tag_end(bytes, index) else {
            index += 1;
            continue;
        };
        flush_text(&mut tokens, &html[text_start..index]);
        let raw = html[index..=close].to_string();
        if is_end {
            tokens.push(Token::End { name, raw });
        } else {
            let self_closing = is_self_closing(bytes, close);
            tokens.push(Token::Start {
                name,
                raw,
                self_closing,
            });
        }
        index = close + 1;
        text_start = index;
    }
    flush_text(&mut tokens, &html[text_start..]);
    tokens
}

fn flush_text(tokens: &mut Vec<Token>, text: &str) {
    if !text.is_empty() {
        tokens.push(Token::Text(text.to_string()));
    }
}

fn parse_tag_name(html: &str, start: usize) -> Option<(String, usize)> {
    let bytes = html.as_bytes();
    if !bytes.get(start).is_some_and(u8::is_ascii_alphabetic) {
        return None;
    }
    let mut index = start;
    while index < bytes.len()
        && (bytes[index].is_ascii_alphanumeric() || matches!(bytes[index], b'-' | b':' | b'_'))
    {
        index += 1;
    }
    Some((html[start..index].to_ascii_lowercase(), index))
}

fn find_tag_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut index = start + 1;
    let mut quote: Option<u8> = None;
    while index < bytes.len() {
        let byte = bytes[index];
        match quote {
            Some(open) => {
                if byte == open {
                    quote = None;
                }
            }
            None => match byte {
                b'"' | b'\'' => quote = Some(byte),
                b'>' => return Some(index),
                _ => {}
            },
        }
        index += 1;
    }
    None
}

fn is_self_closing(bytes: &[u8], close: usize) -> bool {
    let mut index = close;
    while index > 0 {
        index -= 1;
        match bytes[index] {
            b' ' | b'\t' | b'\r' | b'\n' => continue,
            b'/' => return true,
            _ => return false,
        }
    }
    false
}

fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    let bytes = text.as_bytes();
    while index < bytes.len() {
        if bytes[index] != b'&' {
            let Some(next) = text[index..].chars().next() else {
                break;
            };
            out.push(next);
            index += next.len_utf8();
            continue;
        }
        let Some(end) = text[index..].find(';') else {
            out.push('&');
            index += 1;
            continue;
        };
        let entity = &text[index + 1..index + end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some('\u{00a0}'),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                u32::from_str_radix(&entity[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
            }
            _ if entity.starts_with('#') => {
                entity[1..].parse::<u32>().ok().and_then(char::from_u32)
            }
            _ => None,
        };
        match decoded {
            Some(ch) => {
                out.push(ch);
                index += end + 1;
            }
            None => {
                out.push('&');
                index += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_inline_tag_validator_catches_dropped_and_unbalanced_tags() {
        let src = "<p>She <em>whispered</em><br><strong>softly</strong>.</p>";
        let good = "<p>Ela <em>sussurrou</em><br><strong>suavemente</strong>.</p>";
        assert!(validate_inline_tags(src, good).is_ok());
        assert!(accept_translation(src, good).is_ok());

        // Dropped <em>
        let dropped_em = "<p>Ela sussurrou<br><strong>suavemente</strong>.</p>";
        assert!(matches!(
            validate_inline_tags(src, dropped_em),
            Err(Ao3Error::TranslationMalformed(_))
        ));

        // Unclosed <strong>
        let unclosed = "<p>Ela <em>sussurrou</em><br><strong>suavemente.</p>";
        assert!(matches!(
            validate_inline_tags(src, unclosed),
            Err(Ao3Error::TranslationMalformed(_))
        ));

        // Dropped <br>
        let dropped_br = "<p>Ela <em>sussurrou</em><strong>suavemente</strong>.</p>";
        assert!(matches!(
            validate_inline_tags(src, dropped_br),
            Err(Ao3Error::TranslationMalformed(_))
        ));
    }
}
