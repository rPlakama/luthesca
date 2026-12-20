//! Folder- and filename-derived series fallbacks (expected-metadata §5.1/§5.2).
//!
//! The format adapters only report series data that the container itself
//! declares (`ComicInfo <Series>/<Number>`, OPF `calibre:series*` /
//! `belongs-to-collection` / `group-position`). A real library also encodes the
//! series in the folder layout and the volume/chapter in the file name, so the
//! scanner consults this module **only** where container metadata is absent:
//!
//! * [`folder_series`] / [`clean_folder_series`] — the folder-derived series
//!   title for a manga/novel work (`mangas/<Series>/…`, `novels/<Series>/…`,
//!   nested subfolders ignored).
//! * [`folder_majority_series`] — §5.1 majority rule: when at least 60 % of a
//!   folder's works declare the same container series (case/punctuation
//!   insensitive), that majority spelling is the folder's canonical fallback
//!   title. Otherwise the cleaned folder name is used.
//! * [`filename_series_order`] — the §5.2 filename parser: `Vol./Volume N`,
//!   `vNN`, `Chapter/Capítulo/Ch./Cap. N`, leading scanlation-style `cNNN`
//!   chapter markers (`c003.1`), decimal suffixes (`8_5`) and a bare trailing
//!   number (chapter-numbered web novels). `[Caps. A-B]` ranges are evidence
//!   only and never become an order.
//! * [`resolve_series_titles`] / [`resolve_series_order`] — the per-work
//!   precedence rules: metadata wins, except that an explicit `cNNN(.M)`
//!   chapter marker in the title/filename outranks a collapsed container
//!   order (which may be a volume number); fallbacks fill gaps only, and
//!   books/articles never get an invented series.
//!
//! Everything here is pure and synchronous so the scan pipeline can resolve a
//! whole batch before writing any work row: every work of one folder then lands
//! in the same series row (no find-or-create race, no split spellings).

use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path};

/// Numbering scheme a filename-derived series order was parsed from (§5.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeriesOrderKind {
    /// Volume number (`Vol. 21`, `v01`, `Volume 8_5`).
    Volume,
    /// Chapter number (`Chapter 001`, `Capítulo 76`, bare trailing `122_1`).
    Chapter,
}

/// Media families that get a folder-derived series (§5.1); books/articles stay
/// standalone.
fn is_series_media_type(media_type: &str) -> bool {
    matches!(media_type, "manga" | "novel")
}

/// File extensions the scanner discovers (`formats/types.rs` matrix); a
/// trailing one is stripped before filename parsing so `Volume 01 .cbr` and
/// `Chapter 001.cbz` parse and `Ch. 13.5` (no known extension) stays intact.
const MEDIA_EXTENSIONS: &[&str] = &[
    "cbz", "cbr", "cb7", "cbt", "pdf", "xps", "oxps", "djvu", "djv", "epub", "fb2", "mobi", "azw",
    "azw3", "kf8", "html", "htm", "xhtml", "txt", "md", "markdown", "docx", "odt", "rtf", "zip",
    "rar", "7z", "tar",
];

/// §5.1 majority threshold: at least this percentage of a folder's works must
/// declare the same container series for the majority spelling to win.
const FOLDER_MAJORITY_PERCENT: u64 = 60;

/// Keywords of the §5.2 chapter rule, in regex-alternation priority order.
const CHAPTER_KEYWORDS: &[&str] = &["chapter", "capítulo", "capitulo", "ch", "cap"];

// ---------------------------------------------------------------------------
// §5.1 — folder-derived series
// ---------------------------------------------------------------------------

/// First path component below `library_root`, when the path is nested.
///
/// Returns the raw series folder name (`mangas/<Series>/<file>` →
/// `<Series>`); a file directly in the library root yields `None`, so
/// root-level files never invent a series. Nested subfolders are ignored (the
/// first component is always the series folder, e.g.
/// `novels/<Series>/EPUB/<file>` → `<Series>`).
#[must_use]
pub fn folder_component(path: &Path, library_root: &Path) -> Option<String> {
    let relative = path.strip_prefix(library_root).ok()?;
    let mut components = relative.components();
    let first = components.next()?;
    // A path with a single component is a file directly inside the root.
    components.next()?;
    match first {
        Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
        Component::CurDir | Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
            None
        }
    }
}

/// Folder-derived series title for one work (§5.1), cleaned for display.
///
/// `None` for books/articles (standalone by definition), for files directly in
/// the library root, and when the cleaned folder name is empty.
#[must_use]
pub fn folder_series(path: &Path, library_root: &Path, media_type: &str) -> Option<String> {
    if !is_series_media_type(media_type) {
        return None;
    }
    let raw = folder_component(path, library_root)?;
    clean_folder_series(&raw)
}

/// Cleans a raw series folder name per §5.1:
///
/// 1. strip a trailing release tail (` - [Completo] _ Traduzido por X`),
/// 2. remove every `[...]` and `(...)` group,
/// 3. `_` encodes punctuation (`X_ Y` / `Re_Zero` → `X: Y` / `Re:Zero`),
/// 4. collapse whitespace and trim `- – — : . , _`.
///
/// Returns `None` when nothing but separators remains.
#[must_use]
pub fn clean_folder_series(raw: &str) -> Option<String> {
    let without_tail = match release_tail_start(raw) {
        Some(cut) => raw.get(..cut).unwrap_or(raw),
        None => raw,
    };
    let without_groups = strip_bracket_groups(without_tail);
    let with_colons = without_groups.replace('_', ":");
    let cleaned = trim_series_edges(&with_colons);
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

/// Byte index where a ` - [Completo] _ Traduzido por X` release tail starts.
fn release_tail_start(text: &str) -> Option<usize> {
    let mut search = 0;
    while search < text.len() {
        let found = find_ignore_ascii_case(text.get(search..)?, "traduzido por")?;
        let keyword = search + found;
        if let Some(dash) = text.get(..keyword)?.rfind(" - ") {
            let tail = text.get(dash + 3..)?.trim_start();
            if tail.starts_with('[') {
                return Some(dash);
            }
        }
        search = keyword + "traduzido por".len();
    }
    None
}

/// Removes balanced `[...]`/`(...)` groups, leaving one space per group so
/// adjacent tokens never fuse (`Title[tag]01` → `Title 01`). Unbalanced
/// brackets cannot panic: an unclosed group simply runs to the end.
pub(crate) fn strip_bracket_groups(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut square = 0_u32;
    let mut round = 0_u32;
    for ch in text.chars() {
        match ch {
            '[' => {
                if square == 0 && round == 0 {
                    output.push(' ');
                }
                square += 1;
            }
            ']' if square > 0 => square -= 1,
            '(' => {
                if square == 0 && round == 0 {
                    output.push(' ');
                }
                round += 1;
            }
            ')' if round > 0 => round -= 1,
            _ if square > 0 || round > 0 => {}
            ']' | ')' => {}
            _ => output.push(ch),
        }
    }
    output
}

/// Collapses every whitespace run to one ASCII space and trims the result.
pub(crate) fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// §5.1 trim set: whitespace plus `- – — : . , _` on both edges.
fn trim_series_edges(text: &str) -> String {
    let trimmed = text.trim_matches(|ch: char| {
        ch.is_whitespace() || matches!(ch, '-' | '–' | '—' | ':' | '.' | ',' | '_')
    });
    collapse_whitespace(trimmed)
}

/// §5.1 folder-identity key: case- and punctuation-insensitive series title.
fn series_identity(title: &str) -> String {
    title
        .chars()
        .flat_map(char::to_lowercase)
        .filter(|ch| ch.is_alphanumeric())
        .collect()
}

/// §5.1 majority rule over one folder's declared series titles.
///
/// `declared` carries one entry per work of the folder (`None` when the
/// container declares no series), so the denominator is the folder's work
/// count. When at least 60 % normalize to the same series (case/punctuation
/// insensitive), the most common raw spelling of that majority is returned;
/// ties between spellings are broken lexicographically for determinism.
#[must_use]
pub fn folder_majority_series(declared: &[Option<&str>]) -> Option<String> {
    let total = u64::try_from(declared.len()).unwrap_or(u64::MAX);
    if total == 0 {
        return None;
    }
    let mut groups: BTreeMap<String, HashMap<String, u64>> = BTreeMap::new();
    for title in declared.iter().flatten() {
        let trimmed = title.trim();
        let identity = series_identity(trimmed);
        if identity.is_empty() {
            continue;
        }
        *groups
            .entry(identity)
            .or_default()
            .entry(trimmed.to_owned())
            .or_insert(0) += 1;
    }
    for spellings in groups.values() {
        let count: u64 = spellings.values().copied().sum();
        if count.saturating_mul(100) < total.saturating_mul(FOLDER_MAJORITY_PERCENT) {
            continue;
        }
        let mut ranked: Vec<(&String, u64)> = spellings.iter().map(|(raw, &n)| (raw, n)).collect();
        ranked.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(right.0)));
        return ranked.first().map(|(spelling, _)| (*spelling).clone());
    }
    None
}

/// One work's inputs for the batch folder-series resolution pass.
#[derive(Debug, Clone, Copy)]
pub struct SeriesInput<'a> {
    /// Owning library (`series` rows are library-scoped).
    pub library_id: &'a str,
    /// Canonical file path (the first component below the root is the folder).
    pub path: &'a Path,
    /// Canonical library root the path was discovered under.
    pub library_root: &'a Path,
    /// Library media family (`manga`/`novel`/`book`).
    pub media_type: &'a str,
    /// Series title declared by the container, if any.
    pub declared: Option<&'a str>,
}

/// Resolves the series title of every work in one scan batch (§5.1).
///
/// * a declared (container) series always wins verbatim — metadata is never
///   replaced by a folder fallback;
/// * a manga/novel work without a declared series falls back to the folder's
///   declared majority spelling when one exists, otherwise to the cleaned
///   folder name ([`folder_series`]);
/// * files directly in the library root and every book/article stay `None`.
#[must_use]
pub fn resolve_series_titles(inputs: &[SeriesInput<'_>]) -> Vec<Option<String>> {
    // Raw series folder per work (none for books and root-level files).
    let folders: Vec<Option<String>> = inputs
        .iter()
        .map(|input| {
            if is_series_media_type(input.media_type) {
                folder_component(input.path, input.library_root)
            } else {
                None
            }
        })
        .collect();
    // Declared per field for every folder: one slot per work of that folder, so
    // the §5.1 majority denominator is the folder's work count.
    let mut folder_index: HashMap<(&str, &str), usize> = HashMap::new();
    let mut folder_declared: Vec<Vec<Option<&str>>> = Vec::new();
    for (input, folder) in inputs.iter().zip(&folders) {
        let Some(folder) = folder.as_deref() else {
            continue;
        };
        let index = folder_index
            .entry((input.library_id, folder))
            .or_insert_with(|| {
                folder_declared.push(Vec::new());
                folder_declared.len() - 1
            });
        folder_declared[*index].push(input.declared);
    }
    inputs
        .iter()
        .enumerate()
        .map(|(position, input)| {
            if let Some(declared) = input
                .declared
                .map(str::trim)
                .filter(|title| !title.is_empty())
            {
                return Some(declared.to_owned());
            }
            let folder = folders[position].as_deref()?;
            let declared = folder_declared.get(*folder_index.get(&(input.library_id, folder))?)?;
            folder_majority_series(declared)
                .or_else(|| folder_series(input.path, input.library_root, input.media_type))
        })
        .collect()
}

// ---------------------------------------------------------------------------
// §5.2 — filename-derived series order
// ---------------------------------------------------------------------------

/// Leading scanlation-style chapter marker: `cNNN`, `cNNN.M` or `cNNN_M`.
///
/// The marker must be at the start of the text (leading whitespace ignored)
/// and followed by a non-alphanumeric boundary, so `C3PO` is never parsed as a
/// chapter. Returns the numeric chapter (including the decimal suffix).
pub(crate) fn leading_c_chapter_order(text: &str) -> Option<f64> {
    let trimmed = text.trim_start();
    let (_, first) = trimmed.char_indices().next()?;
    if !first.eq_ignore_ascii_case(&'c') {
        return None;
    }
    let rest = trimmed.get(first.len_utf8()..)?;
    let digits = rest.chars().take_while(|ch| ch.is_ascii_digit()).count();
    if digits == 0 || digits > 4 {
        return None;
    }
    let mut end = digits;
    let after = rest.get(digits..)?;
    if let Some(separator) = after.chars().next()
        && matches!(separator, '.' | '_')
    {
        let fraction_text = after.get(separator.len_utf8()..)?;
        let fraction_digits = fraction_text
            .chars()
            .take_while(|ch| ch.is_ascii_digit())
            .count();
        if (1..=2).contains(&fraction_digits) {
            end += separator.len_utf8() + fraction_digits;
        }
    }
    let tail = rest.get(end..)?;
    if tail.chars().next().is_some_and(char::is_alphanumeric) {
        return None;
    }
    parse_number(rest.get(..end)?, &['.', '_'])
}

/// Parses a filename-derived series order, first match wins (§5.2).
///
/// Accepted forms (case-insensitive):
///
/// | pattern | example | kind |
/// |---|---|---|
/// | leading `cNNN` / `cNNN.M` chapter marker | `c003.1 - Volume 1 Extras.cbz` | chapter |
/// | `vol`/`volume`/`vol.` + N (decimal `_`/`.` suffix) | `Trigun Maximum - Volume 01 .cbr` | volume |
/// | `vNN` (1–3 digits) | `Blood on the Tracks v01 …` | volume |
/// | `chapter`/`capítulo`/`ch.`/`cap.` + N (decimal `.` suffix) | `unofficial_Ch. 13.5` | chapter |
/// | bare trailing number after removing `(...)`/`[...]` | `The Boxer 122_1 …` | chapter |
///
/// `[Caps. A-B]` ranges are evidence only and deliberately never match; a
/// filename that only carries a range yields `None`.
#[must_use]
pub fn filename_series_order(filename: &str) -> Option<(f64, SeriesOrderKind)> {
    let base = filename.rsplit(['/', '\\']).next().unwrap_or(filename);
    let name = strip_media_extension(base).to_lowercase();
    if let Some(order) = leading_c_chapter_order(&name) {
        return Some((order, SeriesOrderKind::Chapter));
    }
    if let Some(order) = volume_keyword_order(&name) {
        return Some((order, SeriesOrderKind::Volume));
    }
    if let Some(order) = volume_letter_order(&name) {
        return Some((order, SeriesOrderKind::Volume));
    }
    if let Some(order) = chapter_keyword_order(&name) {
        return Some((order, SeriesOrderKind::Chapter));
    }
    if let Some(order) = bare_trailing_order(&name) {
        return Some((order, SeriesOrderKind::Chapter));
    }
    None
}

/// Explicit scanlation-style `cNNN(.M)` chapter marker in the title or
/// filename, if either carries one.
#[must_use]
pub fn explicit_c_chapter_order(filename: &str, title: &str) -> Option<f64> {
    let base = filename.rsplit(['/', '\\']).next().unwrap_or(filename);
    leading_c_chapter_order(title).or_else(|| leading_c_chapter_order(base))
}

/// Resolves one work's series order (§5.2): an explicit `cNNN(.M)` chapter
/// marker in the title or filename is the strongest signal (container adapters
/// may collapse a `Volume` into `declared`), otherwise container metadata wins
/// and a manga/novel work that belongs to a series falls back to its filename.
///
/// A declared order is preserved even without a series (the scan writer keeps
/// existing container behaviour); filename fallbacks never invent a number for
/// books/articles or for works without a series.
#[must_use]
pub fn resolve_series_order(
    media_type: &str,
    declared: Option<f32>,
    has_series: bool,
    filename: &str,
    title: &str,
) -> Option<f64> {
    let series_work = has_series && is_series_media_type(media_type);
    if series_work && let Some(order) = explicit_c_chapter_order(filename, title) {
        return Some(order);
    }
    if let Some(order) = declared {
        return Some(f64::from(order));
    }
    if !series_work {
        return None;
    }
    filename_series_order(filename).map(|(order, _kind)| order)
}

/// Strips a trailing known media extension (`Chapter 001.cbz` → `Chapter 001`).
pub(crate) fn strip_media_extension(name: &str) -> &str {
    let Some((stem, extension)) = name.rsplit_once('.') else {
        return name;
    };
    if MEDIA_EXTENSIONS
        .iter()
        .any(|known| extension.eq_ignore_ascii_case(known))
    {
        stem
    } else {
        name
    }
}

/// Whether `index` is inside a word: the regex's `(?<![a-z])` lookbehind.
///
/// The documented regexes are case-insensitive, so the lookbehind also rejects
/// an ASCII uppercase letter; non-ASCII letters are not part of `[a-z]`.
fn blocked_by_letter(name: &str, index: usize) -> bool {
    name.get(..index)
        .and_then(|prefix| prefix.chars().next_back())
        .is_some_and(|ch| ch.is_ascii_alphabetic())
}

/// Skips ASCII/Unicode whitespace from `index`, returning the next char index.
fn skip_whitespace(name: &str, mut index: usize) -> usize {
    loop {
        let Some(ch) = name.get(index..).and_then(|rest| rest.chars().next()) else {
            return index;
        };
        if !ch.is_whitespace() {
            return index;
        }
        index += ch.len_utf8();
    }
}

/// Parses leading ASCII digits plus an optional `separator`-prefixed fraction.
///
/// `Volume 8_5` → `8.5`, `Ch. 13.5` → `13.5`, `Vol. 21` → `21.0`.
fn parse_number(text: &str, separators: &[char]) -> Option<f64> {
    let whole_digits = text.chars().take_while(|ch| ch.is_ascii_digit()).count();
    if whole_digits == 0 {
        return None;
    }
    let whole = text.get(..whole_digits)?.parse::<u64>().ok()?;
    let mut value = whole as f64;
    let rest = text.get(whole_digits..)?;
    let Some(separator) = rest.chars().next() else {
        return Some(value);
    };
    if !separators.contains(&separator) {
        return Some(value);
    }
    let fraction_text = rest.get(separator.len_utf8()..)?;
    let fraction_digits = fraction_text
        .chars()
        .take_while(|ch| ch.is_ascii_digit())
        .count();
    if fraction_digits == 0 || fraction_digits > 9 {
        return Some(value);
    }
    let fraction = fraction_text.get(..fraction_digits)?.parse::<u64>().ok()?;
    let scale = 10_f64.powi(i32::try_from(fraction_digits).ok()?);
    value += fraction as f64 / scale;
    Some(value)
}

/// `vol` / `volume` / `vol.` + optional whitespace + number (§5.2 rule 1).
///
/// Mirrors `(?<![a-z])vol(?:ume)?\.?\s*(\d+(?:\.\d+)?)` with the documented
/// fractional-`_` extension from the `Volume 8_5.epub` example.
fn volume_keyword_order(name: &str) -> Option<f64> {
    for (index, _) in name.char_indices() {
        let Some(rest) = name.get(index..).and_then(|rest| rest.strip_prefix("vol")) else {
            continue;
        };
        if blocked_by_letter(name, index) {
            continue;
        }
        // `vol(?:ume)?` is greedy: consume the long spelling when present.
        let keyword_length = if rest.starts_with("ume") { 6 } else { 3 };
        let mut cursor = index + keyword_length;
        if name.get(cursor..).is_some_and(|rest| rest.starts_with('.')) {
            cursor += 1;
        }
        cursor = skip_whitespace(name, cursor);
        if let Some(order) = parse_number(name.get(cursor..)?, &['.', '_']) {
            return Some(order);
        }
    }
    None
}

/// `vNN` volume marker (§5.2 rule 2): `v` + optional whitespace + 1–3 digits.
fn volume_letter_order(name: &str) -> Option<f64> {
    for (index, ch) in name.char_indices() {
        if ch != 'v' || blocked_by_letter(name, index) {
            continue;
        }
        let cursor = skip_whitespace(name, index + 1);
        let digits = name
            .get(cursor..)?
            .chars()
            .take_while(|ch| ch.is_ascii_digit())
            .count();
        if digits == 0 {
            continue;
        }
        // Regex `\d{1,3}`: a longer digit run still matches its first three.
        let end = cursor + digits.min(3);
        if let Some(order) = parse_number(name.get(cursor..end)?, &[]) {
            return Some(order);
        }
    }
    None
}

/// `chapter` / `capítulo` / `ch.` / `cap.` + optional whitespace + number.
///
/// Mirrors `(?<![a-z])(?:chapter|cap[ií]tulo|ch|cap)\.?\s*(\d+(?:\.\d+)?)`.
/// `[Caps. A-B]` cannot match: after `cap` the next char is `s`, not a digit.
fn chapter_keyword_order(name: &str) -> Option<f64> {
    for (index, ch) in name.char_indices() {
        if ch != 'c' || blocked_by_letter(name, index) {
            continue;
        }
        for keyword in CHAPTER_KEYWORDS {
            if !name
                .get(index..)
                .is_some_and(|tail| tail.starts_with(keyword))
            {
                continue;
            }
            let mut cursor = index + keyword.len();
            if name.get(cursor..).is_some_and(|tail| tail.starts_with('.')) {
                cursor += 1;
            }
            cursor = skip_whitespace(name, cursor);
            if let Some(order) = parse_number(name.get(cursor..)?, &['.']) {
                return Some(order);
            }
        }
    }
    None
}

/// Bare trailing number (§5.2 rule 5), evaluated after bracket removal.
///
/// Mirrors `^(.+?)[\s_-]+(\d{1,4})(?:_(\d{1,2}))?$`: at least one character
/// before a separator run, then 1–4 digits, plus an optional `_` fraction
/// (`The Boxer 122_1` → 122.1).
fn bare_trailing_order(name: &str) -> Option<f64> {
    let stripped = strip_bracket_groups(name);
    let collapsed = collapse_whitespace(&stripped);
    let trimmed = collapsed
        .trim_matches(|ch: char| ch.is_whitespace() || matches!(ch, '-' | '–' | '—' | '_'));
    let (whole_text, fraction) = split_trailing_number(trimmed)?;
    let fraction_length = fraction.map_or(0, |digits| digits.len() + 1);
    let number_start = trimmed.len() - whole_text.len() - fraction_length;
    let separator_start = separator_run_start(trimmed, number_start)?;
    // `^(.+?)` requires at least one character before the separator run.
    if separator_start == 0 {
        return None;
    }
    let whole = whole_text.parse::<u64>().ok()? as f64;
    let Some(fraction) = fraction else {
        return Some(whole);
    };
    let fraction_value = fraction.parse::<u64>().ok()? as f64;
    let scale = 10_f64.powi(i32::try_from(fraction.len()).ok()?);
    Some(whole + fraction_value / scale)
}

/// Splits the trailing `(\d{1,4})(?:_(\d{1,2}))?` token off `text`.
fn split_trailing_number(text: &str) -> Option<(&str, Option<&str>)> {
    if let Some((before, fraction)) = text.rsplit_once('_') {
        let fraction_ok =
            (1..=2).contains(&fraction.len()) && fraction.bytes().all(|byte| byte.is_ascii_digit());
        if fraction_ok {
            let whole = trailing_ascii_digits(before);
            if (1..=4).contains(&whole.len()) {
                return Some((whole, Some(fraction)));
            }
        }
    }
    let whole = trailing_ascii_digits(text);
    if (1..=4).contains(&whole.len()) {
        return Some((whole, None));
    }
    None
}

/// Longest trailing run of ASCII digits (a suffix slice; possibly empty).
fn trailing_ascii_digits(text: &str) -> &str {
    let trimmed = text.trim_end_matches(|ch: char| ch.is_ascii_digit());
    text.get(trimmed.len()..).unwrap_or("")
}

/// Start of the `[\s_-]+` separator run directly before `number_start`.
fn separator_run_start(trimmed: &str, number_start: usize) -> Option<usize> {
    let prefix = trimmed.get(..number_start)?;
    let mut start = number_start;
    for (index, ch) in prefix.char_indices().rev() {
        if ch.is_whitespace() || matches!(ch, '-' | '_') {
            start = index;
        } else {
            break;
        }
    }
    if start == number_start {
        None
    } else {
        Some(start)
    }
}

/// Case-insensitive ASCII substring search; returns a byte index.
fn find_ignore_ascii_case(haystack: &str, needle: &str) -> Option<usize> {
    haystack
        .char_indices()
        .map(|(index, _)| index)
        .find(|&index| {
            haystack
                .as_bytes()
                .get(index..index.saturating_add(needle.len()))
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(needle.as_bytes()))
        })
}

#[cfg(test)]
mod tests;
