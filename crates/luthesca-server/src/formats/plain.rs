//! `.txt` plain-text reflowable adapter.
//!
//! Multi-encoding detection (`chardetng` + `encoding_rs`: UTF-8/UTF-16 with or
//! without BOM, Shift-JIS, GBK, Windows-1252, …), a chapter splitter for the
//! usual web-novel heading heuristics (`Chapter 12`, `Prologue`,
//! `第N章`, …) and semantic `<p>` paragraphs with deterministic block anchors.
//! All text is HTML-escaped before the shared `ammonia` pass (threat T1).

use std::path::Path;

use super::markup::{
    self, MAX_TEXT_BYTES, TextBook, clean_meta, decode_text, escape_html, make_chapter,
    normalize_text, text_error,
};
use super::{
    FormatAdapter, FormatResult, InspectedWork, RenderPipeline, SanitizedChapter, WorkRecord,
};

/// `works.format` id for plain-text works.
pub(crate) const FORMAT_TXT: &str = "txt";

/// One detected chapter boundary inside the plain text.
#[derive(Debug)]
struct TextChapterDraft {
    title: Option<String>,
    paragraphs: Vec<String>,
}

/// Metadata headers commonly found at the top of `.txt` books
/// (`Title: …`, `Author: …`, Project Gutenberg style).
#[derive(Debug, Default)]
struct PlainMetadata {
    title: Option<String>,
    author: Option<String>,
    body_from_line: usize,
}

fn strip_plain_metadata(lines: &[&str]) -> PlainMetadata {
    let mut metadata = PlainMetadata::default();
    let scan = lines.len().min(60);
    let mut last_metadata_line = 0usize;
    for (idx, line) in lines.iter().take(scan).enumerate() {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("title:")
            && let Some(title) = clean_meta(&trimmed[trimmed.len() - rest.len()..])
        {
            metadata.title.get_or_insert(title);
            last_metadata_line = idx + 1;
        } else if let Some(rest) = lower.strip_prefix("author:")
            && let Some(author) = clean_meta(&trimmed[trimmed.len() - rest.len()..])
        {
            metadata.author.get_or_insert(author);
            last_metadata_line = idx + 1;
        }
    }
    metadata.body_from_line = last_metadata_line;
    metadata
}

fn is_roman_numeral(text: &str) -> bool {
    let trimmed = text.trim();
    !trimmed.is_empty()
        && trimmed.len() <= 12
        && trimmed.chars().all(|ch| {
            matches!(
                ch.to_ascii_uppercase(),
                'I' | 'V' | 'X' | 'L' | 'C' | 'D' | 'M'
            )
        })
}

fn starts_with_number_word(text: &str) -> bool {
    const NUMBER_WORDS: &[&str] = &[
        "one",
        "two",
        "three",
        "four",
        "five",
        "six",
        "seven",
        "eight",
        "nine",
        "ten",
        "eleven",
        "twelve",
        "thirteen",
        "fourteen",
        "fifteen",
        "sixteen",
        "seventeen",
        "eighteen",
        "nineteen",
        "twenty",
    ];
    let first = text.split_whitespace().next().unwrap_or_default();
    NUMBER_WORDS.contains(&first.to_ascii_lowercase().as_str())
}

/// Recognizes the common web-novel chapter heading styles.
///
/// Conservative on purpose: the line must be short, must not end like a
/// sentence, and must match a structural keyword plus a number/name.
fn heading_title(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let char_count = trimmed.chars().count();
    if !(2..=72).contains(&char_count) {
        return None;
    }
    if matches!(
        trimmed.chars().next_back()?,
        '.' | ',' | '!' | '?' | ';' | '。' | '，' | '！' | '？' | '；' | '…'
    ) {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    const STRUCTURAL: &[&str] = &[
        "chapter",
        "capítulo",
        "capitulo",
        "chapitre",
        "kapitel",
        "part",
        "book",
        "volume",
        "act",
        "scene",
    ];
    for keyword in STRUCTURAL {
        if let Some(rest) = lower.strip_prefix(keyword) {
            let rest = rest.trim_start_matches([' ', ':', '—', '-', '·']);
            let first = rest.chars().next()?;
            if first.is_ascii_digit() || is_roman_numeral(rest) || starts_with_number_word(rest) {
                return Some(trimmed.to_string());
            }
        }
    }
    const STANDALONE: &[&str] = &[
        "prologue",
        "epilogue",
        "interlude",
        "foreword",
        "afterword",
        "preface",
        "introduction",
        "appendix",
        "序章",
        "終章",
        "プロローグ",
        "エピローグ",
        "間章",
        "番外編",
    ];
    for keyword in STANDALONE {
        if lower.starts_with(keyword) || trimmed.starts_with(keyword) {
            return Some(trimmed.to_string());
        }
    }
    // CJK chapter headings: 第12章 / 第三章 / 第1話 / 第二回 …
    if let Some(rest) = trimmed.strip_prefix('第') {
        let chars: Vec<char> = rest.chars().take(12).collect();
        if chars.iter().any(|ch| {
            matches!(
                ch,
                '章' | '节' | '節' | '回' | '卷' | '部' | '篇' | '話' | '话'
            )
        }) {
            return Some(trimmed.to_string());
        }
    }
    None
}

fn paragraphs_into_html(paragraphs: &[String]) -> String {
    let mut html = String::new();
    for paragraph in paragraphs {
        let text = normalize_text(paragraph);
        if text.is_empty() {
            continue;
        }
        html.push_str("<p>");
        html.push_str(&escape_html(&text));
        html.push_str("</p>");
    }
    html
}

/// Splits decoded plain text into chapter drafts.
fn split_plain_text(source: &str) -> (PlainMetadata, Vec<TextChapterDraft>) {
    let normalized = source.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.lines().collect();
    let metadata = strip_plain_metadata(&lines);
    let mut drafts: Vec<TextChapterDraft> = Vec::new();
    let mut current = TextChapterDraft {
        title: None,
        paragraphs: Vec::new(),
    };
    let mut paragraph = String::new();
    let mut pending_blank = false;

    let flush_paragraph = |paragraph: &mut String, current: &mut TextChapterDraft| {
        let trimmed = paragraph.trim();
        if !trimmed.is_empty() {
            current.paragraphs.push(trimmed.to_string());
        }
        paragraph.clear();
    };

    for line in lines.iter().skip(metadata.body_from_line) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            pending_blank = true;
            continue;
        }
        if trimmed.len() <= 160
            && let Some(title) = heading_title(trimmed)
        {
            flush_paragraph(&mut paragraph, &mut current);
            if !current.paragraphs.is_empty() || current.title.is_some() {
                drafts.push(current);
            }
            current = TextChapterDraft {
                title: Some(title),
                paragraphs: Vec::new(),
            };
            pending_blank = false;
            continue;
        }
        if pending_blank && !paragraph.is_empty() {
            flush_paragraph(&mut paragraph, &mut current);
        }
        if paragraph.is_empty() {
            paragraph.push_str(trimmed);
        } else {
            paragraph.push(' ');
            paragraph.push_str(trimmed);
        }
        pending_blank = false;
    }
    flush_paragraph(&mut paragraph, &mut current);
    if !current.paragraphs.is_empty() || current.title.is_some() {
        drafts.push(current);
    }
    (metadata, drafts)
}

/// Parses plain text bytes into the intermediate model.
pub(crate) fn parse_plain_bytes(bytes: &[u8]) -> FormatResult<TextBook> {
    let source = decode_text(bytes);
    let (metadata, drafts) = split_plain_text(&source);
    let mut book = TextBook::new(FORMAT_TXT);
    book.title = metadata.title;
    book.author = metadata.author;
    let mut chapters = Vec::new();
    for draft in drafts {
        let html = paragraphs_into_html(&draft.paragraphs);
        if html.trim().is_empty() {
            continue;
        }
        chapters.push(make_chapter(draft.title, None, &html));
    }
    if chapters.is_empty() {
        return Err(text_error(FORMAT_TXT, "text file has no readable content"));
    }
    book.chapters = chapters;
    book.finalize()
}

/// Parses a `.txt` file.
pub(crate) fn parse_plain_file(path: &Path) -> FormatResult<TextBook> {
    let bytes = markup::read_file_capped(path, MAX_TEXT_BYTES)?;
    let mut book = parse_plain_bytes(&bytes)?;
    if book.title.is_none() {
        book.title = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .and_then(|stem| clean_meta(&stem));
    }
    Ok(book)
}

/// `.txt` plain-text adapter.
#[derive(Debug, Default, Clone, Copy)]
pub struct PlainTextAdapter;

#[async_trait::async_trait]
impl FormatAdapter for PlainTextAdapter {
    fn format_id(&self) -> &'static str {
        FORMAT_TXT
    }

    fn pipeline(&self) -> RenderPipeline {
        RenderPipeline::Text
    }

    async fn inspect(&self, path: &Path) -> FormatResult<InspectedWork> {
        markup::inspect_text(path, parse_plain_file).await
    }

    async fn read_chapter(
        &self,
        work: &WorkRecord,
        chapter_idx: u32,
    ) -> FormatResult<SanitizedChapter> {
        markup::read_text_chapter(work, chapter_idx, parse_plain_file).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp_txt(name: &str, bytes: &[u8]) -> tempfile::NamedTempFile {
        let mut file = tempfile::Builder::new()
            .suffix(name)
            .tempfile()
            .expect("temp file");
        file.write_all(bytes).expect("write fixture");
        file
    }

    fn sample_utf8() -> &'static str {
        "Title: The Plain Book\nAuthor: T. Author\n\nPrologue\n\nIt was a dark night.\n\nChapter 1\n\nFirst chapter paragraph.\n\nSecond paragraph.\n\nChapter 2: The Return\n\nAnother chapter here.\n"
    }

    #[test]
    fn plain_text_extracts_metadata_and_splits_chapters() {
        let book = parse_plain_bytes(sample_utf8().as_bytes()).expect("parse txt");
        assert_eq!(book.format_id, "txt");
        assert_eq!(book.title.as_deref(), Some("The Plain Book"));
        assert_eq!(book.author.as_deref(), Some("T. Author"));
        assert_eq!(book.chapters.len(), 3);
        assert_eq!(book.chapters[0].title.as_deref(), Some("Prologue"));
        assert_eq!(book.chapters[1].title.as_deref(), Some("Chapter 1"));
        assert_eq!(
            book.chapters[2].title.as_deref(),
            Some("Chapter 2: The Return")
        );
        assert!(
            book.chapters[1]
                .html
                .contains("<p>First chapter paragraph.</p>")
        );
        assert_eq!(book.chapters[1].blocks.len(), 2);
        assert_eq!(book.toc.len(), 3);
        assert_eq!(book.toc[2].chapter_idx, 3);
    }

    #[test]
    fn plain_text_detects_shift_jis_and_cjk_chapters() {
        let source = "第1章 始まり\n\nこれは物語の始まりです。\n\n第2章 続き\n\n次の章です。\n";
        let (encoded, _, _) = encoding_rs::SHIFT_JIS.encode(source);
        let book = parse_plain_bytes(&encoded).expect("parse shift-jis txt");
        assert_eq!(book.chapters.len(), 2);
        assert_eq!(book.chapters[0].title.as_deref(), Some("第1章 始まり"));
        assert!(book.chapters[0].html.contains("これは物語の始まりです。"));
        assert!(book.chapters[1].html.contains("次の章です。"));
    }

    #[test]
    fn plain_text_detects_utf16le_with_and_without_bom() {
        let source = "Chapter 1\n\nUTF sixteen text.\n";
        let mut with_bom = vec![0xFF, 0xFE];
        for unit in source.encode_utf16() {
            with_bom.extend_from_slice(&unit.to_le_bytes());
        }
        let book = parse_plain_bytes(&with_bom).expect("parse utf16 bom");
        assert_eq!(book.chapters.len(), 1);
        assert!(book.chapters[0].html.contains("UTF sixteen text."));

        let mut bomless = Vec::new();
        for unit in source.encode_utf16() {
            bomless.extend_from_slice(&unit.to_le_bytes());
        }
        let book = parse_plain_bytes(&bomless).expect("parse utf16 bomless");
        assert_eq!(book.chapters[0].title.as_deref(), Some("Chapter 1"));
    }

    #[test]
    fn plain_text_does_not_treat_sentences_as_headings() {
        let source =
            "Chapter 1 was long ago.\n\nChapter 2 is here.\n\nThe part we played was small.\n";
        let book = parse_plain_bytes(source.as_bytes()).expect("parse");
        assert_eq!(book.chapters.len(), 1);
        assert!(book.chapters[0].html.contains("Chapter 1 was long ago."));
    }

    #[test]
    fn plain_text_single_chapter_without_headings_and_escaped_markup() {
        let source = "Just one <script>alert(1)</script> paragraph.\n\nAnd another & more.\n";
        let book = parse_plain_bytes(source.as_bytes()).expect("parse");
        assert_eq!(book.chapters.len(), 1);
        let html = &book.chapters[0].html;
        assert!(!html.contains("<script"));
        assert!(html.contains("&lt;script&gt;"));
        assert!(html.contains("And another &amp; more."));
        assert_eq!(book.chapters[0].blocks.len(), 2);
    }

    #[test]
    fn adapter_inspect_and_read_chapter() {
        let file = temp_txt(".txt", sample_utf8().as_bytes());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let adapter = PlainTextAdapter;
        let inspected = runtime
            .block_on(adapter.inspect(file.path()))
            .expect("inspect");
        assert_eq!(inspected.format_id, "txt");
        assert_eq!(inspected.chapter_count, 3);
        let work = WorkRecord::new("w", "txt", RenderPipeline::Text, file.path());
        let chapter = runtime
            .block_on(adapter.read_chapter(&work, 2))
            .expect("chapter");
        assert_eq!(chapter.title, "Chapter 1");
        assert!(chapter.html.contains("First chapter paragraph."));
    }
}
