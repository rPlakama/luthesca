//! SSRF-guarded, cookie-free author-embedded image cache and HTML `src` rewriter.
//!
//! Fetches third-party images embedded in AO3 works one at a time, enforces
//! public-IP + port 80/443 + IP-pinning + max 3 manual redirects + magic-byte
//! sniffing (PNG/JPEG/GIF/WebP) + per-image/per-work byte caps, and rewrites
//! cached `<img src>` attributes to `/api/v1/ao3/images/<hash>`.

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use luthesca_metadata::images::{
    CappedBodyError, is_public_ip, read_capped_body, sniff_image_mime,
};
use parking_lot::Mutex;
use reqwest::Url;
use reqwest::header::{ACCEPT, LOCATION, REFERER};
use scraper::{Html, Selector};
use sqlx::SqlitePool;

use crate::consts;
use crate::crypto::sha256_hex;
use crate::error::{Ao3Error, Result};
use crate::time::now_secs;

const ACCEPT_VALUE: &str = "image/png,image/jpeg,image/gif,image/webp,image/*;q=0.8";

/// Maximum pinned `reqwest::Client` instances kept per fetcher; the cache is
/// cleared when full so a work linking many hosts cannot grow it unboundedly.
const MAX_POOLED_CLIENTS: usize = 32;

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

/// Rewrites `<img src="...">` attributes for cached hashes to `/api/v1/ao3/images/<hash>`.
///
/// A small HTML start-tag tokenizer handles attribute order, quoting styles and
/// entity-encoded URLs instead of raw `src="..."` string replacement, so only
/// real `<img>` `src` attributes are rewritten and the surrounding markup is
/// preserved byte-for-byte.
pub fn rewrite_image_srcs(html: &str, raw_to_hash: &HashMap<String, String>) -> String {
    if raw_to_hash.is_empty() {
        return html.to_string();
    }
    let bytes = html.as_bytes();
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    let mut pos = 0usize;
    while let Some(offset) = html[pos..].find('<') {
        let tag_start = pos + offset;
        let name_start = tag_start + 1;
        if !is_img_tag_start(bytes, name_start) {
            pos = name_start;
            continue;
        }
        let Some(tag_end) = find_tag_end(bytes, name_start + 3) else {
            break;
        };
        collect_img_src_edits(html, name_start + 3, tag_end, raw_to_hash, &mut edits);
        pos = tag_end + 1;
    }
    if edits.is_empty() {
        return html.to_string();
    }
    let mut out = String::with_capacity(html.len() + edits.len() * 24);
    let mut cursor = 0usize;
    for (start, end, replacement) in edits {
        out.push_str(&html[cursor..start]);
        out.push_str(&replacement);
        cursor = end;
    }
    out.push_str(&html[cursor..]);
    out
}

/// True when `bytes[name_start..]` begins an `<img` start tag.
fn is_img_tag_start(bytes: &[u8], name_start: usize) -> bool {
    let Some(rest) = bytes.get(name_start..name_start + 3) else {
        return false;
    };
    if !rest.eq_ignore_ascii_case(b"img") {
        return false;
    }
    matches!(
        bytes.get(name_start + 3),
        Some(b' ' | b'\t' | b'\n' | b'\r' | b'/' | b'>')
    )
}

/// Finds the closing `>` of a start tag, skipping quoted attribute values.
fn find_tag_end(bytes: &[u8], mut index: usize) -> Option<usize> {
    let mut quote: Option<u8> = None;
    while index < bytes.len() {
        let byte = bytes[index];
        match quote {
            Some(open) => {
                if byte == open {
                    quote = None;
                }
            }
            None => match byte {
                b'"' | b'\'' => quote = Some(byte),
                b'>' => return Some(index),
                _ => {}
            },
        }
        index += 1;
    }
    None
}

/// Parses `<img>` attributes in `html[mut index..tag_end]` and records edits
/// for every `src` attribute whose decoded value is in `raw_to_hash`.
fn collect_img_src_edits(
    html: &str,
    mut index: usize,
    tag_end: usize,
    raw_to_hash: &HashMap<String, String>,
    edits: &mut Vec<(usize, usize, String)>,
) {
    let bytes = html.as_bytes();
    while index < tag_end {
        while index < tag_end && matches!(bytes[index], b' ' | b'\t' | b'\n' | b'\r' | b'/') {
            index += 1;
        }
        if index >= tag_end {
            break;
        }
        let name_start = index;
        while index < tag_end
            && !matches!(
                bytes[index],
                b' ' | b'\t' | b'\n' | b'\r' | b'=' | b'/' | b'>'
            )
        {
            index += 1;
        }
        let name_end = index;
        if name_end == name_start {
            index += 1;
            continue;
        }
        let name = &html[name_start..name_end];
        while index < tag_end && matches!(bytes[index], b' ' | b'\t' | b'\n' | b'\r') {
            index += 1;
        }
        let mut value_span: Option<(usize, usize, usize, usize)> = None;
        if index < tag_end && bytes[index] == b'=' {
            index += 1;
            while index < tag_end && matches!(bytes[index], b' ' | b'\t' | b'\n' | b'\r') {
                index += 1;
            }
            if index < tag_end && matches!(bytes[index], b'"' | b'\'') {
                let quote = bytes[index];
                let quote_start = index;
                index += 1;
                let value_start = index;
                while index < tag_end && bytes[index] != quote {
                    index += 1;
                }
                let value_end = index;
                if index < tag_end {
                    index += 1;
                }
                value_span = Some((quote_start, index, value_start, value_end));
            } else {
                let value_start = index;
                while index < tag_end
                    && !matches!(bytes[index], b' ' | b'\t' | b'\n' | b'\r' | b'>')
                {
                    index += 1;
                }
                let value_end = index;
                value_span = Some((value_start, value_end, value_start, value_end));
            }
        }
        if !name.eq_ignore_ascii_case("src") {
            continue;
        }
        let Some((replace_start, replace_end, value_start, value_end)) = value_span else {
            continue;
        };
        let raw_value = &html[value_start..value_end];
        let decoded = decode_html_attribute(raw_value);
        if let Some(hash) = raw_to_hash
            .get(&decoded)
            .or_else(|| raw_to_hash.get(raw_value))
        {
            edits.push((
                replace_start,
                replace_end,
                format!("\"/api/v1/ao3/images/{hash}\""),
            ));
        }
    }
}

/// Decodes the character references that can appear in an HTML `src` value
/// (named, decimal and hex) so entity-encoded URLs match the DOM-extracted key.
fn decode_html_attribute(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_owned();
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(index) = rest.find('&') {
        out.push_str(&rest[..index]);
        let after = &rest[index + 1..];
        let Some(semi) = after.find(';') else {
            out.push('&');
            rest = after;
            continue;
        };
        let entity = &after[..semi];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                u32::from_str_radix(&entity[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
            }
            _ if entity.starts_with('#') => {
                entity[1..].parse::<u32>().ok().and_then(char::from_u32)
            }
            _ => None,
        };
        match decoded {
            Some(character) => {
                out.push(character);
                rest = &after[semi + 1..];
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Cookie-free, SSRF-guarded image fetcher.
#[derive(Debug, Clone)]
pub struct ImageFetcher {
    allow_local: bool,
    timeout: Duration,
    user_agent: String,
    /// Pinned clients keyed by `(host, validated socket address)`.
    clients: Arc<Mutex<HashMap<(String, SocketAddr), reqwest::Client>>>,
}

impl ImageFetcher {
    pub fn new(user_agent: &str) -> Self {
        Self {
            allow_local: false,
            timeout: consts::IMAGE_REQUEST_TIMEOUT,
            user_agent: user_agent.to_string(),
            clients: Arc::new(Mutex::new(HashMap::new())),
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
            let bytes = read_capped_body(response, consts::IMAGE_MAX_BYTES)
                .await
                .map_err(|error| match error {
                    CappedBodyError::TooLarge => {
                        Ao3Error::Validation("image exceeds size cap".into())
                    }
                    CappedBodyError::Empty => Ao3Error::Validation("empty image body".into()),
                    CappedBodyError::Transport(message) => {
                        Ao3Error::Http(format!("read image: {message}"))
                    }
                })?;
            let Some(mime) = sniff_image_mime(&bytes) else {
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
            let client = self.client_for(&host, *address)?;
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

    /// Returns a pooled client pinned to `address` for `host`, building it once.
    fn client_for(&self, host: &str, address: SocketAddr) -> Result<reqwest::Client> {
        let key = (host.to_owned(), address);
        if let Some(client) = self.clients.lock().get(&key) {
            return Ok(client.clone());
        }
        let mut builder = reqwest::Client::builder()
            .connect_timeout(consts::CONNECT_TIMEOUT)
            .timeout(self.timeout)
            .redirect(reqwest::redirect::Policy::none());
        if host.parse::<IpAddr>().is_err() {
            builder = builder.resolve(host, address);
        }
        let client = builder
            .build()
            .map_err(|e| Ao3Error::Http(format!("build image client: {e}")))?;
        let mut clients = self.clients.lock();
        if clients.len() >= MAX_POOLED_CLIENTS {
            clients.clear();
        }
        clients.insert(key, client.clone());
        Ok(client)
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

    #[test]
    fn rewrites_only_img_src_attributes_and_preserves_markup() {
        let mut map = HashMap::new();
        map.insert(
            "https://cdn.example.org/pic.png?a=1&b=2".into(),
            "hash-1".into(),
        );
        map.insert("https://cdn.example.org/two.jpg".into(), "hash-2".into());

        // Attribute order, single quotes, uppercase tag/attr, entity-encoded URL.
        let html = concat!(
            r#"<p>Keep src="https://cdn.example.org/two.jpg" in prose.</p>"#,
            r#"<IMG alt="a > b" SRC='https://cdn.example.org/pic.png?a=1&amp;b=2'>"#,
            r#"<img data-src="https://cdn.example.org/two.jpg" src=https://cdn.example.org/two.jpg />"#,
            r#"<div src="https://cdn.example.org/two.jpg">not an img</div>"#,
        );
        let rewritten = rewrite_image_srcs(html, &map);
        assert_eq!(
            rewritten,
            concat!(
                r#"<p>Keep src="https://cdn.example.org/two.jpg" in prose.</p>"#,
                r#"<IMG alt="a > b" SRC="/api/v1/ao3/images/hash-1">"#,
                r#"<img data-src="https://cdn.example.org/two.jpg" src="/api/v1/ao3/images/hash-2" />"#,
                r#"<div src="https://cdn.example.org/two.jpg">not an img</div>"#,
            )
        );
    }

    #[test]
    fn rewrite_leaves_unknown_sources_and_empty_maps_untouched() {
        let html = r#"<p><img src="https://other.example/x.png" alt="x"></p>"#;
        assert_eq!(rewrite_image_srcs(html, &HashMap::new()), html);
        let mut map = HashMap::new();
        map.insert("https://cdn.example.org/known.png".into(), "h".into());
        assert_eq!(rewrite_image_srcs(html, &map), html);
    }
}
