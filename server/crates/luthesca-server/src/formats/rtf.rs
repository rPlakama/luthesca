//! `.rtf` pure-Rust reflowable adapter (no external RTF crate).
//!
//! A small control-word state machine: `{}` groups with per-group character
//! formatting, `\par` paragraphs, `\outlinelevelN` headings, `\'hh` codepage
//! escapes (`\ansicpgN` selects UTF-8/Shift-JIS/GBK/CP125x through
//! `encoding_rs`), `\uN` Unicode escapes, and skipped destinations (`fonttbl`,
//! `stylesheet`, `pict`, `info` metadata is captured for title/author, …).
//! Extracted text is escaped and the resulting semantic HTML is sanitized by
//! [`super::markup`] (threat T1: never trust `<script>`-looking RTF text).

use std::path::Path;

use super::markup::{
    self, MAX_TEXT_BYTES, TextBook, clean_meta, escape_html, make_chapter, normalize_text,
    text_error,
};
use super::office::wrap_run;
use super::{
    FormatAdapter, FormatResult, InspectedWork, RenderPipeline, SanitizedChapter, WorkRecord,
};

/// `works.format` id for Rich Text Format documents.
pub(crate) const FORMAT_RTF: &str = "rtf";

/// Maximum accepted `{` group nesting.
const MAX_RTF_GROUP_DEPTH: usize = 64;

/// Active character formatting.
#[derive(Debug, Clone, Copy, Default)]
struct CharState {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
}

/// One rendered paragraph/heading of the RTF stream.
#[derive(Debug)]
enum RtfBlock {
    Heading(u8, String),
    Paragraph(String),
}

/// `\info` metadata capture state.
#[derive(Debug, Clone, Copy)]
enum MetaKind {
    Title,
    Author,
}

#[derive(Debug, Default)]
struct MetaState {
    info_level: Option<usize>,
    capture: Option<(MetaKind, usize)>,
    buffer: String,
    title: Option<String>,
    author: Option<String>,
}

struct RtfParser<'a> {
    bytes: &'a [u8],
    pos: usize,
    groups: Vec<(CharState, bool)>,
    state: CharState,
    skip: bool,
    encoding: &'static encoding_rs::Encoding,
    uc: usize,
    unicode_skip: usize,
    pending: Vec<u8>,
    paragraph: String,
    paragraph_level: Option<u8>,
    blocks: Vec<RtfBlock>,
    meta: MetaState,
}

/// Maps an RTF `\ansicpgN` codepage to an `encoding_rs` decoder.
fn encoding_for_codepage(codepage: Option<i32>) -> &'static encoding_rs::Encoding {
    match codepage {
        Some(932) => encoding_rs::SHIFT_JIS,
        Some(936) => encoding_rs::GBK,
        Some(949) => encoding_rs::EUC_KR,
        Some(950) => encoding_rs::BIG5,
        Some(1250) => encoding_rs::WINDOWS_1250,
        Some(1251) => encoding_rs::WINDOWS_1251,
        Some(1254) => encoding_rs::WINDOWS_1254,
        Some(65001) | Some(1200) => encoding_rs::UTF_8,
        _ => encoding_rs::WINDOWS_1252,
    }
}

impl<'a> RtfParser<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        RtfParser {
            bytes,
            pos: 0,
            groups: Vec::new(),
            state: CharState::default(),
            skip: false,
            encoding: encoding_rs::WINDOWS_1252,
            uc: 1,
            unicode_skip: 0,
            pending: Vec::new(),
            paragraph: String::new(),
            paragraph_level: None,
            blocks: Vec::new(),
            meta: MetaState::default(),
        }
    }

    fn parse(mut self) -> (Vec<RtfBlock>, Option<String>, Option<String>) {
        while self.pos < self.bytes.len() {
            let byte = self.bytes[self.pos];
            self.pos += 1;
            match byte {
                b'{' => self.open_group(),
                b'}' => self.close_group(),
                b'\\' => self.control(),
                b'\r' | b'\n' => {}
                byte => self.plain_byte(byte),
            }
        }
        self.flush_pending();
        self.end_paragraph();
        (self.blocks, self.meta.title, self.meta.author)
    }

    fn open_group(&mut self) {
        self.flush_pending();
        self.groups.push((self.state, self.skip));
        if self.groups.len() > MAX_RTF_GROUP_DEPTH {
            self.skip = true;
        }
    }

    fn close_group(&mut self) {
        self.flush_pending();
        if let Some((state, skip)) = self.groups.pop() {
            self.state = state;
            self.skip = skip;
        }
        if let Some((kind, level)) = self.meta.capture
            && level > self.groups.len()
        {
            self.finish_capture(kind);
        }
        if self
            .meta
            .info_level
            .is_some_and(|level| level > self.groups.len())
        {
            self.meta.info_level = None;
        }
    }

    fn plain_byte(&mut self, byte: u8) {
        if self.skip {
            return;
        }
        if self.unicode_skip > 0 {
            self.unicode_skip -= 1;
            return;
        }
        self.pending.push(byte);
    }

    fn control(&mut self) {
        let Some(&byte) = self.bytes.get(self.pos) else {
            return;
        };
        match byte {
            b'\'' => {
                self.pos += 1;
                let hex = self.read_hex_byte();
                if self.skip {
                    return;
                }
                if self.unicode_skip > 0 {
                    self.unicode_skip -= 1;
                    return;
                }
                if let Some(value) = hex {
                    self.pending.push(value);
                }
            }
            b'*' => {
                self.pos += 1;
                self.flush_pending();
                self.skip = true;
            }
            b'\\' | b'{' | b'}' => {
                self.pos += 1;
                self.plain_byte(byte);
            }
            b'~' => {
                self.pos += 1;
                self.flush_pending();
                self.emit_text(" ");
            }
            b'-' | b'_' => {
                self.pos += 1;
                self.flush_pending();
                self.emit_text("-");
            }
            b'\r' | b'\n' => {
                self.pos += 1;
                self.end_paragraph();
            }
            byte if byte.is_ascii_alphabetic() => {
                // `pos` still points at the control word's first letter.
                let (name, parameter) = self.read_control_word();
                self.handle_control(&name, parameter);
            }
            _ => self.pos += 1,
        }
    }

    fn read_hex_byte(&mut self) -> Option<u8> {
        let mut value = 0u8;
        let mut digits = 0usize;
        while digits < 2 {
            let byte = *self.bytes.get(self.pos)?;
            let Some(digit) = (byte as char).to_digit(16) else {
                break;
            };
            value = value * 16 + u8::try_from(digit).ok()?;
            self.pos += 1;
            digits += 1;
        }
        (digits == 2).then_some(value)
    }

    fn read_control_word(&mut self) -> (String, Option<i32>) {
        let start = self.pos;
        while self
            .bytes
            .get(self.pos)
            .is_some_and(u8::is_ascii_alphabetic)
        {
            self.pos += 1;
        }
        let name = String::from_utf8_lossy(&self.bytes[start..self.pos]).to_ascii_lowercase();
        let mut negative = false;
        if self.bytes.get(self.pos) == Some(&b'-') {
            negative = true;
            self.pos += 1;
        }
        let number_start = self.pos;
        while self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
            self.pos += 1;
        }
        let parameter = if number_start == self.pos {
            None
        } else {
            String::from_utf8_lossy(&self.bytes[number_start..self.pos])
                .parse::<i32>()
                .ok()
                .map(|value| if negative { -value } else { value })
        };
        if self.bytes.get(self.pos) == Some(&b' ') {
            self.pos += 1;
        }
        (name, parameter)
    }

    fn handle_control(&mut self, name: &str, parameter: Option<i32>) {
        self.flush_pending();
        if name == "u" {
            let code = parameter.unwrap_or_default();
            let scalar = u32::try_from(if code < 0 { code + 65_536 } else { code }).unwrap_or(0);
            if let Some(ch) = char::from_u32(scalar) {
                let mut buffer = [0u8; 4];
                self.emit_text(ch.encode_utf8(&mut buffer));
            }
            self.unicode_skip = self.uc;
            return;
        }
        if self.meta.info_level.is_some() {
            match name {
                "title" => self.begin_capture(MetaKind::Title),
                "author" => self.begin_capture(MetaKind::Author),
                _ => {}
            }
            return;
        }
        if self.skip {
            return;
        }
        match name {
            "par" | "sect" | "section" | "page" => self.end_paragraph(),
            "pard" => {
                self.paragraph_level = None;
                self.state = CharState::default();
            }
            "plain" => self.state = CharState::default(),
            "line" => self.paragraph.push_str("<br>"),
            "b" => self.state.bold = parameter != Some(0),
            "i" => self.state.italic = parameter != Some(0),
            "ul" => self.state.underline = parameter != Some(0),
            "ulnone" => self.state.underline = false,
            "strike" | "striked" => self.state.strike = parameter != Some(0),
            "outlinelevel" => {
                let level = parameter.unwrap_or_default().clamp(0, 8);
                self.paragraph_level = Some(u8::try_from(level).unwrap_or(0));
            }
            "uc" => {
                self.uc = usize::try_from(parameter.unwrap_or(1).max(0)).unwrap_or(1);
            }
            "ansicpg" => self.encoding = encoding_for_codepage(parameter),
            "tab" => self.emit_text("\t"),
            "emdash" => self.emit_text("—"),
            "endash" => self.emit_text("–"),
            "lquote" => self.emit_text("‘"),
            "rquote" => self.emit_text("’"),
            "ldblquote" => self.emit_text("“"),
            "rdblquote" => self.emit_text("”"),
            "bullet" => self.emit_text("•"),
            "bin" => {
                let amount = usize::try_from(parameter.unwrap_or_default().max(0)).unwrap_or(0);
                self.pos = self.pos.saturating_add(amount).min(self.bytes.len());
            }
            "info" => self.meta.info_level = Some(self.groups.len()),
            "fonttbl" | "colortbl" | "stylesheet" | "pict" | "object" | "fldinst" | "header"
            | "headerl" | "headerr" | "headerf" | "footer" | "footerl" | "footerr" | "footerf"
            | "footnote" | "listtable" | "listoverridetable" | "revtbl" | "rsidtbl"
            | "generator" | "themedata" | "colorschememapping" | "datastore" | "latentstyles"
            | "xmlnstbl" | "filetbl" | "pntext" => self.skip = true,
            "field" | "fldrslt" | "super" | "sub" | "nosupersub" | "up" | "dn" | "chftn"
            | "chatn" | "bkmkstart" | "bkmkend" | "s" | "cs" | "fs" | "cf" | "cb" | "highlight"
            | "f" | "qc" | "ql" | "qr" | "qj" | "lang" | "loch" | "hich" => {}
            _ => {}
        }
    }

    fn begin_capture(&mut self, kind: MetaKind) {
        self.flush_pending();
        self.meta.buffer.clear();
        self.meta.capture = Some((kind, self.groups.len()));
    }

    fn finish_capture(&mut self, kind: MetaKind) {
        self.meta.capture = None;
        let text = normalize_text(&std::mem::take(&mut self.meta.buffer));
        let value = clean_meta(&text);
        match kind {
            MetaKind::Title => {
                if self.meta.title.is_none() {
                    self.meta.title = value;
                }
            }
            MetaKind::Author => {
                if self.meta.author.is_none() {
                    self.meta.author = value;
                }
            }
        }
    }

    fn flush_pending(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let bytes = std::mem::take(&mut self.pending);
        if self.skip {
            return;
        }
        let decoded = self.encoding.decode(&bytes).0.into_owned();
        self.emit_text(&decoded);
    }

    fn emit_text(&mut self, text: &str) {
        if text.is_empty() || self.skip {
            return;
        }
        if self.meta.capture.is_some() {
            self.meta.buffer.push_str(text);
            return;
        }
        if self.meta.info_level.is_some() {
            return;
        }
        let wrapped = wrap_run(
            escape_html(text),
            self.state.bold,
            self.state.italic,
            self.state.underline,
            self.state.strike,
        );
        self.paragraph.push_str(&wrapped);
    }

    fn end_paragraph(&mut self) {
        self.flush_pending();
        if self.skip {
            self.paragraph.clear();
            return;
        }
        let html = std::mem::take(&mut self.paragraph);
        let trimmed = html.trim();
        if !trimmed.is_empty() {
            let block = match self.paragraph_level {
                Some(level) => RtfBlock::Heading(level.clamp(0, 5) + 1, trimmed.to_string()),
                None => RtfBlock::Paragraph(trimmed.to_string()),
            };
            self.blocks.push(block);
        }
        self.paragraph_level = None;
    }
}

/// Groups RTF paragraphs into chapters at level 1-2 headings.
fn chapters_from_blocks(blocks: Vec<RtfBlock>) -> Vec<super::markup::TextChapter> {
    let mut chapters = Vec::new();
    let mut title: Option<String> = None;
    let mut html = String::new();
    for block in blocks {
        match block {
            RtfBlock::Heading(level, inline) if level <= 2 => {
                if !html.trim().is_empty() {
                    let raw = std::mem::take(&mut html);
                    chapters.push(make_chapter(title.take(), None, &raw));
                }
                title = clean_meta(&markup::plain_text(&inline));
                html.clear();
            }
            RtfBlock::Heading(level, inline) => {
                html.push_str(&format!("<h{level}>{inline}</h{level}>"));
            }
            RtfBlock::Paragraph(inline) => {
                html.push_str("<p>");
                html.push_str(&inline);
                html.push_str("</p>");
            }
        }
    }
    if !html.trim().is_empty() {
        chapters.push(make_chapter(title, None, &html));
    }
    chapters
}

/// Parses RTF bytes into the intermediate model.
pub(crate) fn parse_rtf_bytes(bytes: &[u8]) -> FormatResult<TextBook> {
    let source = markup::decode_text(bytes);
    if !source.trim_start().starts_with("{\\rtf") {
        return Err(text_error(FORMAT_RTF, "missing {\\rtf header"));
    }
    let (blocks, title, author) = RtfParser::new(source.as_bytes()).parse();
    let mut book = TextBook::new(FORMAT_RTF);
    book.title = title;
    book.author = author;
    book.chapters = chapters_from_blocks(blocks);
    book.finalize()
}

/// Parses a `.rtf` file.
pub(crate) fn parse_rtf_file(path: &Path) -> FormatResult<TextBook> {
    let bytes = markup::read_file_capped(path, MAX_TEXT_BYTES)?;
    let mut book = parse_rtf_bytes(&bytes)?;
    if book.title.is_none() {
        book.title = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .and_then(|stem| clean_meta(&stem));
    }
    Ok(book)
}

/// RTF reflowable adapter.
#[derive(Debug, Default, Clone, Copy)]
pub struct RtfAdapter;

#[async_trait::async_trait]
impl FormatAdapter for RtfAdapter {
    fn format_id(&self) -> &'static str {
        FORMAT_RTF
    }

    fn pipeline(&self) -> RenderPipeline {
        RenderPipeline::Text
    }

    async fn inspect(&self, path: &Path) -> FormatResult<InspectedWork> {
        markup::inspect_text(path, parse_rtf_file).await
    }

    async fn read_chapter(
        &self,
        work: &WorkRecord,
        chapter_idx: u32,
    ) -> FormatResult<SanitizedChapter> {
        markup::read_text_chapter(work, chapter_idx, parse_rtf_file).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp_rtf(contents: &[u8]) -> tempfile::NamedTempFile {
        let mut file = tempfile::Builder::new()
            .suffix(".rtf")
            .tempfile()
            .expect("temp rtf");
        file.write_all(contents).expect("write fixture");
        file
    }

    fn fixture() -> Vec<u8> {
        br##"{\rtf1\ansi\ansicpg1252\deff0
{\fonttbl{\f0\fnil Arial;}}
{\info{\title RTF Test}{\author R. Writer}}
{\*\generator Riched20}
\pard\outlinelevel0 Chapter One\par
\pard Plain {\b bold} and {\i italic} and {\ul underlined} text.\par
Caf\'e9 and \u233? unicode.\par
Literal <script>alert(1)</script> payload.\par
\pard\outlinelevel1 Chapter Two\par
Second chapter with \{ braces \} and \\ backslash.\par
}"##
        .to_vec()
    }

    #[test]
    fn rtf_parses_metadata_headings_formatting_and_escapes() {
        let book = parse_rtf_bytes(&fixture()).expect("parse rtf");
        assert_eq!(book.format_id, "rtf");
        assert_eq!(book.title.as_deref(), Some("RTF Test"));
        assert_eq!(book.author.as_deref(), Some("R. Writer"));
        assert_eq!(book.chapters.len(), 2);
        assert_eq!(book.chapters[0].title.as_deref(), Some("Chapter One"));
        let first = &book.chapters[0].html;
        assert!(first.contains("<strong>bold</strong>"), "html: {first}");
        assert!(first.contains("<em>italic</em>"));
        assert!(first.contains("<u>underlined</u>"));
        assert!(first.contains("Café"), "cp1252 escape: {first}");
        assert!(first.contains('é'), "unicode escape: {first}");
        assert!(!first.contains("<script"));
        assert!(first.contains("&lt;script&gt;"));
        let second = &book.chapters[1].html;
        assert!(second.contains("{ braces }"));
        assert!(second.contains('\\'));
    }

    #[test]
    fn rtf_rejects_files_without_header_and_empty_content() {
        assert!(parse_rtf_bytes(b"not an rtf file").is_err());
        assert!(parse_rtf_bytes(br"{\rtf1}").is_err());
    }

    #[test]
    fn rtf_single_paragraph_without_headings_is_one_chapter() {
        let book = parse_rtf_bytes(br"{\rtf1\ansi Just one paragraph.\par And another.\par}")
            .expect("parse");
        assert_eq!(book.chapters.len(), 1);
        assert_eq!(book.chapters[0].blocks.len(), 2);
    }

    #[test]
    fn adapter_inspect_and_read_chapter() {
        let file = temp_rtf(&fixture());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let adapter = RtfAdapter;
        let inspected = runtime
            .block_on(adapter.inspect(file.path()))
            .expect("inspect");
        assert_eq!(inspected.format_id, "rtf");
        assert_eq!(inspected.chapter_count, 2);
        let work = WorkRecord::new("w", "rtf", RenderPipeline::Text, file.path());
        let chapter = runtime
            .block_on(adapter.read_chapter(&work, 2))
            .expect("chapter");
        assert_eq!(chapter.title, "Chapter Two");
    }
}
