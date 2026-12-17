//! Typed errors for external metadata providers, pacing, and cover downloads.

use thiserror::Error;

/// Result alias for `luthesca-metadata`.
pub type Result<T> = std::result::Result<T, MetadataError>;

/// Errors returned by metadata providers, the rate-limit governor, and image fetching.
#[derive(Debug, Error)]
pub enum MetadataError {
    /// Metadata matching is disabled by administrator policy.
    #[error("metadata matching is disabled")]
    Disabled,
    /// Provider is disabled or lacks a required API key.
    #[error("provider {provider} is not configured: {reason}")]
    NotConfigured {
        provider: &'static str,
        reason: &'static str,
    },
    /// Provider is currently parked after a 429/503 or rate-limit ceiling.
    #[error("provider {provider} is rate-limited; retry after {retry_after_secs}s")]
    RateLimited {
        provider: &'static str,
        retry_after_secs: u64,
    },
    /// Upstream returned 401/403 (bad or revoked API key).
    #[error("provider {provider} rejected credentials (HTTP {status})")]
    AuthRejected { provider: &'static str, status: u16 },
    /// Upstream returned 404 or no matching entity.
    #[error("not found on {provider}")]
    NotFound { provider: &'static str },
    /// Upstream returned an unexpected HTTP status.
    #[error("provider {provider} returned HTTP {status}")]
    HttpStatus { provider: &'static str, status: u16 },
    /// Network / transport failure.
    #[error("http error for {provider}: {message}")]
    Http {
        provider: &'static str,
        message: String,
    },
    /// Response JSON/GraphQL payload could not be decoded.
    #[error("failed to parse response from {provider}: {message}")]
    Parse {
        provider: &'static str,
        message: String,
    },
    /// Cover download URL failed SSRF / allowlist validation.
    #[error("blocked image URL: {0}")]
    SsrfBlocked(&'static str),
    /// Downloaded cover exceeded size limit or was empty.
    #[error("invalid cover image: {0}")]
    InvalidImage(&'static str),
}
