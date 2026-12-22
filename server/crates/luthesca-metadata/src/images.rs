//! SSRF-guarded cover image downloader for metadata providers.
//!
//! Only HTTPS URLs on an explicit per-provider CDN host allowlist are permitted.
//! Every redirect hop is re-validated against that allowlist, DNS answers are
//! checked against the public-IP guard and pinned to the resolved socket address,
//! redirects are never followed automatically (`Policy::none()`), and bodies are
//! streamed through a hard 10 MiB cap before magic-byte sniffing so Luthesca's
//! local `CoverStore` + Material 3 palette pipeline receives verified image
//! bytes.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use reqwest::Url;
use reqwest::header::LOCATION;

use crate::error::{MetadataError, Result};
use crate::types::ProviderId;

/// Maximum cover image payload accepted from an external provider (10 MiB).
pub const MAX_COVER_BYTES: usize = 10 * 1024 * 1024;

/// Maximum redirect hops followed manually for one cover download.
const MAX_COVER_REDIRECTS: usize = 3;

/// Connect timeout for pinned cover connections.
const COVER_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Whole-request timeout for one cover hop.
const COVER_REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

/// Allowed CDN host suffixes for cover downloads (HTTPS only).
///
/// Only exact provider-controlled CDN hosts are listed: broad parent domains
/// such as `hardcover.app` are deliberately absent so a sibling subdomain can
/// never become an SSRF pivot.
const ALLOWED_IMAGE_HOSTS: &[(&str, ProviderId)] = &[
    ("s4.anilist.co", ProviderId::Anilist),
    ("uploads.mangadex.org", ProviderId::Mangadex),
    ("cdn.mangaupdates.com", ProviderId::Mangaupdates),
    ("images.ranobedb.org", ProviderId::Ranobedb),
    ("covers.openlibrary.org", ProviderId::Openlibrary),
    ("assets.hardcover.app", ProviderId::Hardcover),
];

/// Downloaded cover bytes ready for Luthesca's `CoverStore`.
#[derive(Debug, Clone)]
pub struct FetchedCover {
    pub bytes: Vec<u8>,
    pub mime: String,
}

/// Failure modes of the streaming body reader shared with AO3 image caching.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CappedBodyError {
    /// The declared `Content-Length` or the streamed body exceeded the cap.
    TooLarge,
    /// The body ended without any bytes.
    Empty,
    /// The underlying HTTP body read failed.
    Transport(String),
}

/// Streams a response body into memory, aborting as soon as `max_bytes` is
/// exceeded.
///
/// The cap is enforced on every chunk, so a chunked response without a
/// `Content-Length` header can never buffer more than `max_bytes + one chunk`
/// before being dropped.
///
/// # Errors
///
/// Returns [`CappedBodyError`] when the body is oversized, empty, or fails to
/// read.
pub async fn read_capped_body(
    mut response: reqwest::Response,
    max_bytes: usize,
) -> std::result::Result<Vec<u8>, CappedBodyError> {
    if let Some(len) = response.content_length()
        && len > max_bytes as u64
    {
        return Err(CappedBodyError::TooLarge);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| CappedBodyError::Transport(error.to_string()))?
    {
        if bytes.len().saturating_add(chunk.len()) > max_bytes {
            return Err(CappedBodyError::TooLarge);
        }
        bytes.extend_from_slice(&chunk);
    }
    if bytes.is_empty() {
        return Err(CappedBodyError::Empty);
    }
    Ok(bytes)
}

/// Validates that `raw_url` is an HTTPS URL on an allowlisted provider CDN host.
///
/// # Errors
///
/// Returns [`MetadataError::SsrfBlocked`] if the scheme, host, or port is disallowed.
pub fn validate_cover_url(raw_url: &str, expected_provider: Option<ProviderId>) -> Result<String> {
    validate_cover_url_with(raw_url, expected_provider, false)
}

fn validate_cover_url_with(
    raw_url: &str,
    expected_provider: Option<ProviderId>,
    allow_loopback: bool,
) -> Result<String> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() || trimmed.len() > 2048 {
        return Err(MetadataError::SsrfBlocked("cover URL is empty or too long"));
    }
    let (after_scheme, https) = if let Some(rest) = trimmed.strip_prefix("https://") {
        (rest, true)
    } else if allow_loopback && let Some(rest) = trimmed.strip_prefix("http://") {
        (rest, false)
    } else {
        return Err(MetadataError::SsrfBlocked("cover URL must use https://"));
    };
    if after_scheme.contains('@') {
        return Err(MetadataError::SsrfBlocked("userinfo in URL is forbidden"));
    }
    let authority_end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    let authority = &after_scheme[..authority_end];
    if authority.is_empty() {
        return Err(MetadataError::SsrfBlocked(
            "custom ports or empty hosts are forbidden",
        ));
    }
    let (host_part, port_part) = match authority.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    if let Some(port) = port_part {
        let loopback_http = allow_loopback && !https;
        if !loopback_http || port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
            return Err(MetadataError::SsrfBlocked(
                "custom ports or empty hosts are forbidden",
            ));
        }
    }
    let host = host_part.to_ascii_lowercase();
    if host.is_empty() {
        return Err(MetadataError::SsrfBlocked(
            "custom ports or empty hosts are forbidden",
        ));
    }
    // Test-only escape hatch for a local mock server; redirect targets are
    // always validated with `allow_loopback = false`.
    if allow_loopback && !https && (host == "localhost" || host.parse::<IpAddr>().is_ok()) {
        return Ok(trimmed.to_owned());
    }
    if host == "localhost" || host.parse::<IpAddr>().is_ok() {
        return Err(MetadataError::SsrfBlocked(
            "literal IPs and localhost are forbidden",
        ));
    }

    let matched = ALLOWED_IMAGE_HOSTS
        .iter()
        .find(|(allowed, _)| host == *allowed || host.ends_with(&format!(".{allowed}")));
    let Some((_, owner)) = matched else {
        return Err(MetadataError::SsrfBlocked(
            "cover host is not on the metadata provider allowlist",
        ));
    };
    if let Some(expected) = expected_provider
        && *owner != expected
    {
        return Err(MetadataError::SsrfBlocked(
            "cover host does not belong to the requested provider",
        ));
    }
    Ok(trimmed.to_owned())
}

/// Downloads a cover image from an allowlisted provider CDN URL.
///
/// Redirects are followed manually (at most [`MAX_COVER_REDIRECTS`] hops) and
/// each target is re-validated with [`validate_cover_url`] before any socket is
/// opened. Each hop resolves the host, rejects non-public addresses, and pins
/// the connection to the validated IP.
///
/// # Errors
///
/// Returns [`MetadataError::SsrfBlocked`] for any disallowed URL/redirect,
/// [`MetadataError::InvalidImage`] for oversized/empty/non-image bodies, and
/// the usual HTTP/not-found errors for upstream failures.
pub async fn fetch_cover_image(
    user_agent: &str,
    raw_url: &str,
    expected_provider: Option<ProviderId>,
) -> Result<FetchedCover> {
    fetch_cover_image_with(
        user_agent,
        raw_url,
        expected_provider,
        FetchOptions::default(),
    )
    .await
}

/// Internal fetch knobs; production always uses [`FetchOptions::default`].
#[derive(Debug, Clone, Copy)]
struct FetchOptions {
    max_bytes: usize,
    /// Test-only: allows a loopback HTTP endpoint for the initial hop.
    allow_loopback: bool,
}

impl Default for FetchOptions {
    fn default() -> Self {
        Self {
            max_bytes: MAX_COVER_BYTES,
            allow_loopback: false,
        }
    }
}

async fn fetch_cover_image_with(
    user_agent: &str,
    raw_url: &str,
    expected_provider: Option<ProviderId>,
    options: FetchOptions,
) -> Result<FetchedCover> {
    let provider = expected_provider.map_or("image", ProviderId::as_str);
    let mut current = validate_cover_url_with(raw_url, expected_provider, options.allow_loopback)?;
    for hop in 0..=MAX_COVER_REDIRECTS {
        let url = Url::parse(&current)
            .map_err(|_| MetadataError::SsrfBlocked("cover URL is not a valid absolute URL"))?;
        let addresses =
            resolve_cover_addresses(&url, expected_provider, options.allow_loopback).await?;
        let response = get_pinned(&url, &addresses, user_agent, provider).await?;
        let status = response.status().as_u16();
        if (300..400).contains(&status) {
            if hop == MAX_COVER_REDIRECTS {
                return Err(MetadataError::SsrfBlocked(
                    "cover redirect chain exceeded the hop limit",
                ));
            }
            let Some(location) = response
                .headers()
                .get(LOCATION)
                .and_then(|value| value.to_str().ok())
            else {
                return Err(MetadataError::HttpStatus { provider, status });
            };
            current = redirect_target(&url, location, expected_provider)?;
            continue;
        }
        if status == 404 {
            return Err(MetadataError::NotFound { provider });
        }
        if !(200..300).contains(&status) {
            return Err(MetadataError::HttpStatus { provider, status });
        }
        let bytes = read_capped_body(response, options.max_bytes)
            .await
            .map_err(|error| match error {
                CappedBodyError::TooLarge => {
                    MetadataError::InvalidImage("cover exceeds 10 MiB limit")
                }
                CappedBodyError::Empty => MetadataError::InvalidImage("cover response was empty"),
                CappedBodyError::Transport(message) => MetadataError::Http { provider, message },
            })?;
        let mime = sniff_image_mime(&bytes)
            .ok_or(MetadataError::InvalidImage(
                "unsupported or invalid image magic bytes",
            ))?
            .to_owned();
        return Ok(FetchedCover { bytes, mime });
    }
    Err(MetadataError::SsrfBlocked(
        "cover redirect chain exceeded the hop limit",
    ))
}

/// Resolves and validates the next redirect target against the strict
/// HTTPS-only allowlist (never the test loopback escape hatch).
fn redirect_target(
    current: &Url,
    location: &str,
    expected_provider: Option<ProviderId>,
) -> Result<String> {
    let location = location.trim();
    if location.is_empty() || location.len() > 2048 {
        return Err(MetadataError::SsrfBlocked(
            "cover redirect target is invalid",
        ));
    }
    let joined = current
        .join(location)
        .map_err(|_| MetadataError::SsrfBlocked("cover redirect target is invalid"))?;
    validate_cover_url(joined.as_str(), expected_provider)
        .map_err(|_| MetadataError::SsrfBlocked("cover redirect target is not allowed"))
}

/// Resolves `url`'s host and rejects any non-public address before connecting.
async fn resolve_cover_addresses(
    url: &Url,
    expected_provider: Option<ProviderId>,
    allow_loopback: bool,
) -> Result<Vec<SocketAddr>> {
    let provider = expected_provider.map_or("image", ProviderId::as_str);
    let host = url
        .host_str()
        .ok_or(MetadataError::SsrfBlocked("cover URL missing host"))?;
    let port = url
        .port_or_known_default()
        .ok_or(MetadataError::SsrfBlocked("cover URL missing port"))?;
    if !allow_loopback && port != 443 {
        return Err(MetadataError::SsrfBlocked("cover port must be 443"));
    }
    let addresses: Vec<SocketAddr> = if let Ok(ip) = host.parse::<IpAddr>() {
        vec![SocketAddr::new(ip, port)]
    } else {
        tokio::net::lookup_host((host, port))
            .await
            .map_err(|error| MetadataError::Http {
                provider,
                message: format!("resolve {host}: {error}"),
            })?
            .collect()
    };
    if addresses.is_empty() {
        return Err(MetadataError::Http {
            provider,
            message: format!("cover host {host} resolved to no addresses"),
        });
    }
    if !allow_loopback && addresses.iter().any(|addr| !is_public_ip(addr.ip())) {
        return Err(MetadataError::SsrfBlocked(
            "cover host resolved to a non-public address",
        ));
    }
    Ok(addresses)
}

/// Sends one pinned GET request: the host is mapped to the validated socket
/// address, redirects are disabled, and each resolved address is tried in turn.
async fn get_pinned(
    url: &Url,
    addresses: &[SocketAddr],
    user_agent: &str,
    provider: &'static str,
) -> Result<reqwest::Response> {
    let host = url
        .host_str()
        .ok_or(MetadataError::SsrfBlocked("cover URL missing host"))?
        .to_owned();
    let mut last_error = None;
    for address in addresses {
        let mut builder = reqwest::Client::builder()
            .connect_timeout(COVER_CONNECT_TIMEOUT)
            .timeout(COVER_REQUEST_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(user_agent.to_owned());
        if host.parse::<IpAddr>().is_err() {
            builder = builder.resolve(&host, *address);
        }
        let client = builder.build().map_err(|error| MetadataError::Http {
            provider,
            message: error.to_string(),
        })?;
        match client.get(url.clone()).send().await {
            Ok(response) => return Ok(response),
            Err(error) => last_error = Some(error.to_string()),
        }
    }
    Err(MetadataError::Http {
        provider,
        message: last_error.unwrap_or_else(|| "no usable cover address".to_owned()),
    })
}

/// Magic-byte MIME detection for standard raster cover formats.
#[must_use]
pub fn sniff_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Some("image/jpeg");
    }
    if bytes.len() >= 8 && &bytes[..8] == b"\x89PNG\r\n\x1a\n" {
        return Some("image/png");
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    if bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a") {
        return Some("image/gif");
    }
    None
}

/// Public (globally routable) address check used by the SSRF guard.
#[must_use]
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::task::JoinHandle;

    enum MockReply {
        Bytes(Vec<u8>),
        /// Streams 64 KiB chunks until the peer closes the connection.
        StreamForever,
    }

    async fn spawn_mock(
        handler: impl Fn(&str, SocketAddr) -> MockReply + Send + Sync + 'static,
    ) -> (SocketAddr, Arc<AtomicBool>, JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind mock");
        let addr = listener.local_addr().expect("mock addr");
        let aborted = Arc::new(AtomicBool::new(false));
        let aborted_task = Arc::clone(&aborted);
        let handler = Arc::new(handler);
        let handle = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let handler = Arc::clone(&handler);
                let aborted = Arc::clone(&aborted_task);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let Ok(n) = stream.read(&mut buf).await else {
                        return;
                    };
                    let request = String::from_utf8_lossy(&buf[..n]);
                    let path = request
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap_or("/")
                        .to_owned();
                    match handler(&path, addr) {
                        MockReply::Bytes(bytes) => {
                            let _ = stream.write_all(&bytes).await;
                            let _ = stream.shutdown().await;
                        }
                        MockReply::StreamForever => {
                            let head = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: image/png\r\nConnection: close\r\n\r\n";
                            if stream.write_all(head).await.is_err() {
                                aborted.store(true, Ordering::SeqCst);
                                return;
                            }
                            let chunk = vec![0xAAu8; 64 * 1024];
                            let mut frame = format!("{:x}\r\n", chunk.len()).into_bytes();
                            frame.extend_from_slice(&chunk);
                            frame.extend_from_slice(b"\r\n");
                            while stream.write_all(&frame).await.is_ok() {}
                            aborted.store(true, Ordering::SeqCst);
                        }
                    }
                });
            }
        });
        (addr, aborted, handle)
    }

    fn loopback_options() -> FetchOptions {
        FetchOptions {
            allow_loopback: true,
            ..FetchOptions::default()
        }
    }

    #[test]
    fn allowlist_accepts_known_cdns_and_blocks_ssrf() {
        assert!(
            validate_cover_url(
                "https://s4.anilist.co/file/anilistcdn/media/manga/cover/large/bx30002.jpg",
                Some(ProviderId::Anilist)
            )
            .is_ok()
        );
        assert!(
            validate_cover_url(
                "https://uploads.mangadex.org/covers/abc/def.jpg.512.jpg",
                Some(ProviderId::Mangadex)
            )
            .is_ok()
        );
        assert!(
            validate_cover_url(
                "https://assets.hardcover.app/edition/123/cover.jpg",
                Some(ProviderId::Hardcover)
            )
            .is_ok()
        );
        // The broad parent domain must not be an allowlist entry.
        assert!(validate_cover_url("https://hardcover.app/books/x", None).is_err());
        assert!(validate_cover_url("https://evil.hardcover.app/x.jpg", None).is_err());
        assert!(validate_cover_url("http://s4.anilist.co/cover.jpg", None).is_err());
        assert!(validate_cover_url("https://127.0.0.1/cover.jpg", None).is_err());
        assert!(validate_cover_url("https://localhost/cover.jpg", None).is_err());
        assert!(validate_cover_url("https://evil.example.com/cover.jpg", None).is_err());
        assert!(validate_cover_url("https://s4.anilist.co:8443/cover.jpg", None).is_err());
        assert!(validate_cover_url("https://user@s4.anilist.co/cover.jpg", None).is_err());
        assert!(
            validate_cover_url(
                "https://s4.anilist.co/cover.jpg",
                Some(ProviderId::Mangadex)
            )
            .is_err()
        );
    }

    #[test]
    fn redirect_targets_are_revalidated_against_the_strict_allowlist() {
        let current = Url::parse("https://assets.hardcover.app/cover.jpg").expect("url");
        for blocked in [
            "http://127.0.0.1/secret",
            "http://127.0.0.1:8080/secret",
            "https://127.0.0.1/secret",
            "https://localhost/secret",
            "https://evil.example/cover.jpg",
            "//127.0.0.1/secret",
            "file:///etc/passwd",
            "javascript:alert(1)",
        ] {
            let err =
                redirect_target(&current, blocked, Some(ProviderId::Hardcover)).expect_err(blocked);
            assert!(matches!(err, MetadataError::SsrfBlocked(_)), "{blocked}");
        }
        let cross_provider = redirect_target(
            &current,
            "https://s4.anilist.co/other.jpg",
            Some(ProviderId::Hardcover),
        )
        .expect_err("cross-provider redirect");
        assert!(
            matches!(cross_provider, MetadataError::SsrfBlocked(_)),
            "{cross_provider:?}"
        );
        assert_eq!(
            redirect_target(&current, "/next.jpg", Some(ProviderId::Hardcover))
                .expect("same-host redirect"),
            "https://assets.hardcover.app/next.jpg"
        );
    }

    #[tokio::test]
    async fn local_mock_redirect_to_loopback_fails_closed() {
        let (addr, _aborted, handle) = spawn_mock(|path, addr| match path {
            "/redirect-loopback" => MockReply::Bytes(
                format!(
                    "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{}/secret\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    addr.port()
                )
                .into_bytes(),
            ),
            "/redirect-https-ip" => MockReply::Bytes(
                b"HTTP/1.1 302 Found\r\nLocation: https://127.0.0.1/secret\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .to_vec(),
            ),
            "/redirect-evil" => MockReply::Bytes(
                b"HTTP/1.1 302 Found\r\nLocation: https://evil.example/cover.jpg\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .to_vec(),
            ),
            "/secret" => MockReply::Bytes(
                b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello"
                    .to_vec(),
            ),
            _ => MockReply::Bytes(
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .to_vec(),
            ),
        })
        .await;
        let options = loopback_options();
        for path in ["/redirect-loopback", "/redirect-https-ip", "/redirect-evil"] {
            let url = format!("http://127.0.0.1:{}{path}", addr.port());
            let err = fetch_cover_image_with("test-agent", &url, None, options)
                .await
                .expect_err(path);
            assert!(
                matches!(err, MetadataError::SsrfBlocked(_)),
                "{path}: {err:?}"
            );
        }
        handle.abort();
    }

    #[tokio::test]
    async fn oversized_chunked_response_aborts_once_cap_is_crossed() {
        let (addr, aborted, handle) = spawn_mock(|path, _addr| match path {
            "/chunked-huge" => MockReply::StreamForever,
            _ => MockReply::Bytes(
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .to_vec(),
            ),
        })
        .await;
        let url = format!("http://127.0.0.1:{}/chunked-huge", addr.port());
        let err = fetch_cover_image_with("test-agent", &url, None, loopback_options())
            .await
            .expect_err("oversized body must fail");
        assert!(
            matches!(err, MetadataError::InvalidImage(message) if message.contains("exceeds")),
            "{err:?}"
        );
        // The client must close the stream as soon as the cap is crossed; the
        // mock only observes a broken pipe once it stops reading.
        for _ in 0..200 {
            if aborted.load(Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            aborted.load(Ordering::SeqCst),
            "client must abort the stream at the cap instead of buffering the whole body"
        );
        handle.abort();
    }

    #[tokio::test]
    async fn chunked_image_without_content_length_succeeds_under_cap() {
        let (addr, _aborted, handle) = spawn_mock(|path, _addr| match path {
            "/chunked-png" => {
                let png = b"\x89PNG\r\n\x1a\nchunked-cover-bytes";
                let mut response =
                    b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: image/png\r\nConnection: close\r\n\r\n".to_vec();
                for part in [&png[..5], &png[5..]] {
                    response.extend_from_slice(format!("{:x}\r\n", part.len()).as_bytes());
                    response.extend_from_slice(part);
                    response.extend_from_slice(b"\r\n");
                }
                response.extend_from_slice(b"0\r\n\r\n");
                MockReply::Bytes(response)
            }
            "/plain-jpeg" => {
                let mut response =
                    b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\nContent-Type: image/jpeg\r\nConnection: close\r\n\r\n".to_vec();
                response.extend_from_slice(b"\xFF\xD8\xFF\xE0jpegdata");
                MockReply::Bytes(response)
            }
            _ => MockReply::Bytes(
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .to_vec(),
            ),
        })
        .await;
        let png_url = format!("http://127.0.0.1:{}/chunked-png", addr.port());
        let png = fetch_cover_image_with("test-agent", &png_url, None, loopback_options())
            .await
            .expect("chunked png");
        assert_eq!(png.mime, "image/png");
        assert_eq!(png.bytes, b"\x89PNG\r\n\x1a\nchunked-cover-bytes");

        let jpeg_url = format!("http://127.0.0.1:{}/plain-jpeg", addr.port());
        let jpeg = fetch_cover_image_with("test-agent", &jpeg_url, None, loopback_options())
            .await
            .expect("plain jpeg");
        assert_eq!(jpeg.mime, "image/jpeg");

        let missing_url = format!("http://127.0.0.1:{}/nope", addr.port());
        let err = fetch_cover_image_with("test-agent", &missing_url, None, loopback_options())
            .await
            .expect_err("404");
        assert!(matches!(err, MetadataError::NotFound { .. }), "{err:?}");
        handle.abort();
    }

    #[test]
    fn ssrf_ip_guard_blocks_private_and_reserved_ranges() {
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
            assert!(!is_public_ip(blocked.parse().expect("ip")), "{blocked}");
        }
        assert!(is_public_ip("8.8.8.8".parse().expect("ip")));
        assert!(is_public_ip("2606:4700:4700::1111".parse().expect("ip")));
    }
}
