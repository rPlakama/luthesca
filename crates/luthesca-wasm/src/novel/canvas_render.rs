//! WebAssembly Canvas2D text measurement & instant page painting (`wasm32` only).
//!
//! Uses a per-style ASCII character-width table measured once per layout pass
//! (~0.3 ms) so ASCII word wrapping runs 100% inside Rust/WASM with zero
//! JS-to-WASM crossings; non-ASCII words fall back to `measureText` with a
//! local cache. Painting a page draws only the ~25–35 lines on `pages[pageIdx]`
//! directly onto the DPR-scaled `<canvas>` in < 0.5 ms.

use std::collections::HashMap;

use web_sys::CanvasRenderingContext2d;

use super::canvas_pages::{
    CanvasBookPages, CanvasLayoutConfig, LINE_FLAG_PRE, LINE_FLAG_QUOTE, RunStyle,
    layout_canvas_pages,
};
use super::tokenizer::ChapterBlocks;

const ALL_STYLES: [RunStyle; RunStyle::COUNT] = [
    RunStyle::Regular,
    RunStyle::Bold,
    RunStyle::Italic,
    RunStyle::BoldItalic,
    RunStyle::Code,
    RunStyle::Heading1,
    RunStyle::Heading2,
    RunStyle::Heading3,
    RunStyle::HeadingSmall,
];

/// Colors read from the active Reading Preset CSS custom properties.
pub(super) struct CanvasPalette<'a> {
    pub bg: &'a str,
    pub fg: &'a str,
    pub muted: &'a str,
    pub accent: &'a str,
    pub border: &'a str,
}

/// Optional active search match highlight on the canvas.
#[derive(Debug, Clone, Copy)]
pub(super) struct CanvasHighlight {
    pub block_idx: u32,
    pub byte_start: u32,
    pub byte_end: u32,
}

/// Builds Canvas2D font strings for all 9 [`RunStyle`] variants.
#[must_use]
pub(super) fn build_font_strings(
    base_font_size: f64,
    font_family: &str,
    mono_family: &str,
) -> [String; RunStyle::COUNT] {
    let family = if font_family.trim().is_empty() {
        "Georgia, serif"
    } else {
        font_family.trim()
    };
    let mono = if mono_family.trim().is_empty() {
        "ui-monospace, monospace"
    } else {
        mono_family.trim()
    };
    std::array::from_fn(|idx| {
        let style = ALL_STYLES[idx];
        let px = (base_font_size * style.size_scale()).max(10.0);
        let italic = if style.is_italic() { "italic " } else { "" };
        let weight = if style.is_bold() { "600 " } else { "400 " };
        let stack = if style.is_mono() { mono } else { family };
        format!("{italic}{weight}{px:.2}px {stack}")
    })
}

/// Lays out all pages of `chapter` in WASM using a pre-warmed ASCII width table.
pub(super) fn layout_on_canvas(
    ctx: &CanvasRenderingContext2d,
    chapter: &ChapterBlocks,
    html: &str,
    config: CanvasLayoutConfig,
    fonts: &[String; RunStyle::COUNT],
) -> CanvasBookPages {
    let cfg = config.sanitized();
    // Pre-measure printable ASCII 0x20..=0x7E for each style once (~0.3 ms total).
    let mut ascii_widths = [[0.0f64; 95]; RunStyle::COUNT];
    let mut buf = [0u8; 1];
    for style in ALL_STYLES {
        let s_idx = style as usize;
        ctx.set_font(&fonts[s_idx]);
        for code in 0x20u8..=0x7Eu8 {
            buf[0] = code;
            let ch_str = std::str::from_utf8(&buf).unwrap_or(" ");
            let w = ctx
                .measure_text(ch_str)
                .map_or(cfg.font_size * 0.55, |m| m.width());
            ascii_widths[s_idx][usize::from(code - 0x20)] = w;
        }
    }

    let mut active_style: Option<usize> = None;
    let mut unicode_cache: HashMap<(usize, String), f64> = HashMap::new();

    layout_canvas_pages(chapter, html, cfg, |style, text| {
        let s_idx = style as usize;
        if text.is_ascii() {
            let table = &ascii_widths[s_idx];
            let mut sum = 0.0f64;
            for &byte in text.as_bytes() {
                if (0x20..=0x7E).contains(&byte) {
                    sum += table[usize::from(byte - 0x20)];
                } else {
                    sum += table[0];
                }
            }
            return sum;
        }
        let key = (s_idx, text.to_owned());
        if let Some(&cached) = unicode_cache.get(&key) {
            return cached;
        }
        if active_style != Some(s_idx) {
            ctx.set_font(&fonts[s_idx]);
            active_style = Some(s_idx);
        }
        let width = ctx
            .measure_text(text)
            .map_or(text.chars().count() as f64 * cfg.font_size * 0.6, |m| {
                m.width()
            });
        if unicode_cache.len() < 4096 {
            unicode_cache.insert(key, width);
        }
        width
    })
}

/// Paints a single page (`pages.pages[page_idx]`) directly onto `ctx` at `dpr`.
pub(super) fn paint_page(
    ctx: &CanvasRenderingContext2d,
    pages: &CanvasBookPages,
    fonts: &[String; RunStyle::COUNT],
    page_idx: u32,
    dpr: f64,
    palette: &CanvasPalette<'_>,
    highlight: Option<CanvasHighlight>,
) -> bool {
    let idx = usize::try_from(page_idx).unwrap_or(usize::MAX);
    let Some(page) = pages.pages.get(idx) else {
        return false;
    };
    let scale = if dpr.is_finite() {
        dpr.clamp(1.0, 4.0)
    } else {
        1.0
    };
    let cfg = pages.config;
    let _ = ctx.set_transform(scale, 0.0, 0.0, scale, 0.0, 0.0);

    // Clear with Reading Preset background.
    ctx.set_fill_style_str(palette.bg);
    ctx.fill_rect(0.0, 0.0, cfg.width, cfg.height);

    let col_width = cfg.col_width();
    let mut current_font: Option<usize> = None;
    let mut current_color: u8 = 255;

    for line in &page.lines {
        let col_x = cfg.col_x(line.column);

        if line.flags & LINE_FLAG_PRE != 0 {
            ctx.set_fill_style_str(palette.border);
            ctx.set_global_alpha(0.22);
            ctx.fill_rect(col_x, line.y, col_width, line.height + 1.0);
            ctx.set_global_alpha(1.0);
            current_color = 255;
        }
        if line.flags & LINE_FLAG_QUOTE != 0 {
            ctx.set_fill_style_str(palette.border);
            ctx.fill_rect(col_x + 2.0, line.y, 3.0, line.height + 1.0);
            current_color = 255;
        }

        for run in &line.runs {
            let draw_x = col_x + run.x;

            if let Some(hl) = highlight
                && hl.block_idx == line.block_idx
                && run.byte_end > hl.byte_start
                && run.byte_start < hl.byte_end
            {
                ctx.set_fill_style_str(palette.accent);
                ctx.set_global_alpha(0.32);
                ctx.fill_rect(
                    draw_x - 1.0,
                    line.y + 1.0,
                    run.width + 2.0,
                    line.height - 2.0,
                );
                ctx.set_global_alpha(1.0);
                current_color = 255;
            }

            let s_idx = run.style as usize;
            if current_font != Some(s_idx) {
                ctx.set_font(&fonts[s_idx]);
                current_font = Some(s_idx);
            }
            if current_color != run.color_role {
                let color = match run.color_role {
                    1 => palette.muted,
                    2 => palette.accent,
                    _ => palette.fg,
                };
                ctx.set_fill_style_str(color);
                current_color = run.color_role;
            }
            let _ = ctx.fill_text(&run.text, draw_x, line.baseline_y);
        }
    }
    true
}
