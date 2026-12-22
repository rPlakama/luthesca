//! Adjacent series neighbor lookup (T2.6) and raw byte-range file streaming (T5.2).

use std::io::SeekFrom;

use axum::body::Body;
use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Json, Response};
use serde::Serialize;
use sqlx::Row;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

use super::ApiError;
use super::AppState;
use super::auth::Authenticated;
use super::byte_range::{ByteRangeRequest, parse_byte_range};
use super::catalog::{load_work, push_library_acl, readable_library_ids};

#[derive(Debug, Serialize)]
pub(crate) struct WorkNeighbors {
    prev_work_id: Option<String>,
    prev_title: Option<String>,
    next_work_id: Option<String>,
    next_title: Option<String>,
}

/// `GET /api/v1/works/{id}/neighbors`: adjacent chapters/volumes in the same series.
pub(crate) async fn work_neighbors(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    AxumPath(work_id): AxumPath<String>,
) -> Result<Json<WorkNeighbors>, ApiError> {
    let work = load_work(&state, &session.account, &work_id).await?;
    let Some(series_id) = work.series_id else {
        return Ok(Json(WorkNeighbors {
            prev_work_id: None,
            prev_title: None,
            next_work_id: None,
            next_title: None,
        }));
    };
    let allowed = readable_library_ids(&state, &session.account).await?;
    if allowed.is_empty() {
        return Ok(Json(WorkNeighbors {
            prev_work_id: None,
            prev_title: None,
            next_work_id: None,
            next_title: None,
        }));
    }

    let mut sql = String::from("SELECT w.id, w.title FROM works w WHERE w.series_id = ?1 AND ");
    push_library_acl(&mut sql, &allowed);
    sql.push_str(&format!(
        " ORDER BY {} ASC, w.id ASC",
        super::catalog::keyset::SERIES_ORDER_KEY_SQL
    ));
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql)).bind(&series_id);
    for lid in &allowed {
        q = q.bind(lid);
    }
    let rows = q
        .fetch_all(&state.databases.library_read)
        .await
        .map_err(|e| ApiError::database("series neighbors", e))?;

    let mut siblings: Vec<(String, String)> = Vec::with_capacity(rows.len());
    for row in rows {
        let id: String = row.try_get("id").map_err(|e| ApiError::database("id", e))?;
        let title: String = row
            .try_get("title")
            .map_err(|e| ApiError::database("title", e))?;
        siblings.push((id, title));
    }

    let pos = siblings.iter().position(|(id, _)| id == &work_id);
    let (prev_work_id, prev_title) = pos
        .and_then(|i| i.checked_sub(1))
        .and_then(|i| siblings.get(i))
        .map_or((None, None), |(id, t)| (Some(id.clone()), Some(t.clone())));
    let (next_work_id, next_title) = pos
        .and_then(|i| siblings.get(i + 1))
        .map_or((None, None), |(id, t)| (Some(id.clone()), Some(t.clone())));

    Ok(Json(WorkNeighbors {
        prev_work_id,
        prev_title,
        next_work_id,
        next_title,
    }))
}

/// `GET /api/v1/works/{id}/file`: ACL-checked HTTP `Range` streaming for PDF.js (T5.2).
pub(crate) async fn work_file(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    AxumPath(work_id): AxumPath<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let work = load_work(&state, &session.account, &work_id).await?;
    let meta = tokio::fs::metadata(&work.fs_path)
        .await
        .map_err(|_| ApiError::NotFound)?;
    if !meta.is_file() {
        return Err(ApiError::BadRequest("work path is not a regular file"));
    }
    let total_len = meta.len();
    let etag = format!("\"file-{}-{}\"", work.fs_mtime_ns, work.fs_size);
    let content_type = match work.format.as_str() {
        "pdf" => "application/pdf",
        "epub" | "epub_fxl" => "application/epub+zip",
        "cbz" => "application/vnd.comicbook+zip",
        _ => "application/octet-stream",
    };
    if headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|raw| raw.split(',').any(|c| c.trim() == etag || c.trim() == "*"))
    {
        let mut resp = StatusCode::NOT_MODIFIED.into_response();
        set_header(resp.headers_mut(), header::ETAG, &etag);
        set_header(resp.headers_mut(), header::ACCEPT_RANGES, "bytes");
        set_header(
            resp.headers_mut(),
            header::X_CONTENT_TYPE_OPTIONS,
            "nosniff",
        );
        return Ok(resp);
    }

    let range_header = headers.get(header::RANGE).and_then(|v| v.to_str().ok());
    let mut file = tokio::fs::File::open(&work.fs_path)
        .await
        .map_err(|_| ApiError::NotFound)?;

    match parse_byte_range(range_header, total_len) {
        ByteRangeRequest::Full => {}
        ByteRangeRequest::Unsatisfiable => {
            let mut resp = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
            set_header(
                resp.headers_mut(),
                header::CONTENT_RANGE,
                &format!("bytes */{total_len}"),
            );
            set_header(resp.headers_mut(), header::ACCEPT_RANGES, "bytes");
            set_header(resp.headers_mut(), header::ETAG, &etag);
            set_header(
                resp.headers_mut(),
                header::X_CONTENT_TYPE_OPTIONS,
                "nosniff",
            );
            return Ok(resp);
        }
        ByteRangeRequest::Partial { start, end } => {
            let slice_len = end - start + 1;
            file.seek(SeekFrom::Start(start))
                .await
                .map_err(|_| ApiError::Internal)?;
            let stream = ReaderStream::new(file.take(slice_len));
            let mut resp = (StatusCode::PARTIAL_CONTENT, Body::from_stream(stream)).into_response();
            set_header(resp.headers_mut(), header::CONTENT_TYPE, content_type);
            set_header(resp.headers_mut(), header::ETAG, &etag);
            set_header(resp.headers_mut(), header::ACCEPT_RANGES, "bytes");
            set_header(
                resp.headers_mut(),
                header::CONTENT_RANGE,
                &format!("bytes {start}-{end}/{total_len}"),
            );
            set_header(
                resp.headers_mut(),
                header::CONTENT_LENGTH,
                &slice_len.to_string(),
            );
            set_header(
                resp.headers_mut(),
                header::CACHE_CONTROL,
                "private, max-age=86400",
            );
            set_header(
                resp.headers_mut(),
                header::X_CONTENT_TYPE_OPTIONS,
                "nosniff",
            );
            return Ok(resp);
        }
    }

    let stream = ReaderStream::new(file);
    let mut resp = (StatusCode::OK, Body::from_stream(stream)).into_response();
    set_header(resp.headers_mut(), header::CONTENT_TYPE, content_type);
    set_header(resp.headers_mut(), header::ETAG, &etag);
    set_header(resp.headers_mut(), header::ACCEPT_RANGES, "bytes");
    set_header(
        resp.headers_mut(),
        header::CONTENT_LENGTH,
        &total_len.to_string(),
    );
    set_header(
        resp.headers_mut(),
        header::CACHE_CONTROL,
        "private, max-age=86400",
    );
    set_header(
        resp.headers_mut(),
        header::X_CONTENT_TYPE_OPTIONS,
        "nosniff",
    );
    Ok(resp)
}

/// Inserts one response header, logging but never failing on invalid values.
///
/// Shared by the media, EPUB resource, page-manifest, metadata preview and
/// byte-range handlers so every route applies headers identically.
pub(crate) fn set_header(headers: &mut HeaderMap, name: header::HeaderName, value: &str) {
    match HeaderValue::from_str(value) {
        Ok(value) => {
            headers.insert(name, value);
        }
        Err(error) => tracing::error!(%error, header = ?name, "invalid response header value"),
    }
}
