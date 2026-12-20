//! Sub-millisecond in-chapter `/` search with Unicode-aware highlighting.
//!
//! Matching is **per top-level block** (paragraph/heading), case-insensitive
//! through simple Unicode lowercase folding (`İ` → `i` + combining dot, `ß`
//! stays `ß` — the same folding JavaScript's `String.prototype.toLowerCase`
//! uses). Hits are returned in document order with both a Unicode scalar index
//! (what the DOM range walker needs) and UTF-8 byte offsets (what the anchor /
//! progress pipeline needs), plus the chapter `pct` for fallback restoration.
//!
//! Results are non-overlapping and capped by `limit`; a phrase that spans two
//! blocks is intentionally not matched because paragraphs are the addressable
//! unit for highlighting and anchors.

use super::tokenizer::{Block, ChapterBlocks};

/// Default maximum number of in-chapter hits returned to the UI (`[i/N]`).
pub const DEFAULT_SEARCH_LIMIT: usize = 1000;

/// One highlighted match inside a chapter.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SearchHit {
    /// Top-level block the match lives in.
    pub block_idx: u32,
    /// Unicode scalar index of the first matched character inside the block.
    pub char_start: u32,
    /// Unicode scalar index just past the match inside the block.
    pub char_end: u32,
    /// Intra-block UTF-8 byte offset of the match start.
    pub byte_start: u32,
    /// Intra-block UTF-8 byte offset just past the match.
    pub byte_end: u32,
    /// Chapter character fraction of the match start.
    pub pct: f64,
}

/// Ordered, truncated search result set.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchOutcome {
    /// Normalized query that produced the hits (`trimmed`, original casing).
    pub query: String,
    /// Matches in document order.
    pub hits: Vec<SearchHit>,
    /// `true` when the scan stopped at `limit` before the end of the chapter.
    pub truncated: bool,
}

impl SearchOutcome {
    /// Number of hits (`[i/N]` denominator).
    #[must_use]
    pub fn len(&self) -> usize {
        self.hits.len()
    }

    /// `true` when nothing matched.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.hits.is_empty()
    }
}

/// Scans a chapter for `query`, returning at most `limit` hits.
#[must_use]
pub fn search(chapter: &ChapterBlocks, query: &str, limit: usize) -> SearchOutcome {
    let normalized = query.trim();
    if normalized.is_empty() {
        return SearchOutcome {
            query: String::new(),
            hits: Vec::new(),
            truncated: false,
        };
    }
    let needle: String = normalized.chars().flat_map(char::to_lowercase).collect();
    let limit = if limit == 0 {
        DEFAULT_SEARCH_LIMIT
    } else {
        limit
    };
    let mut hits = Vec::new();
    for block in &chapter.blocks {
        if hits.len() >= limit {
            return SearchOutcome {
                query: normalized.to_owned(),
                hits,
                truncated: true,
            };
        }
        scan_block(block, chapter, needle.as_str(), limit, &mut hits);
    }
    SearchOutcome {
        query: normalized.to_owned(),
        hits,
        truncated: false,
    }
}

fn scan_block(
    block: &Block,
    chapter: &ChapterBlocks,
    needle: &str,
    limit: usize,
    hits: &mut Vec<SearchHit>,
) {
    if block.text.is_empty() || needle.is_empty() {
        return;
    }
    let folded = fold_block(&block.text);
    let haystack = folded.text.as_str();
    let mut from = 0usize;
    while hits.len() < limit {
        let Some(relative) = haystack.get(from..).and_then(|tail| tail.find(needle)) else {
            return;
        };
        let start = from + relative;
        let end = start + needle.len();
        if let (Some(first), Some(last)) = (folded.mapping.get(start), folded.mapping.get(end - 1))
        {
            let byte_end = last.1 + char_width(&block.text, last.1);
            let char_end = last.0 + 1;
            hits.push(SearchHit {
                block_idx: block.block_idx,
                char_start: first.0,
                char_end,
                byte_start: first.1,
                byte_end,
                pct: block.pct_at_char(first.0, chapter),
            });
            from = end;
        } else {
            return;
        }
    }
}

/// Folded block text plus a per-folded-byte map back into the original text.
struct Folded {
    text: String,
    /// For every folded byte: `(Unicode scalar index, original byte offset)`.
    mapping: Vec<(u32, u32)>,
}

fn fold_block(text: &str) -> Folded {
    let mut folded = String::with_capacity(text.len());
    let mut mapping = Vec::with_capacity(text.len());
    let mut char_index = 0u32;
    for (byte_offset, ch) in text.char_indices() {
        let byte_offset = u32::try_from(byte_offset).unwrap_or(u32::MAX);
        for lowered in ch.to_lowercase() {
            folded.push(lowered);
        }
        for _ in 0..folded.len() - mapping.len() {
            mapping.push((char_index, byte_offset));
        }
        char_index = char_index.saturating_add(1);
    }
    Folded {
        text: folded,
        mapping,
    }
}

fn char_width(text: &str, byte_offset: u32) -> u32 {
    usize::try_from(byte_offset)
        .ok()
        .and_then(|offset| text.get(offset..))
        .and_then(|tail| tail.chars().next())
        .map_or(1, |ch| u32::try_from(ch.len_utf8()).unwrap_or(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::novel::tokenizer::tokenize;

    #[test]
    fn hits_are_ordered_case_insensitive_and_non_overlapping() {
        let chapter = tokenize(
            1,
            "<h1>The Lantern Sea</h1><p>a lantern in the dark</p><p>LAND LANTERN</p><p>unrelated</p>",
        );
        let outcome = search(&chapter, "lantern", DEFAULT_SEARCH_LIMIT);
        let blocks: Vec<u32> = outcome.hits.iter().map(|hit| hit.block_idx).collect();
        assert_eq!(blocks, [0, 1, 2]);
        assert!(!outcome.truncated);
        // Lower-cased query matches upper-case prose too.
        let upper = search(&chapter, "LANTERN", DEFAULT_SEARCH_LIMIT);
        assert_eq!(upper.hits, outcome.hits);
        // Non-overlapping scan: "aaa" holds one "aa" match, not two.
        let repeated = tokenize(2, "<p>aaa</p>");
        let hits = search(&repeated, "aa", DEFAULT_SEARCH_LIMIT);
        assert_eq!(hits.len(), 1);
        assert_eq!((hits.hits[0].char_start, hits.hits[0].char_end), (0, 2));
        // Empty query, whitespace and no-match are all empty results.
        for query in ["", "   ", "zzz"] {
            assert!(search(&chapter, query, DEFAULT_SEARCH_LIMIT).is_empty());
        }
    }

    #[test]
    fn unicode_offsets_are_scalar_and_utf8_exact() {
        let chapter = tokenize(
            1,
            "<p>Café éclair</p><p>ΑΘΗΝΑ ΟΔΟΣ</p><p>こんにちは世界</p>",
        );
        // Accents: "é" is 2 UTF-8 bytes, so byte != char offsets after it.
        let cafe = search(&chapter, "ÉCLAIR", DEFAULT_SEARCH_LIMIT);
        assert_eq!(cafe.len(), 1);
        let hit = cafe.hits[0];
        assert_eq!(hit.block_idx, 0);
        assert_eq!(hit.char_start, 5);
        assert_eq!(hit.byte_start, 6);
        assert_eq!(hit.byte_end, 13);
        assert!(
            chapter.blocks[0]
                .text
                .is_char_boundary(hit.byte_start as usize)
        );
        // Greek case folding (upper -> lower query and prose).
        let greek = search(&chapter, "αθηνα", DEFAULT_SEARCH_LIMIT);
        assert_eq!(greek.len(), 1);
        assert_eq!(greek.hits[0].block_idx, 1);
        let greek_upper = search(&chapter, "ΟΔΟΣ", DEFAULT_SEARCH_LIMIT);
        assert_eq!(greek_upper.len(), 1);
        assert_eq!(greek_upper.hits[0].block_idx, 1);
        // CJK: every glyph is 3 bytes.
        let cjk = search(&chapter, "にちは", DEFAULT_SEARCH_LIMIT);
        assert_eq!(cjk.len(), 1);
        assert_eq!(cjk.hits[0].char_start, 2);
        assert_eq!(cjk.hits[0].byte_start, 6);
        assert_eq!(cjk.hits[0].byte_end, 15);
        // Astral character (4 bytes) keeps both offsets consistent.
        let astral = tokenize(2, "<p>a🌟b</p>");
        let star = search(&astral, "🌟", DEFAULT_SEARCH_LIMIT);
        assert_eq!(star.len(), 1);
        assert_eq!(star.hits[0].char_start, 1);
        assert_eq!(star.hits[0].byte_start, 1);
        assert_eq!(star.hits[0].byte_end, 5);
        // Simple folding is not diacritic folding: "cafe" does not match "café".
        assert!(search(&chapter, "cafe", DEFAULT_SEARCH_LIMIT).is_empty());
    }

    #[test]
    fn limit_truncates_in_document_order() {
        let chapter = tokenize(1, "<p>one two one two one two</p><p>one</p>");
        let limited = search(&chapter, "one", 2);
        assert_eq!(limited.len(), 2);
        assert!(limited.truncated);
        assert_eq!(limited.hits[0].char_start, 0);
        assert_eq!(limited.hits[1].char_start, 8);
        let all = search(&chapter, "one", DEFAULT_SEARCH_LIMIT);
        assert_eq!(all.len(), 4);
        assert!(!all.truncated);
        // pct increases monotonically with the match offset.
        assert!(all.hits.windows(2).all(|pair| pair[0].pct <= pair[1].pct));
    }
}
