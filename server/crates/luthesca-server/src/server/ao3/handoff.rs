//! Session handoff endpoint (`POST /api/v1/ao3/session/handoff`).
//!
//! Accepts Track A WebView payloads, Manifest V3 extension payloads, or a raw
//! `Copy as cURL` / Cookie header paste. Validation and normalization live in
//! `luthesca_ao3::handoff`; secrets are encrypted before touching SQLite.

use std::sync::Arc;

use axum::Router;
use axum::extract::{Extension, Json};
use axum::http::{HeaderName, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use luthesca_ao3::{Ao3Error, parse_handoff_payload};
use serde_json::{Value, json};

use super::map_ao3_error;
use crate::server::auth::Authenticated;
use crate::server::reader_extra::set_header;
use crate::server::services::Services;
use crate::server::{ApiError, AppState};

pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/ao3/session/handoff", post(handoff_session))
        // Deprecated pre-versioning alias kept for existing userscripts; the
        // canonical route above is what the web client and auth helper use.
        .route("/api/ao3/session/handoff", post(handoff_session_deprecated))
}

/// Maps handoff validation failures to fixed, redaction-safe messages.
fn map_handoff_error(err: Ao3Error) -> ApiError {
    match &err {
        Ao3Error::Validation(msg) if msg.contains("cURL command must target") => {
            ApiError::BadRequest(
                "The cURL command must be copied from an archiveofourown.org request",
            )
        }
        Ao3Error::Validation(msg)
            if msg.contains("did not include a Cookie") || msg.contains("no usable cookies") =>
        {
            ApiError::BadRequest("The cURL command does not include AO3 cookies")
        }
        Ao3Error::Validation(msg)
            if msg.contains("missing _otwarchive_session")
                || msg.contains("no archiveofourown.org cookies") =>
        {
            ApiError::BadRequest(
                "The handoff is missing _otwarchive_session or user_credentials for archiveofourown.org",
            )
        }
        Ao3Error::Validation(msg)
            if msg.contains("invalid session handoff") || msg.contains("handoff payload") =>
        {
            ApiError::BadRequest("The AO3 session handoff payload is invalid")
        }
        Ao3Error::Validation(msg)
            if msg.contains("could not detect AO3") || msg.contains("username") =>
        {
            ApiError::BadRequest(
                "Could not determine your AO3 username — provide your AO3 username and try again",
            )
        }
        _ => map_ao3_error("ao3 session handoff", err),
    }
}

async fn handoff_session(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    handle_handoff(services, Authenticated(session), body).await
}

/// Deprecated alias: same behavior as [`handoff_session`], annotated with
/// `Deprecation`/`Link` headers pointing at the `/api/v1` route.
async fn handoff_session_deprecated(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Json(body): Json<Value>,
) -> Result<Response, ApiError> {
    let Json(value) = handle_handoff(services, Authenticated(session), body).await?;
    let mut response = Json(value).into_response();
    set_header(
        response.headers_mut(),
        HeaderName::from_static("deprecation"),
        "true",
    );
    set_header(
        response.headers_mut(),
        header::LINK,
        "</api/v1/ao3/session/handoff>; rel=\"successor-version\"",
    );
    Ok(response)
}

async fn handle_handoff(
    services: Arc<Services>,
    session: Authenticated,
    body: Value,
) -> Result<Json<Value>, ApiError> {
    let Authenticated(session) = session;
    let request = parse_handoff_payload(&body).map_err(map_handoff_error)?;
    let source = request.source.as_str();
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let status = svc
        .handoff_session(aid, request)
        .await
        .map_err(map_handoff_error)?;
    Ok(Json(json!({
        "session": status,
        "handoff": {
            "source": source,
            "accepted": true,
        }
    })))
}
