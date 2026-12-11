//! AO3 external integration routes and lazy runtime.
//!
//! Mounted inside [`super::api_router`] so every mutating route is
//! automatically protected by the CSRF/Origin/`Sec-Fetch-Site` middleware.

mod admin;
mod read;
mod runtime;
mod translate;
mod writes;

use axum::Router;
use luthesca_ao3::Ao3Error;

use super::{ApiError, AppState};

pub use runtime::{Ao3ConfigPatch, Ao3ConfigView, Ao3Runtime, FeaturesView};

/// Complete AO3 + Admin External AO3 router.
pub fn router() -> Router<AppState> {
    Router::new()
        .merge(admin::router())
        .merge(read::router())
        .merge(writes::router())
        .merge(translate::router())
}

/// Maps typed `luthesca_ao3::Ao3Error` values to redaction-safe `ApiError`s.
///
/// Never returns `401 Unauthorized` for AO3-side auth failures, because `401`
/// signals Luthesca session expiry to the web shell.
pub(crate) fn map_ao3_error(context: &'static str, err: Ao3Error) -> ApiError {
    match err {
        Ao3Error::Disabled => ApiError::Ao3Disabled,
        Ao3Error::WritesDisabled => ApiError::Ao3WritesDisabled,
        Ao3Error::TranslationDisabled => ApiError::Forbidden,
        Ao3Error::RateLimited { retry_after } => ApiError::TooManyRequests {
            retry_after_secs: retry_after.unwrap_or(5).max(1),
        },
        Ao3Error::NotFound(_) => ApiError::NotFound,
        Ao3Error::LoggedOut
        | Ao3Error::SessionIncomplete
        | Ao3Error::RestrictedWork
        | Ao3Error::PasswordChangeRequired => ApiError::Forbidden,
        Ao3Error::LoginRejected(_) => ApiError::BadRequest("AO3 login was rejected"),
        Ao3Error::SpamRejected => ApiError::BadRequest("AO3 spam filter rejected the submission"),
        Ao3Error::SsrfBlocked(_) => ApiError::BadRequest("target URL is blocked by egress policy"),
        Ao3Error::Validation(_) => ApiError::BadRequest("invalid AO3 request parameters"),
        Ao3Error::Config(_) => ApiError::BadRequest("invalid AO3 or translation configuration"),
        Ao3Error::TranslationCancelled => ApiError::Conflict,
        Ao3Error::BlockedByEdge { .. } => {
            tracing::warn!(context, error = %err, "AO3 upstream edge blocked request");
            ApiError::BadGateway("AO3 temporarily blocked the request")
        }
        Ao3Error::Http(_)
        | Ao3Error::Parse(_)
        | Ao3Error::CsrfMissing
        | Ao3Error::CsrfExpired
        | Ao3Error::LogoutFailed(_)
        | Ao3Error::UpstreamChanged(_)
        | Ao3Error::TranslationUnavailable(_)
        | Ao3Error::TranslationFailed(_)
        | Ao3Error::TranslationMalformed(_)
        | Ao3Error::TranslationRefused(_) => {
            tracing::warn!(context, error = %err, "AO3 upstream or translation error");
            ApiError::BadGateway("upstream AO3 or translation request failed")
        }
        Ao3Error::Db(_) | Ao3Error::Crypto(_) | Ao3Error::Io(_) => {
            tracing::error!(context, error = %err, "AO3 internal storage error");
            ApiError::Internal
        }
    }
}
