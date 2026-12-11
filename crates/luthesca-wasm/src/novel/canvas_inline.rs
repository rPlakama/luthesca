//! Inline styled-run parser for the WASM Canvas2D novel renderer.
//!
//! Walks one sanitized block's HTML fragment and emits [`InlinePiece`] values
//! carrying exact UTF-8 byte offsets into `block.text` plus inline styling
//! (`bold`, `italic`, `code`, `link`, `<br>`, `<li>`).

use super::canvas_pages::RunStyle;
use super::tokenizer::{BlockKind, decode_entities};

/// Raw styled text fragment extracted from one block's HTML.
#[derive(Debug, Clone)]
pub(super) struct InlinePiece {
    pub text: String,
    pub byte_start: u32,
    pub style: RunStyle,
    pub color_role: u8,
    pub hard_break: bool,
}

/// Maps heading level (`1..=6`) to its [`RunStyle`].
#[must_use]
pub(super) const fn heading_style(level: u8) -> RunStyle {
    match level {
        1 => RunStyle::Heading1,
        2 => RunStyle::Heading2,
        3 => RunStyle::Heading3,
        _ => RunStyle::HeadingSmall,
    }
}

/// Extracts styled inline pieces from a sanitized block fragment.
#[must_use]
pub(super) fn parse_inline_pieces(fragment: &str, kind: BlockKind) -> Vec<InlinePiece> {
    let mut pieces: Vec<InlinePiece> = Vec::new();
    let bytes = fragment.as_bytes();
    let mut cursor = 0usize;
    let mut text_byte: u32 = 0;
    let mut bold_depth: u32 = 0;
    let mut italic_depth: u32 = u32::from(matches!(kind, BlockKind::Quote));
    let mut code_depth: u32 = u32::from(matches!(kind, BlockKind::Preformatted));
    let mut link_depth: u32 = 0;
    let mut list_items: u32 = 0;

    while cursor < bytes.len() {
        if bytes[cursor] != b'<' {
            let start = cursor;
            while cursor < bytes.len() && bytes[cursor] != b'<' {
                cursor += 1;
            }
            if let Some(raw) = fragment.get(start..cursor) {
                let mut decoded = String::with_capacity(raw.len());
                decode_entities(raw, &mut decoded);
                let byte_len = u32::try_from(decoded.len()).unwrap_or(u32::MAX);
                let style =
                    current_run_style(kind, bold_depth > 0, italic_depth > 0, code_depth > 0);
                let color_role = if link_depth > 0 {
                    2
                } else if matches!(kind, BlockKind::Quote) {
                    1
                } else {
                    0
                };
                if !decoded.is_empty() {
                    pieces.push(InlinePiece {
                        text: decoded,
                        byte_start: text_byte,
                        style,
                        color_role,
                        hard_break: false,
                    });
                    text_byte = text_byte.saturating_add(byte_len);
                }
            }
            continue;
        }
        let Some(rel_end) = bytes[cursor + 1..].iter().position(|b| *b == b'>') else {
            break;
        };
        let tag_end = cursor + 1 + rel_end;
        let mut name_cur = cursor + 1;
        let closing = bytes.get(name_cur) == Some(&b'/');
        if closing {
            name_cur += 1;
        }
        let name_start = name_cur;
        while name_cur < tag_end
            && !bytes[name_cur].is_ascii_whitespace()
            && bytes[name_cur] != b'/'
            && bytes[name_cur] != b'>'
        {
            name_cur += 1;
        }
        let name = fragment[name_start..name_cur].to_ascii_lowercase();
        match name.as_str() {
            "b" | "strong" => {
                if closing {
                    bold_depth = bold_depth.saturating_sub(1);
                } else {
                    bold_depth += 1;
                }
            }
            "i" | "em" => {
                if closing {
                    italic_depth = italic_depth.saturating_sub(1);
                } else {
                    italic_depth += 1;
                }
            }
            "code" | "kbd" | "samp" => {
                if closing {
                    code_depth = code_depth.saturating_sub(1);
                } else {
                    code_depth += 1;
                }
            }
            "a" => {
                if closing {
                    link_depth = link_depth.saturating_sub(1);
                } else {
                    link_depth += 1;
                }
            }
            "br" if !closing => {
                pieces.push(InlinePiece {
                    text: String::new(),
                    byte_start: text_byte,
                    style: RunStyle::Regular,
                    color_role: 0,
                    hard_break: true,
                });
            }
            "li" if !closing => {
                if list_items > 0 {
                    pieces.push(InlinePiece {
                        text: String::new(),
                        byte_start: text_byte,
                        style: RunStyle::Regular,
                        color_role: 0,
                        hard_break: true,
                    });
                }
                list_items += 1;
                pieces.push(InlinePiece {
                    text: "• ".to_owned(),
                    byte_start: text_byte,
                    style: RunStyle::Regular,
                    color_role: 1,
                    hard_break: false,
                });
            }
            _ => {}
        }
        cursor = tag_end + 1;
    }
    pieces
}

const fn current_run_style(kind: BlockKind, bold: bool, italic: bool, code: bool) -> RunStyle {
    if let BlockKind::Heading(level) = kind {
        return heading_style(level);
    }
    if code {
        return RunStyle::Code;
    }
    match (bold, italic) {
        (true, true) => RunStyle::BoldItalic,
        (true, false) => RunStyle::Bold,
        (false, true) => RunStyle::Italic,
        (false, false) => RunStyle::Regular,
    }
}
