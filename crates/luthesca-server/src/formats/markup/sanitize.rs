//! Shared `ammonia` HTML sanitizer for reflowable text chapters (threat T1).

use std::collections::HashSet;
use std::sync::LazyLock;

struct LuthescaUrlPolicy;

impl ammonia::UrlRelativeEvaluate<'_> for LuthescaUrlPolicy {
    fn evaluate<'a>(&self, url: &'a str) -> Option<std::borrow::Cow<'a, str>> {
        let trimmed = url.trim();
        if trimmed.starts_with("__LUTHESCA_RES__/")
            || trimmed.starts_with("/api/v1/works/")
            || trimmed.starts_with('#')
        {
            Some(std::borrow::Cow::Borrowed(trimmed))
        } else {
            None
        }
    }
}

/// Sanitizes an inline `style` attribute with the same declaration rules as
/// publisher stylesheets (so every ordinary typographic property works), minus
/// anything that can load resources or take an element out of flow.
fn filter_inline_style(value: &str) -> Option<String> {
    let safe: Vec<&str> = value
        .split(';')
        .filter(|decl| {
            let lower = decl.to_ascii_lowercase();
            let prop = lower.split(':').next().unwrap_or_default().trim();
            !lower.contains("url(")
                && !lower.contains("image-set(")
                && !lower.contains("@import")
                && prop != "position"
        })
        .collect();
    let cleaned = crate::formats::epub::css::sanitize_declarations(&safe.join(";"), "", false);
    (!cleaned.is_empty()).then_some(cleaned)
}

/// Strict `ammonia` sanitizer shared by every reflowable adapter.
static SANITIZER: LazyLock<ammonia::Builder<'static>> = LazyLock::new(|| {
    let mut builder = ammonia::Builder::default();
    builder
        .add_tags(&[
            "img",
            "svg",
            "image",
            "ruby",
            "rt",
            "rp",
            "rb",
            "rtc",
            "table",
            "thead",
            "tbody",
            "tfoot",
            "tr",
            "th",
            "td",
            "col",
            "colgroup",
            "caption",
            "figure",
            "figcaption",
            "aside",
            "section",
            "hr",
            "sup",
            "sub",
            "s",
            "del",
            "ins",
            "mark",
            "small",
            "abbr",
            "cite",
            "q",
            "dl",
            "dt",
            "dd",
            "center",
        ])
        .add_generic_attributes(&[
            "id",
            "class",
            "dir",
            "lang",
            "data-luthesca-chapter",
            "data-luthesca-fragment",
            "data-luthesca-noteref",
            "style",
            "align",
        ])
        .add_tag_attributes("img", &["src", "alt", "width", "height"])
        .add_tag_attributes("image", &["href", "xlink:href", "width", "height"])
        .add_tag_attributes("svg", &["viewbox", "width", "height", "xmlns"])
        .add_tag_attributes("a", &["href", "title"])
        .link_rel(Some("noopener noreferrer"))
        .url_schemes(HashSet::from(["http", "https"]))
        .url_relative(ammonia::UrlRelative::Custom(Box::new(LuthescaUrlPolicy)))
        .attribute_filter(|element, attribute, value| {
            if attribute == "style" {
                return filter_inline_style(value).map(std::borrow::Cow::Owned);
            }
            if attribute == "align" {
                let v = value.trim().to_ascii_lowercase();
                return matches!(v.as_str(), "left" | "right" | "center" | "justify")
                    .then_some(std::borrow::Cow::Owned(v));
            }
            if element == "img" && attribute == "src" {
                let v = value.trim();
                if v.starts_with("__LUTHESCA_RES__/") || v.starts_with("/api/v1/works/") {
                    return Some(value.into());
                }
                return None;
            }
            Some(value.into())
        });
    builder
});

/// Sanitizes an untrusted HTML fragment for server-side serving (threat T1).
pub(crate) fn sanitize_html(fragment: &str) -> String {
    SANITIZER.clean(fragment).to_string()
}
