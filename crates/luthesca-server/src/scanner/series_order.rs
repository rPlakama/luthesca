//! Structured series-position resolution and canonical sort keys.
//!
//! Series numbering is richer than one scalar: a file can carry chapter,
//! volume and sub-chapter evidence at the same time (`c017: Chapter 17 -
//! Volume 6`), and extras (`c003.1 - Volume 1 Extras`, `Bonus`, `Omnibus`)
//! must stay in their numeric neighbourhood instead of sorting before chapter
//! one. This module produces:
//!
//! * the structured evidence persisted on `works` (`series_volume`,
//!   `series_chapter`, `series_sub`, `series_kind`, `series_order_source`);
//! * the backwards-compatible scalar `series_order`; and
//! * a deterministic lexicographic key
//!   `rank|primary|secondary|kind|natural-title` used by every series-ordered
//!   query, so SQL can order works without knowing about chapter/volume
//!   semantics.
//!
//! Everything here is pure and synchronous; backfills reuse the exact same
//! resolver over stored title/path/order values without touching files.

use super::fallbacks;

/// Structured kind of a work inside its series.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeriesOrderKind {
    /// Numbered by chapter (`c001`, `Chapter 12`, bare trailing `122_1`).
    Chapter,
    /// Numbered by volume (`Vol. 03`, `v01`, `Volume 8_5`).
    Volume,
    /// Extra/bonus work (numbered extras keep their numeric position).
    Extra,
    /// Special entry; unnumbered specials sort after numbered works.
    Special,
    /// Omnibus/collected edition; unnumbered omnibuses sort after numbered works.
    Omnibus,
    /// No positional evidence at all.
    Unnumbered,
}

impl SeriesOrderKind {
    /// Stable DB/API spelling.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Chapter => "chapter",
            Self::Volume => "volume",
            Self::Extra => "extra",
            Self::Special => "special",
            Self::Omnibus => "omnibus",
            Self::Unnumbered => "unnumbered",
        }
    }

    /// Parses a persisted kind; unknown values are ignored.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "chapter" => Some(Self::Chapter),
            "volume" => Some(Self::Volume),
            "extra" => Some(Self::Extra),
            "special" => Some(Self::Special),
            "omnibus" => Some(Self::Omnibus),
            "unnumbered" => Some(Self::Unnumbered),
            _ => None,
        }
    }

    fn is_extra_like(self) -> bool {
        matches!(self, Self::Extra | Self::Special | Self::Omnibus)
    }

    /// Numeric sort tier inside equal `(rank, primary, secondary)` slots so
    /// main works (`chapter`/`volume`) always precede extras and specials.
    fn sort_rank(self) -> u8 {
        match self {
            Self::Chapter | Self::Volume => 0,
            Self::Extra => 1,
            Self::Special => 2,
            Self::Omnibus => 3,
            Self::Unnumbered => 4,
        }
    }
}

/// Provenance of the chosen series position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeriesOrderSource {
    /// Container metadata (`ComicInfo Number/Volume`, OPF/FB2 series index).
    Metadata,
    /// Parsed from the display title.
    Title,
    /// Parsed from the file name/path.
    Filename,
    /// Existing stored order preserved while backfilling legacy rows.
    Legacy,
}

impl SeriesOrderSource {
    /// Stable DB/API spelling.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Metadata => "metadata",
            Self::Title => "title",
            Self::Filename => "filename",
            Self::Legacy => "legacy",
        }
    }
}

/// Inputs for resolving one work's structured series position.
#[derive(Debug, Clone)]
pub struct SeriesOrderInput<'a> {
    /// Library media family (`manga`/`novel`/`book`).
    pub media_type: &'a str,
    /// Whether the work belongs to a resolved series row.
    pub has_series: bool,
    /// Display title (container title or cleaned filename title).
    pub title: &'a str,
    /// Filename or full filesystem path (the final component is parsed).
    pub filename: &'a str,
    /// Declared series number (ComicInfo `Number`, EPUB/FB2 series index).
    pub declared_number: Option<f64>,
    /// Declared volume (ComicInfo `Volume`).
    pub declared_volume: Option<f64>,
    /// Provenance label used when a declared value is selected.
    pub declared_source: SeriesOrderSource,
}

/// Resolved structured position plus the canonical sort key.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedSeriesOrder {
    /// Compatibility scalar stored in `works.series_order`.
    pub order: Option<f64>,
    /// Structured kind stored in `works.series_kind`.
    pub kind: SeriesOrderKind,
    /// Parsed/declared volume evidence.
    pub volume: Option<f64>,
    /// Parsed/declared chapter evidence (including any fractional suffix).
    pub chapter: Option<f64>,
    /// Fractional part of the chapter number (`c003.1` → `0.1`).
    pub sub: Option<f64>,
    /// Provenance of [`Self::order`].
    pub source: Option<SeriesOrderSource>,
    /// Secondary ordering number (volume for chapter-primary, chapter for
    /// volume-primary).
    pub secondary: Option<f64>,
    /// Lexicographic key `rank|primary|secondary|kind|natural-title`.
    pub sort_key: String,
}

impl ResolvedSeriesOrder {
    /// Persisted kind spelling (always one of [`SeriesOrderKind`]).
    #[must_use]
    pub fn kind_str(&self) -> &'static str {
        self.kind.as_str()
    }

    /// Persisted source spelling, when one applied.
    #[must_use]
    pub fn source_str(&self) -> Option<&'static str> {
        self.source.map(SeriesOrderSource::as_str)
    }
}

/// Resolves one work's structured position and canonical sort key.
#[must_use]
pub fn resolve_series_order(input: &SeriesOrderInput<'_>) -> ResolvedSeriesOrder {
    let title_text = parse_text(input.title, false);
    let filename_text = parse_text(input.filename, true);
    let series_work = input.has_series && is_series_media_type(input.media_type);

    let title_chapter = title_text
        .leading_c
        .or_else(|| title_text.chapter.map(|marker| marker.value));
    let filename_chapter = filename_text
        .leading_c
        .or_else(|| filename_text.chapter.map(|marker| marker.value));
    let mut chapter_evidence = title_chapter
        .or(filename_chapter)
        .or(filename_text.bare_chapter);
    let mut volume_evidence = input
        .declared_volume
        .filter(|value| value.is_finite())
        .or_else(|| title_text.volume.map(|marker| marker.value))
        .or_else(|| filename_text.volume.map(|marker| marker.value));

    let leading_c = if series_work {
        title_text
            .leading_c
            .map(|value| (value, SeriesOrderSource::Title))
            .or_else(|| {
                filename_text
                    .leading_c
                    .map(|value| (value, SeriesOrderSource::Filename))
            })
    } else {
        None
    };

    let mut chosen: Option<ChosenOrder> = None;
    if let Some((value, source)) = leading_c {
        chosen = Some(ChosenOrder {
            value,
            unit: OrderUnit::Chapter,
            source,
        });
    } else if let Some(value) = input.declared_number.filter(|value| value.is_finite()) {
        chosen = Some(ChosenOrder {
            value,
            unit: OrderUnit::Chapter,
            source: input.declared_source,
        });
    } else if series_work {
        if let Some((value, source)) = explicit_chapter_before_volume(&title_text, &filename_text) {
            chosen = Some(ChosenOrder {
                value,
                unit: OrderUnit::Chapter,
                source,
            });
        } else if let Some(value) = input.declared_volume.filter(|value| value.is_finite()) {
            chosen = Some(ChosenOrder {
                value,
                unit: OrderUnit::Volume,
                source: input.declared_source,
            });
        } else if let Some(marker) = title_text.volume {
            chosen = Some(ChosenOrder {
                value: marker.value,
                unit: OrderUnit::Volume,
                source: SeriesOrderSource::Title,
            });
        } else if let Some(marker) = filename_text.volume {
            chosen = Some(ChosenOrder {
                value: marker.value,
                unit: OrderUnit::Volume,
                source: SeriesOrderSource::Filename,
            });
        } else if let Some(marker) = title_text.chapter {
            chosen = Some(ChosenOrder {
                value: marker.value,
                unit: OrderUnit::Chapter,
                source: SeriesOrderSource::Title,
            });
        } else if let Some(marker) = filename_text.chapter {
            chosen = Some(ChosenOrder {
                value: marker.value,
                unit: OrderUnit::Chapter,
                source: SeriesOrderSource::Filename,
            });
        } else if let Some(value) = filename_text.bare_chapter {
            chosen = Some(ChosenOrder {
                value,
                unit: OrderUnit::Chapter,
                source: SeriesOrderSource::Filename,
            });
        }
    } else if let Some(value) = input.declared_volume.filter(|value| value.is_finite()) {
        chosen = Some(ChosenOrder {
            value,
            unit: OrderUnit::Volume,
            source: input.declared_source,
        });
    }

    let extra_kind = if series_work || chosen.is_some() {
        title_text.extra.or(filename_text.extra)
    } else {
        None
    };

    if !series_work && chosen.is_none() {
        chapter_evidence = None;
        volume_evidence = None;
    }

    let mut primary = chosen.map(|order| order.value);
    let primary_unit = chosen.map(|order| order.unit);
    let mut secondary = None;
    if let (Some(order), Some(unit)) = (chosen, primary_unit) {
        match unit {
            OrderUnit::Chapter => {
                chapter_evidence = Some(order.value);
                secondary = volume_evidence;
            }
            OrderUnit::Volume => {
                volume_evidence = Some(order.value);
                secondary = chapter_evidence;
            }
        }
        primary = Some(order.value);
    }

    let kind = extra_kind.unwrap_or(match primary_unit {
        Some(OrderUnit::Chapter) => SeriesOrderKind::Chapter,
        Some(OrderUnit::Volume) => SeriesOrderKind::Volume,
        None => SeriesOrderKind::Unnumbered,
    });
    let source = chosen.map(|order| order.source).or_else(|| {
        extra_kind.and_then(|_| {
            if title_text.extra.is_some() {
                Some(SeriesOrderSource::Title)
            } else if filename_text.extra.is_some() {
                Some(SeriesOrderSource::Filename)
            } else {
                None
            }
        })
    });

    let sub = chapter_evidence.and_then(fractional_part);
    let sort_key = canonical_sort_key(primary, secondary, kind, input.title);

    ResolvedSeriesOrder {
        order: primary,
        kind,
        volume: volume_evidence,
        chapter: chapter_evidence,
        sub,
        source,
        secondary,
        sort_key,
    }
}

/// Resolves a legacy row during backfill, where `works.series_order` may
/// have been collapsed from either `ComicInfo Number` or `ComicInfo Volume`.
///
/// The stored title/path evidence decides whether the legacy scalar was a
/// chapter or volume number so explicit chapter markers can still win over an
/// incidental volume and volume series keep their volume kind.
#[must_use]
pub fn resolve_legacy_order(
    media_type: &str,
    title: &str,
    filename: &str,
    legacy_order: Option<f64>,
) -> ResolvedSeriesOrder {
    let title_evidence = parse_text(title, false);
    let filename_evidence = parse_text(filename, true);
    let leading_c = title_evidence.leading_c.or(filename_evidence.leading_c);
    let chapter = title_evidence
        .leading_c
        .or(title_evidence.chapter.map(|marker| marker.value))
        .or(filename_evidence.leading_c)
        .or(filename_evidence.chapter.map(|marker| marker.value))
        .or(filename_evidence.bare_chapter);
    let volume = title_evidence
        .volume
        .map(|marker| marker.value)
        .or(filename_evidence.volume.map(|marker| marker.value));

    let legacy = legacy_order.filter(|value| value.is_finite());
    let (declared_number, declared_volume) = match (legacy, leading_c, chapter, volume) {
        (Some(value), Some(_), _, Some(parsed_volume)) if parsed_volume == value => {
            (None, Some(value))
        }
        (Some(value), Some(_), _, _) => (Some(value), None),
        (Some(value), None, Some(parsed_chapter), Some(parsed_volume))
            if parsed_volume == value && parsed_chapter != value =>
        {
            (None, Some(value))
        }
        (Some(value), None, None, Some(parsed_volume)) if parsed_volume == value => {
            (None, Some(value))
        }
        (Some(value), _, _, _) => (Some(value), None),
        (None, _, _, _) => (None, None),
    };

    resolve_series_order(&SeriesOrderInput {
        media_type,
        has_series: true,
        title,
        filename,
        declared_number,
        declared_volume,
        declared_source: SeriesOrderSource::Legacy,
    })
}

/// Builds the canonical lexicographic key.
///
/// `rank` 0 = numbered evidence, 1 = unnumbered extra/special/omnibus,
/// 2 = unnumbered/unknown. Numeric components are zero-padded fixed-point
/// values (4 fractional digits) so SQL text comparison matches numeric order.
#[must_use]
pub fn canonical_sort_key(
    primary: Option<f64>,
    secondary: Option<f64>,
    kind: SeriesOrderKind,
    title: &str,
) -> String {
    let rank = if primary.is_some() {
        0
    } else if kind.is_extra_like() {
        1
    } else {
        2
    };
    let primary_key = number_key(primary);
    let secondary_key = number_key(secondary);
    let title_key = natural_title_key(title);
    format!(
        "{rank}|{primary_key}|{secondary_key}|{}|{title_key}",
        kind.sort_rank()
    )
}

/// Lowercased, digit-padded natural title key used as the final tie-break.
#[must_use]
pub fn natural_title_key(title: &str) -> String {
    let lowered = title.to_lowercase();
    let mut out = String::with_capacity(lowered.len());
    let mut chars = lowered.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch.is_ascii_digit() {
            let mut digits = String::new();
            digits.push(ch);
            while let Some(&next) = chars.peek() {
                if next.is_ascii_digit() {
                    digits.push(next);
                    let _ = chars.next();
                } else {
                    break;
                }
            }
            if digits.len() < 12 {
                for _ in 0..(12 - digits.len()) {
                    out.push('0');
                }
            } else if digits.len() > 12 {
                // Extremely long digit runs are compared by their last 12 digits
                // after the fixed-width prefix is already saturated.
                let start = digits.len().saturating_sub(12);
                out.push_str(digits.get(start..).unwrap_or(&digits));
                continue;
            }
            out.push_str(&digits);
        } else if ch == '|' {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out
}

#[derive(Debug, Clone, Copy)]
enum OrderUnit {
    Chapter,
    Volume,
}

#[derive(Debug, Clone, Copy)]
struct ChosenOrder {
    value: f64,
    unit: OrderUnit,
    source: SeriesOrderSource,
}

#[derive(Debug, Clone, Copy)]
struct Marker {
    value: f64,
    pos: usize,
}

#[derive(Debug, Default)]
struct TextEvidence {
    leading_c: Option<f64>,
    volume: Option<Marker>,
    chapter: Option<Marker>,
    bare_chapter: Option<f64>,
    extra: Option<SeriesOrderKind>,
}

fn explicit_chapter_before_volume(
    title: &TextEvidence,
    filename: &TextEvidence,
) -> Option<(f64, SeriesOrderSource)> {
    if let Some(chapter) = title.chapter
        && title.volume.is_none_or(|volume| chapter.pos < volume.pos)
    {
        return Some((chapter.value, SeriesOrderSource::Title));
    }
    if let Some(chapter) = filename.chapter
        && filename
            .volume
            .is_none_or(|volume| chapter.pos < volume.pos)
    {
        return Some((chapter.value, SeriesOrderSource::Filename));
    }
    None
}

fn parse_text(raw: &str, is_filename: bool) -> TextEvidence {
    let base = if is_filename {
        raw.rsplit(['/', '\\']).next().unwrap_or(raw)
    } else {
        raw
    };
    let stripped = if is_filename {
        fallbacks::strip_media_extension(base)
    } else {
        base
    };
    let lowered = stripped.to_lowercase();
    let leading_c = fallbacks::leading_c_chapter_order(&lowered);
    let volume = volume_keyword_order(&lowered).or_else(|| volume_letter_order(&lowered));
    let chapter = chapter_keyword_order(&lowered);
    let bare_chapter =
        if is_filename && leading_c.is_none() && volume.is_none() && chapter.is_none() {
            bare_trailing_order(&lowered)
        } else {
            None
        };
    let extra = detect_extra_kind(&lowered);
    TextEvidence {
        leading_c,
        volume,
        chapter,
        bare_chapter,
        extra,
    }
}

fn is_series_media_type(media_type: &str) -> bool {
    matches!(media_type, "manga" | "novel")
}

fn number_key(value: Option<f64>) -> String {
    let Some(value) = value.filter(|value| value.is_finite() && *value >= 0.0) else {
        return "000000000000".to_owned();
    };
    let scaled = (value * 10_000.0).round().clamp(0.0, 999_999_999_999.0) as u64;
    format!("{scaled:012}")
}

fn fractional_part(value: f64) -> Option<f64> {
    if !value.is_finite() {
        return None;
    }
    let fraction = value - value.trunc();
    let rounded = (fraction * 100.0).round() / 100.0;
    (rounded > 0.0).then_some(rounded)
}

fn detect_extra_kind(lowered: &str) -> Option<SeriesOrderKind> {
    for (needle, kind) in [
        ("omnibus", SeriesOrderKind::Omnibus),
        ("special", SeriesOrderKind::Special),
        ("bonus", SeriesOrderKind::Extra),
        ("extras", SeriesOrderKind::Extra),
        ("extra", SeriesOrderKind::Extra),
        ("omake", SeriesOrderKind::Extra),
    ] {
        if contains_word(lowered, needle) {
            return Some(kind);
        }
    }
    None
}

fn contains_word(haystack: &str, needle: &str) -> bool {
    let bytes = haystack.as_bytes();
    let needle_bytes = needle.as_bytes();
    if needle_bytes.is_empty() || needle_bytes.len() > bytes.len() {
        return false;
    }
    let mut start = 0;
    while start + needle_bytes.len() <= bytes.len() {
        let Some(window) = bytes.get(start..start + needle_bytes.len()) else {
            return false;
        };
        if window.eq_ignore_ascii_case(needle_bytes) {
            let before_ok =
                start == 0 || !bytes.get(start - 1).is_some_and(u8::is_ascii_alphanumeric);
            let end = start + needle_bytes.len();
            let after_ok =
                end == bytes.len() || !bytes.get(end).is_some_and(u8::is_ascii_alphanumeric);
            if before_ok && after_ok {
                return true;
            }
        }
        start += 1;
    }
    false
}

fn blocked_by_letter(name: &str, index: usize) -> bool {
    name.get(..index)
        .and_then(|prefix| prefix.chars().next_back())
        .is_some_and(|ch| ch.is_ascii_alphabetic())
}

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

fn volume_keyword_order(name: &str) -> Option<Marker> {
    for (index, _) in name.char_indices() {
        let Some(rest) = name.get(index..).and_then(|rest| rest.strip_prefix("vol")) else {
            continue;
        };
        if blocked_by_letter(name, index) {
            continue;
        }
        let keyword_length = if rest.starts_with("ume") { 6 } else { 3 };
        let mut cursor = index + keyword_length;
        if name.get(cursor..).is_some_and(|rest| rest.starts_with('.')) {
            cursor += 1;
        }
        cursor = skip_whitespace(name, cursor);
        if let Some(value) = name
            .get(cursor..)
            .and_then(|tail| parse_number(tail, &['.', '_']))
        {
            return Some(Marker { value, pos: index });
        }
    }
    None
}

fn volume_letter_order(name: &str) -> Option<Marker> {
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
        let end = cursor + digits.min(3);
        if let Some(value) = name
            .get(cursor..end)
            .and_then(|tail| parse_number(tail, &[]))
        {
            return Some(Marker { value, pos: index });
        }
    }
    None
}

fn chapter_keyword_order(name: &str) -> Option<Marker> {
    const CHAPTER_KEYWORDS: &[&str] = &["chapter", "capítulo", "capitulo", "ch", "cap"];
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
            if let Some(value) = name
                .get(cursor..)
                .and_then(|tail| parse_number(tail, &['.', '_']))
            {
                return Some(Marker { value, pos: index });
            }
        }
    }
    None
}

fn bare_trailing_order(name: &str) -> Option<f64> {
    let stripped = fallbacks::strip_bracket_groups(name);
    let collapsed = fallbacks::collapse_whitespace(&stripped);
    let trimmed = collapsed
        .trim_matches(|ch: char| ch.is_whitespace() || matches!(ch, '-' | '–' | '—' | '_'));
    let (whole_text, fraction) = split_trailing_number(trimmed)?;
    let fraction_length = fraction.map_or(0, |digits| digits.len() + 1);
    let number_start = trimmed.len() - whole_text.len() - fraction_length;
    let separator_start = separator_run_start(trimmed, number_start)?;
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

fn trailing_ascii_digits(text: &str) -> &str {
    let trimmed = text.trim_end_matches(|ch: char| ch.is_ascii_digit());
    text.get(trimmed.len()..).unwrap_or("")
}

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

#[cfg(test)]
mod tests;
