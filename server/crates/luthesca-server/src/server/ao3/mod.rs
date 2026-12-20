//! AO3 external integration routes and lazy runtime.
//!
//! Mounted inside [`super::api_router`] so every mutating route is
//! automatically protected by the CSRF/Origin/`Sec-Fetch-Site` middleware.

mod admin;
mod author;
mod handoff;
mod read;
mod runtime;
mod translate;
mod writes;

use std::sync::Arc;

use axum::Router;
use axum::extract::{Extension, Json};
use axum::routing::post;
use luthesca_ao3::{Ao3Error, CachedWorksFilter, LiveSearchQuery};
use serde::Deserialize;
use serde_json::{Value, json};

use super::auth::Authenticated;
use super::services::Services;
use super::{ApiError, AppState};

pub use runtime::{Ao3ConfigPatch, Ao3ConfigView, Ao3Runtime, FeaturesView};

/// Complete AO3 + Admin External AO3 router.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/ao3/images/fetch", post(fetch_image))
        .merge(admin::router())
        .merge(handoff::router())
        .merge(read::router())
        .merge(author::router())
        .merge(writes::router())
        .merge(translate::router())
}

#[derive(Debug, Deserialize)]
struct FetchImageBody {
    work_id: String,
    url: String,
}

async fn fetch_image(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(_session): Authenticated,
    Json(body): Json<FetchImageBody>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let hash = svc
        .fetch_and_cache_image(body.work_id.trim(), body.url.trim())
        .await
        .map_err(|e| map_ao3_error("ao3 fetch image", e))?;
    Ok(Json(json!({
        "hash": hash,
        "url": format!("/api/v1/ao3/images/{hash}"),
    })))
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
        Ao3Error::HistoryDisabled => {
            ApiError::BadRequest("Reading history is disabled in your AO3 account preferences")
        }
        Ao3Error::Config(_) => ApiError::BadRequest("invalid AO3 or translation configuration"),
        Ao3Error::TranslationCancelled => ApiError::Conflict,
        Ao3Error::BlockedByEdge { .. } => {
            tracing::warn!(context, error = %err, "AO3 upstream edge blocked request");
            ApiError::BadGateway("AO3 temporarily blocked the request")
        }
        Ao3Error::SearchUnavailable => {
            tracing::warn!(context, error = %err, "AO3 Elasticsearch search backend unavailable");
            ApiError::BadGateway("AO3 search is temporarily unavailable; please try again shortly")
        }
        Ao3Error::UpstreamTimeout => {
            tracing::warn!(context, error = %err, "AO3 upstream request timed out");
            ApiError::BadGateway("AO3 timed out while handling the request")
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

/// Parsed AO3 live search / tag-works query parameters extracted from `RawQuery`.
pub(super) struct ParsedAo3Search {
    pub tag: Option<String>,
    pub query: LiveSearchQuery,
    pub words_from: Option<String>,
    pub words_to: Option<String>,
    pub page: i64,
    pub refresh: bool,
}

/// Parses a raw URL query string (`a=1&b=2&b=3`) without failing on repeated keys,
/// decoding `+` as space and `%XX` percent-escapes.
pub(super) fn parse_query_pairs(raw: &str) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    for segment in raw.split('&') {
        if segment.is_empty() {
            continue;
        }
        let (raw_k, raw_v) = match segment.split_once('=') {
            Some((k, v)) => (k, v),
            None => (segment, ""),
        };
        let key = decode_query_component(raw_k);
        if !key.is_empty() {
            pairs.push((key, decode_query_component(raw_v)));
        }
    }
    pairs
}

fn decode_query_component(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub(super) fn query_first(pairs: &[(String, String)], key: &str) -> Option<String> {
    pairs
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

pub(super) fn query_all_tags(pairs: &[(String, String)], key: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (k, v) in pairs {
        if k == key {
            for part in v.split(',') {
                let trimmed = part.trim();
                if !trimmed.is_empty() {
                    out.push(trimmed.to_owned());
                }
            }
        }
    }
    out
}

fn is_truthy(val: Option<&str>) -> bool {
    matches!(
        val.map(str::trim),
        Some("1" | "true" | "TRUE" | "yes" | "YES" | "T")
    )
}

fn build_word_count(from: Option<&str>, to: Option<&str>) -> Option<String> {
    match (
        from.and_then(|s| s.trim().parse::<u64>().ok()),
        to.and_then(|s| s.trim().parse::<u64>().ok()),
    ) {
        (Some(f), Some(t)) => Some(format!("{f}-{t}")),
        (Some(f), None) => Some(format!(">{f}")),
        (None, Some(t)) => Some(format!("<{t}")),
        (None, None) => None,
    }
}

/// Parses all AO3 `LiveSearchQuery` parameters from a raw query string.
pub(super) fn parse_ao3_search_query(raw: Option<&str>) -> ParsedAo3Search {
    let pairs = parse_query_pairs(raw.unwrap_or_default());
    let page = query_first(&pairs, "page")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(1)
        .max(1);
    let words_from = query_first(&pairs, "words_from");
    let words_to = query_first(&pairs, "words_to");
    let word_count = query_first(&pairs, "word_count")
        .or_else(|| build_word_count(words_from.as_deref(), words_to.as_deref()));

    let query = LiveSearchQuery {
        query: query_first(&pairs, "q").unwrap_or_default(),
        title: query_first(&pairs, "title"),
        creator: query_first(&pairs, "creator"),
        date: query_first(&pairs, "date"),
        fandom: query_first(&pairs, "fandom"),
        characters: query_first(&pairs, "characters"),
        relationships: query_first(&pairs, "relationships"),
        additional_tags: query_first(&pairs, "additional_tags"),
        rating: query_first(&pairs, "rating"),
        warning: query_first(&pairs, "warning"),
        category: query_first(&pairs, "category"),
        include_tags: query_all_tags(&pairs, "include_tag"),
        exclude_tags: query_all_tags(&pairs, "exclude_tag"),
        language: query_first(&pairs, "language"),
        word_count,
        hits_min: query_first(&pairs, "hits_min").and_then(|v| v.parse::<u64>().ok()),
        kudos_min: query_first(&pairs, "kudos_min").and_then(|v| v.parse::<u64>().ok()),
        comments_min: query_first(&pairs, "comments_min").and_then(|v| v.parse::<u64>().ok()),
        bookmarks_min: query_first(&pairs, "bookmarks_min").and_then(|v| v.parse::<u64>().ok()),
        complete: query_first(&pairs, "complete"),
        crossover: query_first(&pairs, "crossover"),
        single_chapter: is_truthy(query_first(&pairs, "single_chapter").as_deref()),
        sort: query_first(&pairs, "sort"),
        direction: query_first(&pairs, "direction"),
        page,
    };

    ParsedAo3Search {
        tag: query_first(&pairs, "tag"),
        query,
        words_from,
        words_to,
        page,
        refresh: is_truthy(query_first(&pairs, "refresh").as_deref()),
    }
}

/// Parses `GET /api/v1/ao3/cached` filter query parameters and `include_facets`.
pub(super) fn parse_cached_works_query(raw: Option<&str>) -> (CachedWorksFilter, bool) {
    let pairs = parse_query_pairs(raw.unwrap_or_default());
    let limit = query_first(&pairs, "limit")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(60)
        .clamp(1, 200);
    let page = match query_first(&pairs, "page").and_then(|v| v.parse::<i64>().ok()) {
        Some(p) => p.max(1),
        None => query_first(&pairs, "offset")
            .and_then(|v| v.parse::<i64>().ok())
            .map_or(1, |off| (off.max(0) / limit) + 1),
    };
    let complete =
        query_first(&pairs, "complete").and_then(|v| match v.to_ascii_lowercase().as_str() {
            "1" | "true" | "t" | "yes" | "complete" => Some(true),
            "0" | "false" | "f" | "no" | "wip" | "in_progress" => Some(false),
            _ => None,
        });
    let include_facets = is_truthy(query_first(&pairs, "include_facets").as_deref());
    let filter = CachedWorksFilter {
        q: query_first(&pairs, "q"),
        rating: query_first(&pairs, "rating"),
        fandom: query_first(&pairs, "fandom"),
        author: query_first(&pairs, "author"),
        tag: query_first(&pairs, "tag"),
        language: query_first(&pairs, "language"),
        complete,
        sort: query_first(&pairs, "sort"),
        page,
        limit,
    };
    (filter, include_facets)
}

#[cfg(test)]
mod query_tests {
    use super::*;

    #[test]
    fn parses_repeated_and_comma_separated_tags_and_word_bounds() {
        let parsed = parse_ao3_search_query(Some(
            "q=clockwork+ferry&include_tag=Fluff&include_tag=Slow%20Burn,Hurt%2FComfort\
             &exclude_tag=Angst&exclude_tag=Major+Character+Death\
             &words_from=5000&words_to=20000&kudos_min=100&single_chapter=1&page=3&refresh=true",
        ));
        assert_eq!(parsed.query.query, "clockwork ferry");
        assert_eq!(
            parsed.query.include_tags,
            vec!["Fluff", "Slow Burn", "Hurt/Comfort"]
        );
        assert_eq!(
            parsed.query.exclude_tags,
            vec!["Angst", "Major Character Death"]
        );
        assert_eq!(parsed.query.word_count.as_deref(), Some("5000-20000"));
        assert_eq!(parsed.query.kudos_min, Some(100));
        assert!(parsed.query.single_chapter);
        assert_eq!(parsed.page, 3);
        assert!(parsed.refresh);
    }

    #[test]
    fn parses_cached_works_query_and_facets_flag() {
        let (f, facets) = parse_cached_works_query(Some(
            "q=tea&rating=General+Audiences&complete=true&sort=words&page=2&limit=10&include_facets=1",
        ));
        assert!(facets);
        assert_eq!(f.q.as_deref(), Some("tea"));
        assert_eq!(f.rating.as_deref(), Some("General Audiences"));
        assert_eq!(f.complete, Some(true));
        assert_eq!(f.sort.as_deref(), Some("words"));
        assert_eq!(f.page, 2);
        assert_eq!(f.limit, 10);
    }
}
