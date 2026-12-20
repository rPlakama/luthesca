//! Search query parser supporting `@tag` (include) and `!@tag` (exclude).
//!
//! Multiple `@tag` tokens are combined with `AND`; `!@tag` tokens exclude
//! matching items. Spaced tags use quotes (`@"Slice of Life"`,
//! `!@"Dark Fantasy"`). Mid-word `@` (such as email addresses) stays in the
//! free-text portion.

use std::collections::HashSet;

/// Split representation of a user search query.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedSearchQuery {
    /// Required tags (AND semantics), deduplicated by [`normalize_tag_key`].
    pub include_tags: Vec<String>,
    /// Excluded tags, deduplicated by [`normalize_tag_key`].
    pub exclude_tags: Vec<String>,
    /// Remaining free-text query with tag tokens removed.
    pub text: String,
}

impl ParsedSearchQuery {
    /// Returns `true` when at least one include or exclude tag is present.
    #[must_use]
    pub fn has_tags(&self) -> bool {
        !self.include_tags.is_empty() || !self.exclude_tags.is_empty()
    }
}

/// Normalizes a tag for case-, hyphen-, underscore-, and whitespace-insensitive
/// comparison.
#[must_use]
pub fn normalize_tag_key(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = true;
    for ch in raw.chars() {
        if ch.is_whitespace() || matches!(ch, '_' | '-') {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            for lower in ch.to_lowercase() {
                out.push(lower);
            }
            prev_space = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Parses `@tag` / `!@tag` tokens (including quoted multi-word tags) out of
/// `raw`, returning the separated tag filters and remaining free text.
#[must_use]
pub fn parse_search_query(raw: &str) -> ParsedSearchQuery {
    let mut include_tags = Vec::new();
    let mut exclude_tags = Vec::new();
    let mut seen_include = HashSet::new();
    let mut seen_exclude = HashSet::new();
    let mut text = String::with_capacity(raw.len());

    let bytes = raw.as_bytes();
    let mut idx = 0;
    let mut at_boundary = true;
    let mut prev_text_space = true;

    while idx < bytes.len() {
        let Some(rest) = raw.get(idx..) else {
            break;
        };
        if at_boundary && (rest.starts_with("!@") || rest.starts_with('@')) {
            let excluded = rest.starts_with("!@");
            let prefix_len = if excluded { 2 } else { 1 };
            let after_prefix = rest.get(prefix_len..).unwrap_or("");
            let (tag_raw, consumed) = read_tag_token(after_prefix);
            let normalized = normalize_tag_key(tag_raw);
            if !normalized.is_empty() {
                let target_set = if excluded {
                    &mut seen_exclude
                } else {
                    &mut seen_include
                };
                if target_set.insert(normalized) {
                    let target_vec = if excluded {
                        &mut exclude_tags
                    } else {
                        &mut include_tags
                    };
                    target_vec.push(tag_raw.trim().to_owned());
                }
            }
            idx += prefix_len + consumed;
            at_boundary = false;
            continue;
        }

        let Some(ch) = rest.chars().next() else {
            break;
        };
        if ch.is_whitespace() {
            at_boundary = true;
            if !prev_text_space {
                text.push(' ');
                prev_text_space = true;
            }
        } else {
            at_boundary = false;
            text.push(ch);
            prev_text_space = false;
        }
        idx += ch.len_utf8();
    }

    if text.ends_with(' ') {
        text.pop();
    }

    ParsedSearchQuery {
        include_tags,
        exclude_tags,
        text,
    }
}

/// Reads a single quoted or unquoted tag token from the slice immediately
/// following `@` or `!@`. Returns `(tag_slice, bytes_consumed)`.
fn read_tag_token(after_prefix: &str) -> (&str, usize) {
    let Some(first) = after_prefix.chars().next() else {
        return ("", 0);
    };
    if matches!(first, '"' | '\'') {
        let quote_len = first.len_utf8();
        let inner = after_prefix.get(quote_len..).unwrap_or("");
        for (offset, ch) in inner.char_indices() {
            if ch == first {
                let tag = inner.get(..offset).unwrap_or("");
                return (tag, quote_len + offset + ch.len_utf8());
            }
        }
        // Unclosed quote runs to the end of the query.
        return (inner, after_prefix.len());
    }

    let mut end = after_prefix.len();
    for (offset, ch) in after_prefix.char_indices() {
        if ch.is_whitespace() {
            end = offset;
            break;
        }
    }
    let tag = after_prefix.get(..end).unwrap_or("");
    (tag, end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_single_and_multiple_include_tags() {
        let parsed = parse_search_query("@War @Fantasy");
        assert_eq!(parsed.include_tags, vec!["War", "Fantasy"]);
        assert!(parsed.exclude_tags.is_empty());
        assert_eq!(parsed.text, "");
    }

    #[test]
    fn parses_exclude_and_quoted_spaced_tags() {
        let parsed = parse_search_query(r#"@"Slice of Life" !@"Dark Fantasy" bugle call !@Horror"#);
        assert_eq!(parsed.include_tags, vec!["Slice of Life"]);
        assert_eq!(parsed.exclude_tags, vec!["Dark Fantasy", "Horror"]);
        assert_eq!(parsed.text, "bugle call");
    }

    #[test]
    fn ignores_mid_word_at_and_deduplicates_normalized_tags() {
        let parsed = parse_search_query("alice@example.com @Slice_of_Life @\"slice-of-life\" @ !@");
        assert_eq!(parsed.include_tags, vec!["Slice_of_Life"]);
        assert!(parsed.exclude_tags.is_empty());
        assert_eq!(parsed.text, "alice@example.com");
    }

    #[test]
    fn handles_unclosed_quote_without_panicking() {
        let parsed = parse_search_query(r#"@"Slice of Life"#);
        assert_eq!(parsed.include_tags, vec!["Slice of Life"]);
        assert_eq!(parsed.text, "");
    }

    #[test]
    fn normalizes_separators_and_case() {
        assert_eq!(normalize_tag_key("Slice_of-Life  "), "slice of life");
        assert_eq!(normalize_tag_key("  WAR "), "war");
    }
}
