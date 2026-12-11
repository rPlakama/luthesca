//! Runtime configuration for the AO3 integration.

use std::net::IpAddr;
use std::time::Duration;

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
        self.base_url.trim().trim_end_matches('/').to_string()
    }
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
}
