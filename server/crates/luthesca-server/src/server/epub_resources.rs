//! Authenticated, immutable EPUB embedded resource endpoint (T3.1).
//!
//! Serves manifest-declared images, fonts, and stylesheets from EPUB containers
//! at `GET /api/v1/works/{id}/resources/{*href}` with path-traversal rejection,
//! MIME allowlisting, SVG XSS sanitization, and strong ETag / immutable caching.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, LazyLock};

use axum::body::Body;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use quick_xml::XmlVersion;
use quick_xml::events::{BytesStart, Event};
use quick_xml::reader::Reader;
use serde::Deserialize;

use super::ApiError;
use super::AppState;
use super::auth::Authenticated;
use super::catalog::load_work;
use super::reader_extra::set_header;
use super::services::{content_hash, if_none_match_matches};
use crate::formats::epub::{open_text_archive, read_text_zip_entry, safe_entry_name};
use crate::formats::markup::MAX_IMAGE_BYTES;
use crate::formats::parse_cache::{FileCache, FileVersion};
use crate::formats::{FormatError, FormatResult};

static MANIFEST_CACHE: LazyLock<FileCache<Arc<HashMap<String, String>>>> =
    LazyLock::new(|| FileCache::new("epub-manifest", 64, 8 * 1024 * 1024));

#[derive(Debug, Default, Deserialize)]
pub(crate) struct ResourceQuery {
    v: Option<String>,
}

/// Lowercased media type with any `; charset=...`-style parameters removed.
fn base_mime(mime: &str) -> String {
    mime.split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
}

fn is_allowed_resource_mime(mime: &str) -> bool {
    matches!(
        base_mime(mime).as_str(),
        "image/jpeg"
            | "image/jpg"
            | "image/png"
            | "image/webp"
            | "image/gif"
            | "image/svg+xml"
            | "font/woff2"
            | "font/woff"
            | "font/ttf"
            | "font/otf"
            | "application/vnd.ms-opentype"
            | "application/font-woff"
            | "application/font-sfnt"
            | "text/css"
    )
}

/// `GET /api/v1/works/{id}/resources/{*href}`.
pub(crate) async fn work_resource(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    AxumPath((work_id, raw_href)): AxumPath<(String, String)>,
    Query(query): Query<ResourceQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let started = std::time::Instant::now();
    let work = load_work(&state, &session.account, &work_id).await?;
    if work.format != "epub" && work.format != "epub_fxl" {
        return Err(ApiError::BadRequest("work is not an EPUB document"));
    }
    let href = raw_href.trim_start_matches('/');
    if !safe_entry_name(href) {
        return Err(ApiError::BadRequest("invalid resource path"));
    }
    let etag = format!(
        "\"res-{}-{}-{}\"",
        work.fs_mtime_ns,
        work.fs_size,
        content_hash(href.as_bytes())
    );
    let versioned = query
        .v
        .as_deref()
        .is_some_and(|v| v == work.fs_mtime_ns.to_string());
    let cache_control = if versioned {
        "private, max-age=31536000, immutable"
    } else {
        "private, max-age=86400"
    };
    if if_none_match_matches(&headers, &etag) {
        let mut resp = StatusCode::NOT_MODIFIED.into_response();
        set_header(resp.headers_mut(), header::ETAG, &etag);
        set_header(resp.headers_mut(), header::CACHE_CONTROL, cache_control);
        return Ok(resp);
    }

    let path = work.fs_path.clone();
    let href_owned = href.to_owned();
    let result = tokio::task::spawn_blocking(move || read_epub_resource(&path, &href_owned))
        .await
        .map_err(|_| ApiError::Internal)?;

    let (bytes, mime) = match result {
        Ok(pair) => pair,
        Err(FormatError::PathTraversal(_) | FormatError::Unsupported(_)) => {
            return Err(ApiError::NotFound);
        }
        Err(_) => return Err(ApiError::Internal),
    };

    let mut resp = (StatusCode::OK, Body::from(bytes)).into_response();
    set_header(resp.headers_mut(), header::CONTENT_TYPE, &mime);
    set_header(resp.headers_mut(), header::ETAG, &etag);
    set_header(resp.headers_mut(), header::CACHE_CONTROL, cache_control);
    set_header(
        resp.headers_mut(),
        header::X_CONTENT_TYPE_OPTIONS,
        "nosniff",
    );
    set_header(
        resp.headers_mut(),
        header::HeaderName::from_static("server-timing"),
        &format!("total;dur={:.2}", started.elapsed().as_secs_f64() * 1000.0),
    );
    Ok(resp)
}

fn read_epub_resource(path: &Path, href: &str) -> FormatResult<(Vec<u8>, String)> {
    let version = FileVersion::capture(path)?;
    let manifest = if let Some(cached) = MANIFEST_CACHE.get(&version) {
        cached
    } else {
        let (mut zip, mut budget) = open_text_archive(path)?;
        let package = crate::formats::epub::opf_manifest_map(&mut zip, &mut budget)?;
        let approx = u64::try_from(package.len()).unwrap_or(0).saturating_mul(96);
        let arc = Arc::new(package);
        MANIFEST_CACHE.insert(version, Arc::clone(&arc), approx);
        arc
    };

    let Some(mime) = manifest.get(href) else {
        return Err(FormatError::Unsupported("resource not found".to_owned()));
    };
    // Normalize the MIME type once (stripping parameters such as
    // `; charset=utf-8`) and reuse the same base value for allowlisting and
    // SVG sanitization dispatch, so a parameterized `image/svg+xml` cannot
    // bypass sanitization.
    let base = base_mime(mime);
    if !is_allowed_resource_mime(&base) {
        return Err(FormatError::Unsupported(format!(
            "disallowed EPUB resource MIME: {mime}"
        )));
    }
    let Some(bytes) = read_text_zip_entry(path, href, MAX_IMAGE_BYTES)? else {
        return Err(FormatError::Unsupported("resource not found".to_owned()));
    };
    Ok(finalize_resource(mime, bytes))
}

/// Applies the per-MIME payload policy for one validated resource.
///
/// SVG payloads are always sanitized, regardless of any MIME parameters on the
/// manifest entry; other resources pass through with their original MIME.
fn finalize_resource(mime: &str, bytes: Vec<u8>) -> (Vec<u8>, String) {
    if base_mime(mime) == "image/svg+xml" {
        let raw = String::from_utf8_lossy(&bytes);
        return (sanitize_svg(&raw).into_bytes(), "image/svg+xml".to_owned());
    }
    (bytes, mime.to_owned())
}

/// Allowed SVG element names, canonical XML casing.
const ALLOWED_SVG_TAGS: &[&str] = &[
    "svg",
    "g",
    "path",
    "rect",
    "circle",
    "ellipse",
    "line",
    "polyline",
    "polygon",
    "text",
    "tspan",
    "textPath",
    "defs",
    "clipPath",
    "mask",
    "pattern",
    "linearGradient",
    "radialGradient",
    "stop",
    "title",
    "desc",
    "use",
    "image",
    "symbol",
    "marker",
    "filter",
    "feGaussianBlur",
    "feOffset",
    "feBlend",
    "feColorMatrix",
    "feComponentTransfer",
    "feFuncR",
    "feFuncG",
    "feFuncB",
    "feFuncA",
    "feComposite",
    "feFlood",
    "feMerge",
    "feMergeNode",
    "feMorphology",
    "feTurbulence",
    "feDisplacementMap",
    "feDropShadow",
    "switch",
];

/// Allowed SVG attribute names, canonical XML casing.
const ALLOWED_SVG_ATTRS: &[&str] = &[
    "id",
    "class",
    "fill",
    "fill-opacity",
    "fill-rule",
    "stroke",
    "stroke-width",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-miterlimit",
    "stroke-dasharray",
    "stroke-dashoffset",
    "stroke-opacity",
    "opacity",
    "color",
    "display",
    "visibility",
    "overflow",
    "transform",
    "transform-origin",
    "d",
    "x",
    "y",
    "x1",
    "y1",
    "x2",
    "y2",
    "cx",
    "cy",
    "r",
    "rx",
    "ry",
    "width",
    "height",
    "points",
    "viewBox",
    "preserveAspectRatio",
    "xmlns",
    "xmlns:xlink",
    "href",
    "xlink:href",
    "offset",
    "stop-color",
    "stop-opacity",
    "gradientUnits",
    "gradientTransform",
    "spreadMethod",
    "fx",
    "fy",
    "fr",
    "clipPathUnits",
    "maskUnits",
    "maskContentUnits",
    "patternUnits",
    "patternContentUnits",
    "patternTransform",
    "markerWidth",
    "markerHeight",
    "refX",
    "refY",
    "orient",
    "markerUnits",
    "clip-path",
    "mask",
    "filter",
    "stdDeviation",
    "in",
    "in2",
    "result",
    "mode",
    "values",
    "type",
    "tableValues",
    "slope",
    "intercept",
    "amplitude",
    "exponent",
    "operator",
    "k1",
    "k2",
    "k3",
    "k4",
    "text-anchor",
    "font-family",
    "font-size",
    "font-weight",
    "font-style",
    "letter-spacing",
    "word-spacing",
    "dominant-baseline",
    "alignment-baseline",
    "baseline-shift",
    "dx",
    "dy",
    "rotate",
    "textLength",
    "lengthAdjust",
    "filterUnits",
    "primitiveUnits",
    "color-interpolation",
    "color-interpolation-filters",
    "edgeMode",
    "preserveAlpha",
    "baseFrequency",
    "numOctaves",
    "seed",
    "stitchTiles",
    "targetX",
    "targetY",
    "surfaceScale",
    "specularConstant",
    "specularExponent",
    "diffuseConstant",
    "kernelMatrix",
    "kernelUnitLength",
    "order",
    "divisor",
    "bias",
    "radius",
    "scale",
    "xChannelSelector",
    "yChannelSelector",
    "shape-rendering",
    "text-rendering",
    "image-rendering",
    "paint-order",
    "vector-effect",
];

fn canonical_svg_tag(raw: &str) -> Option<&'static str> {
    ALLOWED_SVG_TAGS
        .iter()
        .copied()
        .find(|allowed| allowed.eq_ignore_ascii_case(raw))
}

fn canonical_svg_attr(raw: &str) -> Option<&'static str> {
    ALLOWED_SVG_ATTRS
        .iter()
        .copied()
        .find(|allowed| allowed.eq_ignore_ascii_case(raw))
}

/// Sanitizes embedded SVGs without mangling XML casing.
///
/// Parses the document as XML with `quick-xml`, keeps only allowlisted SVG
/// elements/attributes in their canonical camelCase form (`viewBox`,
/// `preserveAspectRatio`, `linearGradient`, `clipPath`, `stdDeviation`, …), drops
/// `<script>`, event handlers, `<foreignObject>`, DTDs/comments, and strips any
/// `href`/`xlink:href` or `url(...)` reference that is not an internal `#id`
/// fragment.
pub(crate) fn sanitize_svg(raw: &str) -> String {
    let mut reader = Reader::from_str(raw);
    reader.config_mut().check_end_names = false;
    let mut out = String::with_capacity(raw.len());
    // Stack of emitted element names so malformed/unknown nesting still
    // produces well-formed XML with correctly cased closing tags.
    let mut open: Vec<&'static str> = Vec::new();
    let mut skip_depth = 0usize;
    loop {
        match reader.read_event() {
            Ok(Event::Start(start)) => {
                if skip_depth > 0 {
                    skip_depth += 1;
                    continue;
                }
                if let Some(tag) = canonical_svg_tag(start.name().into_inner()) {
                    emit_svg_start(&mut out, &start, tag, false);
                    open.push(tag);
                } else {
                    skip_depth += 1;
                }
            }
            Ok(Event::Empty(start)) => {
                if skip_depth > 0 {
                    continue;
                }
                if let Some(tag) = canonical_svg_tag(start.name().into_inner()) {
                    emit_svg_start(&mut out, &start, tag, true);
                }
            }
            Ok(Event::End(_)) => {
                if skip_depth > 0 {
                    skip_depth -= 1;
                    continue;
                }
                if let Some(tag) = open.pop() {
                    out.push_str("</");
                    out.push_str(tag);
                    out.push('>');
                }
            }
            Ok(Event::Text(text)) => {
                if skip_depth == 0 {
                    let content = text.xml_content(XmlVersion::Implicit1_0);
                    out.push_str(&quick_xml::escape::escape(content.as_ref()));
                }
            }
            Ok(Event::CData(data)) => {
                if skip_depth == 0 {
                    let content = data.into_inner();
                    out.push_str(&quick_xml::escape::escape(content.as_ref()));
                }
            }
            Ok(Event::GeneralRef(reference)) => {
                if skip_depth == 0 {
                    out.push_str(&resolve_svg_reference(&reference.into_inner()));
                }
            }
            Ok(Event::Eof) => break,
            Ok(Event::Comment(_) | Event::Decl(_) | Event::PI(_) | Event::DocType(_)) => {}
            Err(_) => break,
        }
    }
    while let Some(tag) = open.pop() {
        out.push_str("</");
        out.push_str(tag);
        out.push('>');
    }
    out
}

fn emit_svg_start(out: &mut String, start: &BytesStart<'_>, tag: &'static str, self_closing: bool) {
    out.push('<');
    out.push_str(tag);
    for attr in start.attributes().flatten() {
        let Some(name) = canonical_svg_attr(attr.key.into_inner()) else {
            continue;
        };
        let Ok(value) = attr.normalized_value(XmlVersion::Implicit1_0) else {
            continue;
        };
        if !attribute_value_allowed(name, &value) {
            continue;
        }
        out.push(' ');
        out.push_str(name);
        out.push_str("=\"");
        out.push_str(&escape_attribute(&value));
        out.push('"');
    }
    if self_closing {
        out.push_str("/>");
    } else {
        out.push('>');
    }
}

/// Validates one allowlisted attribute value before it is emitted.
fn attribute_value_allowed(name: &str, value: &str) -> bool {
    if value.len() > 8192 || value.chars().any(char::is_control) {
        return false;
    }
    match name {
        "href" | "xlink:href" => {
            let trimmed = value.trim();
            trimmed.len() > 1
                && trimmed.starts_with('#')
                && !trimmed.chars().any(char::is_whitespace)
        }
        "xmlns" => value.trim() == "http://www.w3.org/2000/svg",
        "xmlns:xlink" => value.trim() == "http://www.w3.org/1999/xlink",
        _ => urls_are_local(value),
    }
}

/// True when every `url(...)` reference in a presentation attribute targets an
/// internal `#id` fragment (no external paint servers, filters, or images).
fn urls_are_local(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    let mut rest = lower.as_str();
    while let Some(index) = rest.find("url(") {
        let after = rest[index + 4..].trim_start();
        let after = after
            .strip_prefix('"')
            .or_else(|| after.strip_prefix('\''))
            .unwrap_or(after);
        if !after.starts_with('#') {
            return false;
        }
        rest = after;
    }
    true
}

/// Resolves an XML entity/character reference for SVG text content.
fn resolve_svg_reference(raw: &str) -> String {
    let name = raw.trim();
    if let Some(hex) = name.strip_prefix("#x").or_else(|| name.strip_prefix("#X")) {
        return u32::from_str_radix(hex, 16)
            .ok()
            .and_then(char::from_u32)
            .map(|ch| quick_xml::escape::escape(ch.to_string()).into_owned())
            .unwrap_or_default();
    }
    if let Some(decimal) = name.strip_prefix('#') {
        return decimal
            .parse::<u32>()
            .ok()
            .and_then(char::from_u32)
            .map(|ch| quick_xml::escape::escape(ch.to_string()).into_owned())
            .unwrap_or_default();
    }
    match name {
        "amp" => "&amp;".to_owned(),
        "lt" => "&lt;".to_owned(),
        "gt" => "&gt;".to_owned(),
        "quot" => "&quot;".to_owned(),
        "apos" => "&apos;".to_owned(),
        // Unknown entities are emitted as literal text (no DTD is preserved,
        // so custom entity expansion is impossible).
        other => {
            let escaped = escape_attribute(other);
            format!("&amp;{escaped};")
        }
    }
}

fn escape_attribute(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            '\t' => out.push_str("&#9;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mime_normalization_strips_parameters_and_dispatches_once() {
        assert_eq!(base_mime("image/svg+xml; charset=utf-8"), "image/svg+xml");
        assert_eq!(
            base_mime("  IMAGE/SVG+XML ; charset=UTF-8 "),
            "image/svg+xml"
        );
        assert!(is_allowed_resource_mime("image/svg+xml; charset=utf-8"));
        assert!(is_allowed_resource_mime("text/css; charset=utf-8"));
        assert!(!is_allowed_resource_mime("text/html"));
        assert!(!is_allowed_resource_mime("application/javascript"));
    }

    #[test]
    fn svg_with_mime_parameters_is_sanitized() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10" onload="alert(1)"><script>alert(2)</script><rect width="10" height="10"/></svg>"#;
        assert!(is_allowed_resource_mime("image/svg+xml; charset=utf-8"));
        let (bytes, mime) = finalize_resource("image/svg+xml; charset=utf-8", svg.to_vec());
        assert_eq!(mime, "image/svg+xml");
        let text = String::from_utf8(bytes).expect("utf8 svg");
        assert!(text.contains("viewBox=\"0 0 10 10\""), "{text}");
        assert!(!text.contains("script"), "{text}");
        assert!(!text.contains("onload"), "{text}");
    }

    #[test]
    fn svg_sanitizer_strips_scripts_handlers_and_external_references() {
        let svg = concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" onload="alert(1)">"#,
            r#"<script>alert('xss')</script>"#,
            r#"<a href="javascript:alert(2)"><text>bad-link</text></a>"#,
            r#"<image href="https://evil.example/x.png"/>"#,
            r#"<rect width="10" height="10" fill="url(https://evil.example/f)"/>"#,
            r#"<foreignObject><body xmlns="http://www.w3.org/1999/xhtml"><script>alert(3)</script></body></foreignObject>"#,
            r#"<text x="1" y="2">hi</text>"#,
            r#"</svg>"#,
        );
        let cleaned = sanitize_svg(svg);
        assert!(cleaned.contains("viewBox=\"0 0 100 100\""), "{cleaned}");
        assert!(
            cleaned.contains("<text x=\"1\" y=\"2\">hi</text>"),
            "{cleaned}"
        );
        for forbidden in [
            "script",
            "onload",
            "javascript:",
            "evil.example",
            "foreignObject",
            "bad-link",
            "fill=",
        ] {
            assert!(!cleaned.contains(forbidden), "{forbidden} in {cleaned}");
        }
        // Output must remain well-formed XML.
        let mut reader = Reader::from_str(&cleaned);
        reader.config_mut().check_end_names = true;
        let mut events = 0usize;
        loop {
            match reader.read_event() {
                Ok(Event::Eof) => break,
                Ok(_) => events += 1,
                Err(error) => panic!("sanitized SVG is not well-formed: {error}: {cleaned}"),
            }
        }
        assert!(events > 0);
    }

    #[test]
    fn svg_sanitizer_preserves_canonical_camelcase_tags_and_attributes() {
        let svg = concat!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 64 64" preserveAspectRatio="xMidYMid meet">"##,
            r##"<defs><linearGradient id="g" gradientUnits="userSpaceOnUse"><stop offset="0" stop-color="#fff"/></linearGradient>"##,
            r##"<radialGradient id="r"><stop offset="1" stop-color="#000"/></radialGradient>"##,
            r##"<clipPath id="c"><rect width="64" height="64"/></clipPath></defs>"##,
            r##"<filter id="f"><feGaussianBlur stdDeviation="2.5"/></filter>"##,
            r##"<g clip-path="url(#c)" fill="url(#g)"><use xlink:href="#shape"/><path d="M0 0h10v10z"/></g></svg>"##,
        );
        let cleaned = sanitize_svg(svg);
        for expected in [
            "viewBox=\"0 0 64 64\"",
            "preserveAspectRatio=\"xMidYMid meet\"",
            "<linearGradient",
            "<radialGradient",
            "<clipPath",
            "stdDeviation=\"2.5\"",
            "<feGaussianBlur",
            "xlink:href=\"#shape\"",
            "fill=\"url(#g)\"",
            "clip-path=\"url(#c)\"",
            "gradientUnits=\"userSpaceOnUse\"",
            "xmlns:xlink=\"http://www.w3.org/1999/xlink\"",
        ] {
            assert!(
                cleaned.contains(expected),
                "missing {expected} in {cleaned}"
            );
        }
        for forbidden in [
            "viewbox=",
            "preserveaspectratio=",
            "lineargradient",
            "radialgradient",
            "clippath",
            "stddeviation=",
            "fegaussianblur",
        ] {
            assert!(!cleaned.contains(forbidden), "{forbidden} in {cleaned}");
        }
    }

    #[test]
    fn svg_sanitizer_keeps_internal_references_and_text_entities() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20"><defs><path id="p" d="M0 0h5v5z"/></defs><use href="#p"/><text x="1" y="10">A &amp; B &lt;3 &#x2713;</text></svg>"##;
        let cleaned = sanitize_svg(svg);
        assert!(cleaned.contains("href=\"#p\""), "{cleaned}");
        assert!(cleaned.contains("A &amp; B &lt;3"), "{cleaned}");
        assert!(cleaned.contains("\u{2713}"), "{cleaned}");
        assert!(!cleaned.contains("url(http"), "{cleaned}");
    }
}
