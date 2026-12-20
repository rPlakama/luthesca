//! Prompt construction with context-aware sliding window, fiction metadata
//! glossary injection, preset-aware style, and segment marker framing.

use std::fmt;

use super::languages::Language;
use super::presets::EngineFamily;

/// Fiction metadata extracted from `ao3_works` and injected into the prompt
/// (capped to ~500 tokens / ~2000 chars) to preserve character/fandom names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkMetadataContext {
    pub title: String,
    pub fandoms: Vec<String>,
    pub characters: Vec<String>,
    pub relationships: Vec<String>,
}

impl WorkMetadataContext {
    /// Formats a compact metadata reference block capped at ~2000 chars (~500 tokens).
    pub fn format_capped(&self) -> Option<String> {
        let mut parts = Vec::new();
        if !self.title.trim().is_empty() {
            parts.push(format!("Work Title: {}", self.title.trim()));
        }
        if !self.fandoms.is_empty() {
            parts.push(format!("Fandoms: {}", self.fandoms.join(", ")));
        }
        if !self.characters.is_empty() {
            parts.push(format!("Characters: {}", self.characters.join(", ")));
        }
        if !self.relationships.is_empty() {
            parts.push(format!("Relationships: {}", self.relationships.join(", ")));
        }
        if parts.is_empty() {
            return None;
        }
        let joined = parts.join(" | ");
        const MAX_CHARS: usize = 2_000;
        if joined.chars().count() <= MAX_CHARS {
            Some(joined)
        } else {
            let truncated: String = joined.chars().take(MAX_CHARS - 1).collect();
            Some(format!("{truncated}…"))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchPrompt {
    pub system: String,
    pub user: String,
}

/// Extracts the last 1–2 sentences of `previous_block_html` as a read-only
/// sliding-window context snippet (capped to ~320 chars).
pub fn tail_context_sentences(previous_block_html: &str) -> Option<String> {
    let text = super::html::text_of(previous_block_html);
    let trimmed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if trimmed.is_empty() {
        return None;
    }
    let sentences: Vec<&str> = trimmed
        .split_inclusive(['.', '!', '?', '。', '！', '？'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let tail = if sentences.len() <= 2 {
        trimmed
    } else {
        sentences[sentences.len() - 2..].join(" ")
    };
    const MAX_CTX_CHARS: usize = 320;
    if tail.chars().count() <= MAX_CTX_CHARS {
        Some(tail)
    } else {
        let skipped = tail.chars().count() - MAX_CTX_CHARS;
        Some(tail.chars().skip(skipped).collect())
    }
}

/// Builds system and user prompts for one batch of HTML blocks.
#[allow(
    clippy::too_many_arguments,
    reason = "explicit prompt parameters avoid hidden state"
)]
pub fn build(
    family: EngineFamily,
    source_hint: Option<&str>,
    target: &Language,
    blocks: &[String],
    nonce: &str,
    prev_context: Option<&str>,
    work_meta: Option<&WorkMetadataContext>,
    glossary: &[(String, String)],
    strict: bool,
) -> BatchPrompt {
    let single = blocks.len() == 1;
    let source = match source_hint.map(str::trim).filter(|n| !n.is_empty()) {
        Some(name) => format!("from {name}"),
        None => "from the source language".to_string(),
    };
    let target_name = target.prompt_name();

    let mut system = match family {
        EngineFamily::Inference => {
            if single {
                format!(
                    "You are a professional literary translator working on fan fiction. \
                     Translate the user's text {source} into {target_name}. \
                     Preserve literary voice, pacing, tone, register, characterization, names, \
                     honorifics, profanity, and formatting. Keep every HTML tag and attribute \
                     (<em>, <strong>, <br>, <hr>, <a>, etc.) exactly as it appears and translate \
                     only the text between tags. Never translate URLs or work ids. Output only \
                     the translated HTML."
                )
            } else {
                format!(
                    "You are a professional literary translator working on fan fiction. \
                     Translate the user's text {source} into {target_name}. \
                     Preserve literary voice, pacing, tone, register, characterization, names, \
                     honorifics, profanity, and formatting. Keep every HTML tag and attribute \
                     (<em>, <strong>, <br>, <hr>, <a>, etc.) exactly as it appears and translate \
                     only the text between tags. Never translate URLs, work ids, or segment \
                     markers. Output only the translated segments."
                )
            }
        }
        EngineFamily::Local => {
            if single {
                format!(
                    "Translate the following HTML {source} into {target_name}. \
                     Keep all HTML tags and attributes unchanged. Output only the translated HTML."
                )
            } else {
                format!(
                    "Translate each numbered HTML segment {source} into {target_name}. \
                     Keep all HTML tags, attributes, and segment markers unchanged. Output only \
                     the translated segments."
                )
            }
        }
    };

    if strict {
        if single {
            system.push_str(
                " Retry: preserve every HTML tag (<em>, <strong>, <br>, <hr>, <a>) and attribute \
                 with balanced opening/closing tags, and return only the translated block.",
            );
        } else {
            system.push_str(
                " Retry: return every segment marker exactly once in order, preserving every \
                 HTML tag and attribute.",
            );
        }
    }

    if let Some(meta_text) = work_meta.and_then(WorkMetadataContext::format_capped) {
        system.push_str(" Story metadata (keep character/fandom names consistent): ");
        system.push_str(&meta_text);
        system.push('.');
    }

    if !glossary.is_empty() {
        system.push_str(" Preferred term translations: ");
        for (idx, (term, trans)) in glossary.iter().take(200).enumerate() {
            if idx > 0 {
                system.push_str("; ");
            }
            system.push_str(&format!("{term} → {trans}"));
        }
        system.push('.');
    }

    let mut user = String::new();
    if let Some(ctx) = prev_context.map(str::trim).filter(|c| !c.is_empty()) {
        user.push_str(&format!(
            "[Context from previous paragraph (do not translate or repeat): {ctx}]\n\n"
        ));
    }
    if single {
        user.push_str("Translate the following HTML block.\n");
    } else {
        user.push_str(
            "Translate each numbered segment below. Keep the exact segment markers in order.\n",
        );
    }
    if let Some(name) = source_hint.map(str::trim).filter(|n| !n.is_empty()) {
        user.push_str(&format!("Declared source language: {name}.\n"));
    }
    user.push('\n');
    if single {
        user.push_str(blocks[0].trim());
    } else {
        for (idx, block) in blocks.iter().enumerate() {
            user.push_str(&marker(nonce, idx + 1));
            user.push('\n');
            user.push_str(block.trim());
            user.push_str("\n\n");
        }
    }
    BatchPrompt { system, user }
}

pub fn marker(nonce: &str, number: usize) -> String {
    format!("[[[SEG:{nonce}:{number}]]]")
}

pub(crate) fn contains_segment_marker(text: &str) -> bool {
    text.contains("[[[SEG:") || text.contains("[[SEG:")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BatchParseError {
    NoSegments { expected: usize },
    WrongCount { got: usize, expected: usize },
    OutOfRange { number: usize, expected: usize },
    Duplicate { number: usize },
    EmptySegment { number: usize },
    EmptySingle,
    UnexpectedMarker,
}

impl fmt::Display for BatchParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSegments { expected } => {
                write!(f, "no segment markers found (expected {expected})")
            }
            Self::WrongCount { got, expected } => write!(f, "got {got} of {expected} segments"),
            Self::OutOfRange { number, expected } => {
                write!(
                    f,
                    "out-of-range segment #{number} (expected 1..={expected})"
                )
            }
            Self::Duplicate { number } => write!(f, "repeated segment #{number}"),
            Self::EmptySegment { number } => write!(f, "empty segment #{number}"),
            Self::EmptySingle => write!(f, "empty response"),
            Self::UnexpectedMarker => {
                write!(f, "unexpected segment marker in single-block response")
            }
        }
    }
}

pub fn parse_response_detailed(
    content: &str,
    expected: usize,
    nonce: &str,
) -> std::result::Result<Vec<String>, BatchParseError> {
    let mut markers: Vec<(usize, usize, usize)> = Vec::new();
    let mut cursor = 0usize;
    while let Some((start, end, number)) = find_next_marker(content, cursor, nonce) {
        markers.push((start, end, number));
        cursor = end;
    }

    if markers.is_empty() {
        if expected == 1 {
            let trimmed = content.trim();
            if trimmed.is_empty() {
                return Err(BatchParseError::EmptySingle);
            }
            if contains_segment_marker(trimmed) {
                return Err(BatchParseError::UnexpectedMarker);
            }
            return Ok(vec![trimmed.to_string()]);
        }
        return Err(BatchParseError::NoSegments { expected });
    }

    let mut found: Vec<(usize, String)> = Vec::with_capacity(markers.len());
    for idx in 0..markers.len() {
        let (_, body_start, number) = markers[idx];
        let body_end = markers
            .get(idx + 1)
            .map_or(content.len(), |&(next_start, _, _)| next_start);
        let body = content[body_start..body_end].trim().to_string();
        if body.is_empty() {
            return Err(BatchParseError::EmptySegment { number });
        }
        found.push((number, body));
    }

    let mut ordered: Vec<Option<String>> = vec![None; expected];
    for (number, body) in &found {
        if !(1..=expected).contains(number) {
            return Err(BatchParseError::OutOfRange {
                number: *number,
                expected,
            });
        }
        let slot = &mut ordered[*number - 1];
        if slot.is_some() {
            return Err(BatchParseError::Duplicate { number: *number });
        }
        *slot = Some(body.clone());
    }

    if found.len() != expected {
        return Err(BatchParseError::WrongCount {
            got: found.len(),
            expected,
        });
    }

    ordered
        .into_iter()
        .collect::<Option<Vec<String>>>()
        .ok_or(BatchParseError::WrongCount {
            got: found.len(),
            expected,
        })
}

fn find_next_marker(content: &str, mut from: usize, nonce: &str) -> Option<(usize, usize, usize)> {
    while let Some(rel) = content[from..].find("[[") {
        let marker_start = from + rel;
        if let Some((marker_end, number)) = parse_marker_at(content, marker_start, nonce) {
            return Some((marker_start, marker_end, number));
        }
        from = marker_start + 2;
    }
    None
}

fn parse_marker_at(content: &str, start: usize, nonce: &str) -> Option<(usize, usize)> {
    let rest = content[start..].strip_prefix("[[")?;
    let rest = rest.strip_prefix('[').unwrap_or(rest);
    let rest = skip_hspace(rest).strip_prefix("SEG")?;
    let rest = skip_hspace(rest).strip_prefix(':')?;
    let rest = skip_hspace(rest).strip_prefix(nonce)?;
    let rest = skip_hspace(rest).strip_prefix(':')?;
    let rest = skip_hspace(rest);
    let digits_len = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits_len == 0 {
        return None;
    }
    let number = rest[..digits_len].parse::<usize>().ok()?;
    let rest = skip_hspace(&rest[digits_len..]).strip_prefix("]]")?;
    let rest = rest.strip_prefix(']').unwrap_or(rest);
    let marker_end = content.len() - rest.len();
    Some((marker_end, number))
}

fn skip_hspace(text: &str) -> &str {
    text.trim_start_matches([' ', '\t'])
}

pub fn single_batches(len: usize) -> Vec<Vec<usize>> {
    (0..len).map(|i| vec![i]).collect()
}

pub fn batches(blocks: &[String], max_chars: usize) -> Vec<Vec<usize>> {
    let max_chars = max_chars.max(1);
    let mut batches = Vec::new();
    let mut current: Vec<usize> = Vec::new();
    let mut current_chars = 0usize;
    for (idx, block) in blocks.iter().enumerate() {
        let chars = super::html::effective_len(&super::html::text_of(block));
        if !current.is_empty()
            && (current_chars + chars > max_chars
                || current.len() >= crate::consts::TRANSLATION_MAX_BATCH_BLOCKS)
        {
            batches.push(std::mem::take(&mut current));
            current_chars = 0;
        }
        current.push(idx);
        current_chars += chars;
    }
    if !current.is_empty() {
        batches.push(current);
    }
    batches
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::translate::languages::by_code;

    #[test]
    fn context_window_and_metadata_glossary_are_injected() {
        let prev = "<p>First sentence. Second sentence! Third sentence?</p>";
        let ctx = tail_context_sentences(prev).unwrap();
        assert_eq!(ctx, "Second sentence! Third sentence?");

        let meta = WorkMetadataContext {
            title: "The Clockwork Ferry".into(),
            fandoms: vec!["Original Work".into()],
            characters: vec!["Alice".into(), "Bob".into()],
            relationships: vec!["Alice/Bob".into()],
        };
        let prompt = build(
            EngineFamily::Inference,
            Some("English"),
            by_code("pt-BR").unwrap(),
            &["<p>Hello <em>Alice</em>.</p>".into()],
            "n1",
            Some(&ctx),
            Some(&meta),
            &[("Ferry".into(), "Balsa".into())],
            false,
        );
        assert!(prompt.user.contains("[Context from previous paragraph"));
        assert!(prompt.user.contains("Second sentence! Third sentence?"));
        assert!(prompt.system.contains("The Clockwork Ferry"));
        assert!(prompt.system.contains("Alice/Bob"));
        assert!(prompt.system.contains("Ferry → Balsa"));
        assert!(prompt.system.contains("literary translator"));

        let local_prompt = build(
            EngineFamily::Local,
            Some("English"),
            by_code("pt-BR").unwrap(),
            &["<p>Hello.</p>".into()],
            "n1",
            None,
            None,
            &[],
            false,
        );
        assert!(!local_prompt.system.contains("literary translator"));
    }
}
