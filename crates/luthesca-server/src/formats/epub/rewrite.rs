//! Pre-sanitization EPUB DOM attribute rewriter (T3.2).
//!
//! Rewrites relative `<img src>`, `<svg><image href/xlink:href>`, cross-chapter
//! `<a href>`, same-chapter `#fragment` links, and EPUB3 `noteref` footnotes
//! before `ammonia` sanitization.

use std::collections::HashMap;

use super::css::RES_PLACEHOLDER;
use super::zip::{parent_dir, resolve_path};

/// Rewrites relative image/link URLs and footnote markers in `source`.
#[must_use]
pub(crate) fn rewrite_epub_html(
    source: &str,
    chapter_href: &str,
    spine_map: &HashMap<String, u32>,
) -> String {
    let base_dir = parent_dir(chapter_href);
    let bytes = source.as_bytes();
    let mut out = String::with_capacity(source.len() + 64);
    let mut pos = 0usize;

    while let Some(rel) = bytes[pos..].iter().position(|b| *b == b'<') {
        let start = pos + rel;
        out.push_str(&source[pos..start]);
        let Some(end_rel) = find_tag_end(&bytes[start..]) else {
            out.push_str(&source[start..]);
            pos = bytes.len();
            break;
        };
        let end = start + end_rel;
        let tag = &source[start..=end];
        if let Some(rewritten) = rewrite_tag(tag, &base_dir, spine_map) {
            out.push_str(&rewritten);
        } else {
            out.push_str(tag);
        }
        pos = end + 1;
    }
    if pos < source.len() {
        out.push_str(&source[pos..]);
    }
    out
}

fn find_tag_end(slice: &[u8]) -> Option<usize> {
    let mut quote: Option<u8> = None;
    for (i, &b) in slice.iter().enumerate().skip(1) {
        match quote {
            Some(q) => {
                if b == q {
                    quote = None;
                }
            }
            None => {
                if b == b'"' || b == b'\'' {
                    quote = Some(b);
                } else if b == b'>' {
                    return Some(i);
                }
            }
        }
    }
    None
}

fn rewrite_tag(tag: &str, base_dir: &str, spine_map: &HashMap<String, u32>) -> Option<String> {
    let inner = tag.strip_prefix('<')?.strip_suffix('>')?;
    let trimmed = inner.trim_start();
    if trimmed.starts_with('/') || trimmed.starts_with('!') || trimmed.starts_with('?') {
        return None;
    }
    let name_end = trimmed
        .find(|c: char| c.is_ascii_whitespace() || c == '/')
        .unwrap_or(trimmed.len());
    let name = &trimmed[..name_end];
    let lower_name = name.to_ascii_lowercase();
    if !matches!(lower_name.as_str(), "img" | "image" | "a") {
        return None;
    }
    let self_closing = trimmed.trim_end().ends_with('/');
    let rest_raw = &trimmed[name_end..];
    let rest = if self_closing {
        rest_raw.trim_end().strip_suffix('/').unwrap_or(rest_raw)
    } else {
        rest_raw
    };
    let mut attrs = parse_attrs(rest);
    let mut changed = false;

    match lower_name.as_str() {
        "img" => {
            for (k, v) in &mut attrs {
                if k.eq_ignore_ascii_case("src")
                    && let Some(rewritten) = rewrite_resource_url(v, base_dir)
                {
                    *v = rewritten;
                    changed = true;
                }
            }
        }
        "image" => {
            for (k, v) in &mut attrs {
                if (k.eq_ignore_ascii_case("href") || k.eq_ignore_ascii_case("xlink:href"))
                    && let Some(rewritten) = rewrite_resource_url(v, base_dir)
                {
                    *k = "href".to_owned();
                    *v = rewritten;
                    changed = true;
                }
            }
        }
        "a" => {
            let is_noteref = attrs.iter().any(|(k, v)| {
                (k.eq_ignore_ascii_case("epub:type") || k.eq_ignore_ascii_case("role"))
                    && v.to_ascii_lowercase().contains("noteref")
            });
            let mut extra: Vec<(String, String)> = Vec::new();
            for (k, v) in &mut attrs {
                if !k.eq_ignore_ascii_case("href") {
                    continue;
                }
                let href = v.trim();
                if href.is_empty()
                    || href.starts_with("http://")
                    || href.starts_with("https://")
                    || href.starts_with("mailto:")
                    || href.starts_with("javascript:")
                {
                    continue;
                }
                let (file_part, frag_part) = match href.split_once('#') {
                    Some((f, frag)) => (f, Some(frag)),
                    None => (href, None),
                };
                if file_part.is_empty() {
                    if let Some(frag) = frag_part
                        && !frag.is_empty()
                    {
                        extra.push(("data-luthesca-fragment".to_owned(), frag.to_owned()));
                        if is_noteref || frag.starts_with("fn") || frag.starts_with("note") {
                            extra.push(("data-luthesca-noteref".to_owned(), frag.to_owned()));
                        }
                        changed = true;
                    }
                } else if let Ok(resolved) = resolve_path(base_dir, file_part)
                    && let Some(&chapter_idx) = spine_map.get(&resolved)
                {
                    let frag = frag_part.map(str::to_owned).unwrap_or_default();
                    *v = if frag.is_empty() {
                        "#".to_owned()
                    } else {
                        format!("#{frag}")
                    };
                    extra.push(("data-luthesca-chapter".to_owned(), chapter_idx.to_string()));
                    if !frag.is_empty() {
                        extra.push(("data-luthesca-fragment".to_owned(), frag.clone()));
                        if is_noteref {
                            extra.push(("data-luthesca-noteref".to_owned(), frag));
                        }
                    }
                    changed = true;
                }
            }
            attrs.extend(extra);
        }
        _ => {}
    }

    if !changed {
        return None;
    }
    let mut rebuilt = String::with_capacity(tag.len() + 48);
    rebuilt.push('<');
    rebuilt.push_str(name);
    for (k, v) in attrs {
        rebuilt.push(' ');
        rebuilt.push_str(&k);
        rebuilt.push_str("=\"");
        rebuilt.push_str(&escape_attr(&v));
        rebuilt.push('"');
    }
    if self_closing {
        rebuilt.push_str(" /");
    }
    rebuilt.push('>');
    Some(rebuilt)
}

fn rewrite_resource_url(raw: &str, base_dir: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("javascript:")
        || lower.starts_with("data:")
        || trimmed.starts_with(RES_PLACEHOLDER)
    {
        return None;
    }
    let clean = trimmed.split('#').next().unwrap_or(trimmed);
    let resolved = resolve_path(base_dir, clean).ok()?;
    Some(format!("{RES_PLACEHOLDER}{resolved}"))
}

fn parse_attrs(mut rest: &str) -> Vec<(String, String)> {
    let mut attrs = Vec::new();
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            break;
        }
        let name_end = rest
            .find(|c: char| c.is_ascii_whitespace() || c == '=')
            .unwrap_or(rest.len());
        let name = rest[..name_end].to_owned();
        rest = rest[name_end..].trim_start();
        if let Some(after_eq) = rest.strip_prefix('=') {
            let after_eq = after_eq.trim_start();
            let (val, next) = if let Some(after_q) = after_eq.strip_prefix('"') {
                let end = after_q.find('"').unwrap_or(after_q.len());
                (&after_q[..end], &after_q[(end + 1).min(after_q.len())..])
            } else if let Some(after_q) = after_eq.strip_prefix('\'') {
                let end = after_q.find('\'').unwrap_or(after_q.len());
                (&after_q[..end], &after_q[(end + 1).min(after_q.len())..])
            } else {
                let end = after_eq
                    .find(|c: char| c.is_ascii_whitespace())
                    .unwrap_or(after_eq.len());
                (&after_eq[..end], &after_eq[end..])
            };
            attrs.push((name, val.to_owned()));
            rest = next;
        } else {
            attrs.push((name, String::new()));
        }
    }
    attrs
}

fn escape_attr(val: &str) -> String {
    val.replace('&', "&amp;").replace('"', "&quot;")
}
