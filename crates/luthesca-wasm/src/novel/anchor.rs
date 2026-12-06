//! Content-anchored reading progress (`ao3instance` parity, §A.1.3).
//!
//! The persisted anchor is `(chapter_idx, block_idx, char_offset, pct)`:
//!
//! * `block_idx` — 0-based index of a top-level block from [`super::tokenizer`];
//! * `char_offset` — **intra-block** UTF-8 byte offset into that block's plain
//!   text (`migrations_library/0001_init.sql`: "Novel/EPUB intra-block offset");
//! * `pct` — chapter-level character fraction (`0.0..=1.0`) used as the coarse
//!   fallback when the chapter content was re-rendered and block indices moved.
//!
//! Pixels are never persisted: font size, viewport width and sanitizer version
//! all change the layout, but the tokenizer output is deterministic for the
//! same sanitized HTML. [`resolve_anchor`] reconnects a saved anchor to the
//! current token stream, reporting whether it matched exactly or had to clamp.

use super::tokenizer::{Block, ChapterBlocks};

/// Tolerance (in chapter-character fraction) for accepting `pct` as consistent
/// with `block_idx`. Rounding to a couple of decimal places in the wire format
/// must not trigger the content-changed fallback.
pub const PCT_TOLERANCE: f64 = 0.02;

/// Content-anchored reading position persisted per `(account_id, work_id)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Anchor {
    /// 0-based top-level block index.
    pub block_idx: u32,
    /// Intra-block UTF-8 byte offset (the DB `char_offset` column).
    pub char_offset: u32,
    /// Chapter-level character fraction (`0.0..=1.0`).
    pub pct: f64,
}

impl Anchor {
    /// Builds a sanitized anchor (`NaN`/out-of-range `pct` is clamped).
    #[must_use]
    pub fn new(block_idx: u32, char_offset: u32, pct: f64) -> Self {
        Self {
            block_idx,
            char_offset,
            pct: sanitize_pct(pct),
        }
    }

    /// The beginning of a chapter.
    #[must_use]
    pub fn chapter_start() -> Self {
        Self::new(0, 0, 0.0)
    }
}

impl Default for Anchor {
    fn default() -> Self {
        Self::chapter_start()
    }
}

/// Why [`resolve_anchor`] had to move an anchor from its saved block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnchorClamp {
    /// The anchor matched the current token stream (possibly with its
    /// intra-block offset clamped into the block's byte range).
    Aligned,
    /// `block_idx` is past the end of the current chapter: resolved by `pct`.
    BlockMissing,
    /// The block exists but `pct` says it is a different one: the chapter HTML
    /// changed underneath the saved anchor; resolved by `pct`.
    ContentChanged,
    /// The chapter has no blocks at all (empty sanitized fragment).
    EmptyChapter,
}

/// Anchor resolved against the current token stream and geometry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedAnchor {
    /// Block the reading position now points at.
    pub block_idx: u32,
    /// Intra-block UTF-8 byte offset, clamped into the block's text.
    pub char_offset: u32,
    /// `char_offset` divided by the block's text byte length (`0.0..=1.0`).
    pub within_block: f64,
    /// Chapter-level character fraction of the resolved position.
    pub pct: f64,
    /// `true` when the saved block matched and the offset needed no clamp.
    pub exact: bool,
    /// Why the anchor moved, if it did.
    pub clamp: AnchorClamp,
}

impl ResolvedAnchor {
    /// Resolves to the beginning of the chapter (also the empty-chapter case).
    #[must_use]
    fn chapter_start(clamp: AnchorClamp) -> Self {
        Self {
            block_idx: 0,
            char_offset: 0,
            within_block: 0.0,
            pct: 0.0,
            exact: false,
            clamp,
        }
    }

    /// `true` when the resolver had to fall back to `pct` / clamp.
    #[must_use]
    pub fn was_clamped(&self) -> bool {
        self.clamp != AnchorClamp::Aligned
    }
}

/// Builds the anchor for a position inside `block_idx`.
///
/// `char_offset` is clamped into the block's UTF-8 byte range; returns `None`
/// when the chapter has no blocks.
#[must_use]
pub fn anchor_at(chapter: &ChapterBlocks, block_idx: u32, char_offset: u32) -> Option<Anchor> {
    let block = chapter.block(block_idx)?;
    let offset = char_offset.min(block.text_bytes);
    let within = if block.text_bytes == 0 {
        0.0
    } else {
        f64::from(offset) / f64::from(block.text_bytes)
    };
    let pct = block.pct + within * (chapter.block_pct_end(block_idx) - block.pct);
    Some(Anchor::new(block_idx, offset, pct))
}

/// Builds the anchor for a visual fraction into `block_idx` (`0.0..=1.0`).
///
/// Used by the reader when the scroll position is only known as a fraction of
/// the rendered block's height. Text bytes are a good proxy for rendered
/// height in a paragraph; the exact DOM byte offset is re-derived on restore
/// with the same tokenizer, so the round trip stays stable.
#[must_use]
pub fn anchor_at_fraction(
    chapter: &ChapterBlocks,
    block_idx: u32,
    fraction: f64,
) -> Option<Anchor> {
    let block = chapter.block(block_idx)?;
    let ratio = sanitize_fraction(fraction);
    let offset = round_fraction_to_bytes(block, ratio);
    anchor_at(chapter, block_idx, offset)
}

/// Builds the anchor for a Unicode scalar index into `block_idx`.
#[must_use]
pub fn anchor_at_char(chapter: &ChapterBlocks, block_idx: u32, char_index: u32) -> Option<Anchor> {
    let block = chapter.block(block_idx)?;
    let clamped = char_index.min(block.chars);
    let offset = char_index_to_byte_offset(block.text.as_str(), clamped);
    anchor_at(chapter, block_idx, offset)
}

/// Resolves a saved anchor against the current chapter token stream.
///
/// * Exact match — the block exists and `pct` is consistent with it — keeps
///   the intra-block offset (`exact = true`).
/// * Otherwise the block is located by `pct` (the saved fraction is monotonic
///   and survives block re-indexing) and clamped into range, which is how
///   reflowed/re-rendered chapters restore to the nearest readable position.
/// * Empty chapters resolve to the chapter start with [`AnchorClamp::EmptyChapter`].
#[must_use]
pub fn resolve_anchor(chapter: &ChapterBlocks, anchor: Anchor) -> ResolvedAnchor {
    if chapter.blocks.is_empty() {
        return ResolvedAnchor::chapter_start(AnchorClamp::EmptyChapter);
    }
    let saved = Anchor::new(anchor.block_idx, anchor.char_offset, anchor.pct);
    if let Some(block) = chapter.block(saved.block_idx) {
        let pct_end = chapter.block_pct_end(saved.block_idx);
        let pct_consistent =
            saved.pct + PCT_TOLERANCE >= block.pct && saved.pct <= pct_end + PCT_TOLERANCE;
        if pct_consistent {
            let offset = saved.char_offset.min(block.text_bytes);
            return ResolvedAnchor {
                block_idx: saved.block_idx,
                char_offset: offset,
                within_block: ratio(f64::from(offset), f64::from(block.text_bytes)),
                pct: block.pct
                    + ratio(f64::from(offset), f64::from(block.text_bytes)) * (pct_end - block.pct),
                exact: offset == saved.char_offset,
                clamp: AnchorClamp::Aligned,
            };
        }
        let by_pct = resolve_by_pct(chapter, saved.pct);
        return ResolvedAnchor {
            clamp: AnchorClamp::ContentChanged,
            ..by_pct
        };
    }
    ResolvedAnchor {
        clamp: AnchorClamp::BlockMissing,
        ..resolve_by_pct(chapter, saved.pct)
    }
}

fn resolve_by_pct(chapter: &ChapterBlocks, pct: f64) -> ResolvedAnchor {
    let target = sanitize_pct(pct);
    let mut chosen = &chapter.blocks[0];
    for block in &chapter.blocks {
        if block.pct <= target {
            chosen = block;
        } else {
            break;
        }
    }
    let pct_end = chapter.block_pct_end(chosen.block_idx);
    let span = pct_end - chosen.pct;
    let within = if span > f64::EPSILON {
        ((target - chosen.pct) / span).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let offset = round_fraction_to_bytes(chosen, within);
    ResolvedAnchor {
        block_idx: chosen.block_idx,
        char_offset: offset,
        within_block: within,
        pct: chosen.pct + within * span,
        exact: false,
        clamp: AnchorClamp::Aligned,
    }
}

/// Clamps a fraction into `0.0..=1.0`, mapping non-finite to `0.0`.
#[must_use]
pub fn sanitize_fraction(value: f64) -> f64 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Clamps `pct` into `0.0..=1.0`, mapping non-finite to `0.0`.
#[must_use]
pub fn sanitize_pct(value: f64) -> f64 {
    sanitize_fraction(value)
}

fn ratio(numerator: f64, denominator: f64) -> f64 {
    if denominator <= 0.0 {
        0.0
    } else {
        (numerator / denominator).clamp(0.0, 1.0)
    }
}

/// Walks the UTF-8 text to convert a fraction into a **char-boundary** offset.
fn round_fraction_to_bytes(block: &Block, fraction: f64) -> u32 {
    let target = (fraction * f64::from(block.text_bytes)).round();
    let mut bytes = 0u32;
    for ch in block.text.chars() {
        let width = u32::try_from(ch.len_utf8()).unwrap_or(1);
        if f64::from(bytes) + f64::from(width) / 2.0 > target {
            break;
        }
        bytes = bytes.saturating_add(width);
    }
    bytes.min(block.text_bytes)
}

/// Converts a Unicode scalar index into a UTF-8 byte offset within `text`.
#[must_use]
pub fn char_index_to_byte_offset(text: &str, char_index: u32) -> u32 {
    text.char_indices()
        .nth(usize::try_from(char_index).unwrap_or(usize::MAX))
        .map_or(
            u32::try_from(text.len()).unwrap_or(u32::MAX),
            |(offset, _)| u32::try_from(offset).unwrap_or(u32::MAX),
        )
}

/// Converts a UTF-8 byte offset into a Unicode scalar index within `text`.
#[must_use]
pub fn byte_offset_to_char_index(text: &str, byte_offset: u32) -> u32 {
    let target = usize::try_from(byte_offset).unwrap_or(usize::MAX);
    if target >= text.len() {
        return u32::try_from(text.chars().count()).unwrap_or(u32::MAX);
    }
    let mut index = 0u32;
    for (offset, _) in text.char_indices() {
        if offset >= target {
            break;
        }
        index = index.saturating_add(1);
    }
    index
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::novel::tokenizer::tokenize;

    const CHAPTER: &str =
        "<h1>Start</h1><p>first paragraph</p><p>second paragraph with more words</p><p>third</p>";

    #[test]
    fn round_trip_anchor_across_two_reads() {
        let first = tokenize(3, CHAPTER);
        for block_idx in 0..first.blocks.len() as u32 {
            let block = first.block(block_idx).expect("block exists");
            for char_index in [0, block.chars / 2, block.chars] {
                let anchor = anchor_at_char(&first, block_idx, char_index).expect("anchor");
                // Second read of the same HTML (e.g. after a tab reopen).
                let second = tokenize(3, CHAPTER);
                let resolved = resolve_anchor(&second, anchor);
                assert!(resolved.exact, "exact round trip for block {block_idx}");
                assert_eq!(resolved.block_idx, block_idx);
                assert_eq!(resolved.char_offset, anchor.char_offset);
                assert!((resolved.pct - anchor.pct).abs() < 1e-9);
                // Saving the resolved position again is idempotent.
                let again = anchor_at(&second, resolved.block_idx, resolved.char_offset)
                    .expect("re-anchor");
                assert!((again.pct - anchor.pct).abs() < 1e-9);
            }
        }
        // Empty chapters restore to the start instead of panicking.
        let empty = tokenize(4, " ");
        let resolved = resolve_anchor(&empty, Anchor::new(9, 99, 0.5));
        assert_eq!(resolved.clamp, AnchorClamp::EmptyChapter);
        assert_eq!(resolved.block_idx, 0);
    }

    #[test]
    fn anchor_moves_to_pct_block_when_content_changes() {
        let chapter = tokenize(1, CHAPTER);
        // A saved anchor pointing at block 0 but with a late pct: the HTML was
        // re-rendered (block indices shifted), so resolve by fraction.
        let stale = Anchor::new(0, 0, 0.95);
        let resolved = resolve_anchor(&chapter, stale);
        assert_eq!(resolved.clamp, AnchorClamp::ContentChanged);
        assert!(!resolved.exact);
        // 0.95 of the characters lands in the last block ("third").
        assert_eq!(resolved.block_idx, 3);
        // A block index past the end falls back to pct too.
        let missing = resolve_anchor(&chapter, Anchor::new(99, 0, 0.1));
        assert_eq!(missing.clamp, AnchorClamp::BlockMissing);
        assert_eq!(missing.block_idx, 1);
        // Inconsistent intra-block offsets clamp into the block's byte range.
        let oversized = resolve_anchor(&chapter, Anchor::new(1, 10_000, 0.2));
        assert_eq!(oversized.clamp, AnchorClamp::Aligned);
        assert_eq!(oversized.char_offset, chapter.blocks[1].text_bytes);
        assert!(oversized.within_block <= 1.0);
    }

    #[test]
    fn fraction_and_char_anchors_are_equivalent() {
        let chapter = tokenize(2, "<p>abcdef</p><p>ghijkl</p>");
        let fraction = anchor_at_fraction(&chapter, 0, 0.5).expect("anchor");
        let chars = anchor_at_char(&chapter, 0, 3).expect("anchor");
        assert_eq!(fraction.block_idx, 0);
        assert_eq!(fraction.char_offset, 3);
        assert_eq!(chars.char_offset, 3);
        assert!((fraction.pct - chars.pct).abs() < 1e-9);
        // Half of a multibyte block lands on a char boundary.
        let unicode = tokenize(2, "<p>éééé</p>");
        let anchor = anchor_at_fraction(&unicode, 0, 0.5).expect("anchor");
        assert_eq!(anchor.char_offset, 4);
        assert!(
            unicode.blocks[0]
                .text
                .is_char_boundary(anchor.char_offset as usize)
        );
    }

    #[test]
    fn byte_and_char_offset_conversions_agree() {
        let text = "aé日z";
        assert_eq!(byte_offset_to_char_index(text, 0), 0);
        assert_eq!(byte_offset_to_char_index(text, 1), 1);
        assert_eq!(byte_offset_to_char_index(text, 3), 2); // after 日
        assert_eq!(byte_offset_to_char_index(text, 6), 3); // after z
        assert_eq!(byte_offset_to_char_index(text, 999), 4);
        assert_eq!(char_index_to_byte_offset(text, 0), 0);
        assert_eq!(char_index_to_byte_offset(text, 2), 3);
        assert_eq!(char_index_to_byte_offset(text, 3), 6);
        assert_eq!(char_index_to_byte_offset(text, 4), 7);
        assert_eq!(char_index_to_byte_offset(text, 999), 7);
    }
}
