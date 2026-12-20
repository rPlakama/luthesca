//! SSRF-guarded, cookie-free author-embedded image cache and HTML `src` rewriter.
//!
//! Fetches third-party images embedded in AO3 works one at a time, enforces
//! public-IP + port 80/443 + IP-pinning + max 3 manual redirects + magic-byte
//! sniffing (PNG/JPEG/GIF/WebP) + per-image/per-work byte caps, and rewrites
//! cached `<img src>` attributes to `/api/v1/ao3/images/<hash>`.

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use reqwest::Url;
use reqwest::header::{ACCEPT, LOCATION, REFERER};
use scraper::{Html, Selector};
use sqlx::SqlitePool;

use crate::consts;
use crate::crypto::sha256_hex;
use crate::error::{Ao3Error, Result};
use crate::time::now_secs;

const ACCEPT_VALUE: &str = "image/png,image/jpeg,image/gif,image/webp,image/*;q=0.8";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageSource {
    pub raw: String,
    pub resolved: String,
    pub hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedImage {
    pub hash: String,
    pub mime: String,
    pub bytes: Vec<u8>,
}

/// Extracts usable `http(s)` `<img src>` references from an HTML fragment.
pub fn image_sources(html: &str, base_url: &str) -> Vec<ImageSource> {
    let Ok(selector) = Selector::parse("img") else {
        return Vec::new();
    };
    let Ok(base) = Url::parse(base_url) else {
        return Vec::new();
    };
    let document = Html::parse_fragment(html);
    let mut sources = Vec::new();
    let mut seen_raw = HashSet::new();
    for element in document.select(&selector) {
        let Some(raw) = element.value().attr("src").map(str::trim) else {
            continue;
        };
        if raw.is_empty()
            || raw.len() > consts::IMAGE_MAX_URL_CHARS
            || raw.starts_with("data:")
            || raw.starts_with("javascript:")
            || raw.starts_with("/api/v1/ao3/images/")
        {
            continue;
        }
        let Ok(mut url) = Url::parse(raw).or_else(|_| base.join(raw)) else {
            continue;
        };
        if !is_http_url(&url) {
            continue;
        }
        url.set_fragment(None);
        let resolved = url.to_string();
        if seen_raw.insert(raw.to_string()) {
            let hash = sha256_hex(resolved.as_bytes());
            sources.push(ImageSource {
                raw: raw.to_string(),
                resolved,
                hash,
            });
        }
    }
    sources
}

/// Rewrites `<img src="...">` occurrences for cached hashes to `/api/v1/ao3/images/<hash>`.
pub fn rewrite_image_srcs(html: &str, raw_to_hash: &HashMap<String, String>) -> String {
    if raw_to_hash.is_empty() {
        return html.to_string();
    }
    let mut out = html.to_string();
    for (raw, hash) in raw_to_hash {
        let replacement = format!("/api/v1/ao3/images/{hash}");
        out = out.replace(&format!("src=\"{raw}\""), &format!("src=\"{replacement}\""));
        out = out.replace(&format!("src='{raw}'"), &format!("src='{replacement}'"));
    }
    out
}

/// Cookie-free, SSRF-guarded image fetcher.
#[derive(Debug, Clone)]
pub struct ImageFetcher {
    allow_local: bool,
    timeout: Duration,
    user_agent: String,
}

impl ImageFetcher {
    pub fn new(user_agent: &str) -> Self {
        Self {
            allow_local: false,
            timeout: consts::IMAGE_REQUEST_TIMEOUT,
            user_agent: user_agent.to_string(),
        }
    }

    /// Fetches and validates one image URL without sending any AO3 cookies.
    pub async fn fetch(&self, url: &str, referer: &str) -> Result<CachedImage> {
        let mut current =
            Url::parse(url).map_err(|_| Ao3Error::Validation("invalid image URL".into()))?;
        if !is_http_url(&current) {
            return Err(Ao3Error::Validation("invalid image URL scheme".into()));
        }
        let canonical = {
            let mut u = current.clone();
            u.set_fragment(None);
            u.to_string()
        };
        let hash = sha256_hex(canonical.as_bytes());

        for _ in 0..=consts::IMAGE_REDIRECT_LIMIT {
            if !is_http_url(&current) {
                return Err(Ao3Error::Validation("invalid redirect image URL".into()));
            }
            let addresses = self.resolve(&current).await?;
            let response = self.get(&current, &addresses, referer).await?;
            let status = response.status().as_u16();
            if (300..400).contains(&status) {
                let Some(loc) = response
                    .headers()
                    .get(LOCATION)
                    .and_then(|v| v.to_str().ok())
                else {
                    return Err(Ao3Error::Http(format!("image host answered HTTP {status}")));
                };
                current = current
                    .join(loc)
                    .map_err(|_| Ao3Error::Validation("invalid redirect target".into()))?;
                continue;
            }
            if status != 200 {
                return Err(Ao3Error::Http(format!("image host answered HTTP {status}")));
            }
            let bytes = read_capped(response).await?;
            let Some(mime) = sniff_image(&bytes) else {
                return Err(Ao3Error::Validation(
                    "response is not a PNG/JPEG/GIF/WebP image".into(),
                ));
            };
            return Ok(CachedImage {
                hash,
                mime: mime.to_string(),
                bytes,
            });
        }
        Err(Ao3Error::Http("image fetch exceeded redirect limit".into()))
    }

    /// Sequentially caches up to `IMAGE_MAX_PER_WORK` images (capped at
    /// `IMAGE_MAX_TOTAL_BYTES_PER_WORK`) into `ao3_images` and returns a
    /// `raw_src -> hash` map for HTML rewriting.
    pub async fn cache_html_images(
        &self,
        pool: &SqlitePool,
        html: &str,
        base_url: &str,
        referer: &str,
    ) -> HashMap<String, String> {
        let sources = image_sources(html, base_url);
        let mut map = HashMap::new();
        let mut total_bytes = 0usize;
        let mut fetched_count = 0usize;

        for source in sources {
            if fetched_count >= consts::IMAGE_MAX_PER_WORK
                || total_bytes >= consts::IMAGE_MAX_TOTAL_BYTES_PER_WORK
            {
                break;
            }
            if let Ok(Some(_)) = load_cached_image(pool, &source.hash).await {
                map.insert(source.raw, source.hash);
                continue;
            }
            if let Ok(img) = self.fetch(&source.resolved, referer).await {
                if total_bytes + img.bytes.len() > consts::IMAGE_MAX_TOTAL_BYTES_PER_WORK {
                    break;
                }
                total_bytes += img.bytes.len();
                fetched_count += 1;
                if save_cached_image(pool, &source.resolved, &img)
                    .await
                    .is_ok()
                {
                    map.insert(source.raw, source.hash);
                }
            }
        }
        map
    }

    async fn resolve(&self, url: &Url) -> Result<Vec<SocketAddr>> {
        let host = url
            .host_str()
            .ok_or_else(|| Ao3Error::Validation("image URL missing host".into()))?;
        let port = url
            .port_or_known_default()
            .ok_or_else(|| Ao3Error::Validation("image URL missing port".into()))?;
        if !self.allow_local && !matches!(port, 80 | 443) {
            return Err(Ao3Error::SsrfBlocked(format!(
                "image port {port} is not 80 or 443"
            )));
        }
        let addresses: Vec<SocketAddr> = if let Ok(ip) = host.parse::<IpAddr>() {
            vec![SocketAddr::new(ip, port)]
        } else {
            tokio::net::lookup_host((host, port))
                .await
                .map_err(|e| Ao3Error::Http(format!("resolve {host}: {e}")))?
                .collect()
        };
        if addresses.is_empty() {
            return Err(Ao3Error::Http("image host resolved to no addresses".into()));
        }
        if !self.allow_local && addresses.iter().any(|addr| !is_public_ip(addr.ip())) {
            return Err(Ao3Error::SsrfBlocked(format!(
                "image host {host} resolved to a non-public address"
            )));
        }
        Ok(addresses)
    }

    async fn get(
        &self,
        url: &Url,
        addresses: &[SocketAddr],
        referer: &str,
    ) -> Result<reqwest::Response> {
        let host = url
            .host_str()
            .ok_or_else(|| Ao3Error::Validation("image URL missing host".into()))?
            .to_string();
        let mut last_error = None;
        for address in addresses {
            let mut builder = reqwest::Client::builder()
                .connect_timeout(consts::CONNECT_TIMEOUT)
                .timeout(self.timeout)
                .redirect(reqwest::redirect::Policy::none());
            if host.parse::<IpAddr>().is_err() {
                builder = builder.resolve(&host, *address);
            }
            let client = builder
                .build()
                .map_err(|e| Ao3Error::Http(format!("build image client: {e}")))?;
            let req = client
                .get(url.clone())
                .header(ACCEPT, ACCEPT_VALUE)
                .header(REFERER, referer)
                .header(reqwest::header::USER_AGENT, self.user_agent.as_str());
            match req.send().await {
                Ok(resp) => return Ok(resp),
                Err(err) => last_error = Some(err.to_string()),
            }
        }
        Err(Ao3Error::Http(
            last_error.unwrap_or_else(|| "no usable image address".into()),
        ))
    }
}

pub async fn save_cached_image(
    pool: &SqlitePool,
    source_url: &str,
    image: &CachedImage,
) -> Result<()> {
    sqlx::query(
        "INSERT OR REPLACE INTO ao3_images (hash, source_url, mime, bytes, fetched_at) \
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(&image.hash)
    .bind(source_url)
    .bind(&image.mime)
    .bind(&image.bytes)
    .bind(now_secs())
    .execute(pool)
    .await
    .map_err(|e| Ao3Error::Db(format!("save ao3_images: {e}")))?;
    Ok(())
}

pub async fn load_cached_image(pool: &SqlitePool, hash: &str) -> Result<Option<CachedImage>> {
    let row: Option<(String, Vec<u8>)> =
        sqlx::query_as("SELECT mime, bytes FROM ao3_images WHERE hash = ?")
            .bind(hash)
            .fetch_optional(pool)
            .await
            .map_err(|e| Ao3Error::Db(format!("load ao3_images: {e}")))?;
    Ok(row.map(|(mime, bytes)| CachedImage {
        hash: hash.to_string(),
        mime,
        bytes,
    }))
}

async fn read_capped(mut response: reqwest::Response) -> Result<Vec<u8>> {
    if let Some(len) = response.content_length()
        && len > consts::IMAGE_MAX_BYTES as u64
    {
        return Err(Ao3Error::Validation("image exceeds size cap".into()));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| Ao3Error::Http(format!("read image: {e}")))?
    {
        if bytes.len() + chunk.len() > consts::IMAGE_MAX_BYTES {
            return Err(Ao3Error::Validation("image exceeds size cap".into()));
        }
        bytes.extend_from_slice(&chunk);
    }
    if bytes.is_empty() {
        return Err(Ao3Error::Validation("empty image body".into()));
    }
    Ok(bytes)
}

pub fn sniff_image(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png");
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    None
}

/// Public (globally routable) address check used by the SSRF guard.
pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_public_ipv4(ip),
        IpAddr::V6(ip) => is_public_ipv6(ip),
    }
}

fn is_public_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(mapped) = ip.to_ipv4_mapped() {
        return is_public_ipv4(mapped);
    }
    if ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || ip.is_unique_local()
        || ip.is_unicast_link_local()
    {
        return false;
    }
    let segments = ip.segments();
    if segments[..6].iter().all(|s| *s == 0) || (segments[0] == 0x64 && segments[1] == 0xff9b) {
        return false;
    }
    if segments[0] == 0x2001 && (segments[1] == 0x0db8 || segments[1] == 0x0000) {
        return false;
    }
    if segments[0] & 0xffc0 == 0xfec0 {
        return false;
    }
    if segments[0] == 0x2002 {
        let embedded = Ipv4Addr::new(
            (segments[1] >> 8) as u8,
            segments[1] as u8,
            (segments[2] >> 8) as u8,
            segments[2] as u8,
        );
        return is_public_ipv4(embedded);
    }
    true
}

fn is_public_ipv4(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    if ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_unspecified()
        || ip.is_multicast()
        || ip.is_documentation()
    {
        return false;
    }
    !(octets[0] == 0
        || (octets[0] == 100 && (64..=127).contains(&octets[1]))
        || (octets[0] == 192 && octets[1] == 0 && octets[2] == 0)
        || (octets[0] == 198 && (octets[1] == 18 || octets[1] == 19))
        || octets[0] >= 240)
}

fn is_http_url(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssrf_ip_guard_blocks_private_and_reserved() {
        for blocked in [
            "127.0.0.1",
            "10.0.0.1",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "::1",
            "fc00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
            "64:ff9b::7f00:1",
        ] {
            assert!(!is_public_ip(blocked.parse().unwrap()), "{blocked}");
        }
        assert!(is_public_ip("8.8.8.8".parse().unwrap()));
        assert!(is_public_ip("2606:4700:4700::1111".parse().unwrap()));
    }

    #[tokio::test]
    async fn fetcher_blocks_loopback_and_non_standard_ports() {
        let fetcher = ImageFetcher::new("test");
        for url in [
            "http://127.0.0.1/a.png",
            "http://10.0.0.1/a.png",
            "http://example.org:8080/a.png",
        ] {
            let err = fetcher
                .fetch(url, "https://archiveofourown.org/")
                .await
                .unwrap_err();
            assert!(matches!(err, Ao3Error::SsrfBlocked(_)), "{url}: {err:?}");
        }
    }

    #[test]
    fn rewrites_cached_image_srcs() {
        let mut map = HashMap::new();
        map.insert("https://cdn.example.org/pic.png".into(), "abc123".into());
        let rewritten = rewrite_image_srcs(
            r#"<p><img src="https://cdn.example.org/pic.png" alt="x"></p>"#,
            &map,
        );
        assert_eq!(
            rewritten,
            r#"<p><img src="/api/v1/ao3/images/abc123" alt="x"></p>"#
        );
    }
}
