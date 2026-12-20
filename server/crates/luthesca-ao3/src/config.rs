//! Runtime configuration for the AO3 integration.

use std::net::IpAddr;
use std::time::Duration;

use reqwest::Url;
use serde::{Deserialize, Serialize};

use crate::consts;
use crate::error::{Ao3Error, Result};

/// Admin-provided default translation engine that users may opt into.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminTranslationDefault {
    pub engine_kind: String,
    pub endpoint_url: String,
    pub model: String,
    /// Encrypted or resolved server-side; never exposed in status responses.
    #[serde(default, skip_serializing)]
    pub api_key: Option<String>,
}

fn default_flaresolverr_mode() -> String {
    "off".to_string()
}

fn default_flaresolverr_url() -> String {
    consts::FLARESOLVERR_DEFAULT_URL.to_string()
}

/// Runtime configuration for `Ao3Service`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ao3Config {
    pub enabled: bool,
    pub writes_enabled: bool,
    pub base_url: String,
    #[serde(default)]
    pub search_base_url: Option<String>,
    #[serde(default)]
    pub work_base_url: Option<String>,
    pub min_spacing_ms: u64,
    pub image_cache_enabled: bool,
    pub user_agent: String,
    pub translation_enabled: bool,
    pub translation_allow_remote: bool,
    pub default_translation: Option<AdminTranslationDefault>,
    #[serde(default = "default_flaresolverr_mode")]
    pub flaresolverr_mode: String,
    #[serde(default = "default_flaresolverr_url")]
    pub flaresolverr_url: String,
    #[serde(default)]
    pub flaresolverr_allow_remote: bool,
}

impl Default for Ao3Config {
    fn default() -> Self {
        Self {
            enabled: true,
            writes_enabled: false,
            base_url: consts::BASE_URL.to_string(),
            search_base_url: None,
            work_base_url: None,
            min_spacing_ms: consts::DEFAULT_MIN_SPACING_MS,
            image_cache_enabled: true,
            user_agent: consts::USER_AGENT.to_string(),
            translation_enabled: true,
            translation_allow_remote: false,
            default_translation: None,
            flaresolverr_mode: default_flaresolverr_mode(),
            flaresolverr_url: default_flaresolverr_url(),
            flaresolverr_allow_remote: false,
        }
    }
}

impl Ao3Config {
    pub fn min_spacing(&self) -> Duration {
        Duration::from_millis(self.min_spacing_ms)
    }

    pub fn normalized_base_url(&self) -> String {
        normalize_base_url(&self.base_url)
            .unwrap_or_else(|_| self.base_url.trim().trim_end_matches('/').to_string())
    }

    /// Effective mirror origin for Search / Browse / Autocomplete requests.
    ///
    /// When `search_base_url` is unset and `base_url` points to an official AO3
    /// host, defaults to [`consts::DEFAULT_SEARCH_BASE_URL`] (or [`consts::BASE_URL`]
    /// if `base_url` already uses that host). Non-official / local test origins stay
    /// unified on `base_url` unless explicitly overridden.
    pub fn normalized_search_base_url(&self) -> String {
        if let Some(raw) = self.search_base_url.as_deref().map(str::trim)
            && !raw.is_empty()
            && let Ok(norm) = normalize_base_url(raw)
        {
            return norm;
        }
        let primary = self.normalized_base_url();
        if !is_official_ao3_origin(&primary) {
            return primary;
        }
        if primary.eq_ignore_ascii_case(consts::DEFAULT_SEARCH_BASE_URL) {
            consts::BASE_URL.to_string()
        } else {
            consts::DEFAULT_SEARCH_BASE_URL.to_string()
        }
    }

    /// Effective mirror origin for Work / Fanfic load & comments requests.
    pub fn normalized_work_base_url(&self) -> String {
        if let Some(raw) = self.work_base_url.as_deref().map(str::trim)
            && !raw.is_empty()
            && let Ok(norm) = normalize_base_url(raw)
        {
            return norm;
        }
        let primary = self.normalized_base_url();
        if !is_official_ao3_origin(&primary) {
            return primary;
        }
        if primary.eq_ignore_ascii_case(consts::DEFAULT_WORK_BASE_URL) {
            consts::BASE_URL.to_string()
        } else {
            consts::DEFAULT_WORK_BASE_URL.to_string()
        }
    }
}

/// Returns `true` when `origin` parses as an HTTP(S) URL whose host is an
/// official AO3 primary or mirror hostname.
pub fn is_official_ao3_origin(origin: &str) -> bool {
    Url::parse(origin)
        .ok()
        .and_then(|u| u.host_str().map(consts::is_official_ao3_host))
        .unwrap_or(false)
}

/// Validates and normalizes an optional mirror override URL.
/// Empty or whitespace-only strings return `Ok(None)` (reverting to default).
pub fn normalize_optional_mirror_url(raw: Option<&str>) -> Result<Option<String>> {
    match raw.map(str::trim) {
        None | Some("") => Ok(None),
        Some(v) => normalize_base_url(v).map(Some),
    }
}

/// Validates and normalizes an AO3 `base_url` to an origin-only `scheme://host[:port]`
/// string (stripping any path, query, fragment, trailing slash, and default port).
///
/// Empty input defaults to [`consts::BASE_URL`].
pub fn normalize_base_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(consts::BASE_URL.to_string());
    }
    if trimmed.chars().any(char::is_control) {
        return Err(Ao3Error::Config(
            "base_url must not contain control characters".into(),
        ));
    }
    let url = Url::parse(trimmed)
        .map_err(|_| Ao3Error::Config("base_url must be a valid http:// or https:// URL".into()))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(Ao3Error::Config(
            "base_url must start with http:// or https://".into(),
        ));
    }
    if url.host_str().is_none_or(str::is_empty) {
        return Err(Ao3Error::Config("base_url must include a host".into()));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(Ao3Error::Config(
            "base_url must not include credentials".into(),
        ));
    }
    Ok(url.origin().ascii_serialization())
}

/// True when `host` refers to the local loopback interface.
pub fn is_loopback_host(host: &str) -> bool {
    let trimmed = host.trim().trim_matches(['[', ']']);
    if trimmed.eq_ignore_ascii_case("localhost") {
        return true;
    }
    trimmed.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Splits an authority `host[:port]` (including bracketed IPv6 `[::1]:8080`).
pub fn split_host_port<'a>(label: &str, authority: &'a str) -> Result<(&'a str, Option<u16>)> {
    if let Some(rest) = authority.strip_prefix('[') {
        let Some((host, tail)) = rest.split_once(']') else {
            return Err(Ao3Error::Config(format!(
                "{label} has unclosed IPv6 bracket: {authority:?}"
            )));
        };
        if tail.is_empty() {
            return Ok((host, None));
        }
        let Some(port_str) = tail.strip_prefix(':') else {
            return Err(Ao3Error::Config(format!(
                "{label} has invalid authority: {authority:?}"
            )));
        };
        let port = port_str
            .parse::<u16>()
            .map_err(|_| Ao3Error::Config(format!("{label} has invalid port: {port_str:?}")))?;
        return Ok((host, Some(port)));
    }
    if let Some((host, port_str)) = authority.rsplit_once(':') {
        let port = port_str
            .parse::<u16>()
            .map_err(|_| Ao3Error::Config(format!("{label} has invalid port: {port_str:?}")))?;
        return Ok((host, Some(port)));
    }
    Ok((authority, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_host_detection() {
        assert!(is_loopback_host("localhost"));
        assert!(is_loopback_host("LOCALHOST"));
        assert!(is_loopback_host("127.0.0.1"));
        assert!(is_loopback_host("127.0.0.42"));
        assert!(is_loopback_host("::1"));
        assert!(is_loopback_host("[::1]"));
        assert!(!is_loopback_host("10.0.0.1"));
        assert!(!is_loopback_host("example.org"));
    }

    #[test]
    fn split_host_port_handles_v4_v6_and_names() {
        assert_eq!(
            split_host_port("ep", "127.0.0.1:8080").unwrap(),
            ("127.0.0.1", Some(8080))
        );
        assert_eq!(
            split_host_port("ep", "[::1]:11434").unwrap(),
            ("::1", Some(11434))
        );
        assert_eq!(
            split_host_port("ep", "api.example.com").unwrap(),
            ("api.example.com", None)
        );
        assert!(split_host_port("ep", "host:notaport").is_err());
    }

    #[test]
    fn normalize_base_url_strips_paths_and_rejects_invalid_origins() {
        assert_eq!(normalize_base_url("").unwrap(), consts::BASE_URL);
        assert_eq!(normalize_base_url("   ").unwrap(), consts::BASE_URL);
        assert_eq!(
            normalize_base_url("https://archiveofourown.org/users/login?foo=1#bar").unwrap(),
            "https://archiveofourown.org"
        );
        assert_eq!(
            normalize_base_url("HTTPS://ArchiveOfOurOwn.GAY:443/works/123").unwrap(),
            "https://archiveofourown.gay"
        );
        assert_eq!(
            normalize_base_url("http://127.0.0.1:8080/users/login").unwrap(),
            "http://127.0.0.1:8080"
        );
        assert_eq!(
            normalize_base_url("http://[::1]:8080/").unwrap(),
            "http://[::1]:8080"
        );
        assert_eq!(
            normalize_base_url("http://example.org:80/path").unwrap(),
            "http://example.org"
        );
        assert!(normalize_base_url("archiveofourown.org").is_err());
        assert!(normalize_base_url("ftp://archiveofourown.org").is_err());
        assert!(normalize_base_url("https://user:pass@archiveofourown.org").is_err());
        assert!(normalize_base_url("https://archive\nofourown.org").is_err());
        assert!(normalize_base_url("https://").is_err());
    }
}
