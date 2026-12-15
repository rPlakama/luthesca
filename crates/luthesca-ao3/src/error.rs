//! Typed errors for `luthesca-ao3`.
//!
//! Callers branch on the variant, never on strings. No variant may carry a
//! cookie, password, API key, or CSRF token.

use thiserror::Error;

pub type Result<T> = std::result::Result<T, Ao3Error>;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Ao3Error {
    #[error("configuration error: {0}")]
    Config(String),
    #[error("io error: {0}")]
    Io(String),
    #[error("database error: {0}")]
    Db(String),
    #[error("secret store error: {0}")]
    Crypto(String),
    #[error("network error: {0}")]
    Http(String),
    #[error("parse error: {0}")]
    Parse(String),
    #[error("login rejected: {0}")]
    LoginRejected(String),
    #[error("AO3 requires a password change before this session can be used")]
    PasswordChangeRequired,
    #[error("session is logged out")]
    LoggedOut,
    #[error("session cookie jar is incomplete (missing user_credentials)")]
    SessionIncomplete,
    #[error("csrf token missing from upstream page")]
    CsrfMissing,
    #[error("csrf token was rejected; refetch required")]
    CsrfExpired,
    #[error("logout failed upstream: {0}")]
    LogoutFailed(String),
    #[error("upstream rejected the action: {0}")]
    Validation(String),
    #[error("AO3's spam filter rejected the content")]
    SpamRejected,
    #[error("AO3 integration is disabled")]
    Disabled,
    #[error("AO3 write actions are disabled by server configuration")]
    WritesDisabled,
    #[error("rate limited{}", .retry_after.map(|s| format!("; retry after {s}s")).unwrap_or_default())]
    RateLimited { retry_after: Option<u64> },
    #[error("upstream blocked the request (HTTP {status})")]
    BlockedByEdge { status: u16 },
    #[error("AO3 search backend is temporarily unavailable (HTTP 445)")]
    SearchUnavailable,
    #[error("AO3 timed out while handling the request")]
    UpstreamTimeout,
    #[error("reading history is disabled in your AO3 account preferences")]
    HistoryDisabled,
    #[error("upstream page changed: {0}")]
    UpstreamChanged(String),
    #[error("SSRF guard blocked request: {0}")]
    SsrfBlocked(String),
    #[error("restricted work requires an active AO3 session")]
    RestrictedWork,
    #[error("not found: {0}")]
    NotFound(String),
    #[error("translation is disabled")]
    TranslationDisabled,
    #[error("translation provider unavailable: {0}")]
    TranslationUnavailable(String),
    #[error("translation failed: {0}")]
    TranslationFailed(String),
    #[error("translation output malformed: {0}")]
    TranslationMalformed(String),
    #[error("translation provider refused the content: {0}")]
    TranslationRefused(String),
    #[error("translation cancelled")]
    TranslationCancelled,
}
