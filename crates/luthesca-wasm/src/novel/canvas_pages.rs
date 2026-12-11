//! Pure-Rust reflowable text-page layout engine for client WebAssembly `<canvas>` rendering.
//!
//! Parses each sanitized chapter block into styled inline runs (`regular`, `bold`,
//! `italic`, `code`, `heading`, `quote`), wraps words into lines using fast
//! caller-supplied width measurements (ASCII table lookup + non-ASCII cache),
//! and paginates into 1-column or 2-column spreads.
//!
//! Every laid-out line carries its exact `(block_idx, char_offset)` UTF-8 byte
//! anchor, giving:
//!   - **O(1)** page anchor capture (`page_anchor(page_idx)`),
//!   - **O(log P)** anchor-to-page lookup (`page_for_anchor(block_idx, char_offset)`),
//!   - **< 1 ms** Canvas2D page turns (paints only the ~25–35 lines on the active page).

use super::canvas_inline::{InlinePiece, heading_style, parse_inline_pieces};
use super::tokenizer::{BlockKind, ChapterBlocks};

/// Upper bound on generated pages (hostile-input guard).
pub const MAX_CANVAS_PAGES: usize = 50_000;

/// Style variant for a laid-out text run (maps 1:1 to a Canvas2D font string).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum RunStyle {
    Regular = 0,
    Bold = 1,
    Italic = 2,
    BoldItalic = 3,
    Code = 4,
    Heading1 = 5,
    Heading2 = 6,
    Heading3 = 7,
    HeadingSmall = 8,
}

impl RunStyle {
    /// Total distinct style variants (for fixed-size font/width tables).
    pub const COUNT: usize = 9;

    /// Font size multiplier relative to the reader's base `font_size`.
    #[must_use]
    pub const fn size_scale(self) -> f64 {
        match self {
            Self::Heading1 => 1.65,
            Self::Heading2 => 1.35,
            Self::Heading3 => 1.18,
            Self::HeadingSmall => 1.05,
            Self::Code => 0.88,
            _ => 1.0,
        }
    }

    /// Whether this style is rendered bold.
    #[must_use]
    pub const fn is_bold(self) -> bool {
        matches!(
            self,
            Self::Bold
                | Self::BoldItalic
                | Self::Heading1
                | Self::Heading2
                | Self::Heading3
                | Self::HeadingSmall
        )
    }

    /// Whether this style is rendered italic.
    #[must_use]
    pub const fn is_italic(self) -> bool {
        matches!(self, Self::Italic | Self::BoldItalic)
    }

    /// Whether this style uses the monospace font stack.
    #[must_use]
    pub const fn is_mono(self) -> bool {
        matches!(self, Self::Code)
    }
}

/// One styled run positioned on a laid-out line.
#[derive(Debug, Clone, PartialEq)]
pub struct LineRun {
    /// Horizontal offset inside the column (CSS px).
    pub x: f64,
    /// Measured width of `text` (CSS px).
    pub width: f64,
    /// UTF-8 byte start inside `block.text`.
    pub byte_start: u32,
    /// UTF-8 byte end (exclusive) inside `block.text`.
    pub byte_end: u32,
    /// Typography style variant.
    pub style: RunStyle,
    /// Muted/accent tint flag (`0 = fg`, `1 = muted`, `2 = accent`).
    pub color_role: u8,
    /// Rendered text slice.
    pub text: String,
}

/// One laid-out text line positioned inside a page column.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderedLine {
    /// Column index on the page (`0` for single-column, `0` or `1` for 2-column spread).
    pub column: u8,
    /// Top y coordinate inside the page (CSS px).
    pub y: f64,
    /// Line box height (CSS px).
    pub height: f64,
    /// Baseline y coordinate for `fillText` (CSS px).
    pub baseline_y: f64,
    /// Left indent inside the column (CSS px, e.g. for blockquotes/lists/code).
    pub indent: f64,
    /// Owning block index.
    pub block_idx: u32,
    /// First UTF-8 byte offset on this line inside `block.text`.
    pub char_offset: u32,
    /// Decorative block flags (`bit 0 = quote bar`, `bit 1 = code bg`).
    pub flags: u8,
    /// Styled runs on this line.
    pub runs: Vec<LineRun>,
}

/// Flag bit: draw blockquote vertical bar along the left edge.
pub const LINE_FLAG_QUOTE: u8 = 1;
/// Flag bit: draw subtle preformatted/code background behind this line.
pub const LINE_FLAG_PRE: u8 = 2;

/// One complete rendered page (1 or 2 columns of lines).
#[derive(Debug, Clone, PartialEq)]
pub struct RenderedPage {
    /// Lines in paint order.
    pub lines: Vec<RenderedLine>,
    /// First anchor on this page `(block_idx, char_offset)`.
    pub first_block: u32,
    /// First UTF-8 byte offset on this page inside `first_block`.
    pub first_offset: u32,
}

/// Typography and viewport configuration for canvas pagination.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CanvasLayoutConfig {
    /// Viewport width in CSS px.
    pub width: f64,
    /// Viewport height in CSS px.
    pub height: f64,
    /// Base font size in CSS px.
    pub font_size: f64,
    /// Base line height multiplier.
    pub line_height: f64,
    /// Column gap in CSS px (used when `columns == 2`).
    pub col_gap: f64,
    /// Number of columns per page (`1` or `2`).
    pub columns: u8,
}

impl CanvasLayoutConfig {
    /// Sanitizes hostile dimensions and computes column geometry.
    #[must_use]
    pub fn sanitized(self) -> Self {
        let width = if self.width.is_finite() {
            self.width.clamp(160.0, 8192.0)
        } else {
            640.0
        };
        let height = if self.height.is_finite() {
            self.height.clamp(160.0, 8192.0)
        } else {
            720.0
        };
        let font_size = if self.font_size.is_finite() {
            self.font_size.clamp(10.0, 64.0)
        } else {
            18.0
        };
        let line_height = if self.line_height.is_finite() {
            self.line_height.clamp(1.1, 2.8)
        } else {
            1.6
        };
        let columns = if self.columns >= 2 && width >= 760.0 {
            2
        } else {
            1
        };
        let col_gap = if self.col_gap.is_finite() {
            self.col_gap.clamp(16.0, 96.0)
        } else {
            48.0
        };
        Self {
            width,
            height,
            font_size,
            line_height,
            col_gap,
            columns,
        }
    }

    /// Width of a single column in CSS px.
    #[must_use]
    pub fn col_width(self) -> f64 {
        if self.columns >= 2 {
            ((self.width - self.col_gap) / 2.0).max(160.0)
        } else {
            self.width
        }
    }

    /// Left X origin of column `col` (`0` or `1`).
    #[must_use]
    pub fn col_x(self, col: u8) -> f64 {
        if col == 0 {
            0.0
        } else {
            self.col_width() + self.col_gap
        }
    }
}

/// Complete paginated canvas layout for one chapter.
#[derive(Debug, Clone)]
pub struct CanvasBookPages {
    /// Layout config used to build these pages.
    pub config: CanvasLayoutConfig,
    /// Paginated pages (always at least 1 page).
    pub pages: Vec<RenderedPage>,
}

impl CanvasBookPages {
    /// Number of pages (always `>= 1`).
    #[must_use]
    pub fn page_count(&self) -> u32 {
        u32::try_from(self.pages.len()).unwrap_or(u32::MAX)
    }

    /// O(1) first `(block_idx, char_offset)` anchor of `page_idx`.
    #[must_use]
    pub fn page_anchor(&self, page_idx: u32) -> (u32, u32) {
        let idx = usize::try_from(page_idx)
            .unwrap_or(usize::MAX)
            .min(self.pages.len().saturating_sub(1));
        self.pages
            .get(idx)
            .map_or((0, 0), |page| (page.first_block, page.first_offset))
    }

    /// O(log P) page index containing `(block_idx, char_offset)`.
    #[must_use]
    pub fn page_for_anchor(&self, block_idx: u32, char_offset: u32) -> u32 {
        if self.pages.len() <= 1 {
            return 0;
        }
        let target = (block_idx, char_offset);
        let mut lo = 0usize;
        let mut hi = self.pages.len();
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let key = (self.pages[mid].first_block, self.pages[mid].first_offset);
            if key <= target {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let found = lo.saturating_sub(1).min(self.pages.len().saturating_sub(1));
        u32::try_from(found).unwrap_or(u32::MAX)
    }
}

/// Lays out and paginates an entire chapter using `measure(style, text) -> px`.
pub fn layout_canvas_pages<F>(
    chapter: &ChapterBlocks,
    html: &str,
    config: CanvasLayoutConfig,
    mut measure: F,
) -> CanvasBookPages
where
    F: FnMut(RunStyle, &str) -> f64,
{
    let cfg = config.sanitized();
    let col_width = cfg.col_width();
    let base_line_h = (cfg.font_size * cfg.line_height).max(12.0);
    let para_gap = (cfg.font_size * 0.72).round();

    let mut pages: Vec<RenderedPage> = Vec::new();
    let mut current_lines: Vec<RenderedLine> = Vec::new();
    let mut col: u8 = 0;
    let mut y = 0.0f64;

    let flush_page = |pages: &mut Vec<RenderedPage>, lines: &mut Vec<RenderedLine>| {
        if pages.len() >= MAX_CANVAS_PAGES {
            lines.clear();
            return;
        }
        let (first_block, first_offset) = lines
            .first()
            .map_or((0, 0), |line| (line.block_idx, line.char_offset));
        pages.push(RenderedPage {
            lines: std::mem::take(lines),
            first_block,
            first_offset,
        });
    };

    for block in &chapter.blocks {
        if pages.len() >= MAX_CANVAS_PAGES {
            break;
        }
        let start = usize::try_from(block.html_start)
            .unwrap_or(html.len())
            .min(html.len());
        let end = usize::try_from(block.html_end)
            .unwrap_or(html.len())
            .clamp(start, html.len());
        let fragment = html.get(start..end).unwrap_or_default();
        let pieces = parse_inline_pieces(fragment, block.kind);
        if pieces.is_empty() {
            continue;
        }

        let (indent, flags, line_h, gap_before, gap_after) =
            block_metrics(block.kind, cfg.font_size, base_line_h, para_gap);
        let avail_width =
            (col_width - indent * if flags & LINE_FLAG_PRE != 0 { 2.0 } else { 1.0 }).max(80.0);

        if y > 0.0 && gap_before > 0.0 {
            y += gap_before;
        }
        // Keep headings off the very bottom line of a column when possible.
        if block.kind.is_heading() && y > 0.0 && y + line_h * 2.1 > cfg.height {
            advance_column(
                &mut col,
                &mut y,
                cfg.columns,
                &mut pages,
                &mut current_lines,
            );
        }

        let wrapped = wrap_block_lines(
            &pieces,
            block.block_idx,
            avail_width,
            indent,
            line_h,
            flags,
            cfg.font_size,
            block.kind,
            &mut measure,
        );

        for mut line in wrapped {
            if y + line.height > cfg.height + 0.5 && y > 0.0 {
                advance_column(
                    &mut col,
                    &mut y,
                    cfg.columns,
                    &mut pages,
                    &mut current_lines,
                );
            }
            line.column = col;
            line.y = y;
            line.baseline_y = y + line.height * 0.78;
            y += line.height;
            current_lines.push(line);
        }
        y += gap_after;
    }

    if !current_lines.is_empty() || pages.is_empty() {
        flush_page(&mut pages, &mut current_lines);
    }

    CanvasBookPages { config: cfg, pages }
}

fn advance_column(
    col: &mut u8,
    y: &mut f64,
    columns: u8,
    pages: &mut Vec<RenderedPage>,
    current_lines: &mut Vec<RenderedLine>,
) {
    if *col + 1 < columns {
        *col += 1;
        *y = 0.0;
    } else {
        if pages.len() < MAX_CANVAS_PAGES {
            let (first_block, first_offset) = current_lines
                .first()
                .map_or((0, 0), |line| (line.block_idx, line.char_offset));
            pages.push(RenderedPage {
                lines: std::mem::take(current_lines),
                first_block,
                first_offset,
            });
        } else {
            current_lines.clear();
        }
        *col = 0;
        *y = 0.0;
    }
}

fn block_metrics(
    kind: BlockKind,
    font_size: f64,
    base_line_h: f64,
    para_gap: f64,
) -> (f64, u8, f64, f64, f64) {
    match kind {
        BlockKind::Heading(level) => {
            let style = heading_style(level);
            let h = (font_size * style.size_scale() * 1.28).max(base_line_h);
            (0.0, 0, h, para_gap * 0.6, para_gap * 0.7)
        }
        BlockKind::Quote => (
            font_size * 1.15,
            LINE_FLAG_QUOTE,
            base_line_h,
            0.0,
            para_gap,
        ),
        BlockKind::List => (font_size * 1.1, 0, base_line_h, 0.0, para_gap),
        BlockKind::Preformatted => (
            font_size * 0.75,
            LINE_FLAG_PRE,
            (font_size * 0.88 * 1.45).max(12.0),
            0.0,
            para_gap,
        ),
        _ => (0.0, 0, base_line_h, 0.0, para_gap),
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "internal layout helper avoids heap-allocating a parameter struct per block"
)]
fn wrap_block_lines<F>(
    pieces: &[InlinePiece],
    block_idx: u32,
    avail_width: f64,
    indent: f64,
    line_h: f64,
    flags: u8,
    _font_size: f64,
    kind: BlockKind,
    measure: &mut F,
) -> Vec<RenderedLine>
where
    F: FnMut(RunStyle, &str) -> f64,
{
    let preformatted = matches!(kind, BlockKind::Preformatted);
    let mut lines: Vec<RenderedLine> = Vec::new();
    let mut runs: Vec<LineRun> = Vec::new();
    let mut line_x = 0.0f64;
    let mut line_offset = pieces.first().map_or(0, |p| p.byte_start);

    let push_line = |lines: &mut Vec<RenderedLine>,
                     runs: &mut Vec<LineRun>,
                     line_x: &mut f64,
                     line_offset: u32| {
        if runs.is_empty() {
            return;
        }
        let first_offset = runs.first().map_or(line_offset, |r| r.byte_start);
        lines.push(RenderedLine {
            column: 0,
            y: 0.0,
            height: line_h,
            baseline_y: 0.0,
            indent,
            block_idx,
            char_offset: first_offset,
            flags,
            runs: std::mem::take(runs),
        });
        *line_x = 0.0;
    };

    for piece in pieces {
        if piece.hard_break {
            push_line(&mut lines, &mut runs, &mut line_x, line_offset);
            line_offset = piece.byte_start;
            continue;
        }
        if preformatted {
            let mut rel = 0usize;
            for raw_line in piece.text.split('\n') {
                if rel > 0 {
                    push_line(&mut lines, &mut runs, &mut line_x, line_offset);
                }
                let b_start = piece
                    .byte_start
                    .saturating_add(u32::try_from(rel).unwrap_or(0));
                let b_end = b_start.saturating_add(u32::try_from(raw_line.len()).unwrap_or(0));
                let width = measure(piece.style, raw_line);
                runs.push(LineRun {
                    x: indent + line_x,
                    width,
                    byte_start: b_start,
                    byte_end: b_end,
                    style: piece.style,
                    color_role: piece.color_role,
                    text: raw_line.to_owned(),
                });
                line_x += width;
                rel += raw_line.len() + 1;
            }
            continue;
        }

        // Tokenize into words + whitespace runs, collapsing HTML whitespace.
        let mut idx = 0usize;
        let bytes = piece.text.as_bytes();
        while idx < bytes.len() {
            let is_ws = piece.text[idx..]
                .chars()
                .next()
                .is_some_and(char::is_whitespace);
            let token_start = idx;
            if is_ws {
                while idx < bytes.len()
                    && piece.text[idx..]
                        .chars()
                        .next()
                        .is_some_and(char::is_whitespace)
                {
                    idx += piece.text[idx..].chars().next().map_or(1, char::len_utf8);
                }
                // Skip leading whitespace at line start; collapse inner runs to one space.
                if runs.is_empty() {
                    continue;
                }
                let space_w = measure(piece.style, " ");
                if line_x + space_w <= avail_width {
                    let b_start = piece
                        .byte_start
                        .saturating_add(u32::try_from(token_start).unwrap_or(0));
                    let b_end = piece
                        .byte_start
                        .saturating_add(u32::try_from(idx).unwrap_or(0));
                    append_run(
                        &mut runs,
                        indent + line_x,
                        space_w,
                        b_start,
                        b_end,
                        piece.style,
                        piece.color_role,
                        " ",
                    );
                    line_x += space_w;
                }
                continue;
            }

            while idx < bytes.len()
                && !piece.text[idx..]
                    .chars()
                    .next()
                    .is_some_and(char::is_whitespace)
            {
                idx += piece.text[idx..].chars().next().map_or(1, char::len_utf8);
            }
            let word = &piece.text[token_start..idx];
            let word_w = measure(piece.style, word);
            let b_start = piece
                .byte_start
                .saturating_add(u32::try_from(token_start).unwrap_or(0));
            let b_end = piece
                .byte_start
                .saturating_add(u32::try_from(idx).unwrap_or(0));

            if line_x > 0.0 && line_x + word_w > avail_width {
                trim_trailing_space(&mut runs);
                push_line(&mut lines, &mut runs, &mut line_x, line_offset);
                line_offset = b_start;
            }

            if word_w > avail_width && word.chars().count() > 1 {
                // Break overly long words (URLs, CJK runs) cleanly by character.
                let mut seg_start = 0usize;
                for (char_byte, ch) in word.char_indices() {
                    let next = char_byte + ch.len_utf8();
                    let seg = &word[seg_start..next];
                    let seg_w = measure(piece.style, seg);
                    if line_x + seg_w > avail_width && char_byte > seg_start {
                        let fit = &word[seg_start..char_byte];
                        let fit_w = measure(piece.style, fit);
                        let s0 = b_start.saturating_add(u32::try_from(seg_start).unwrap_or(0));
                        let s1 = b_start.saturating_add(u32::try_from(char_byte).unwrap_or(0));
                        append_run(
                            &mut runs,
                            indent + line_x,
                            fit_w,
                            s0,
                            s1,
                            piece.style,
                            piece.color_role,
                            fit,
                        );
                        push_line(&mut lines, &mut runs, &mut line_x, line_offset);
                        seg_start = char_byte;
                        line_offset = s1;
                    }
                }
                if seg_start < word.len() {
                    let tail = &word[seg_start..];
                    let tail_w = measure(piece.style, tail);
                    let s0 = b_start.saturating_add(u32::try_from(seg_start).unwrap_or(0));
                    append_run(
                        &mut runs,
                        indent + line_x,
                        tail_w,
                        s0,
                        b_end,
                        piece.style,
                        piece.color_role,
                        tail,
                    );
                    line_x += tail_w;
                }
            } else {
                append_run(
                    &mut runs,
                    indent + line_x,
                    word_w,
                    b_start,
                    b_end,
                    piece.style,
                    piece.color_role,
                    word,
                );
                line_x += word_w;
            }
        }
    }

    trim_trailing_space(&mut runs);
    push_line(&mut lines, &mut runs, &mut line_x, line_offset);
    lines
}

#[allow(
    clippy::too_many_arguments,
    reason = "hot-loop run coalescer avoids temporary struct overhead"
)]
fn append_run(
    runs: &mut Vec<LineRun>,
    x: f64,
    width: f64,
    byte_start: u32,
    byte_end: u32,
    style: RunStyle,
    color_role: u8,
    text: &str,
) {
    if let Some(last) = runs.last_mut()
        && last.style == style
        && last.color_role == color_role
        && (last.x + last.width - x).abs() < 0.5
    {
        last.text.push_str(text);
        last.width += width;
        last.byte_end = byte_end;
        return;
    }
    runs.push(LineRun {
        x,
        width,
        byte_start,
        byte_end,
        style,
        color_role,
        text: text.to_owned(),
    });
}

fn trim_trailing_space(runs: &mut Vec<LineRun>) {
    if let Some(last) = runs.last_mut() {
        let trimmed = last.text.trim_end_matches(' ');
        if trimmed.is_empty() {
            runs.pop();
        } else if trimmed.len() < last.text.len() {
            last.text.truncate(trimmed.len());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::novel::tokenizer::tokenize;

    fn mono_measure(style: RunStyle, text: &str) -> f64 {
        text.chars().count() as f64 * 9.0 * style.size_scale()
    }

    #[test]
    fn paginates_chapter_and_round_trips_anchors() {
        let mut html = String::from("<h1>Chapter One</h1>");
        for idx in 0..40 {
            html.push_str(&format!(
                "<p>Paragraph {idx} with <b>bold</b> and <i>italic</i> words for wrapping across lines cleanly.</p>"
            ));
        }
        let chapter = tokenize(1, &html);
        let cfg = CanvasLayoutConfig {
            width: 500.0,
            height: 400.0,
            font_size: 18.0,
            line_height: 1.6,
            col_gap: 48.0,
            columns: 1,
        };
        let laid = layout_canvas_pages(&chapter, &html, cfg, mono_measure);
        assert!(laid.page_count() > 2, "expected multiple pages");
        for page_idx in 0..laid.page_count() {
            let (block, offset) = laid.page_anchor(page_idx);
            let resolved_page = laid.page_for_anchor(block, offset);
            assert_eq!(resolved_page, page_idx);
        }
    }

    #[test]
    fn two_column_spread_populates_both_columns() {
        let mut html = String::new();
        for idx in 0..30 {
            html.push_str(&format!(
                "<p>Line {idx}: the harbor lantern burned through the salt fog.</p>"
            ));
        }
        let chapter = tokenize(1, &html);
        let cfg = CanvasLayoutConfig {
            width: 1100.0,
            height: 420.0,
            font_size: 18.0,
            line_height: 1.6,
            col_gap: 48.0,
            columns: 2,
        };
        let laid = layout_canvas_pages(&chapter, &html, cfg, mono_measure);
        assert!(laid.pages[0].lines.iter().any(|l| l.column == 0));
        assert!(laid.pages[0].lines.iter().any(|l| l.column == 1));
    }
}
