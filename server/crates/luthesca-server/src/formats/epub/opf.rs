//! OPF package parser: Dublin Core metadata, manifest, spine and cover refs.
//!
//! `META-INF/container.xml` gives the `.opf` full path; the package document is
//! parsed with a bounded streaming `quick-xml` reader (threat T2: XML is capped
//! at [`MAX_XML_BYTES`]).

use std::collections::HashMap;

use quick_xml::XmlVersion;
use quick_xml::events::{BytesStart, Event};
use quick_xml::reader::Reader as XmlReader;

use super::FORMAT_EPUB;
use super::zip::{Archive, MAX_XML_BYTES, ReadBudget, entry_names, parent_dir, resolve_path};
use crate::formats::markup::{self, clean_meta, decode_text, normalize_text, text_error};
use crate::formats::{FormatError, FormatResult};

pub(super) fn xml_attribute(element: &BytesStart<'_>, name: &str) -> Option<String> {
    for attribute in element.attributes().flatten() {
        if attribute
            .key
            .local_name()
            .into_inner()
            .eq_ignore_ascii_case(name)
        {
            return attribute
                .normalized_value(XmlVersion::Implicit1_0)
                .ok()
                .map(|value| value.into_owned());
        }
    }
    None
}

/// One `<manifest><item>` entry.
#[derive(Debug, Clone, Default)]
pub(super) struct ManifestItem {
    pub(super) id: String,
    pub(super) href: String,
    pub(super) media_type: String,
    pub(super) properties: Vec<String>,
}

impl ManifestItem {
    pub(super) fn is_image(&self) -> bool {
        self.media_type.starts_with("image/")
            && !self.media_type.eq_ignore_ascii_case("image/svg+xml")
    }
}

/// One `<spine><itemref>` entry after idref → manifest resolution.
#[derive(Debug, Clone, Default)]
pub(super) struct SpineEntry {
    pub(super) idref: String,
    pub(super) href: String,
    pub(super) media_type: String,
    pub(super) linear: bool,
}

/// Parsed OPF package document.
#[derive(Debug, Clone, Default)]
pub(super) struct Package {
    pub(super) opf_dir: String,
    pub(super) title: Option<String>,
    pub(super) authors: Vec<String>,
    pub(super) language: Option<String>,
    pub(super) description: Option<String>,
    pub(super) subjects: Vec<String>,
    pub(super) series: Option<String>,
    pub(super) series_index: Option<f32>,
    pub(super) fixed_layout: bool,
    pub(super) manifest: Vec<ManifestItem>,
    pub(super) spine: Vec<SpineEntry>,
    pub(super) spine_toc: Option<String>,
    pub(super) page_progression_direction: Option<String>,
    pub(super) cover_meta_id: Option<String>,
    pub(super) guide_cover_href: Option<String>,
    pub(super) nav_href: Option<String>,
    pub(super) isbn: Option<String>,
}

impl Package {
    pub(super) fn resolved(&self, raw_href: &str) -> FormatResult<String> {
        resolve_path(&self.opf_dir, raw_href)
    }

    pub(super) fn manifest_by_id(&self, id: &str) -> Option<&ManifestItem> {
        self.manifest.iter().find(|item| item.id == id)
    }

    pub(super) fn nav_item(&self) -> Option<&ManifestItem> {
        self.manifest.iter().find(|item| {
            item.properties
                .iter()
                .any(|property| property.eq_ignore_ascii_case("nav"))
        })
    }

    pub(super) fn ncx_item(&self) -> Option<&ManifestItem> {
        let by_toc_reference = self
            .spine_toc
            .as_deref()
            .and_then(|idref| self.manifest_by_id(idref));
        by_toc_reference.or_else(|| {
            self.manifest
                .iter()
                .find(|item| item.media_type.contains("dtbncx"))
        })
    }

    pub(super) fn cover_href(&self) -> Option<(String, Option<String>)> {
        if let Some(item) = self.manifest.iter().find(|item| {
            item.properties
                .iter()
                .any(|property| property.eq_ignore_ascii_case("cover-image"))
        }) {
            return self
                .resolved(&item.href)
                .ok()
                .map(|href| (href, Some(item.media_type.clone())));
        }
        if let Some(id) = self.cover_meta_id.as_deref()
            && let Some(item) = self.manifest_by_id(id)
        {
            return self
                .resolved(&item.href)
                .ok()
                .map(|href| (href, Some(item.media_type.clone())));
        }
        if let Some(raw) = self.guide_cover_href.as_deref()
            && let Ok(href) = self.resolved(raw)
        {
            let media_type = self
                .manifest
                .iter()
                .find(|item| resolve_path(&self.opf_dir, &item.href).ok().as_deref() == Some(&href))
                .map(|item| item.media_type.clone());
            return Some((href, media_type));
        }
        self.manifest
            .iter()
            .find(|item| item.is_image() && item.href.to_ascii_lowercase().contains("cover"))
            .and_then(|item| {
                self.resolved(&item.href)
                    .ok()
                    .map(|href| (href, Some(item.media_type.clone())))
            })
    }
}

/// Resolves an XML `GeneralRef` (`&amp;`, `&#233;`, …) to its replacement text.
pub(crate) fn resolve_xml_reference(reference: &quick_xml::events::BytesRef<'_>) -> Option<String> {
    if reference.is_char_ref() {
        return reference
            .resolve_char_ref()
            .ok()
            .flatten()
            .map(|ch| ch.to_string());
    }
    quick_xml::escape::resolve_predefined_entity(reference.as_ref()).map(str::to_string)
}

/// What an OPF `<meta>`/Dublin-Core element is currently capturing text for.
#[derive(Debug, Clone)]
enum Capture {
    Title,
    Creator,
    Language,
    Description,
    Subject,
    Identifier,
    MetaText {
        name: Option<String>,
        property: Option<String>,
        content: Option<String>,
    },
}

impl Capture {
    fn element(&self) -> &'static str {
        match self {
            Capture::Title => "title",
            Capture::Creator => "creator",
            Capture::Language => "language",
            Capture::Description => "description",
            Capture::Subject => "subject",
            Capture::Identifier => "identifier",
            Capture::MetaText { .. } => "meta",
        }
    }
}

fn start_capture(local: &str) -> Option<Capture> {
    match local {
        "title" => Some(Capture::Title),
        "creator" => Some(Capture::Creator),
        "language" => Some(Capture::Language),
        "description" => Some(Capture::Description),
        "subject" => Some(Capture::Subject),
        "identifier" => Some(Capture::Identifier),
        _ => None,
    }
}

fn apply_meta(
    package: &mut Package,
    name: Option<&str>,
    property: Option<&str>,
    content: Option<&str>,
    text: &str,
) {
    let value = content
        .map(str::to_string)
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| normalize_text(text));
    if value.is_empty() {
        return;
    }
    if name.is_some_and(|name| name.eq_ignore_ascii_case("cover")) {
        package.cover_meta_id = Some(value);
        return;
    }
    if name.is_some_and(|name| name.eq_ignore_ascii_case("calibre:series")) {
        package.series.get_or_insert(value);
        return;
    }
    if name.is_some_and(|name| name.eq_ignore_ascii_case("calibre:series_index")) {
        package.series_index = value.parse().ok();
        return;
    }
    let Some(property) = property else {
        return;
    };
    if property.eq_ignore_ascii_case("belongs-to-collection") {
        package.series.get_or_insert(value);
    } else if property.eq_ignore_ascii_case("group-position") {
        package.series_index = value.parse().ok();
    } else if property.eq_ignore_ascii_case("rendition:layout") {
        package.fixed_layout = value.trim().eq_ignore_ascii_case("pre-paginated");
    } else if property.eq_ignore_ascii_case("dcterms:modified") {
        // Not part of the catalog metadata we surface.
    }
}

fn handle_package_start(package: &mut Package, element: &BytesStart<'_>, local: &str) {
    match local {
        "package" => {
            if xml_attribute(element, "rendition:layout")
                .is_some_and(|layout| layout.eq_ignore_ascii_case("pre-paginated"))
            {
                package.fixed_layout = true;
            }
        }
        "spine" => {
            package.spine_toc = xml_attribute(element, "toc");
            package.page_progression_direction =
                xml_attribute(element, "page-progression-direction")
                    .map(|v| v.trim().to_ascii_lowercase())
                    .filter(|v| v == "rtl" || v == "ltr" || v == "default");
        }
        "item" => {
            package.manifest.push(ManifestItem {
                id: xml_attribute(element, "id").unwrap_or_default(),
                href: xml_attribute(element, "href").unwrap_or_default(),
                media_type: xml_attribute(element, "media-type").unwrap_or_default(),
                properties: split_properties(
                    &xml_attribute(element, "properties").unwrap_or_default(),
                ),
            });
        }
        "itemref" => {
            let properties =
                split_properties(&xml_attribute(element, "properties").unwrap_or_default());
            if properties
                .iter()
                .any(|property| property.contains("pre-paginated"))
            {
                package.fixed_layout = true;
            }
            package.spine.push(SpineEntry {
                idref: xml_attribute(element, "idref").unwrap_or_default(),
                linear: xml_attribute(element, "linear")
                    .is_none_or(|linear| !linear.eq_ignore_ascii_case("no")),
                ..SpineEntry::default()
            });
        }
        "reference"
            if xml_attribute(element, "type")
                .is_some_and(|kind| kind.eq_ignore_ascii_case("cover")) =>
        {
            package.guide_cover_href = xml_attribute(element, "href");
        }
        _ => {}
    }
}

fn split_properties(raw: &str) -> Vec<String> {
    raw.split_whitespace()
        .map(|property| property.to_ascii_lowercase())
        .collect()
}

fn finalize_capture(package: &mut Package, capture: Capture, text: &str) {
    let text = normalize_text(text);
    match capture {
        Capture::Title => {
            if package.title.is_none() && !text.is_empty() {
                package.title = clean_meta(&text);
            }
        }
        Capture::Creator => {
            if let Some(creator) = clean_meta(&text)
                && !package.authors.iter().any(|author| author == &creator)
            {
                package.authors.push(creator);
            }
        }
        Capture::Language => {
            if package.language.is_none() {
                package.language = clean_meta(&text).map(|language| language.to_ascii_lowercase());
            }
        }
        Capture::Description => {
            if package.description.is_none() {
                // `clean_meta` trims to 512 chars (display-name cap); summaries
                // keep the documented 2,000-char adapter cap instead.
                let plain = normalize_text(&markup::plain_text(&text));
                let capped = if plain.chars().count() > 2000 {
                    plain.chars().take(2000).collect()
                } else {
                    plain
                };
                if !capped.is_empty() {
                    package.description = Some(capped);
                }
            }
        }
        Capture::Subject => {
            if let Some(subject) = clean_meta(&text)
                && !package.subjects.iter().any(|existing| existing == &subject)
            {
                package.subjects.push(subject);
            }
        }
        Capture::Identifier => {
            if package.isbn.is_none()
                && let Some(isbn) = luthesca_metadata::normalize_isbn(&text)
            {
                package.isbn = Some(isbn);
            }
        }
        Capture::MetaText {
            name,
            property,
            content,
        } => apply_meta(
            package,
            name.as_deref(),
            property.as_deref(),
            content.as_deref(),
            &text,
        ),
    }
}

fn parse_package(source: &str, opf_path: &str) -> FormatResult<Package> {
    let mut package = Package {
        opf_dir: parent_dir(opf_path),
        ..Package::default()
    };
    let mut reader = XmlReader::from_str(source);
    reader.config_mut().trim_text(true);
    let mut text = String::new();
    let mut capture: Option<Capture> = None;
    loop {
        let event = reader
            .read_event()
            .map_err(|err| FormatError::invalid(format!("invalid OPF XML: {err}")))?;
        match event {
            Event::Eof => break,
            Event::Start(start) => {
                let local = start.local_name().into_inner().to_ascii_lowercase();
                handle_package_start(&mut package, &start, &local);
                if capture.is_none() {
                    capture = if local == "meta" {
                        Some(Capture::MetaText {
                            name: xml_attribute(&start, "name"),
                            property: xml_attribute(&start, "property"),
                            content: xml_attribute(&start, "content"),
                        })
                    } else {
                        start_capture(&local)
                    };
                    text.clear();
                } else {
                    // Nested markup inside the captured Dublin Core element
                    // (e.g. `<dc:description><p>…</p></dc:description>`): keep
                    // the capture and preserve a word boundary.
                    text.push(' ');
                }
            }
            Event::Empty(empty) => {
                let local = empty.local_name().into_inner().to_ascii_lowercase();
                if local == "meta" {
                    apply_meta(
                        &mut package,
                        xml_attribute(&empty, "name").as_deref(),
                        xml_attribute(&empty, "property").as_deref(),
                        xml_attribute(&empty, "content").as_deref(),
                        "",
                    );
                } else {
                    handle_package_start(&mut package, &empty, &local);
                }
            }
            Event::Text(contents) => {
                if capture.is_some() {
                    text.push_str(&contents.xml_content(XmlVersion::Implicit1_0));
                }
            }
            Event::GeneralRef(reference) => {
                if capture.is_some()
                    && let Some(replacement) = resolve_xml_reference(&reference)
                {
                    text.push_str(&replacement);
                }
            }
            Event::End(end) => {
                let local = end.local_name().into_inner().to_ascii_lowercase();
                if let Some(active) = capture.as_ref()
                    && active.element() == local
                    && let Some(done) = capture.take()
                {
                    finalize_capture(&mut package, done, &text);
                    text.clear();
                } else if capture.is_some() {
                    // Closing a nested element inside the captured text.
                    text.push(' ');
                }
            }
            _ => {}
        }
    }
    // Resolve spine itemrefs against the manifest (borrow-free local copies so
    // the mutable loop below cannot alias the package's own manifest).
    let manifest: HashMap<String, ManifestItem> = package
        .manifest
        .iter()
        .map(|item| (item.id.clone(), item.clone()))
        .collect();
    let opf_dir = package.opf_dir.clone();
    for entry in &mut package.spine {
        let Some(item) = manifest.get(&entry.idref) else {
            continue;
        };
        entry.href = resolve_path(&opf_dir, &item.href)?;
        entry.media_type.clone_from(&item.media_type);
    }
    package.nav_href = package
        .nav_item()
        .and_then(|item| package.resolved(&item.href).ok());
    Ok(package)
}

/// Opens an EPUB and parses `META-INF/container.xml` → OPF package.
pub(super) fn open_package(zip: &mut Archive, budget: &mut ReadBudget) -> FormatResult<Package> {
    let container = budget.read_entry(zip, "META-INF/container.xml", MAX_XML_BYTES)?;
    let container = decode_text(&container);
    let opf_path = find_opf_path(&container).or_else(|| {
        entry_names(zip)
            .into_iter()
            .find(|name| name.to_ascii_lowercase().ends_with(".opf"))
    });
    let Some(opf_path) = opf_path else {
        return Err(text_error(FORMAT_EPUB, "no OPF package found in container"));
    };
    let opf = budget.read_entry(zip, &opf_path, MAX_XML_BYTES)?;
    parse_package(&decode_text(&opf), &opf_path)
}

/// Returns a map of resolved manifest `href -> media_type` for resource serving.
pub(crate) fn opf_manifest_map(
    zip: &mut Archive,
    budget: &mut ReadBudget,
) -> FormatResult<HashMap<String, String>> {
    let package = open_package(zip, budget)?;
    let mut map = HashMap::with_capacity(package.manifest.len());
    for item in &package.manifest {
        if let Ok(resolved) = package.resolved(&item.href) {
            map.insert(resolved, item.media_type.clone());
        }
    }
    Ok(map)
}

fn find_opf_path(container_xml: &str) -> Option<String> {
    let mut reader = XmlReader::from_str(container_xml);
    reader.config_mut().trim_text(true);
    loop {
        match reader.read_event() {
            Ok(Event::Start(element)) | Ok(Event::Empty(element)) => {
                if element
                    .local_name()
                    .into_inner()
                    .eq_ignore_ascii_case("rootfile")
                {
                    let path = xml_attribute(&element, "full-path")?;
                    if !path.trim().is_empty() {
                        return Some(path);
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => return None,
            _ => {}
        }
    }
}
