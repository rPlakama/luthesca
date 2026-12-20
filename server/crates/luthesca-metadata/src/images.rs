//! SSRF-guarded cover image downloader for metadata providers.
//!
//! Only HTTPS URLs on an explicit per-provider CDN host allowlist are permitted.
//! Bodies are capped at 10 MiB and sniffed via magic bytes so Luthesca's local
//! `CoverStore` + Material 3 palette pipeline receives verified image bytes.

use std::net::IpAddr;
use std::time::Duration;

use reqwest::Client;

use crate::error::{MetadataError, Result};
use crate::types::ProviderId;

/// Maximum cover image payload accepted from an external provider (10 MiB).
pub const MAX_COVER_BYTES: usize = 10 * 1024 * 1024;

/// Allowed CDN host suffixes for cover downloads (HTTPS only).
const ALLOWED_IMAGE_HOSTS: &[(&str, ProviderId)] = &[
    ("s4.anilist.co", ProviderId::Anilist),
    ("uploads.mangadex.org", ProviderId::Mangadex),
    ("cdn.mangaupdates.com", ProviderId::Mangaupdates),
    ("images.ranobedb.org", ProviderId::Ranobedb),
    ("covers.openlibrary.org", ProviderId::Openlibrary),
    ("assets.hardcover.app", ProviderId::Hardcover),
    ("hardcover.app", ProviderId::Hardcover),
];

/// Downloaded cover bytes ready for Luthesca's `CoverStore`.
#[derive(Debug, Clone)]
pub struct FetchedCover {
    pub bytes: Vec<u8>,
    pub mime: String,
}

/// Validates that `raw_url` is an HTTPS URL on an allowlisted provider CDN host.
///
/// # Errors
///
/// Returns [`MetadataError::SsrfBlocked`] if the scheme, host, or port is disallowed.
pub fn validate_cover_url(raw_url: &str, expected_provider: Option<ProviderId>) -> Result<String> {
    let trimmed = raw_url.trim();
    let Some(after_scheme) = trimmed.strip_prefix("https://") else {
        return Err(MetadataError::SsrfBlocked("cover URL must use https://"));
    };
    if after_scheme.contains('@') {
        return Err(MetadataError::SsrfBlocked("userinfo in URL is forbidden"));
    }
    let authority_end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    let authority = &after_scheme[..authority_end];
    if authority.is_empty() || authority.contains(':') {
        return Err(MetadataError::SsrfBlocked(
            "custom ports or empty hosts are forbidden",
        ));
    }
    let host = authority.to_ascii_lowercase();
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
pub async fn fetch_cover_image(
    client: &Client,
    raw_url: &str,
    expected_provider: Option<ProviderId>,
) -> Result<FetchedCover> {
    let url = validate_cover_url(raw_url, expected_provider)?;
    let response = client
        .get(&url)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| MetadataError::Http {
            provider: expected_provider.map_or("image", ProviderId::as_str),
            message: e.to_string(),
        })?;

    let status = response.status().as_u16();
    if status == 404 {
        return Err(MetadataError::NotFound {
            provider: expected_provider.map_or("image", ProviderId::as_str),
        });
    }
    if !(200..300).contains(&status) {
        return Err(MetadataError::HttpStatus {
            provider: expected_provider.map_or("image", ProviderId::as_str),
            status,
        });
    }
    if let Some(len) = response.content_length()
        && len > MAX_COVER_BYTES as u64
    {
        return Err(MetadataError::InvalidImage("cover exceeds 10 MiB limit"));
    }

    let bytes = response.bytes().await.map_err(|e| MetadataError::Http {
        provider: expected_provider.map_or("image", ProviderId::as_str),
        message: e.to_string(),
    })?;
    if bytes.is_empty() {
        return Err(MetadataError::InvalidImage("cover response was empty"));
    }
    if bytes.len() > MAX_COVER_BYTES {
        return Err(MetadataError::InvalidImage("cover exceeds 10 MiB limit"));
    }

    let mime = sniff_image_mime(&bytes)
        .ok_or(MetadataError::InvalidImage(
            "unsupported or invalid image magic bytes",
        ))?
        .to_owned();

    Ok(FetchedCover {
        bytes: bytes.to_vec(),
        mime,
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

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(validate_cover_url("http://s4.anilist.co/cover.jpg", None).is_err());
        assert!(validate_cover_url("https://127.0.0.1/cover.jpg", None).is_err());
        assert!(validate_cover_url("https://localhost/cover.jpg", None).is_err());
        assert!(validate_cover_url("https://evil.example.com/cover.jpg", None).is_err());
        assert!(
            validate_cover_url(
                "https://s4.anilist.co/cover.jpg",
                Some(ProviderId::Mangadex)
            )
            .is_err()
        );
    }
}
