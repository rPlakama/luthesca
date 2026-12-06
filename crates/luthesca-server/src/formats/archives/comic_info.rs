//! `ComicInfo.xml` metadata extraction (quick-xml, tolerant of unknown tags).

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
    /// `<Writer>`.
    pub writer: Option<String>,
    /// `<Summary>`.
    pub summary: Option<String>,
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
        _ => {}
    }
}
