//! Closest-result fuzzy scoring for catalog works, series, and AO3 hits.
//!
//! Combines fast normalized exact/prefix/substring matching, `nucleo`
//! subsequence matching, and token-level Damerau-Levenshtein (optimal string
//! alignment) edit distance so real typos (swapped, wrong, missing, or extra
//! characters), out-of-order words, missing punctuation/spaces, and partial
//! multi-word queries still surface the closest titles first.

use super::engine::clean_query;

/// Pre-processed query tokens and compact form built once per search call.
#[derive(Debug, Clone)]
pub struct PreparedQuery {
    pub cleaned: String,
    pub lower: String,
    pub compact: String,
    pub compact_chars: usize,
    pub tokens: Vec<String>,
}

impl PreparedQuery {
    /// Normalizes raw user input into lowercase Unicode tokens.
    pub fn new(raw: &str) -> Self {
        let cleaned = clean_query(raw);
        let lower = cleaned.to_lowercase();
        let tokens: Vec<String> = lower.split_whitespace().map(str::to_owned).collect();
        let compact: String = tokens.concat();
        let compact_chars = compact.chars().count();
        Self {
            cleaned,
            lower,
            compact,
            compact_chars,
            tokens,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.tokens.is_empty()
    }
}

/// Pre-tokenized lowercase text for one searchable field.
#[derive(Debug, Clone)]
pub struct NormalizedField {
    pub lower: String,
    pub compact: String,
    pub compact_chars: usize,
    pub tokens: Vec<String>,
}

impl NormalizedField {
    /// Normalizes a field string using the same punctuation-splitting rules as
    /// [`clean_query`] so `"Re:Zero"` becomes `"re zero"` + compact `"rezero"`.
    pub fn new(raw: &str) -> Self {
        let lower = clean_query(raw).to_lowercase();
        let tokens: Vec<String> = lower.split_whitespace().map(str::to_owned).collect();
        let compact: String = tokens.concat();
        let compact_chars = compact.chars().count();
        Self {
            lower,
            compact,
            compact_chars,
            tokens,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.tokens.is_empty()
    }

    /// Estimated heap footprint for catalog memory accounting.
    pub fn heap_bytes(&self) -> usize {
        self.lower.len()
            + self.compact.len()
            + self
                .tokens
                .iter()
                .map(|t| t.len() + std::mem::size_of::<String>())
                .sum::<usize>()
    }
}

/// Scores a set of weighted pre-normalized fields against `query`.
///
/// Optionally blends a `nucleo` subsequence score (already weighted) when
/// available so subsequence hits like `"rzr"` still rank well. Returns `None`
/// when no field or token is reasonably close to the query.
pub fn score_normalized_fields(
    query: &PreparedQuery,
    fields: &[(&NormalizedField, u32)],
    nucleo_bonus: Option<u32>,
) -> Option<u32> {
    if query.is_empty() {
        return None;
    }

    // 1. Whole-field closeness (exact, prefix, substring, or compact edit distance).
    let mut best_field_score = 0u32;
    let mut matched_fields = 0u32;
    for &(field, weight) in fields {
        if field.is_empty() {
            continue;
        }
        if let Some(raw_score) = score_whole_field(query, field) {
            let weighted = raw_score.saturating_mul(weight) / 100;
            best_field_score = best_field_score.max(weighted);
            matched_fields += 1;
        }
    }

    // 2. Cross-column token matching (out-of-order words, title + author mixes,
    //    per-word typos, and partial multi-word coverage).
    let token_score = score_tokens_across_fields(query, fields);

    let mut best = best_field_score.max(token_score.unwrap_or(0));
    if let Some(n_score) = nucleo_bonus {
        // Map nucleo's raw score into a comparable 320..680 band so it boosts
        // genuine subsequence matches without outranking exact/prefix hits.
        let mapped = 320 + n_score.min(360);
        best = best.max(mapped);
    }

    if best == 0 {
        return None;
    }
    let multi_field_bonus = matched_fields.saturating_sub(1).saturating_mul(12);
    Some(best.saturating_add(multi_field_bonus))
}

/// Convenience helper for scoring ad-hoc string fields (series, AO3 hits).
pub fn score_text_fields(query: &PreparedQuery, fields: &[(&str, u32)]) -> Option<u32> {
    if query.is_empty() {
        return None;
    }
    let normalized: Vec<(NormalizedField, u32)> = fields
        .iter()
        .filter(|(text, _)| !text.trim().is_empty())
        .map(|(text, weight)| (NormalizedField::new(text), *weight))
        .collect();
    let refs: Vec<(&NormalizedField, u32)> = normalized
        .iter()
        .map(|(field, weight)| (field, *weight))
        .collect();
    score_normalized_fields(query, &refs, None)
}

/// Returns a borrowed prefix containing at most `char_count` Unicode scalars.
fn prefix_chars(text: &str, char_count: usize) -> &str {
    match text.char_indices().nth(char_count) {
        Some((byte_idx, _)) => &text[..byte_idx],
        None => text,
    }
}

/// Whole-field similarity on a `0..=1000` scale.
fn score_whole_field(query: &PreparedQuery, field: &NormalizedField) -> Option<u32> {
    if field.lower == query.lower || field.compact == query.compact {
        return Some(1000);
    }
    let q_len = query.compact_chars;
    let f_len = field.compact_chars;
    if field.lower.starts_with(&query.lower) || field.compact.starts_with(&query.compact) {
        let len_penalty = length_gap_penalty(q_len, f_len, 60);
        return Some(920u32.saturating_sub(len_penalty));
    }
    if field.lower.contains(&query.lower) || field.compact.contains(&query.compact) {
        let len_penalty = length_gap_penalty(q_len, f_len, 80);
        return Some(820u32.saturating_sub(len_penalty));
    }

    // Compact whole-string typo check (e.g. "onepeice" vs "One Piece", "rezro" vs "Re:Zero").
    let budget = edit_budget(q_len);
    if budget == 0 {
        return None;
    }

    // Check full compact string or a prefix of the compact string (for typing mid-title).
    let mut best_dist: Option<usize> = None;
    if q_len.abs_diff(f_len) <= budget
        && let Some(d) = bounded_damerau_levenshtein(&query.compact, &field.compact, budget)
    {
        best_dist = Some(d);
    }
    if f_len > q_len + budget && q_len >= 4 {
        let prefix = prefix_chars(&field.compact, q_len);
        if let Some(d) = bounded_damerau_levenshtein(&query.compact, prefix, budget) {
            best_dist = Some(best_dist.map_or(d, |cur| cur.min(d)));
        }
    }

    best_dist.map(|dist| {
        let ratio = 1.0 - (dist as f64 / q_len.max(1) as f64);
        let base = (440.0 + ratio * 280.0).round() as u32;
        let len_penalty = length_gap_penalty(q_len, f_len, 40);
        base.saturating_sub(len_penalty)
    })
}

/// Scores every query token against its closest token across all fields.
fn score_tokens_across_fields(
    query: &PreparedQuery,
    fields: &[(&NormalizedField, u32)],
) -> Option<u32> {
    let total_tokens = query.tokens.len();
    if total_tokens == 0 {
        return None;
    }

    let mut matched = 0usize;
    let mut score_sum = 0u64;

    for q_tok in &query.tokens {
        let mut best_tok_score = 0u32;
        for &(field, weight) in fields {
            if field.is_empty() {
                continue;
            }
            for h_tok in &field.tokens {
                if let Some(sim) = score_token_pair(q_tok, h_tok) {
                    let weighted = sim.saturating_mul(weight) / 100;
                    if weighted > best_tok_score {
                        best_tok_score = weighted;
                        if sim >= 950 {
                            break;
                        }
                    }
                }
            }
        }
        if best_tok_score > 0 {
            matched += 1;
            score_sum += u64::from(best_tok_score);
        }
    }

    if matched == 0 {
        return None;
    }

    // Require at least half of query tokens to match (ceil(n / 2)), so a
    // 2-word query with 1 strong match still surfaces a closest hit, while a
    // 4-word query needs at least 2 matching tokens.
    let min_required = total_tokens.div_ceil(2);
    if matched < min_required {
        return None;
    }

    let avg = (score_sum / matched as u64) as u32;
    if matched == total_tokens {
        Some(avg)
    } else {
        // Scale partial matches down clearly below full-coverage hits.
        let coverage_num = matched as u32;
        let coverage_den = total_tokens as u32;
        let scaled = avg.saturating_mul(coverage_num) / coverage_den;
        Some(scaled.saturating_mul(75) / 100)
    }
}

/// Token-to-token closeness on a `0..=950` scale.
fn score_token_pair(q_tok: &str, h_tok: &str) -> Option<u32> {
    if q_tok == h_tok {
        return Some(950);
    }
    if h_tok.starts_with(q_tok) {
        let gap = length_gap_penalty(q_tok.chars().count(), h_tok.chars().count(), 60);
        return Some(860u32.saturating_sub(gap));
    }
    let q_len = q_tok.chars().count();
    let h_len = h_tok.chars().count();
    if q_len >= 3 && h_tok.contains(q_tok) {
        let gap = length_gap_penalty(q_len, h_len, 60);
        return Some(760u32.saturating_sub(gap));
    }

    let budget = edit_budget(q_len);
    if budget == 0 {
        return None;
    }

    // Full-token edit distance.
    if q_len.abs_diff(h_len) <= budget
        && let Some(dist) = bounded_damerau_levenshtein(q_tok, h_tok, budget)
    {
        return Some(distance_to_score(dist, q_len.max(h_len)));
    }

    // Prefix-of-token typo (e.g. user typed "freir" for "frieren").
    if h_len > q_len && q_len >= 4 {
        let prefix = prefix_chars(h_tok, q_len);
        if let Some(dist) = bounded_damerau_levenshtein(q_tok, prefix, budget.min(1)) {
            return Some(distance_to_score(dist, q_len).saturating_sub(35));
        }
    }

    None
}

fn distance_to_score(dist: usize, max_len: usize) -> u32 {
    let ratio = 1.0 - (dist as f64 / max_len.max(1) as f64);
    (420.0 + ratio * 300.0).round() as u32
}

fn length_gap_penalty(q_len: usize, h_len: usize, max_penalty: u32) -> u32 {
    let extra = h_len.saturating_sub(q_len);
    let penalty = (extra as u32).saturating_mul(3);
    penalty.min(max_penalty)
}

/// Allowed edit distance for a query token of `len` Unicode scalars.
fn edit_budget(len: usize) -> usize {
    match len {
        0..=2 => 0,
        3..=4 => 1,
        5..=8 => 2,
        _ => (len / 3).min(4),
    }
}

/// Optimal String Alignment (restricted Damerau-Levenshtein) distance with
/// diagonal banding and early exit once every cell in a row exceeds `max_dist`.
///
/// Counts insertions, deletions, substitutions, and adjacent transpositions
/// (e.g. `"freiren"` <-> `"frieren"`) as cost 1. Uses stack storage for
/// typical tokens/titles (`<= 64` chars) to avoid heap allocations in hot
/// catalog scans.
pub fn bounded_damerau_levenshtein(a: &str, b: &str, max_dist: usize) -> Option<usize> {
    if a.is_ascii() && b.is_ascii() {
        return bounded_dl_slice(a.as_bytes(), b.as_bytes(), max_dist);
    }
    let mut a_buf = ['\0'; 64];
    let mut b_buf = ['\0'; 64];
    let a_len = a.chars().count();
    let b_len = b.chars().count();
    if a_len.abs_diff(b_len) > max_dist {
        return None;
    }
    if a_len <= a_buf.len() && b_len <= b_buf.len() {
        for (slot, ch) in a_buf.iter_mut().zip(a.chars()) {
            *slot = ch;
        }
        for (slot, ch) in b_buf.iter_mut().zip(b.chars()) {
            *slot = ch;
        }
        bounded_dl_slice(&a_buf[..a_len], &b_buf[..b_len], max_dist)
    } else {
        let a_chars: Vec<char> = a.chars().collect();
        let b_chars: Vec<char> = b.chars().collect();
        bounded_dl_slice(&a_chars, &b_chars, max_dist)
    }
}

fn bounded_dl_slice<T: Copy + PartialEq>(a: &[T], b: &[T], max_dist: usize) -> Option<usize> {
    let m = a.len();
    let n = b.len();
    if m.abs_diff(n) > max_dist {
        return None;
    }
    if m == 0 {
        return (n <= max_dist).then_some(n);
    }
    if n == 0 {
        return (m <= max_dist).then_some(m);
    }

    const STACK_CAP: usize = 65;
    if n < STACK_CAP {
        let mut prev2 = [0usize; STACK_CAP];
        let mut prev = [0usize; STACK_CAP];
        let mut curr = [0usize; STACK_CAP];
        bounded_dl_rows(
            a,
            b,
            max_dist,
            &mut prev2[..=n],
            &mut prev[..=n],
            &mut curr[..=n],
        )
    } else {
        let mut prev2 = vec![0usize; n + 1];
        let mut prev = vec![0usize; n + 1];
        let mut curr = vec![0usize; n + 1];
        bounded_dl_rows(a, b, max_dist, &mut prev2, &mut prev, &mut curr)
    }
}

fn bounded_dl_rows<'a, T: Copy + PartialEq>(
    a: &[T],
    b: &[T],
    max_dist: usize,
    mut prev2: &'a mut [usize],
    mut prev: &'a mut [usize],
    mut curr: &'a mut [usize],
) -> Option<usize> {
    let m = a.len();
    let n = b.len();
    let inf = max_dist.saturating_add(1);
    prev2.fill(inf);
    prev.fill(inf);
    for (j, slot) in prev.iter_mut().enumerate().take(n.min(max_dist) + 1) {
        *slot = j;
    }

    for i in 1..=m {
        let j_start = i.saturating_sub(max_dist).max(1);
        let j_end = (i + max_dist).min(n);
        curr[0] = i;
        if j_start > 1 {
            curr[j_start - 1] = inf;
        }
        let mut row_min = if j_start == 1 { i } else { inf };
        let ai = a[i - 1];
        for j in j_start..=j_end {
            let bj = b[j - 1];
            let cost = usize::from(ai != bj);
            let mut best = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
            if i > 1 && j > 1 && ai == b[j - 2] && a[i - 2] == bj {
                best = best.min(prev2[j - 2] + 1);
            }
            curr[j] = best;
            if best < row_min {
                row_min = best;
            }
        }
        if j_end < n {
            curr[j_end + 1] = inf;
        }
        if row_min > max_dist {
            return None;
        }
        std::mem::swap(&mut prev2, &mut prev);
        std::mem::swap(&mut prev, &mut curr);
    }

    let dist = prev[n];
    (dist <= max_dist).then_some(dist)
}
