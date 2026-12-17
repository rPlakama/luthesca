//! Pluggable [`MetadataProvider`] trait and shared text/UA helpers.

use async_trait::async_trait;

use crate::error::Result;
use crate::types::{
    MatchQuery, MetadataCandidate, ProviderCapabilities, ProviderHealth, ProviderId,
};

/// Default project URL included in polite `User-Agent` headers.
pub const DEFAULT_PROJECT_URL: &str = "https://github.com/luthesca/luthesca";

/// Builds a transparent, non-spoofed `User-Agent` header honoring provider ToS
/// (Open Library, MangaDex, MangaUpdates).
#[must_use]
pub fn build_user_agent(contact: Option<&str>) -> String {
    let version = env!("CARGO_PKG_VERSION");
    let contact = contact.map(str::trim).filter(|c| !c.is_empty());
    match contact {
        Some(contact) => format!("Luthesca/{version} (+{DEFAULT_PROJECT_URL}; {contact})"),
        None => format!("Luthesca/{version} (+{DEFAULT_PROJECT_URL})"),
    }
}

/// Strips simple HTML tags (`<br>`, `<i>`, `<b>`, `<p>`) and common entities from
/// provider synopses into clean plain text suitable for `series.summary` / `works.summary`.
#[must_use]
pub fn clean_description(raw: &str) -> Option<String> {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '<' {
            let mut tag = String::new();
            for next in chars.by_ref() {
                if next == '>' {
                    break;
                }
                if tag.len() < 32 {
                    tag.push(next.to_ascii_lowercase());
                }
            }
            let tag_name = tag
                .trim_start_matches('/')
                .split_whitespace()
                .next()
                .unwrap_or("");
            if matches!(tag_name, "br" | "br/" | "p" | "div" | "li") && !out.ends_with('\n') {
                out.push('\n');
            }
        } else {
            out.push(ch);
        }
    }
    let decoded = out
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ");

    // Collapse runs of >2 newlines and trim outer whitespace.
    let mut collapsed = String::with_capacity(decoded.len());
    let mut nl_run = 0u8;
    for line in decoded.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if !collapsed.is_empty() && nl_run < 1 {
                collapsed.push('\n');
                nl_run += 1;
            }
        } else {
            if !collapsed.is_empty() {
                collapsed.push('\n');
            }
            collapsed.push_str(trimmed);
            nl_run = 0;
        }
    }
    let trimmed = collapsed.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

/// Unified asynchronous metadata provider contract.
#[async_trait]
pub trait MetadataProvider: Send + Sync {
    /// Stable provider identifier.
    fn id(&self) -> ProviderId;

    /// Human-readable name.
    fn display_name(&self) -> &'static str {
        self.id().display_name()
    }

    /// Static capabilities (media kinds, ISBN support, auth, rate ceiling).
    fn capabilities(&self) -> ProviderCapabilities;

    /// Searches this provider for candidates matching `query`.
    async fn search(&self, query: &MatchQuery) -> Result<Vec<MetadataCandidate>>;

    /// Fetches a single entity by its provider-native external ID.
    async fn get_by_id(&self, external_id: &str) -> Result<Option<MetadataCandidate>>;

    /// Fetches a single entity by normalized ISBN-10/ISBN-13, if supported.
    async fn get_by_isbn(&self, _isbn: &str) -> Result<Option<MetadataCandidate>> {
        Ok(None)
    }

    /// Lightweight connectivity / API-key verification probe.
    async fn ping(&self) -> ProviderHealth;
}
