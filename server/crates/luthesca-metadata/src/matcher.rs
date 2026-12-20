//! Deterministic external-ID extraction, title normalization, and fuzzy match scoring.

use std::collections::HashSet;

use crate::types::{ExternalId, MatchQuery, MediaKind, MetadataCandidate, ProviderId};

/// Default minimum confidence required for automatic matching.
pub const DEFAULT_AUTO_MATCH_THRESHOLD: f64 = 0.90;

/// Minimum score gap between candidate #1 and candidate #2 to avoid ambiguous auto-matches.
pub const DEFAULT_AMBIGUITY_MARGIN: f64 = 0.08;

/// Outcome of evaluating a list of scored candidates against the auto-match gate.
#[derive(Debug, Clone)]
pub enum MatchDecision {
    /// Confident unambiguous match ready to apply automatically.
    AutoMatch(Box<MetadataCandidate>),
    /// One or more plausible candidates exist, but confidence or margin was too low.
    NeedsReview(Vec<MetadataCandidate>),
    /// No plausible candidates found.
    NotFound,
}

/// Parses a direct provider URL, folder tag (`[alid-30002]`, `[md-...]`, `[isbn-...]`),
/// or bare `provider:id` string into a typed [`ExternalId`].
#[must_use]
pub fn parse_magic_input(raw: &str) -> Option<ExternalId> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    // 1. Direct provider URLs
    if let Some(ext) = extract_ids_from_text(trimmed).into_iter().next() {
        return Some(ext);
    }

    // 2. Explicit `provider:id` shorthand (e.g., `anilist:30002`, `isbn:978...`)
    if let Some((prefix, rest)) = trimmed.split_once(':') {
        let rest = rest.trim();
        if !rest.is_empty() {
            if prefix.eq_ignore_ascii_case("isbn") {
                if let Some(isbn) = normalize_isbn(rest) {
                    return Some(ExternalId {
                        provider: "isbn".to_owned(),
                        external_id: isbn,
                        url: None,
                    });
                }
            } else if let Some(provider) = ProviderId::parse(prefix) {
                return Some(ExternalId {
                    provider: provider.as_str().to_owned(),
                    external_id: rest.to_owned(),
                    url: None,
                });
            }
        }
    }

    // 3. Bare ISBN-10 / ISBN-13
    if let Some(isbn) = normalize_isbn(trimmed) {
        return Some(ExternalId {
            provider: "isbn".to_owned(),
            external_id: isbn,
            url: None,
        });
    }

    None
}

/// Extracts provider URLs and Jellyfin-style bracketed IDs (`[alid-30002]`, `[md-<uuid>]`,
/// `[mu-1234]`, `[rdb-123]`, `[olid-OL123W]`, `[isbn-978...]`) from free text or folder paths.
#[must_use]
pub fn extract_ids_from_text(text: &str) -> Vec<ExternalId> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    // URL patterns
    for token in
        text.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '"' | '\'' | '<' | '>'))
    {
        let clean = token.trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']' | '.'));
        if clean.is_empty() {
            continue;
        }
        let lower = clean.to_ascii_lowercase();
        let parsed = if let Some(id) = path_segment_after(&lower, clean, "anilist.co/manga/") {
            digits_only(id).map(|d| (ProviderId::Anilist.as_str(), d, Some(clean.to_owned())))
        } else if let Some(id) = path_segment_after(&lower, clean, "mangadex.org/title/") {
            uuid_like(id).map(|u| (ProviderId::Mangadex.as_str(), u, Some(clean.to_owned())))
        } else if let Some(id) = path_segment_after(&lower, clean, "mangaupdates.com/series/") {
            alnum_id(id).map(|s| (ProviderId::Mangaupdates.as_str(), s, Some(clean.to_owned())))
        } else if let Some(id) = path_segment_after(&lower, clean, "ranobedb.org/series/") {
            digits_only(id).map(|d| (ProviderId::Ranobedb.as_str(), d, Some(clean.to_owned())))
        } else if let Some(id) = path_segment_after(&lower, clean, "openlibrary.org/works/") {
            alnum_id(id).map(|s| (ProviderId::Openlibrary.as_str(), s, Some(clean.to_owned())))
        } else if let Some(id) = path_segment_after(&lower, clean, "hardcover.app/books/") {
            slug_id(id).map(|s| (ProviderId::Hardcover.as_str(), s, Some(clean.to_owned())))
        } else {
            None
        };
        if let Some((provider, id, url)) = parsed
            && seen.insert((provider.to_owned(), id.clone()))
        {
            out.push(ExternalId {
                provider: provider.to_owned(),
                external_id: id,
                url,
            });
        }
    }

    // Bracketed folder tags: `[alid-30002]`, `[md-uuid]`, `[mu-123]`, `[rdb-42]`, `[olid-OL123W]`, `[isbn-978...]`
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '['
            && let Some(end) = chars[i + 1..].iter().position(|&c| c == ']')
        {
            let inner: String = chars[i + 1..i + 1 + end].iter().collect();
            if let Some((prefix, val)) = inner.split_once('-').or_else(|| inner.split_once(':')) {
                let val = val.trim();
                if prefix.eq_ignore_ascii_case("isbn") {
                    if let Some(isbn) = normalize_isbn(val)
                        && seen.insert(("isbn".to_owned(), isbn.clone()))
                    {
                        out.push(ExternalId {
                            provider: "isbn".to_owned(),
                            external_id: isbn,
                            url: None,
                        });
                    }
                } else if let Some(provider) = ProviderId::parse(prefix)
                    && !val.is_empty()
                    && val.len() <= 80
                    && seen.insert((provider.as_str().to_owned(), val.to_owned()))
                {
                    out.push(ExternalId {
                        provider: provider.as_str().to_owned(),
                        external_id: val.to_owned(),
                        url: None,
                    });
                }
            }
            i += end + 2;
            continue;
        }
        i += 1;
    }

    out
}

/// Validates and normalizes an ISBN-10 or ISBN-13 string (strips hyphens/spaces/`urn:isbn:`).
#[must_use]
pub fn normalize_isbn(raw: &str) -> Option<String> {
    let cleaned = raw
        .trim()
        .strip_prefix("urn:isbn:")
        .or_else(|| raw.trim().strip_prefix("URN:ISBN:"))
        .unwrap_or(raw.trim());
    let digits: String = cleaned
        .chars()
        .filter(|c| c.is_ascii_digit() || matches!(c, 'X' | 'x'))
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if digits.len() == 13 && digits.chars().all(|c| c.is_ascii_digit()) && valid_isbn13(&digits) {
        return Some(digits);
    }
    if digits.len() == 10 && valid_isbn10(&digits) {
        return Some(digits);
    }
    None
}

fn valid_isbn13(s: &str) -> bool {
    let sum: u32 = s
        .bytes()
        .enumerate()
        .map(|(i, b)| {
            let d = u32::from(b - b'0');
            if i % 2 == 0 { d } else { d * 3 }
        })
        .sum();
    sum.is_multiple_of(10)
}

fn valid_isbn10(s: &str) -> bool {
    let mut sum = 0u32;
    for (i, b) in s.bytes().enumerate() {
        let val = if b == b'X' && i == 9 {
            10
        } else if b.is_ascii_digit() {
            u32::from(b - b'0')
        } else {
            return false;
        };
        sum += val * (10 - u32::try_from(i).unwrap_or(0));
    }
    sum.is_multiple_of(11)
}

/// Normalizes a title for fuzzy comparison: strips `[...]`/`(...)` noise, volume/chapter
/// suffixes, punctuation, macrons, and leading articles.
#[must_use]
pub fn normalize_title(raw: &str) -> String {
    let stripped = strip_bracket_groups(raw);
    let mut folded = String::with_capacity(stripped.len());
    for ch in stripped.chars() {
        let mapped = match ch {
            'ō' | 'Ō' | 'ô' | 'Ô' | 'ö' | 'Ö' => 'o',
            'ū' | 'Ū' | 'û' | 'Û' | 'ü' | 'Ü' => 'u',
            'ā' | 'Ā' | 'â' | 'Â' | 'ä' | 'Ä' => 'a',
            'ē' | 'Ē' | 'ê' | 'Ê' | 'ë' | 'Ë' => 'e',
            'ī' | 'Ī' | 'î' | 'Î' | 'ï' | 'Ï' => 'i',
            '’' | '‘' | '\'' => continue,
            c if c.is_alphanumeric() => {
                for lc in c.to_lowercase() {
                    folded.push(lc);
                }
                continue;
            }
            _ => ' ',
        };
        folded.push(mapped);
    }

    let mut tokens: Vec<&str> = folded.split_whitespace().collect();
    // Drop trailing volume/chapter markers: `vol 01`, `v01`, `ch 12`, `book 1`
    while tokens.len() >= 2 {
        let last = tokens[tokens.len() - 1];
        let prev = tokens[tokens.len() - 2];
        let last_is_num = last.chars().all(|c| c.is_ascii_digit());
        if last_is_num
            && matches!(
                prev,
                "vol" | "volume" | "v" | "ch" | "chapter" | "c" | "book" | "part"
            )
        {
            tokens.truncate(tokens.len() - 2);
            continue;
        }
        if (last.starts_with('v') || last.starts_with('c'))
            && last.len() >= 2
            && last[1..].chars().all(|c| c.is_ascii_digit())
        {
            tokens.pop();
            continue;
        }
        break;
    }

    if let Some(&first) = tokens.first()
        && tokens.len() > 1
        && matches!(first, "the" | "a" | "an")
    {
        tokens.remove(0);
    }
    tokens.join(" ")
}

/// Scores a single candidate against `query` in `0.0..=1.0`.
#[must_use]
pub fn score_candidate(query: &MatchQuery, candidate: &MetadataCandidate) -> f64 {
    // Deterministic external ID match = 1.0
    for ext in &query.external_ids {
        if ext.provider == candidate.provider.as_str() && ext.external_id == candidate.external_id {
            return 1.0;
        }
        if candidate
            .external_ids
            .iter()
            .any(|c| c.provider == ext.provider && c.external_id == ext.external_id)
        {
            return 1.0;
        }
    }

    let mut query_titles = vec![normalize_title(&query.title)];
    for alt in &query.alt_titles {
        let n = normalize_title(alt);
        if !n.is_empty() && !query_titles.contains(&n) {
            query_titles.push(n);
        }
    }

    let mut cand_titles = vec![normalize_title(&candidate.title)];
    for alt in &candidate.alt_titles {
        let n = normalize_title(alt);
        if !n.is_empty() && !cand_titles.contains(&n) {
            cand_titles.push(n);
        }
    }

    let mut best_title = 0.0_f64;
    for qt in &query_titles {
        if qt.is_empty() {
            continue;
        }
        for ct in &cand_titles {
            if ct.is_empty() {
                continue;
            }
            if qt == ct {
                best_title = 1.0;
                break;
            }
            let jw = jaro_winkler(qt, ct);
            let ts = token_set_similarity(qt, ct);
            let combined = (jw * 0.55) + (ts * 0.45);
            if combined > best_title {
                best_title = combined;
            }
        }
    }

    let mut score = best_title * 0.92;

    // Media-kind alignment (crucial to distinguish Light Novel vs Manga of the same name)
    if let (Some(wanted), Some(hint)) = (query.media_kind, candidate.format_hint.as_deref()) {
        let h = hint.to_ascii_lowercase();
        let matches_kind = match wanted {
            MediaKind::Manga => matches!(
                h.as_str(),
                "manga" | "manhwa" | "manhua" | "one_shot" | "doujinshi"
            ),
            MediaKind::Novel => {
                matches!(h.as_str(), "novel" | "light_novel" | "web_novel" | "book")
            }
            MediaKind::Book => matches!(h.as_str(), "book" | "novel" | "light_novel"),
        };
        if matches_kind {
            score += 0.08;
        } else {
            score -= 0.18;
        }
    } else {
        score += 0.04;
    }

    // Author overlap bonus
    if let (Some(qa), Some(ca)) = (query.author.as_deref(), candidate.author.as_deref()) {
        let qa_n = normalize_title(qa);
        let ca_n = normalize_title(ca);
        if !qa_n.is_empty() && !ca_n.is_empty() && token_set_similarity(&qa_n, &ca_n) >= 0.5 {
            score += 0.06;
        }
    }

    // Release year tie-breaker
    if let (Some(qy), Some(cy)) = (query.year, candidate.release_year)
        && (qy - cy).abs() <= 1
    {
        score += 0.04;
    }

    score.clamp(0.0, 1.0)
}

/// Scores, sorts descending, and decides whether the top candidate clears the auto-match gate.
#[must_use]
pub fn evaluate_candidates(
    query: &MatchQuery,
    mut candidates: Vec<MetadataCandidate>,
    threshold: f64,
) -> MatchDecision {
    if candidates.is_empty() {
        return MatchDecision::NotFound;
    }
    for cand in &mut candidates {
        cand.confidence = score_candidate(query, cand);
    }
    candidates.sort_by(|a, b| {
        b.confidence
            .partial_cmp(&a.confidence)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let top = &candidates[0];
    if top.confidence >= 0.999 {
        return MatchDecision::AutoMatch(Box::new(top.clone()));
    }
    if top.confidence >= threshold {
        let second = candidates.get(1).map_or(0.0, |c| c.confidence);
        if top.confidence - second >= DEFAULT_AMBIGUITY_MARGIN {
            return MatchDecision::AutoMatch(Box::new(top.clone()));
        }
        return MatchDecision::NeedsReview(candidates.into_iter().take(5).collect());
    }
    if top.confidence >= 0.55 {
        return MatchDecision::NeedsReview(candidates.into_iter().take(5).collect());
    }
    MatchDecision::NotFound
}

/// Pure-Rust Jaro-Winkler similarity (`0.0..=1.0`).
#[must_use]
pub fn jaro_winkler(a: &str, b: &str) -> f64 {
    if a == b {
        return 1.0;
    }
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let (a_len, b_len) = (a_chars.len(), b_chars.len());
    if a_len == 0 || b_len == 0 {
        return 0.0;
    }

    let match_dist = (a_len.max(b_len) / 2).saturating_sub(1);
    let mut a_matched = vec![false; a_len];
    let mut b_matched = vec![false; b_len];
    let mut matches = 0usize;

    for i in 0..a_len {
        let start = i.saturating_sub(match_dist);
        let end = (i + match_dist + 1).min(b_len);
        for j in start..end {
            if !b_matched[j] && a_chars[i] == b_chars[j] {
                a_matched[i] = true;
                b_matched[j] = true;
                matches += 1;
                break;
            }
        }
    }
    if matches == 0 {
        return 0.0;
    }

    let mut transpositions = 0usize;
    let mut k = 0usize;
    for i in 0..a_len {
        if a_matched[i] {
            while !b_matched[k] {
                k += 1;
            }
            if a_chars[i] != b_chars[k] {
                transpositions += 1;
            }
            k += 1;
        }
    }

    let m = matches as f64;
    let jaro =
        (m / a_len as f64 + m / b_len as f64 + (m - (transpositions as f64 / 2.0)) / m) / 3.0;
    let prefix = a_chars
        .iter()
        .zip(b_chars.iter())
        .take(4)
        .take_while(|(x, y)| x == y)
        .count() as f64;
    (jaro + prefix * 0.1 * (1.0 - jaro)).min(1.0)
}

/// Token-set Jaccard similarity (`0.0..=1.0`).
#[must_use]
pub fn token_set_similarity(a: &str, b: &str) -> f64 {
    let set_a: HashSet<&str> = a.split_whitespace().collect();
    let set_b: HashSet<&str> = b.split_whitespace().collect();
    if set_a.is_empty() || set_b.is_empty() {
        return 0.0;
    }
    let intersection = set_a.intersection(&set_b).count() as f64;
    let union = set_a.union(&set_b).count() as f64;
    intersection / union
}

fn strip_bracket_groups(raw: &str) -> String {
    let chars: Vec<char> = raw.chars().collect();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0;
    while i < chars.len() {
        let close = match chars[i] {
            '[' => Some(']'),
            '(' => Some(')'),
            '{' => Some('}'),
            _ => None,
        };
        if let Some(close) = close
            && let Some(offset) = chars[i + 1..].iter().position(|&c| c == close)
        {
            i += offset + 2;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn path_segment_after<'a>(lower: &str, original: &'a str, needle: &str) -> Option<&'a str> {
    let idx = lower.find(needle)?;
    let start = idx + needle.len();
    let rest = original.get(start..)?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let seg = &rest[..end];
    if seg.is_empty() { None } else { Some(seg) }
}

fn digits_only(s: &str) -> Option<String> {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()) {
        Some(s.to_owned())
    } else {
        None
    }
}

fn uuid_like(s: &str) -> Option<String> {
    if s.len() == 36 && s.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        Some(s.to_ascii_lowercase())
    } else {
        None
    }
}

fn alnum_id(s: &str) -> Option<String> {
    if !s.is_empty() && s.len() <= 32 && s.chars().all(|c| c.is_ascii_alphanumeric()) {
        Some(s.to_owned())
    } else {
        None
    }
}

fn slug_id(s: &str) -> Option<String> {
    if !s.is_empty()
        && s.len() <= 128
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        Some(s.to_owned())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_provider_urls_and_bracket_tags() {
        let ids = extract_ids_from_text(
            "Berserk [alid-30002] https://mangadex.org/title/801513ba-a712-498c-8f57-cae55b38cc92/berserk",
        );
        assert_eq!(ids.len(), 2);
        assert!(
            ids.iter()
                .any(|i| i.provider == "anilist" && i.external_id == "30002")
        );
        assert!(
            ids.iter().any(|i| i.provider == "mangadex"
                && i.external_id == "801513ba-a712-498c-8f57-cae55b38cc92")
        );
    }

    #[test]
    fn normalizes_valid_isbns() {
        assert_eq!(
            normalize_isbn("urn:isbn:978-0-316-33915-5").as_deref(),
            Some("9780316339155")
        );
        assert_eq!(
            normalize_isbn("0-306-40615-2").as_deref(),
            Some("0306406152")
        );
        assert!(normalize_isbn("978-0-316-33915-0").is_none());
    }

    #[test]
    fn disambiguates_manga_vs_novel_same_title() {
        let query = MatchQuery {
            title: "Overlord [Digital] Vol. 01".to_owned(),
            media_kind: Some(MediaKind::Novel),
            ..MatchQuery::default()
        };
        let novel = MetadataCandidate {
            provider: ProviderId::Anilist,
            external_id: "85976".to_owned(),
            url: None,
            title: "Overlord".to_owned(),
            alt_titles: vec![],
            author: None,
            artists: vec![],
            summary: None,
            tags: vec![],
            status: None,
            release_year: Some(2012),
            chapter_count: None,
            cover_url: None,
            format_hint: Some("novel".to_owned()),
            external_ids: vec![],
            confidence: 0.0,
        };
        let mut manga = novel.clone();
        manga.external_id = "85934".to_owned();
        manga.format_hint = Some("manga".to_owned());

        let decision =
            evaluate_candidates(&query, vec![manga, novel], DEFAULT_AUTO_MATCH_THRESHOLD);
        match decision {
            MatchDecision::AutoMatch(chosen) => assert_eq!(chosen.external_id, "85976"),
            other => panic!("expected AutoMatch for novel, got {other:?}"),
        }
    }
}
