//! Auto-splitting of oversized reflowable chapters at leaf-block boundaries.
//!
//! Keeps every served chapter bounded (~96 KiB chunks) so huge single-file
//! TXT/HTML/EPUB books never hand the browser a multi-thousand-node DOM bomb.

use super::{TextChapter, block_refs, count_words, plain_text};

/// Maximum sanitized HTML bytes for a single chapter before auto-splitting.
pub(super) const AUTO_SPLIT_HTML_BYTES: usize = 128 * 1024;
/// Maximum word count for a single chapter before auto-splitting.
pub(super) const AUTO_SPLIT_WORDS: u32 = 15_000;
/// Target chunk size (bytes) when splitting an oversized chapter.
const AUTO_SPLIT_TARGET_BYTES: usize = 96 * 1024;

/// Whether `chapter` exceeds the size/word budget and can be split cleanly.
pub(super) fn needs_split(chapter: &TextChapter) -> bool {
    (chapter.html.len() > AUTO_SPLIT_HTML_BYTES || chapter.word_count > AUTO_SPLIT_WORDS)
        && chapter.blocks.len() >= 2
}

/// Splits a chapter that exceeds the size/word budget into sequential parts at
/// leaf-block boundaries (`BlockRef::char_offset`). Returns the original
/// chapter untouched when within budget or not splittable.
pub(super) fn split_oversized_chapter(chapter: TextChapter) -> Vec<TextChapter> {
    if !needs_split(&chapter) {
        return vec![chapter];
    }
    let html_len = chapter.html.len();
    let mut slices: Vec<(usize, usize)> = Vec::new();
    let mut chunk_start = 0usize;
    for block in chapter.blocks.iter().skip(1) {
        let offset = usize::try_from(block.char_offset)
            .unwrap_or(html_len)
            .min(html_len);
        if offset > chunk_start
            && offset - chunk_start >= AUTO_SPLIT_TARGET_BYTES
            && chapter.html.is_char_boundary(offset)
        {
            slices.push((chunk_start, offset));
            chunk_start = offset;
        }
    }
    if chunk_start < html_len {
        slices.push((chunk_start, html_len));
    }
    if slices.len() <= 1 {
        return vec![chapter];
    }
    let total = slices.len();
    let base_title = chapter.title.clone();
    let mut parts = Vec::with_capacity(total);
    for (idx, (start, end)) in slices.into_iter().enumerate() {
        let fragment = &chapter.html[start..end];
        let words = count_words(&plain_text(fragment));
        if words == 0 {
            continue;
        }
        let part_num = idx + 1;
        let title = Some(match &base_title {
            Some(base) => format!("{base} (Part {part_num}/{total})"),
            None => format!("Part {part_num}/{total}"),
        });
        parts.push(TextChapter {
            chapter_idx: 0,
            title,
            href: chapter.href.clone(),
            html: fragment.to_owned(),
            css: chapter.css.clone(),
            word_count: words,
            has_media: chapter.has_media,
            blocks: block_refs(fragment),
        });
    }
    if parts.is_empty() {
        vec![chapter]
    } else {
        parts
    }
}
