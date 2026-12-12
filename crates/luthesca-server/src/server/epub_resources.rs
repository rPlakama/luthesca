//! Authenticated, immutable EPUB embedded resource endpoint (T3.1).
//!
//! Serves manifest-declared images, fonts, and stylesheets from EPUB containers
//! at `GET /api/v1/works/{id}/resources/{*href}` with path-traversal rejection,
//! MIME allowlisting, SVG XSS sanitization, and strong ETag / immutable caching.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, LazyLock};

use axum::body::Body;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use super::ApiError;
use super::AppState;
use super::auth::Authenticated;
use super::catalog::load_work;
use super::services::content_hash;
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

fn is_allowed_resource_mime(mime: &str) -> bool {
    let base = mime
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    matches!(
        base.as_str(),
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
    if if_none_match(&headers, &etag) {
        let mut resp = StatusCode::NOT_MODIFIED.into_response();
        set_header(&mut resp, header::ETAG, &etag);
        set_header(&mut resp, header::CACHE_CONTROL, cache_control);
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
    set_header(&mut resp, header::CONTENT_TYPE, &mime);
    set_header(&mut resp, header::ETAG, &etag);
    set_header(&mut resp, header::CACHE_CONTROL, cache_control);
    set_header(
        &mut resp,
        header::HeaderName::from_static("x-content-type-options"),
        "nosniff",
    );
    set_header(
        &mut resp,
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
    if !is_allowed_resource_mime(mime) {
        return Err(FormatError::Unsupported(format!(
            "disallowed EPUB resource MIME: {mime}"
        )));
    }
    let Some(bytes) = read_text_zip_entry(path, href, MAX_IMAGE_BYTES)? else {
        return Err(FormatError::Unsupported("resource not found".to_owned()));
    };
    if mime.eq_ignore_ascii_case("image/svg+xml") {
        let raw = String::from_utf8_lossy(&bytes);
        let cleaned = sanitize_svg(&raw);
        return Ok((cleaned.into_bytes(), "image/svg+xml".to_owned()));
    }
    Ok((bytes, mime.clone()))
}

/// Sanitizes embedded SVGs (strips `<script>`, `on*=` handlers, and external URLs).
pub(crate) fn sanitize_svg(raw: &str) -> String {
    let mut builder = ammonia::Builder::new();
    builder
        .tags(HashSet::from([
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
            "defs",
            "clippath",
            "mask",
            "pattern",
            "lineargradient",
            "radialgradient",
            "stop",
            "title",
            "desc",
            "use",
            "image",
        ]))
        .generic_attributes(HashSet::from([
            "id",
            "class",
            "fill",
            "stroke",
            "stroke-width",
            "stroke-linecap",
            "stroke-linejoin",
            "opacity",
            "fill-opacity",
            "stroke-opacity",
            "transform",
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
            "viewbox",
            "preserveaspectratio",
            "xmlns",
            "offset",
            "stop-color",
            "stop-opacity",
        ]))
        .url_schemes(HashSet::new())
        .url_relative(ammonia::UrlRelative::Deny);
    builder.clean(raw).to_string()
}

fn if_none_match(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|raw| {
            raw.split(',').any(|candidate| {
                let c = candidate.trim();
                c == "*" || c == etag || c.strip_prefix("W/") == Some(etag)
            })
        })
}

fn set_header(response: &mut Response, name: header::HeaderName, value: &str) {
    if let Ok(v) = HeaderValue::from_str(value) {
        let _ = response.headers_mut().insert(name, v);
    }
}
