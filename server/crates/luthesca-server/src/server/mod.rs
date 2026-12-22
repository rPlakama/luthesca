//! Axum HTTP/SSE layer: router assembly, shared state and typed API errors (T2.2).
//!
//! InitialIMPL.md §3.2 defines the `/api/v1/*` contract and §A.1.5 the browser
//! security boundary (S6): `HttpOnly; SameSite=Lax; Secure` session cookies, an
//! `Origin`/`Sec-Fetch-Site` check plus an `X-Luthesca-CSRF` token on every
//! state-changing request, and strict per-account library scoping.
//!
//! This module owns:
//!
//! * [`AppState`] — the immutable per-process state shared by every handler
//!   (config, SQLite pools, the AES-256-GCM [`SecretKey`], the session-token
//!   pepper, the bounded `scrypt` hasher and the login rate limiter).
//! * [`ApiError`] — the only error shape handlers return: a typed JSON body
//!   (`{"error":{"code","message"}}`) that never carries request payloads,
//!   passwords, tokens or upstream text (threat T7).
//! * [`api_router`] — the state-bearing API route tree; later segments merge
//!   their routers here (T3.6 catalog/media/admin/SSE, T4.1 assets are mounted
//!   by `main` because they need no state).
//! * [`build_router`] — [`api_router`] plus the T2.2 mutating-request guard,
//!   with [`AppState`] applied.
//!
//! # Mounting
//!
//! `build_router` returns a `Router` with state already applied, so `main` can
//! merge stateless routes and install the SPA fallback on top:
//!
//! ```ignore
//! let app = build_router(state)
//!     .merge(luthesca_server::server::assets::router())
//!     .fallback(luthesca_server::server::assets::serve_spa);
//! axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
//!     .await?;
//! ```
//!
//! The `ConnectInfo` service adapter is required: the login rate limiter uses
//! the peer address when `server.trust_proxy` is disabled.
//!
//! # Extension points
//!
//! T3.6 merges its route modules inside [`api_router`]; the guard installed by
//! [`build_router`] then covers every mutating route automatically. Do **not**
//! mount state-bearing routes in `main`, or the CSRF/Origin guard is bypassed.

use std::sync::Arc;

use anyhow::Context;
use axum::Router;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;

pub mod admin;
pub mod ao3;
pub mod api;
pub mod assets;
pub mod auth;
pub(crate) mod byte_range;
pub mod catalog;
pub(crate) mod chapter_cache;
pub(crate) mod epub_resources;
pub mod events;
pub mod media;
pub mod metadata;
pub mod middleware;
pub(crate) mod page_manifest;
pub(crate) mod rate_limit;
pub(crate) mod reader_extra;
mod registration;
pub mod services;
pub mod user_state;

pub use auth::{Account, Admin, Authenticated, Role, SessionContext, can_read_library};
pub use services::Services;

use crate::config::Config;
use crate::crypto::{ApiKeyPepper, PasswordHasher, SecretKey, SessionPepper};
use crate::db::Databases;

/// Name of the browser session cookie (S6).
pub const SESSION_COOKIE: &str = "luthesca_session";

/// Request header carrying the per-session CSRF token (S6, threat T6).
pub const CSRF_HEADER: &str = "x-luthesca-csrf";

/// Immutable state shared by every HTTP handler and middleware.
///
/// Cheap to clone (two `Arc`s, a [`Databases`] handle which is itself reference
/// counted, and a [`PasswordHasher`]); axum clones it into each request.
///
/// Deliberately not `Debug`: it owns the AES master key and the session pepper,
/// so it must never be formatted into a log line or error string.
#[derive(Clone)]
pub struct AppState {
    /// The one resolved `env.yaml` configuration.
    pub config: Arc<Config>,
    /// The five SQLite pools plus the shared write epoch.
    pub databases: Databases,
    /// AES-256-GCM master key; also the source of the session-token pepper.
    pub key: Arc<SecretKey>,
    /// `HMAC-SHA256(key, "luthesca/session-pepper")`: stores only token hashes.
    pub session_pepper: Arc<SessionPepper>,
    /// `HMAC-SHA256(key, "luthesca/api-key-pepper")`: stores only API-key hashes.
    pub api_key_pepper: Arc<ApiKeyPepper>,
    /// Bounded OpenSSL `scrypt` hasher (`security.max_concurrent_kdf`).
    pub password_hasher: PasswordHasher,
    /// Per-IP + per-username login sliding-window limiter.
    pub login_limiter: Arc<middleware::LoginRateLimiter>,
    /// Per-key + per-IP API request sliding-window limiter.
    pub api_rate_limiter: Arc<api::runtime::ApiRateLimiter>,
}

impl AppState {
    /// Builds the process-wide state from the already-validated dependencies.
    ///
    /// The caller loads [`Config`], opens [`Databases`] (which migrates the
    /// schemas) and loads the [`SecretKey`] once at startup (S3); this
    /// constructor only derives the pepper and the bounded helpers.
    ///
    /// # Errors
    ///
    /// Fails when the session-token pepper cannot be derived from the key
    /// (OpenSSL HMAC failure).
    pub fn new(
        config: Arc<Config>,
        databases: Databases,
        secret_key: SecretKey,
    ) -> anyhow::Result<Self> {
        let session_pepper = secret_key
            .derive_session_pepper()
            .context("failed to derive the session-token pepper")?;
        let api_key_pepper = secret_key
            .derive_api_key_pepper()
            .context("failed to derive the API-key pepper")?;
        let password_hasher = PasswordHasher::new(config.security.max_concurrent_kdf as usize);
        let login_limiter =
            middleware::LoginRateLimiter::new(config.security.login_rate_limit_per_min);
        Ok(Self {
            config,
            databases,
            key: Arc::new(secret_key),
            session_pepper: Arc::new(session_pepper),
            api_key_pepper: Arc::new(api_key_pepper),
            password_hasher,
            login_limiter: Arc::new(login_limiter),
            api_rate_limiter: Arc::new(api::runtime::ApiRateLimiter::default()),
        })
    }
}

/// The typed API failure shape returned by every handler and the T2.2 guard.
///
/// Wire format: `{"error":{"code":"<stable>","message":"<human>"}}`. Messages
/// are static or built from fixed strings only; request payloads, usernames,
/// passwords, tokens and upstream errors never appear in a response body
/// (threat T7). Internal causes are logged separately through [`ApiError::internal`].
#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    /// No session cookie, or the session is unknown/expired/inactive.
    #[error("authentication required")]
    Unauthorized,
    /// Authenticated, but the account lacks the required role.
    #[error("forbidden")]
    Forbidden,
    /// The API key lacks the scope required by this route.
    #[error("api key lacks the required scope")]
    InsufficientScope,
    /// API-key authentication is disabled by administrator policy.
    #[error("api access is disabled")]
    ApiDisabled,
    /// Key creation is disabled for this account's role by policy.
    #[error("api key creation is disabled")]
    ApiKeysDisabled,
    /// The request came from a cross-origin context (`Origin` mismatch).
    #[error("cross-origin request blocked")]
    CrossOriginBlocked,
    /// The per-session CSRF token was missing or did not match.
    #[error("csrf token missing or invalid")]
    CsrfRejected,
    /// Malformed input; the message is a fixed, non-secret explanation.
    #[error("{0}")]
    BadRequest(&'static str),
    /// A library definition (id, name, media type or path list) is invalid.
    #[error("{0}")]
    InvalidLibrary(&'static str),
    /// One library root path failed filesystem validation; the message is a
    /// fixed, non-secret explanation (never the rejected path itself).
    #[error("{0}")]
    InvalidLibraryPath(&'static str),
    /// The requested library id is already in use.
    #[error("a library with this id already exists")]
    LibraryExists,
    /// The library root is declared in `env.yaml` and therefore read-only.
    #[error("this library is managed by the server configuration")]
    ConfiguredLibrary,
    /// `/api/v1/setup` is permanently locked because an account exists.
    #[error("setup is permanently locked")]
    SetupLocked,
    /// No administrator exists yet; the caller must use `/api/v1/setup`.
    #[error("setup required before registration")]
    SetupRequired,
    /// Self-service registration is disabled by configuration.
    #[error("self-service registration is disabled")]
    RegistrationDisabled,
    /// The requested username is already in use (compared case-insensitively).
    #[error("username is already taken")]
    UsernameTaken,
    /// Sliding-window login limit exceeded; `Retry-After` is set.
    #[error("too many requests")]
    TooManyRequests { retry_after_secs: u64 },
    /// The requested resource does not exist (or is not visible to the account).
    #[error("not found")]
    NotFound,
    /// The request conflicts with the current state (duplicate name, a scan
    /// already running, removal of the last administrator, ...).
    #[error("conflict")]
    Conflict,
    /// AO3 external integration is disabled by administrator policy.
    #[error("AO3 integration is disabled")]
    Ao3Disabled,
    /// AO3 write actions are disabled by administrator policy.
    #[error("AO3 write actions are disabled")]
    Ao3WritesDisabled,
    /// Upstream external service failure (never carries upstream secrets/bodies).
    #[error("{0}")]
    BadGateway(&'static str),
    /// Internal failure: logged in full, reported opaquely.
    #[error("internal server error")]
    Internal,
}

impl ApiError {
    /// Logs a database failure without its SQL/bind payload and reports 500.
    pub(crate) fn database(context: &'static str, error: sqlx::Error) -> Self {
        Self::internal(context, error)
    }

    /// Logs a crypto failure (already redaction-safe) and reports 500.
    pub(crate) fn crypto(context: &'static str, error: crate::crypto::CryptoError) -> Self {
        Self::internal(context, error)
    }

    fn internal(context: &'static str, error: impl std::fmt::Display) -> Self {
        tracing::error!(context, error = %error, "request failed");
        Self::Internal
    }

    /// Stable machine-readable code for API clients and tests.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Unauthorized => "unauthorized",
            Self::Forbidden => "forbidden",
            Self::InsufficientScope => "insufficient_scope",
            Self::ApiDisabled => "api_disabled",
            Self::ApiKeysDisabled => "api_keys_disabled",
            Self::CrossOriginBlocked => "cross_origin_blocked",
            Self::CsrfRejected => "csrf_rejected",
            Self::BadRequest(_) => "invalid_request",
            Self::InvalidLibrary(_) => "invalid_library",
            Self::InvalidLibraryPath(_) => "invalid_library_path",
            Self::LibraryExists => "library_exists",
            Self::ConfiguredLibrary => "configured_library",
            Self::SetupLocked => "setup_locked",
            Self::SetupRequired => "setup_required",
            Self::RegistrationDisabled => "registration_disabled",
            Self::UsernameTaken => "username_taken",
            Self::TooManyRequests { .. } => "rate_limited",
            Self::NotFound => "not_found",
            Self::Conflict => "conflict",
            Self::Ao3Disabled => "ao3_disabled",
            Self::Ao3WritesDisabled => "ao3_writes_disabled",
            Self::BadGateway(_) => "upstream_error",
            Self::Internal => "internal_error",
        }
    }

    /// HTTP status for this failure.
    #[must_use]
    pub fn status(&self) -> StatusCode {
        match self {
            Self::Unauthorized => StatusCode::UNAUTHORIZED,
            Self::Forbidden
            | Self::InsufficientScope
            | Self::CrossOriginBlocked
            | Self::CsrfRejected
            | Self::ApiKeysDisabled => StatusCode::FORBIDDEN,
            Self::ApiDisabled => StatusCode::SERVICE_UNAVAILABLE,
            Self::RegistrationDisabled => StatusCode::FORBIDDEN,
            Self::BadRequest(_) => StatusCode::BAD_REQUEST,
            Self::InvalidLibrary(_) | Self::InvalidLibraryPath(_) => StatusCode::BAD_REQUEST,
            Self::SetupLocked => StatusCode::GONE,
            Self::SetupRequired | Self::UsernameTaken => StatusCode::CONFLICT,
            Self::TooManyRequests { .. } => StatusCode::TOO_MANY_REQUESTS,
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::Conflict | Self::LibraryExists | Self::ConfiguredLibrary => StatusCode::CONFLICT,
            Self::Ao3Disabled => StatusCode::SERVICE_UNAVAILABLE,
            Self::Ao3WritesDisabled => StatusCode::FORBIDDEN,
            Self::BadGateway(_) => StatusCode::BAD_GATEWAY,
            Self::Internal => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = self.status();
        let body = serde_json::json!({
            "error": {
                "code": self.code(),
                "message": self.to_string(),
            }
        });
        let mut response = (status, axum::Json(body)).into_response();
        if let Self::TooManyRequests { retry_after_secs } = self
            && let Ok(value) = HeaderValue::from_str(&retry_after_secs.max(1).to_string())
        {
            response.headers_mut().insert(header::RETRY_AFTER, value);
        }
        response
    }
}

/// Liveness probe: `200 ok` once the process is serving requests (§3.2).
async fn health() -> &'static str {
    "ok"
}

/// The state-bearing API route tree.
///
/// Later segments (T3.6) merge their routers here so the guard installed by
/// [`build_router`] covers them automatically:
///
/// ```ignore
/// Router::new()
///     .route("/health", get(health))
///     .merge(auth::router())
///     .merge(catalog::router())   // T3.6
///     .merge(media::router())     // T3.6
///     .merge(user_state::router())// T3.6
///     .merge(admin::router())     // T3.6
///     .merge(events::router())    // T3.6
/// ```
pub fn api_router() -> Router<AppState> {
    Router::new()
        .route("/health", get(health))
        .merge(auth::router())
        // Public (cookie-less) but config-gated; still covered by the T2.2
        // Origin/Sec-Fetch-Site guard installed by `build_router`.
        .merge(registration::router())
        .merge(catalog::router())
        .merge(media::router())
        .merge(user_state::router())
        .merge(admin::router())
        .merge(ao3::router())
        .merge(metadata::router())
        .merge(events::router())
        .merge(api::router())
}

/// Complete application router: API routes + the T2.2 mutating-request guard.
///
/// `main` merges the stateless asset routes (T4.1) and the SPA fallback on the
/// returned router. Serve it with
/// `into_make_service_with_connect_info::<SocketAddr>()` so the login limiter
/// can see the peer address.
pub fn build_router(state: AppState) -> Router {
    let services = services::Services::new(&state);
    build_router_with_services(state, services)
}

/// Complete application router with integrator-supplied services.
///
/// `main` builds [`Services`] once so it can:
///
/// 1. attach the T1.2 `FsyncBatcherHandle` before serving
///    (`Services::set_fsync`), which `/api/v1/admin/diagnostics` reports;
/// 2. keep the `Arc<Services>` and publish the final shutdown event on
///    `/api/v1/events` (`Services::events.publish_shutdown`) during the
///    graceful-stop sequence.
///
/// Everything else is identical to [`build_router`]: the T2.2
/// CSRF/Origin/`Sec-Fetch-Site` guard still wraps every mutating route because
/// the extension layer is added *inside* the guard layer.
pub fn build_router_with_services(state: AppState, services: std::sync::Arc<Services>) -> Router {
    let guard_state = state.clone();
    api_router()
        .layer(tower_http::compression::CompressionLayer::new())
        .layer(axum::middleware::from_fn_with_state(
            guard_state,
            middleware::guard_mutations,
        ))
        .layer(axum::Extension(services))
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_codes_and_statuses_are_stable() {
        let cases = [
            (
                ApiError::Unauthorized,
                StatusCode::UNAUTHORIZED,
                "unauthorized",
            ),
            (ApiError::Forbidden, StatusCode::FORBIDDEN, "forbidden"),
            (
                ApiError::CrossOriginBlocked,
                StatusCode::FORBIDDEN,
                "cross_origin_blocked",
            ),
            (
                ApiError::CsrfRejected,
                StatusCode::FORBIDDEN,
                "csrf_rejected",
            ),
            (
                ApiError::BadRequest("bad input"),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                ApiError::InvalidLibrary("bad library"),
                StatusCode::BAD_REQUEST,
                "invalid_library",
            ),
            (
                ApiError::InvalidLibraryPath("bad path"),
                StatusCode::BAD_REQUEST,
                "invalid_library_path",
            ),
            (
                ApiError::LibraryExists,
                StatusCode::CONFLICT,
                "library_exists",
            ),
            (
                ApiError::ConfiguredLibrary,
                StatusCode::CONFLICT,
                "configured_library",
            ),
            (ApiError::SetupLocked, StatusCode::GONE, "setup_locked"),
            (
                ApiError::SetupRequired,
                StatusCode::CONFLICT,
                "setup_required",
            ),
            (
                ApiError::RegistrationDisabled,
                StatusCode::FORBIDDEN,
                "registration_disabled",
            ),
            (
                ApiError::UsernameTaken,
                StatusCode::CONFLICT,
                "username_taken",
            ),
            (
                ApiError::TooManyRequests {
                    retry_after_secs: 7,
                },
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
            ),
            (ApiError::NotFound, StatusCode::NOT_FOUND, "not_found"),
            (ApiError::Conflict, StatusCode::CONFLICT, "conflict"),
            (
                ApiError::Internal,
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
            ),
        ];
        for (error, status, code) in cases {
            assert_eq!(error.status(), status);
            assert_eq!(error.code(), code);
        }
    }

    #[test]
    fn rate_limited_response_carries_retry_after() {
        let response = ApiError::TooManyRequests {
            retry_after_secs: 42,
        }
        .into_response();
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(
            response
                .headers()
                .get(header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok()),
            Some("42")
        );
    }
}
