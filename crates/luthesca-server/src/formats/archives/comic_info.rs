//! `ComicInfo.xml` metadata extraction (quick-xml, tolerant of unknown tags).

/// Maximum tag strings surfaced from one `ComicInfo.xml`.
///
/// The catalog writer drops tags longer than 128 chars; this cap only guards
/// against pathological genre lists (the reference collection has at most a
/// handful per file).
pub const MAX_COMIC_INFO_TAGS: usize = 64;

/// Metadata parsed from a root `ComicInfo.xml` part.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ComicInfo {
    /// `<Title>`.
    pub title: Option<String>,
    /// `<Series>`.
    pub series: Option<String>,
    /// `<Number>`.
    pub number: Option<String>,
    /// `<Volume>`.
    pub volume: Option<String>,
    /// `<Writer>` (falls back to `<Penciller>` for the author display name).
    pub writer: Option<String>,
    /// `<Summary>`.
    pub summary: Option<String>,
    /// `<Genre>` — comma/semicolon separated genre list.
    pub genre: Option<String>,
    /// `<Tags>` — optional extra tag list (same splitting rules as `Genre`).
    pub tags: Option<String>,
    /// `<Language>` — declared content language (`es`, `en`, …).
    pub language: Option<String>,
    /// `<Manga>` — reading direction hint (`Yes`, `YesAndRightToLeft`, `No`).
    pub manga: Option<String>,
    /// `<Web>` — space/comma separated external URLs (AniList, MangaDex, MAL, ...).
    pub web: Option<String>,
    /// `<Notes>` — optional provider notes/URLs.
    pub notes: Option<String>,
    /// `<GTIN>` — ISBN / UPC identifier (ComicInfo v2.1+).
    pub gtin: Option<String>,
}

impl ComicInfo {
    /// Tags derived from `<Genre>` + `<Tags>`, split on `,`/`;`, trimmed,
    /// de-duplicated (case-insensitively) and capped at
    /// [`MAX_COMIC_INFO_TAGS`] entries.
    #[must_use]
    pub fn tag_list(&self) -> Vec<String> {
        let mut tags: Vec<String> = Vec::new();
        for raw in [self.genre.as_deref(), self.tags.as_deref()]
            .into_iter()
            .flatten()
        {
            for part in raw.split([',', ';']) {
                let tag = part.trim();
                if tag.is_empty()
                    || tag.len() > 256
                    || tags
                        .iter()
                        .any(|existing| existing.eq_ignore_ascii_case(tag))
                {
                    continue;
                }
                tags.push(tag.to_owned());
                if tags.len() >= MAX_COMIC_INFO_TAGS {
                    return tags;
                }
            }
        }
        tags
    }

    /// Declared language normalized to a trimmed lowercase tag (`es`, `pt-br`).
    #[must_use]
    pub fn language_tag(&self) -> Option<String> {
        self.language
            .as_deref()
            .map(str::trim)
            .filter(|language| !language.is_empty())
            .map(str::to_ascii_lowercase)
    }

    /// Returns `true` when `<Manga>` indicates right-to-left reading (`Yes` or `YesAndRightToLeft`).
    #[must_use]
    pub fn is_rtl_manga(&self) -> bool {
        matches!(
            self.manga.as_deref().map(str::trim),
            Some(v) if v.eq_ignore_ascii_case("yes") || v.eq_ignore_ascii_case("yesandrighttoleft")
        )
    }
}

/// Parse the subset of `ComicInfo.xml` the catalog exposes.
///
/// Entity references arrive as separate [`quick_xml::events::Event::GeneralRef`]
/// events in quick-xml 0.42, so text runs and references are accumulated until
/// the closing tag instead of assigning on every text event.
#[must_use]
pub fn parse_comic_info(xml: &[u8]) -> ComicInfo {
    use quick_xml::events::Event;

    let mut reader = quick_xml::Reader::from_reader(xml);
    // Keep inner whitespace: entity references split text into separate events,
    // so trimming each fragment would join words around `&amp;`/`&#...;`.
    reader.config_mut().trim_text(false);
    let mut info = ComicInfo::default();
    let mut field = String::new();
    let mut value = String::new();
    let mut buffer = Vec::new();
    loop {
        match reader.read_event_into(&mut buffer) {
            Ok(Event::Start(start)) => {
                field = start.local_name().as_ref().to_owned();
                value.clear();
            }
            Ok(Event::Text(text)) => {
                if !field.is_empty() {
                    let raw = text.into_inner();
                    match quick_xml::escape::unescape(&raw) {
                        Ok(decoded) => value.push_str(&decoded),
                        Err(_) => value.push_str(&raw),
                    }
                }
            }
            Ok(Event::GeneralRef(reference)) => {
                if !field.is_empty()
                    && let Some(character) = resolve_xml_reference(&reference.into_inner())
                {
                    value.push(character);
                }
            }
            Ok(Event::End(_)) => {
                if !field.is_empty() {
                    let trimmed = value.trim().to_owned();
                    assign_comic_field(&mut info, &field, trimmed);
                    value.clear();
                }
                field.clear();
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buffer.clear();
    }
    info
}

fn resolve_xml_reference(reference: &str) -> Option<char> {
    if let Some(number) = reference.strip_prefix('#') {
        let (digits, radix) = match number.strip_prefix(['x', 'X']) {
            Some(hex) => (hex, 16),
            None => (number, 10),
        };
        let code = u32::from_str_radix(digits, radix).ok()?;
        return char::from_u32(code);
    }
    quick_xml::escape::resolve_predefined_entity(reference).and_then(|resolved| {
        let mut characters = resolved.chars();
        characters.next()
    })
}

fn assign_comic_field(info: &mut ComicInfo, field: &str, value: String) {
    if value.is_empty() {
        return;
    }
    match field {
        "Title" => info.title = Some(value),
        "Series" => info.series = Some(value),
        "Number" => info.number = Some(value),
        "Volume" => info.volume = Some(value),
        "Writer" | "Penciller" => {
            info.writer.get_or_insert(value);
        }
        "Summary" => info.summary = Some(value),
        "Genre" => info.genre = Some(value),
        "Tags" => info.tags = Some(value),
        "Language" => info.language = Some(value),
        "Manga" => info.manga = Some(value),
        "Web" => info.web = Some(value),
        "Notes" => info.notes = Some(value),
        "GTIN" => info.gtin = Some(value),
        _ => {}
    }
}
