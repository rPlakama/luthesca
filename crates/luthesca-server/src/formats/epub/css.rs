//! Pure-Rust EPUB CSS sanitizer & scoper (T3.3).
//!
//! Collects `<style>` tags and local `<link rel="stylesheet">` entries, resolves
//! `@import` up to depth 4, rewrites `url(...)` to `__LUTHESCA_RES__/{resolved}`,
//! strips hazardous declarations (`position: fixed|sticky`, `z-index`, `cursor`,
//! root `overflow: hidden` / `vw`/`vh`), and scopes selectors under `.novel-prose`.

use std::collections::HashSet;

use super::zip::{Archive, ReadBudget, parent_dir, resolve_path};
use crate::formats::markup::{MAX_TEXT_BYTES, decode_text};

const MAX_IMPORT_DEPTH: usize = 4;

/// Placeholder prefix substituted with `/api/v1/works/{work_id}/resources/` at serve time.
pub(crate) const RES_PLACEHOLDER: &str = "__LUTHESCA_RES__/";

/// Extracts, resolves, sanitizes, and scopes all CSS for one EPUB chapter.
pub(crate) fn collect_chapter_css(
    zip: &mut Archive,
    budget: &mut ReadBudget,
    chapter_href: &str,
    raw_html: &str,
    allowed_css_hrefs: &HashSet<String>,
) -> String {
    let mut combined = String::new();
    let doc = crate::formats::markup::parse_html_document(raw_html);
    if let Ok(link_sel) = scraper::Selector::parse("link[rel~=\"stylesheet\"][href]") {
        let base = parent_dir(chapter_href);
        for el in doc.select(&link_sel) {
            if let Some(raw_href) = el.value().attr("href")
                && let Ok(resolved) = resolve_path(&base, raw_href)
                && allowed_css_hrefs.contains(&resolved)
                && let Ok(Some(bytes)) = budget.try_read_entry(zip, &resolved, MAX_TEXT_BYTES)
            {
                let css = decode_text(&bytes);
                let mut visited = HashSet::new();
                visited.insert(resolved.clone());
                let resolved_css = resolve_imports(
                    zip,
                    budget,
                    &resolved,
                    &css,
                    allowed_css_hrefs,
                    &mut visited,
                    0,
                );
                combined.push_str(&resolved_css);
                combined.push('\n');
            }
        }
    }
    if let Ok(style_sel) = scraper::Selector::parse("style") {
        for el in doc.select(&style_sel) {
            let inline: String = el.text().collect();
            if !inline.trim().is_empty() {
                let mut visited = HashSet::new();
                let resolved_css = resolve_imports(
                    zip,
                    budget,
                    chapter_href,
                    &inline,
                    allowed_css_hrefs,
                    &mut visited,
                    0,
                );
                combined.push_str(&resolved_css);
                combined.push('\n');
            }
        }
    }
    if combined.trim().is_empty() {
        return String::new();
    }
    sanitize_and_scope_css(&combined, chapter_href)
}

fn resolve_imports(
    zip: &mut Archive,
    budget: &mut ReadBudget,
    base_href: &str,
    css: &str,
    allowed_css_hrefs: &HashSet<String>,
    visited: &mut HashSet<String>,
    depth: usize,
) -> String {
    if depth >= MAX_IMPORT_DEPTH {
        return strip_import_lines(css);
    }
    let base = parent_dir(base_href);
    let mut out = String::with_capacity(css.len());
    for line in css.lines() {
        let trimmed = line.trim();
        if trimmed.to_ascii_lowercase().starts_with("@import") {
            if let Some(target) = extract_import_href(trimmed)
                && let Ok(resolved) = resolve_path(&base, &target)
                && allowed_css_hrefs.contains(&resolved)
                && visited.insert(resolved.clone())
                && let Ok(Some(bytes)) = budget.try_read_entry(zip, &resolved, MAX_TEXT_BYTES)
            {
                let imported = decode_text(&bytes);
                out.push_str(&resolve_imports(
                    zip,
                    budget,
                    &resolved,
                    &imported,
                    allowed_css_hrefs,
                    visited,
                    depth + 1,
                ));
                out.push('\n');
            }
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn strip_import_lines(css: &str) -> String {
    css.lines()
        .filter(|line| !line.trim().to_ascii_lowercase().starts_with("@import"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn extract_import_href(line: &str) -> Option<String> {
    let rest = line.trim()[7..].trim();
    let inner = if let Some(after_url) = rest.strip_prefix("url(") {
        after_url.split(')').next().unwrap_or_default().trim()
    } else {
        rest.split(';').next().unwrap_or_default().trim()
    };
    let unquoted = inner.trim_matches(|c| c == '"' || c == '\'').trim();
    if unquoted.is_empty() {
        None
    } else {
        Some(unquoted.to_owned())
    }
}

/// Sanitizes CSS rules, rewrites `url(...)` to `__LUTHESCA_RES__/`, and scopes selectors under `.novel-prose`.
#[must_use]
pub(crate) fn sanitize_and_scope_css(css: &str, base_href: &str) -> String {
    let without_comments = strip_css_comments(css);
    let base_dir = parent_dir(base_href);
    let mut out = String::with_capacity(without_comments.len());
    let mut rest = without_comments.as_str();

    while let Some(open) = rest.find('{') {
        let header = rest[..open].trim();
        let after_open = &rest[open + 1..];
        let Some(close) = find_matching_brace(after_open) else {
            break;
        };
        let body = &after_open[..close];
        rest = &after_open[close + 1..];

        if header.is_empty() {
            continue;
        }
        let header_lower = header.to_ascii_lowercase();
        if header_lower.starts_with("@font-face") {
            let cleaned = sanitize_declarations(body, &base_dir, false);
            if !cleaned.is_empty() {
                out.push_str("@font-face{");
                out.push_str(&cleaned);
                out.push('}');
            }
        } else if header_lower.starts_with("@media") || header_lower.starts_with("@supports") {
            let inner = sanitize_and_scope_css(body, base_href);
            if !inner.is_empty() {
                out.push_str(header);
                out.push('{');
                out.push_str(&inner);
                out.push('}');
            }
        } else if header_lower.starts_with('@') {
            // Skip @page, @namespace, @charset, etc.
            continue;
        } else {
            let is_root = is_root_selector(header);
            let cleaned = sanitize_declarations(body, &base_dir, is_root);
            if cleaned.is_empty() {
                continue;
            }
            let scoped = scope_selectors(header);
            if !scoped.is_empty() {
                out.push_str(&scoped);
                out.push('{');
                out.push_str(&cleaned);
                out.push('}');
            }
        }
    }
    out
}

fn find_matching_brace(s: &str) -> Option<usize> {
    let mut depth = 1usize;
    for (idx, ch) in s.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(idx);
                }
            }
            _ => {}
        }
    }
    None
}

fn strip_css_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        if let Some(end) = after.find("*/") {
            rest = &after[end + 2..];
        } else {
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out
}

fn is_root_selector(header: &str) -> bool {
    header.split(',').any(|sel| {
        let s = sel.trim().to_ascii_lowercase();
        s == "html" || s == "body" || s == ":root"
    })
}

fn scope_selectors(header: &str) -> String {
    let mut scoped = Vec::new();
    for part in header.split(',') {
        let sel = part.trim();
        if sel.is_empty() {
            continue;
        }
        let lower = sel.to_ascii_lowercase();
        if lower == "html" || lower == "body" || lower == ":root" {
            scoped.push(".novel-prose".to_owned());
        } else if let Some(rest) = lower
            .strip_prefix("body ")
            .or_else(|| lower.strip_prefix("html "))
        {
            let offset = sel.len() - rest.len();
            scoped.push(format!(".novel-prose {}", &sel[offset..]));
        } else {
            scoped.push(format!(".novel-prose {sel}"));
        }
    }
    scoped.join(",")
}

pub(crate) fn sanitize_declarations(body: &str, base_dir: &str, is_root: bool) -> String {
    let mut out = String::new();
    for decl in body.split(';') {
        let trimmed = decl.trim();
        let Some((prop_raw, val_raw)) = trimmed.split_once(':') else {
            continue;
        };
        let prop = prop_raw.trim().to_ascii_lowercase();
        let val = val_raw.trim();
        if prop.is_empty() || val.is_empty() {
            continue;
        }
        let val_lower = val.to_ascii_lowercase();
        if val_lower.contains("expression(") || val_lower.contains("javascript:") {
            continue;
        }
        if prop == "position" && (val_lower.contains("fixed") || val_lower.contains("sticky")) {
            continue;
        }
        if matches!(
            prop.as_str(),
            "z-index" | "cursor" | "behavior" | "-moz-binding"
        ) {
            continue;
        }
        if is_root
            && ((prop == "overflow" && val_lower.contains("hidden"))
                || ((prop == "width" || prop == "height")
                    && (val_lower.contains("vw") || val_lower.contains("vh"))))
        {
            continue;
        }
        let rewritten_val = rewrite_css_urls(val, base_dir);
        if rewritten_val.is_empty() {
            continue;
        }
        out.push_str(&prop);
        out.push(':');
        out.push_str(&rewritten_val);
        out.push(';');
    }
    out
}

fn rewrite_css_urls(val: &str, base_dir: &str) -> String {
    let lower = val.to_ascii_lowercase();
    if !lower.contains("url(") {
        return val.to_owned();
    }
    let mut out = String::with_capacity(val.len());
    let mut rest = val;
    while let Some(pos) = rest.to_ascii_lowercase().find("url(") {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 4..];
        let Some(end) = after.find(')') else {
            return String::new();
        };
        let raw_url = after[..end]
            .trim()
            .trim_matches(|c| c == '"' || c == '\'')
            .trim();
        rest = &after[end + 1..];

        let raw_lower = raw_url.to_ascii_lowercase();
        if raw_lower.starts_with("http://")
            || raw_lower.starts_with("https://")
            || raw_lower.starts_with("javascript:")
            || raw_lower.starts_with("data:")
        {
            return String::new();
        }
        if let Ok(resolved) = resolve_path(base_dir, raw_url) {
            out.push_str("url(\"");
            out.push_str(RES_PLACEHOLDER);
            out.push_str(&resolved);
            out.push_str("\")");
        } else {
            return String::new();
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scopes_selectors_strips_hazards_and_rewrites_urls() {
        let raw = r#"
            body { font-family: "CustomFont"; overflow: hidden; width: 100vw; }
            p.center, h2 { text-align: center; position: fixed; z-index: 999; }
            @font-face { font-family: "CustomFont"; src: url("../Fonts/font.woff2"); }
            .evil { background-image: url("https://evil.com/x.png"); }
        "#;
        let scoped = sanitize_and_scope_css(raw, "OEBPS/Text/ch1.xhtml");
        assert!(scoped.contains(".novel-prose{font-family:\"CustomFont\";}"));
        assert!(scoped.contains(".novel-prose p.center,.novel-prose h2{text-align:center;}"));
        assert!(!scoped.contains("position:fixed"));
        assert!(!scoped.contains("z-index"));
        assert!(!scoped.contains("overflow:hidden"));
        assert!(!scoped.contains("100vw"));
        assert!(scoped.contains("url(\"__LUTHESCA_RES__/OEBPS/Fonts/font.woff2\")"));
        assert!(!scoped.contains("evil.com"));
    }
}
