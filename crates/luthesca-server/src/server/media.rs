//! Media routes: covers, fixed pages, selectable PDF page text and reflowable
//! chapters.
//!
//! InitialIMPL.md §3.2 (`/works/{id}/cover`, `/pages/{idx}`,
//! `/pages/{idx}/text`, `/chapters/{idx}`) and §A.1.6:
//!
//! * **Covers** are served from the content-addressed T3.5 cache
//!   (`storage.covers_dir` + `covers_dir/thumbs`) with a strong ETag derived
//!   from `covers.hash`, `If-None-Match` → `304`, and a `private` cache policy
//!   (the response is ACL-scoped, so shared caches must never reuse it across
//!   accounts).
//! * **Pages** are rendered by the registered [`FormatAdapter`] for the work's
//!   persisted format with `Accept` negotiation ([`AcceptCaps`]): WebP when the
//!   client accepts it, PNG/JPEG otherwise. Responses carry an ETag of the
//!   encoded bytes, support single `Range` requests (`206`/`416`) and are
//!   marked `immutable` per the blueprint's "range/immutable" rule.
//! * **Page text** (`/pages/{idx}/text`) returns MuPDF's selectable-text boxes
//!   JSON (PDF points) for PDF/XPS works — same ACL, bounds, ETag/`304` and a
//!   `no-cache` policy; non-MuPDF works are a typed `400`.
//! * **Chapters** return the adapter's ammonia-sanitized HTML plus the
//!   deterministic top-level [`BlockRef`] anchors; `no-cache` forces the client
//!   text cache (T5.1) to revalidate with `If-None-Match`.
//!
//! `GET /pages/{idx}` also accepts an optional `?max_edge=<u32>` render hint
//! (clamped to `256..=2400`, forwarded as [`AcceptCaps::max_edge`]) so the
//! reader can request `stage_css_px * devicePixelRatio` without a new route.
//!
//! Every handler resolves the work through [`load_work`](super::catalog::load_work),
//! so the `account_library_access` check (threat T5) is identical to the
//! catalog and a sibling account can never fetch another account's content.
//! Cache filenames come from `media.db` and are validated as single safe path
//! components before they are joined to a canonical cache directory, so a
//! poisoned database row cannot read outside the cover cache (traversal).

use std::path::Path as FsPath;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::{Extension, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::get;
use serde::{Deserialize, Serialize};

use super::ApiError;
use super::AppState;
use super::auth::Authenticated;
use super::catalog::{WorkAccess, load_work};
use super::services::{Services, content_hash, decode, decode_opt, is_safe_cache_file};
use crate::formats::{AcceptCaps, FormatError, RenderPipeline, SanitizedChapter, WorkRecord};

/// The media routes.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/works/{id}/cover", get(work_cover))
        .route("/api/v1/works/{id}/pages/{idx}", get(work_page))
        .route("/api/v1/works/{id}/pages/{idx}/text", get(work_page_text))
        .route("/api/v1/works/{id}/chapters/{idx}", get(work_chapter))
}

// ---------------------------------------------------------------------------
// Cover
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
struct CoverQuery {
    size: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CoverSize {
    Thumb,
    Full,
}

impl CoverSize {
    fn parse(raw: Option<&str>) -> Result<Self, ApiError> {
        match raw.map(str::trim).filter(|raw| !raw.is_empty()) {
            None | Some("thumb") => Ok(Self::Thumb),
            Some("full") => Ok(Self::Full),
            Some(_) => Err(ApiError::BadRequest("size must be thumb or full")),
        }
    }

    fn tag(self) -> &'static str {
        match self {
            Self::Thumb => "thumb",
            Self::Full => "full",
        }
    }
}

/// `GET /works/{id}/cover?size=thumb|full`.
async fn work_cover(
    State(state): State<AppState>,
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    AxumPath(work_id): AxumPath<String>,
    Query(query): Query<CoverQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let size = CoverSize::parse(query.size.as_deref())?;
    let work = load_work(&state, &session.account, &work_id).await?;
    let Some(cover_id) = work.cover_id else {
        return Err(ApiError::NotFound);
    };
    let row = sqlx::query("SELECT file_orig, file_thumb, hash, mime FROM covers WHERE id = ?1")
        .bind(&cover_id)
        .fetch_optional(&state.databases.media)
        .await
        .map_err(|error| ApiError::database("load cover row", error))?
        .ok_or(ApiError::NotFound)?;
    let file_orig: Option<String> = decode_opt(&row, "file_orig")?;
    let file_thumb: String = decode(&row, "file_thumb")?;
    let hash: String = decode(&row, "hash")?;
    let source_mime: String = decode(&row, "mime")?;
    let store = services.covers.as_ref().ok_or_else(|| {
        tracing::warn!("cover cache is not configured");
        ApiError::Internal
    })?;

    let (directory, file, mime) = match size {
        CoverSize::Full => match file_orig {
            Some(file) => (store.source_dir(), file, source_mime),
            None => {
                let mime = thumb_mime_for(&file_thumb);
                (store.thumb_dir(), file_thumb, mime)
            }
        },
        CoverSize::Thumb => {
            let mime = thumb_mime_for(&file_thumb);
            (store.thumb_dir(), file_thumb, mime)
        }
    };
    let bytes = read_cached_file(directory, &file).await?;
    let etag = format!("\"cover-{hash}-{}\"", size.tag());
    let cache_control = "private, max-age=86400";
    let mut response = if if_none_match_matches(&headers, &etag) {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        match range_from_headers(&headers, bytes.len()) {
            RangeResult::Full => (StatusCode::OK, Body::from(bytes)).into_response(),
            RangeResult::Partial(range) => {
                let slice = bytes
                    .get(range.start..=range.end)
                    .map(<[u8]>::to_vec)
                    .unwrap_or_default();
                let mut response = (StatusCode::PARTIAL_CONTENT, Body::from(slice)).into_response();
                insert_header(
                    &mut response,
                    header::CONTENT_RANGE,
                    &format!("bytes {}-{}/{}", range.start, range.end, bytes.len()),
                );
                response
            }
            RangeResult::Unsatisfiable => {
                let mut response = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
                insert_header(
                    &mut response,
                    header::CONTENT_RANGE,
                    &format!("bytes */{}", bytes.len()),
                );
                response
            }
        }
    };
    apply_headers(
        &mut response,
        &[
            (header::ETAG, etag),
            (header::CACHE_CONTROL, cache_control.to_owned()),
            (header::ACCEPT_RANGES, "bytes".to_owned()),
        ],
    );
    insert_header(&mut response, header::CONTENT_TYPE, &mime);
    Ok(response)
}

/// Thumbnail MIME derived from the content-addressed filename extension.
fn thumb_mime_for(file: &str) -> String {
    if file.to_ascii_lowercase().ends_with(".webp") {
        "image/webp".to_owned()
    } else {
        "image/jpeg".to_owned()
    }
}

// ---------------------------------------------------------------------------
// Pages
// ---------------------------------------------------------------------------

/// Bounds for the optional `?max_edge=` render hint (`stage_css_px * DPR`).
const PAGE_MAX_EDGE_MIN: u32 = 256;
const PAGE_MAX_EDGE_MAX: u32 = 2400;

#[derive(Debug, Default, Deserialize)]
struct PageQuery {
    /// Requested long-edge pixel target for PDF/XPS/… rendering.
    max_edge: Option<String>,
}

/// Builds [`AcceptCaps`] from the `Accept` header plus the optional, clamped
/// `?max_edge=` hint forwarded to the fixed-page adapters.
fn accept_caps_with_max_edge(
    headers: &HeaderMap,
    raw_max_edge: Option<&str>,
) -> Result<AcceptCaps, ApiError> {
    let mut caps = AcceptCaps::parse(accept_header(headers));
    if let Some(raw) = raw_max_edge.map(str::trim).filter(|raw| !raw.is_empty()) {
        let parsed: u32 = raw
            .parse()
            .map_err(|_| ApiError::BadRequest("max_edge must be a positive integer"))?;
        caps.max_edge = parsed.clamp(PAGE_MAX_EDGE_MIN, PAGE_MAX_EDGE_MAX);
    }
    Ok(caps)
}

/// `GET /works/{id}/pages/{idx}`: one encoded fixed-pipeline page.
async fn work_page(
    State(state): State<AppState>,
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    AxumPath((work_id, idx)): AxumPath<(String, String)>,
    Query(query): Query<PageQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let page_idx = parse_index(&idx)?;
    let work = load_work(&state, &session.account, &work_id).await?;
    if work.pipeline != RenderPipeline::Pages {
        return Err(ApiError::BadRequest("work is not a fixed-page document"));
    }
    if page_idx >= work.page_count {
        return Err(ApiError::NotFound);
    }
    let adapter = services
        .formats
        .get_by_format_id(&work.format)
        .ok_or_else(|| {
            tracing::warn!(format = %work.format, "no adapter registered for work format");
            ApiError::NotFound
        })?;
    let accept = accept_caps_with_max_edge(&headers, query.max_edge.as_deref())?;
    let record = work_record(&work);
    let payload = adapter
        .read_page(&record, page_idx, &accept)
        .await
        .map_err(|error| map_format_error("read page", error))?;

    let etag = format!("\"page-{}\"", content_hash(&payload.bytes));
    let cache_control = "private, max-age=31536000, immutable";
    if if_none_match_matches(&headers, &etag) {
        let mut response = StatusCode::NOT_MODIFIED.into_response();
        apply_headers(
            &mut response,
            &[
                (header::ETAG, etag),
                (header::CACHE_CONTROL, cache_control.to_owned()),
                (header::VARY, "Accept".to_owned()),
                (header::ACCEPT_RANGES, "bytes".to_owned()),
            ],
        );
        insert_header(&mut response, header::CONTENT_TYPE, &payload.mime);
        return Ok(response);
    }

    let (status, body) = match range_from_headers(&headers, payload.bytes.len()) {
        RangeResult::Full => (StatusCode::OK, payload.bytes.clone()),
        RangeResult::Partial(range) => {
            let slice = payload
                .bytes
                .get(range.start..=range.end)
                .map(<[u8]>::to_vec)
                .unwrap_or_default();
            (StatusCode::PARTIAL_CONTENT, slice)
        }
        RangeResult::Unsatisfiable => {
            let mut response = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
            insert_header(
                &mut response,
                header::CONTENT_RANGE,
                &format!("bytes */{}", payload.bytes.len()),
            );
            return Ok(response);
        }
    };
    let mut response = (status, Body::from(body)).into_response();
    apply_headers(
        &mut response,
        &[
            (header::ETAG, etag),
            (header::CACHE_CONTROL, cache_control.to_owned()),
            (header::VARY, "Accept".to_owned()),
            (header::ACCEPT_RANGES, "bytes".to_owned()),
        ],
    );
    insert_header(&mut response, header::CONTENT_TYPE, &payload.mime);
    insert_header(
        &mut response,
        header::HeaderName::from_static("x-page-count"),
        &payload.page_count.to_string(),
    );
    insert_header(
        &mut response,
        header::HeaderName::from_static("x-page-width"),
        &payload.width.to_string(),
    );
    insert_header(
        &mut response,
        header::HeaderName::from_static("x-page-height"),
        &payload.height.to_string(),
    );
    if let RangeResult::Partial(range) = range_from_headers(&headers, payload.bytes.len()) {
        insert_header(
            &mut response,
            header::CONTENT_RANGE,
            &format!(
                "bytes {}-{}/{}",
                range.start,
                range.end,
                payload.bytes.len()
            ),
        );
    }
    Ok(response)
}

/// `GET /works/{id}/pages/{idx}/text`: MuPDF selectable-text boxes JSON.
///
/// Body is the adapter's JSON verbatim:
/// `{"page_idx","page_width","page_height","boxes":[{"text","x","y","w","h"}]}`
/// in PDF points. Same ACL scoping and page bounds as `/pages/{idx}`; only
/// MuPDF-served formats (`pdf`/`xps`) expose a selectable text layer, every
/// other format is a typed `400`. ETag/`304` revalidation with `no-cache`
/// because the payload is small and cheap to check.
async fn work_page_text(
    State(state): State<AppState>,
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    AxumPath((work_id, idx)): AxumPath<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let page_idx = parse_index(&idx)?;
    let work = load_work(&state, &session.account, &work_id).await?;
    if work.pipeline != RenderPipeline::Pages {
        return Err(ApiError::BadRequest("work is not a fixed-page document"));
    }
    if page_idx >= work.page_count {
        return Err(ApiError::NotFound);
    }
    if work.format != "pdf" && work.format != "xps" {
        return Err(ApiError::BadRequest(
            "work format has no selectable text layer",
        ));
    }
    let adapter = services.mupdf.as_ref().ok_or_else(|| {
        tracing::warn!("MuPDF adapter is unavailable; cannot serve page text boxes");
        ApiError::BadRequest("PDF text extraction is unavailable")
    })?;
    let boxes = adapter
        .page_text_boxes(&work.fs_path, page_idx)
        .await
        .map_err(|error| map_format_error("read page text boxes", error))?;
    let etag = format!("\"text-{}\"", content_hash(boxes.as_bytes()));
    let cache_control = "private, no-cache";
    let mut response = if if_none_match_matches(&headers, &etag) {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        (StatusCode::OK, Body::from(boxes)).into_response()
    };
    apply_headers(
        &mut response,
        &[
            (header::ETAG, etag),
            (header::CACHE_CONTROL, cache_control.to_owned()),
        ],
    );
    insert_header(&mut response, header::CONTENT_TYPE, "application/json");
    Ok(response)
}

// ---------------------------------------------------------------------------
// Chapters
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
struct ChapterResponse {
    chapter: ChapterView,
}

#[derive(Debug, Serialize)]
struct ChapterView {
    work_id: String,
    chapter_idx: u32,
    title: String,
    html: String,
    word_count: u32,
    blocks: Vec<BlockView>,
}

#[derive(Debug, Serialize)]
struct BlockView {
    block_idx: u32,
    char_offset: u32,
}

/// `GET /works/{id}/chapters/{idx}`: sanitized chapter HTML + block anchors.
async fn work_chapter(
    State(state): State<AppState>,
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    AxumPath((work_id, idx)): AxumPath<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let chapter_idx = parse_index(&idx)?;
    let work = load_work(&state, &session.account, &work_id).await?;
    if work.pipeline != RenderPipeline::Text {
        return Err(ApiError::BadRequest("work is not a reflowable document"));
    }
    if chapter_idx == 0 || chapter_idx > work.chapter_count {
        return Err(ApiError::NotFound);
    }
    let adapter = services
        .formats
        .get_by_format_id(&work.format)
        .ok_or_else(|| {
            tracing::warn!(format = %work.format, "no adapter registered for work format");
            ApiError::NotFound
        })?;
    let record = work_record(&work);
    let chapter = adapter
        .read_chapter(&record, chapter_idx)
        .await
        .map_err(|error| map_format_error("read chapter", error))?;

    let etag = chapter_etag(&chapter);
    let cache_control = "private, no-cache";
    if if_none_match_matches(&headers, &etag) {
        let mut response = StatusCode::NOT_MODIFIED.into_response();
        apply_headers(
            &mut response,
            &[
                (header::ETAG, etag),
                (header::CACHE_CONTROL, cache_control.to_owned()),
            ],
        );
        return Ok(response);
    }
    let body = ChapterResponse {
        chapter: ChapterView {
            work_id,
            chapter_idx: chapter.chapter_idx,
            title: chapter.title,
            html: chapter.html,
            word_count: chapter.word_count,
            blocks: chapter
                .blocks
                .into_iter()
                .map(|block| BlockView {
                    block_idx: block.block_idx,
                    char_offset: block.char_offset,
                })
                .collect(),
        },
    };
    let mut response = Json(body).into_response();
    apply_headers(
        &mut response,
        &[
            (header::ETAG, etag),
            (header::CACHE_CONTROL, cache_control.to_owned()),
        ],
    );
    Ok(response)
}

/// Strong ETag over the sanitized chapter (title + HTML + anchors).
fn chapter_etag(chapter: &SanitizedChapter) -> String {
    let mut material = Vec::with_capacity(chapter.html.len() + 16);
    material.extend_from_slice(chapter.title.as_bytes());
    material.extend_from_slice(b"\x00");
    material.extend_from_slice(chapter.html.as_bytes());
    format!("\"chapter-{}\"", content_hash(&material))
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

/// Builds the adapter [`WorkRecord`] from the resolved row.
pub(crate) fn work_record(work: &WorkAccess) -> WorkRecord {
    let mut record = WorkRecord::new(
        work.id.clone(),
        work.format.clone(),
        work.pipeline,
        work.fs_path.clone(),
    );
    record.page_count = work.page_count;
    record.chapter_count = work.chapter_count;
    record
}

/// Parses a 0-based page or 1-based chapter index from the path.
fn parse_index(raw: &str) -> Result<u32, ApiError> {
    raw.trim()
        .parse::<u32>()
        .map_err(|_| ApiError::BadRequest("index must be a non-negative integer"))
}

/// Maps a format-adapter failure onto the typed API error surface.
///
/// Adapter messages may include container details, so they are logged but never
/// returned; clients get a stable code (threat T7).
fn map_format_error(context: &'static str, error: FormatError) -> ApiError {
    match error {
        FormatError::PageOutOfRange { .. } | FormatError::ChapterOutOfRange { .. } => {
            tracing::debug!(context, %error, "media index rejected");
            ApiError::NotFound
        }
        FormatError::Unsupported(_) => {
            tracing::warn!(context, %error, "media format is not served");
            ApiError::NotFound
        }
        FormatError::TooLarge(_) | FormatError::PathTraversal(_) | FormatError::InvalidData(_) => {
            tracing::warn!(context, %error, "media payload rejected");
            ApiError::BadRequest("work content could not be decoded safely")
        }
        FormatError::WrongPipeline { .. } => ApiError::BadRequest("work uses the other pipeline"),
        FormatError::Io(_) | FormatError::Other(_) => {
            tracing::error!(context, %error, "media payload failed");
            ApiError::Internal
        }
    }
}

/// The raw `Accept` header, when present and valid ASCII.
fn accept_header(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::ACCEPT)
        .and_then(|value| value.to_str().ok())
}

/// Whether `If-None-Match` names `etag` (weak comparison, `*` wildcard).
fn if_none_match_matches(headers: &HeaderMap, etag: &str) -> bool {
    let Some(raw) = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    raw.split(',').any(|candidate| {
        let candidate = candidate.trim();
        candidate == "*" || candidate.trim_start_matches("W/") == etag
    })
}

/// Inserts one response header, logging but never failing on invalid values.
fn insert_header(response: &mut Response, name: header::HeaderName, value: &str) {
    match HeaderValue::from_str(value) {
        Ok(value) => {
            response.headers_mut().insert(name, value);
        }
        Err(error) => tracing::error!(%error, header = ?name, "invalid response header value"),
    }
}

/// Inserts a batch of response headers.
fn apply_headers(response: &mut Response, headers: &[(header::HeaderName, String)]) {
    for (name, value) in headers {
        insert_header(response, name.clone(), value);
    }
}

/// A parsed single byte range (inclusive bounds).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ByteRange {
    start: usize,
    end: usize,
}

/// `Range` evaluation result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RangeResult {
    /// No usable range: serve the whole representation (`200`).
    Full,
    /// One satisfiable range: serve `206`.
    Partial(ByteRange),
    /// The range starts past the end: `416`.
    Unsatisfiable,
}

/// Parses the request `Range` header for a representation of `len` bytes.
///
/// Only a single `bytes=` range is honoured (that is all the readers request);
/// malformed or multi-range requests fall back to the full representation.
fn range_from_headers(headers: &HeaderMap, len: usize) -> RangeResult {
    let Some(raw) = headers
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok())
    else {
        return RangeResult::Full;
    };
    let Some(spec) = raw.trim().strip_prefix("bytes=") else {
        return RangeResult::Full;
    };
    let spec = spec.trim();
    if spec.contains(',') || len == 0 {
        return RangeResult::Full;
    }
    let Some((start, end)) = spec.split_once('-') else {
        return RangeResult::Full;
    };
    let (start, end) = (start.trim(), end.trim());
    if start.is_empty() {
        // Suffix range: the last `end` bytes.
        let Ok(suffix) = end.parse::<usize>() else {
            return RangeResult::Full;
        };
        if suffix == 0 {
            return RangeResult::Unsatisfiable;
        }
        let start = len.saturating_sub(suffix);
        return RangeResult::Partial(ByteRange {
            start,
            end: len - 1,
        });
    }
    let Ok(start) = start.parse::<usize>() else {
        return RangeResult::Full;
    };
    if start >= len {
        return RangeResult::Unsatisfiable;
    }
    let end = match end.parse::<usize>() {
        Ok(end) => end.min(len - 1),
        Err(_) => len - 1,
    };
    if end < start {
        return RangeResult::Unsatisfiable;
    }
    RangeResult::Partial(ByteRange { start, end })
}

/// Reads one cache file through a canonicalized, traversal-checked path.
async fn read_cached_file(directory: &FsPath, file: &str) -> Result<Vec<u8>, ApiError> {
    if !is_safe_cache_file(file) {
        tracing::warn!("cover cache row contains an unsafe filename; refusing to open it");
        return Err(ApiError::NotFound);
    }
    let canonical_dir = tokio::fs::canonicalize(directory).await.map_err(|error| {
        tracing::error!(%error, directory = %directory.display(), "cover cache directory vanished");
        ApiError::Internal
    })?;
    let candidate = canonical_dir.join(file);
    let canonical = tokio::fs::canonicalize(&candidate)
        .await
        .map_err(|_| ApiError::NotFound)?;
    if !canonical.starts_with(&canonical_dir) {
        tracing::warn!("cover cache path escaped its directory; refusing to open it");
        return Err(ApiError::NotFound);
    }
    tokio::fs::read(&canonical).await.map_err(|error| {
        tracing::error!(%error, "failed to read cover cache file");
        ApiError::Internal
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn headers_with(name: header::HeaderName, value: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(name, HeaderValue::from_str(value).expect("header value"));
        headers
    }

    #[test]
    fn range_parsing_supports_the_reader_cases() {
        let len = 100;
        assert_eq!(
            range_from_headers(&headers_with(header::RANGE, "bytes=0-9"), len),
            RangeResult::Partial(ByteRange { start: 0, end: 9 })
        );
        assert_eq!(
            range_from_headers(&headers_with(header::RANGE, "bytes=90-"), len),
            RangeResult::Partial(ByteRange { start: 90, end: 99 })
        );
        assert_eq!(
            range_from_headers(&headers_with(header::RANGE, "bytes=-10"), len),
            RangeResult::Partial(ByteRange { start: 90, end: 99 })
        );
        assert_eq!(
            range_from_headers(&headers_with(header::RANGE, "bytes=5-999"), len),
            RangeResult::Partial(ByteRange { start: 5, end: 99 })
        );
        assert_eq!(
            range_from_headers(&headers_with(header::RANGE, "bytes=100-200"), len),
            RangeResult::Unsatisfiable
        );
        assert_eq!(
            range_from_headers(&headers_with(header::RANGE, "bytes=0-1,5-6"), len),
            RangeResult::Full
        );
        assert_eq!(
            range_from_headers(&headers_with(header::RANGE, "items=0-1"), len),
            RangeResult::Full
        );
        assert_eq!(
            range_from_headers(&headers_with(header::RANGE, "bytes=7"), len),
            RangeResult::Full
        );
        assert_eq!(
            range_from_headers(&HeaderMap::new(), len),
            RangeResult::Full
        );
    }

    #[test]
    fn if_none_match_is_weak_and_wildcard_aware() {
        let etag = "\"page-abc\"";
        assert!(if_none_match_matches(
            &headers_with(header::IF_NONE_MATCH, "\"page-abc\""),
            etag
        ));
        assert!(if_none_match_matches(
            &headers_with(header::IF_NONE_MATCH, "W/\"page-abc\""),
            etag
        ));
        assert!(if_none_match_matches(
            &headers_with(header::IF_NONE_MATCH, "\"other\", \"page-abc\""),
            etag
        ));
        assert!(if_none_match_matches(
            &headers_with(header::IF_NONE_MATCH, "*"),
            etag
        ));
        assert!(!if_none_match_matches(
            &headers_with(header::IF_NONE_MATCH, "\"other\""),
            etag
        ));
        assert!(!if_none_match_matches(&HeaderMap::new(), etag));
    }

    #[test]
    fn max_edge_is_parsed_clamped_to_render_bounds() {
        let headers = HeaderMap::new();
        assert_eq!(
            accept_caps_with_max_edge(&headers, None)
                .expect("default caps")
                .max_edge,
            AcceptCaps::DEFAULT_MAX_EDGE
        );
        assert_eq!(
            accept_caps_with_max_edge(&headers, Some("100"))
                .expect("low hint")
                .max_edge,
            256
        );
        assert_eq!(
            accept_caps_with_max_edge(&headers, Some("999999"))
                .expect("high hint")
                .max_edge,
            2400
        );
        assert_eq!(
            accept_caps_with_max_edge(&headers, Some("1024"))
                .expect("mid hint")
                .max_edge,
            1024
        );
        assert_eq!(
            accept_caps_with_max_edge(&headers, Some("  "))
                .expect("blank hint")
                .max_edge,
            AcceptCaps::DEFAULT_MAX_EDGE
        );
        assert!(accept_caps_with_max_edge(&headers, Some("abc")).is_err());
    }

    #[test]
    fn cover_sizes_and_indexes_are_strict() {
        assert_eq!(CoverSize::parse(None).expect("default"), CoverSize::Thumb);
        assert_eq!(
            CoverSize::parse(Some("full")).expect("full"),
            CoverSize::Full
        );
        assert!(CoverSize::parse(Some("medium")).is_err());
        assert_eq!(parse_index("0").expect("zero"), 0);
        assert!(parse_index("-1").is_err());
        assert!(parse_index("abc").is_err());
    }
}
