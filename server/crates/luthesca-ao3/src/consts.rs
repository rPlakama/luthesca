//! Crate-wide constants for timeouts, paths, cookie names, and caps.

use std::time::Duration;

/// Default AO3 upstream origin (Actions / Auth primary mirror).
pub const BASE_URL: &str = "https://archiveofourown.org";
/// Default AO3 mirror for Search / Browse / Autocomplete traffic.
pub const DEFAULT_SEARCH_BASE_URL: &str = "https://archiveofourown.gay";
/// Default AO3 mirror for Work / Fanfic content & comments traffic.
pub const DEFAULT_WORK_BASE_URL: &str = "https://archive.transformativeworks.org";
/// Default cooldown (seconds) when a read mirror returns 403, 5xx, or a transport error.
pub const MIRROR_ERROR_COOLDOWN_SECS: u64 = 30;

/// Official AO3 primary and alias/mirror hostnames permitted for cross-origin
/// login redirects.
pub const OFFICIAL_AO3_HOSTS: [&str; 7] = [
    "archiveofourown.org",
    "www.archiveofourown.org",
    "archiveofourown.gay",
    "ao3.org",
    "archiveofourown.com",
    "archiveofourown.net",
    "archive.transformativeworks.org",
];

/// Returns `true` when `host` is an exact (case-insensitive) match for an
/// official AO3 primary or mirror hostname.
pub fn is_official_ao3_host(host: &str) -> bool {
    let trimmed = host.trim();
    OFFICIAL_AO3_HOSTS
        .iter()
        .any(|official| trimmed.eq_ignore_ascii_case(official))
}

/// Honest default User-Agent for anonymous / unauthenticated requests.
pub const USER_AGENT: &str = concat!("Luthesca-ao3/", env!("CARGO_PKG_VERSION"));

/// Builds the account-specific User-Agent string: `Luthesca-ao3/{version}/{user}`
/// (falling back to `Luthesca-ao3/{version}` when anonymous).
pub fn account_user_agent(user: &str) -> String {
    let cleaned: String = user
        .trim()
        .chars()
        .filter(|c| c.is_ascii_graphic() && !matches!(c, '/' | '\\'))
        .collect();
    if cleaned.is_empty() {
        USER_AGENT.to_string()
    } else {
        format!("{USER_AGENT}/{cleaned}")
    }
}

/// Rails session cookie name.
pub const SESSION_COOKIE: &str = "_otwarchive_session";
/// Companion cookie required by AO3; missing it triggers `/lost_cookie`.
pub const CREDENTIALS_COOKIE: &str = "user_credentials";
/// Devise `rememberable` cookie (3-month lifetime on AO3).
pub const REMEMBER_COOKIE: &str = "remember_user_token";

pub const LOGIN_PATH: &str = "/users/login";
pub const LOGOUT_PATH: &str = "/users/logout";
pub const TOKEN_PATH: &str = "/token_dispenser.json";

/// Maximum official-mirror / scheme-upgrade redirect hops followed by `Ao3Client`.
pub const MAX_MIRROR_REDIRECTS: usize = 3;
/// Upper cap (seconds) for honoring `Retry-After` cooldowns on HTTP 429.
pub const MAX_RETRY_AFTER_COOLDOWN_SECS: u64 = 60;

/// TCP connect timeout for AO3 requests.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Whole-request timeout for ordinary reads.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Tighter timeout for CSRF token fetch.
pub const TOKEN_TIMEOUT: Duration = Duration::from_secs(15);
/// Hard cap on an AO3 response body (16 MiB).
pub const MAX_BODY_BYTES: usize = 16 * 1024 * 1024;
/// Default minimum spacing between upstream requests (2000 ms).
pub const DEFAULT_MIN_SPACING_MS: u64 = 2_000;

/// Rows kept in `ao3_http_errors` before the oldest are pruned.
pub const HTTP_ERROR_LOG_RETENTION: i64 = 500;

/// AO3 comment length limit.
pub const COMMENT_MAX_CHARS: usize = 10_000;
/// AO3 bookmark notes length limit.
pub const BOOKMARK_NOTES_MAX: usize = 5_000;
/// AO3 single tag length limit.
pub const TAG_MAX_CHARS: usize = 100;

/// Freshness window for cached search / list pages (30 minutes).
pub const PAGE_CACHE_TTL_SECS: i64 = 30 * 60;
/// Freshness window for cached AO3 media/fandom directory pages (24 hours).
pub const DIRECTORY_CACHE_TTL_SECS: i64 = 24 * 60 * 60;
/// Maximum upload size accepted when importing a shared `ao3_known_tags.db` (64 MiB).
pub const KNOWN_TAGS_IMPORT_MAX_BYTES: usize = 64 * 1024 * 1024;
/// Default standalone filename for the shareable AO3 Known Tags database.
pub const KNOWN_TAGS_DB_FILENAME: &str = "ao3_known_tags.db";

/// Default FlareSolverr loopback origin.
pub const FLARESOLVERR_DEFAULT_URL: &str = "http://127.0.0.1:8191";
/// FlareSolverr probe timeout.
pub const FLARESOLVERR_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
/// FlareSolverr solve HTTP timeout.
pub const FLARESOLVERR_SOLVE_TIMEOUT: Duration = Duration::from_secs(90);
/// Default maxTimeout passed to FlareSolverr in milliseconds.
pub const FLARESOLVERR_MAX_TIMEOUT_MS: u64 = 60_000;
/// Maximum FlareSolverr solves permitted per rolling hour.
pub const FLARESOLVERR_HOURLY_BUDGET: usize = 20;
/// Minimum cooldown between FlareSolverr solves.
pub const FLARESOLVERR_MIN_COOLDOWN: Duration = Duration::from_secs(15);
/// Cooldown after a failed FlareSolverr attempt.
pub const FLARESOLVERR_FAILURE_COOLDOWN: Duration = Duration::from_secs(60);

/// Image cache timeouts and caps.
pub const IMAGE_REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
pub const IMAGE_MAX_BYTES: usize = 8 * 1024 * 1024;
pub const IMAGE_MAX_PER_WORK: usize = 50;
pub const IMAGE_MAX_TOTAL_BYTES_PER_WORK: usize = 32 * 1024 * 1024;
pub const IMAGE_REDIRECT_LIMIT: usize = 3;
pub const IMAGE_MAX_URL_CHARS: usize = 2_048;

/// Translation timeouts, caps, and batch limits.
pub const TRANSLATION_REQUEST_TIMEOUT: Duration = Duration::from_secs(180);
pub const TRANSLATION_MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
pub const TRANSLATION_MAX_CHAPTER_CHARS: usize = 240_000;
pub const TRANSLATION_MAX_BLOCK_CHARS: usize = 20_000;
pub const TRANSLATION_CHUNK_DEFAULT_LOCAL: usize = 1_800;
pub const TRANSLATION_CHUNK_DEFAULT_INFERENCE: usize = 4_000;
pub const TRANSLATION_CHUNK_MIN: usize = 1_000;
pub const TRANSLATION_CHUNK_MAX: usize = 12_000;
pub const TRANSLATION_MAX_GLOSSARY_BYTES: usize = 8_000;
pub const TRANSLATION_MAX_BATCH_BLOCKS: usize = 20;
pub const TRANSLATION_SEGMENT_MAX_TRIES: usize = 4;
pub const TRANSLATION_MAX_RETRIES_TRANSIENT: usize = 3;
