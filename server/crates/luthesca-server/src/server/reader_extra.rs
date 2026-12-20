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
use super::catalog::{load_work, push_placeholders, readable_library_ids};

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

    let mut lib_in = String::new();
    push_placeholders(&mut lib_in, allowed.len());
    let sql = format!(
        "SELECT w.id, w.title FROM works w \
         WHERE w.series_id = ?1 AND w.library_id IN ({lib_in}) \
         ORDER BY {} ASC, w.id ASC",
        super::catalog::keyset::SERIES_ORDER_KEY_SQL
    );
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
        set_hdr(&mut resp, header::ETAG, &etag);
        set_hdr(&mut resp, header::ACCEPT_RANGES, "bytes");
        return Ok(resp);
    }

    let range_header = headers.get(header::RANGE).and_then(|v| v.to_str().ok());
    let mut file = tokio::fs::File::open(&work.fs_path)
        .await
        .map_err(|_| ApiError::NotFound)?;

    if let Some(raw_range) = range_header
        && let Some(spec) = raw_range.trim().strip_prefix("bytes=")
        && !spec.contains(',')
        && let Some((start_s, end_s)) = spec.split_once('-')
    {
        let parsed = if start_s.is_empty() {
            let suffix: u64 = end_s.trim().parse().unwrap_or(0);
            if suffix == 0 || total_len == 0 {
                None
            } else {
                let start = total_len.saturating_sub(suffix);
                Some((start, total_len - 1))
            }
        } else {
            let start: u64 = start_s
                .trim()
                .parse()
                .map_err(|_| ApiError::BadRequest("invalid Range"))?;
            if start >= total_len {
                let mut resp = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
                set_hdr(
                    &mut resp,
                    header::CONTENT_RANGE,
                    &format!("bytes */{total_len}"),
                );
                return Ok(resp);
            }
            let end = if end_s.trim().is_empty() {
                total_len - 1
            } else {
                end_s
                    .trim()
                    .parse::<u64>()
                    .map_err(|_| ApiError::BadRequest("invalid Range"))?
                    .min(total_len - 1)
            };
            (start <= end).then_some((start, end))
        };
        if let Some((start, end)) = parsed {
            let slice_len = end - start + 1;
            file.seek(SeekFrom::Start(start))
                .await
                .map_err(|_| ApiError::Internal)?;
            let stream = ReaderStream::new(file.take(slice_len));
            let mut resp = (StatusCode::PARTIAL_CONTENT, Body::from_stream(stream)).into_response();
            set_hdr(&mut resp, header::CONTENT_TYPE, content_type);
            set_hdr(&mut resp, header::ETAG, &etag);
            set_hdr(&mut resp, header::ACCEPT_RANGES, "bytes");
            set_hdr(
                &mut resp,
                header::CONTENT_RANGE,
                &format!("bytes {start}-{end}/{total_len}"),
            );
            set_hdr(&mut resp, header::CONTENT_LENGTH, &slice_len.to_string());
            set_hdr(&mut resp, header::CACHE_CONTROL, "private, max-age=86400");
            return Ok(resp);
        }
    }

    let stream = ReaderStream::new(file);
    let mut resp = (StatusCode::OK, Body::from_stream(stream)).into_response();
    set_hdr(&mut resp, header::CONTENT_TYPE, content_type);
    set_hdr(&mut resp, header::ETAG, &etag);
    set_hdr(&mut resp, header::ACCEPT_RANGES, "bytes");
    set_hdr(&mut resp, header::CONTENT_LENGTH, &total_len.to_string());
    set_hdr(&mut resp, header::CACHE_CONTROL, "private, max-age=86400");
    Ok(resp)
}

fn set_hdr(resp: &mut Response, name: header::HeaderName, val: &str) {
    if let Ok(v) = HeaderValue::from_str(val) {
        let _ = resp.headers_mut().insert(name, v);
    }
}
