//! Shared HTML, numeric extraction, and ammonia sanitization primitives.

use std::collections::HashSet;
use std::sync::LazyLock;

use ammonia::Builder;
use scraper::{ElementRef, Selector};

use crate::error::{Ao3Error, Result};

/// Collapses runs of Unicode whitespace into single ASCII spaces and trims ends.
pub fn collapse_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (idx, part) in text.split_whitespace().enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        out.push_str(part);
    }
    out
}

/// Collects text nodes from an HTML element and collapses whitespace.
pub(crate) fn collapse_text(element: &ElementRef<'_>) -> String {
    let joined = element.text().collect::<Vec<_>>().join(" ");
    collapse_whitespace(&joined)
}

/// Parses a displayed AO3 number (ignoring commas/spaces such as `1,024`).
pub(crate) fn parse_number(text: &str) -> Option<u64> {
    let digits: String = text.chars().filter(char::is_ascii_digit).collect();
    (!digits.is_empty()).then(|| digits.parse().ok()).flatten()
}

/// Extracts the leading ASCII digits immediately following `marker` in `input`.
pub(crate) fn extract_digits_after<'a>(input: &'a str, marker: &str) -> Option<&'a str> {
    let start = input.find(marker)? + marker.len();
    let rest = &input[start..];
    let len = rest.bytes().take_while(u8::is_ascii_digit).count();
    (len > 0).then_some(&rest[..len])
}

/// Parses a CSS selector, surfacing any bug as [`Ao3Error::UpstreamChanged`].
pub(crate) fn parse_selector(selector: &str) -> Result<Selector> {
    Selector::parse(selector)
        .map_err(|_| Ao3Error::UpstreamChanged(format!("parser selector is invalid: {selector}")))
}

/// Cached `ammonia` sanitizer for AO3 `userstuff` HTML (constructed once).
static USERSTUFF_SANITIZER: LazyLock<Builder<'static>> = LazyLock::new(|| {
    let mut builder = Builder::default();
    let schemes: HashSet<&str> = ["http", "https", "mailto"].into_iter().collect();
    builder.url_schemes(schemes);
    builder.url_relative(ammonia::UrlRelative::PassThrough);
    builder.add_generic_attributes(["align", "dir", "lang"]);
    builder
});

/// Sanitizes untrusted AO3 `userstuff` HTML with `ammonia`, allowing safe
/// literary formatting tags and images (http/https/relative `/api/v1/ao3/images/`).
pub fn sanitize_userstuff_html(html: &str) -> String {
    USERSTUFF_SANITIZER.clean(html).to_string()
}

/// Strips all HTML tags into plain text (used for FTS5 indexing).
pub fn strip_html_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => {
                in_tag = true;
                out.push(' ');
            }
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    collapse_whitespace(&out)
}
