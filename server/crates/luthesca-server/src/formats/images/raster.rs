//! Raster MIME sniffing, dimension probing, decode and WebP/PNG/JPEG transcode.

use std::fs;
use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::{Arc, LazyLock};

use super::cache::Tile;

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::codecs::webp::WebPEncoder;
use image::{DynamicImage, ExtendedColorType, ImageEncoder, ImageReader};

use crate::formats::types::{MIME_AVIF, MIME_GIF, MIME_JPEG, MIME_JXL, MIME_PNG, MIME_WEBP};
use crate::formats::{AcceptCaps, FormatError, FormatResult, RASTER_IMAGE_EXTENSIONS};

/// Pre-decode edge cap for raster pages (blueprint threat T4, 8192 px class).
pub const MAX_DECODE_EDGE: u32 = 16_384;

/// Pre-decode pixel budget for one decoded page (`width * height * 4`).
pub const MAX_DECODE_BYTES: u64 = 256 * 1024 * 1024;

/// Largest encoded source file the raster path will load into memory.
pub const MAX_SOURCE_BYTES: u64 = 512 * 1024 * 1024;

/// JPEG quality used for the last-resort transcode path.
const JPEG_QUALITY: u8 = 85;

/// `application/octet-stream` fallback MIME for unknown image payloads.
const MIME_OCTET_STREAM: &str = "application/octet-stream";

/// A page already encoded in a client-acceptable raster MIME.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RenderedPage {
    /// Encoded bytes.
    pub bytes: Vec<u8>,
    /// MIME of [`Self::bytes`].
    pub mime: &'static str,
    /// Encoded pixel width.
    pub width: u32,
    /// Encoded pixel height.
    pub height: u32,
}

// ---------------------------------------------------------------------------
// Shared raster helpers.
// ---------------------------------------------------------------------------

/// Whether `name` looks like a raster image page (extension allowlist).
#[must_use]
pub(crate) fn is_page_image_name(name: &str) -> bool {
    let Some((_, extension)) = name.rsplit_once('.') else {
        return false;
    };
    RASTER_IMAGE_EXTENSIONS
        .iter()
        .any(|known| known.eq_ignore_ascii_case(extension))
}

/// MIME type derived from a file name's extension, when known.
#[must_use]
pub(crate) fn image_mime_for_name(name: &str) -> Option<&'static str> {
    let (_, extension) = name.rsplit_once('.')?;
    let extension = extension.to_ascii_lowercase();
    Some(match extension.as_str() {
        "jpg" | "jpeg" => MIME_JPEG,
        "png" => MIME_PNG,
        "webp" => MIME_WEBP,
        "gif" => MIME_GIF,
        "avif" => MIME_AVIF,
        "jxl" => MIME_JXL,
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        _ => return None,
    })
}

/// MIME type detected from magic bytes, falling back to the file name.
#[must_use]
pub(crate) fn sniff_image_mime(bytes: &[u8], name_hint: &str) -> &'static str {
    sniff_magic_mime(bytes)
        .or_else(|| image_mime_for_name(name_hint))
        .unwrap_or(MIME_OCTET_STREAM)
}

fn sniff_magic_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some(MIME_JPEG)
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(MIME_PNG)
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some(MIME_GIF)
    } else if bytes.starts_with(b"BM") {
        Some("image/bmp")
    } else if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        Some("image/tiff")
    } else if bytes.starts_with(&[0xff, 0x0a]) || bytes.starts_with(&[0xff, 0x10]) {
        Some(MIME_JXL)
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some(MIME_WEBP)
    } else if bytes.get(4..8) == Some(b"ftyp")
        && matches!(
            bytes.get(8..12),
            Some(b"avif") | Some(b"avis") | Some(b"mif1")
        )
    {
        Some(MIME_AVIF)
    } else if bytes.get(4..8) == Some(b"JXL ") {
        Some(MIME_JXL)
    } else {
        None
    }
}

/// Read a whole file into memory, refusing anything above `limit` bytes.
pub(crate) fn read_file_capped(path: &Path, limit: u64) -> FormatResult<Vec<u8>> {
    let metadata = fs::metadata(path).map_err(FormatError::Io)?;
    if metadata.len() > limit {
        return Err(FormatError::too_large(format!(
            "{} is {} bytes, above the {} byte cap",
            path.display(),
            metadata.len(),
            limit
        )));
    }
    let file = fs::File::open(path).map_err(FormatError::Io)?;
    read_stream_capped(file, limit, path)
}

/// Read a stream into memory, refusing anything above `limit` bytes.
pub(crate) fn read_stream_capped(
    reader: impl Read,
    limit: u64,
    source: &Path,
) -> FormatResult<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut limited = reader.take(limit.saturating_add(1));
    limited.read_to_end(&mut bytes).map_err(FormatError::Io)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > limit {
        return Err(FormatError::too_large(format!(
            "{} exceeds the {} byte cap",
            source.display(),
            limit
        )));
    }
    Ok(bytes)
}

/// Shared 256 MiB LRU for downscaled/transcoded raster pages.
static RENDERED_PAGE_CACHE: LazyLock<super::cache::TileCache> =
    LazyLock::new(super::cache::TileCache::with_default_budget);

/// Builds a versioned cache key for [`render_page_bytes_cached`].
#[must_use]
pub(crate) fn rendered_page_key(path: &Path, page_idx: u32, accept: &AcceptCaps) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    let modified_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0u128, |d| d.as_nanos());
    let edge = if accept.raw {
        "raw".to_owned()
    } else {
        accept.max_edge.to_string()
    };
    Some(format!(
        "{}#{}#{}#{page_idx}#{edge}#{}",
        path.display(),
        modified_ns,
        meta.len(),
        accept.preferred_image_mime()
    ))
}

/// Like [`render_page_bytes`], but caches transcoded/downscaled variants in
/// [`RENDERED_PAGE_CACHE`] keyed by `(path, mtime, size, page_idx, edge, mime)`.
pub(crate) fn render_page_bytes_cached(
    cache_key: Option<&str>,
    bytes: &[u8],
    name_hint: &str,
    accept: &AcceptCaps,
) -> FormatResult<RenderedPage> {
    let mime = sniff_image_mime(bytes, name_hint);
    let max_edge = if accept.raw {
        u32::MAX
    } else {
        accept.max_edge.max(1)
    };
    if accept.supports(mime)
        && let Some((width, height)) = probe_dimensions(bytes, mime)
        && (accept.raw || (width <= max_edge && height <= max_edge))
    {
        return Ok(RenderedPage {
            bytes: bytes.to_vec(),
            mime,
            width,
            height,
        });
    }
    if let Some(key) = cache_key
        && let Some(tile) = RENDERED_PAGE_CACHE.get(key)
    {
        return Ok(RenderedPage {
            bytes: tile.bytes.as_ref().clone(),
            mime: tile.mime,
            width: tile.width,
            height: tile.height,
        });
    }
    let rendered = render_page_bytes(bytes, name_hint, accept)?;
    if let Some(key) = cache_key {
        RENDERED_PAGE_CACHE.insert(
            key.to_owned(),
            Tile {
                bytes: Arc::new(rendered.bytes.clone()),
                mime: rendered.mime,
                width: rendered.width,
                height: rendered.height,
            },
        );
    }
    Ok(rendered)
}

/// Render one encoded raster page into a MIME the client accepts.
///
/// Native pass-through is used when `accept` supports the detected MIME, the
/// dimensions are known, and the image is within `accept.max_edge`. Otherwise
/// the page is decoded (JPEG/PNG/WebP/GIF/BMP/TIFF via `image`, JPEG XL via
/// `jxl-oxide`), downscaled to `accept.max_edge` when needed, and re-encoded as
/// WebP / PNG / JPEG, in that preference order.
pub(crate) fn render_page_bytes(
    bytes: &[u8],
    name_hint: &str,
    accept: &AcceptCaps,
) -> FormatResult<RenderedPage> {
    let mime = sniff_image_mime(bytes, name_hint);
    let max_edge = if accept.raw {
        u32::MAX
    } else {
        accept.max_edge.max(1)
    };
    if accept.supports(mime)
        && let Some((width, height)) = probe_dimensions(bytes, mime)
        && (accept.raw || (width <= max_edge && height <= max_edge))
    {
        return Ok(RenderedPage {
            bytes: bytes.to_vec(),
            mime,
            width,
            height,
        });
    }

    let decoded = decode_raster(bytes, mime)?;
    let decoded = if accept.raw {
        decoded
    } else {
        downscale_to_edge(decoded, max_edge)
    };
    let (width, height) = (decoded.width(), decoded.height());
    check_decode_limits(width, height)?;
    let target = accept.preferred_image_mime();
    let encoded = encode_dynamic(&decoded, target)?;
    Ok(RenderedPage {
        bytes: encoded,
        mime: target,
        width,
        height,
    })
}

/// Probe encoded image dimensions without allocating the pixel buffer.
#[must_use]
pub(crate) fn probe_dimensions(bytes: &[u8], mime: &str) -> Option<(u32, u32)> {
    if mime == MIME_JXL {
        jxl_dimensions(bytes)
    } else if mime == MIME_AVIF {
        avif_dimensions(bytes)
    } else {
        ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .ok()?
            .into_dimensions()
            .ok()
    }
}

/// Returns `true` if `bytes` start with a JPEG XL codestream or container header.
#[must_use]
pub(crate) fn is_jxl_bytes(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xff, 0x0a])
        || bytes.starts_with(&[0xff, 0x10])
        || bytes.get(4..8) == Some(b"JXL ")
}

pub(crate) fn jxl_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let image = jxl_oxide::JxlImage::builder()
        .read(Cursor::new(bytes))
        .ok()?;
    let (width, height) = (image.width(), image.height());
    (width > 0 && height > 0).then_some((width, height))
}

/// Extract `width`/`height` from the AVIF `ispe` box (decoding is not compiled
/// into this build: `image`'s `avif` feature is encode-only here, so AVIF pages
/// are served natively or rejected as unsupported).
fn avif_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let window = bytes.get(..bytes.len().min(256 * 1024))?;
    let mut offset = 0usize;
    while let Some(position) = window
        .get(offset..)?
        .windows(4)
        .position(|window| window == b"ispe")
    {
        let at = offset.checked_add(position)?;
        let width = read_be_u32(window.get(at.checked_add(8)?..at.checked_add(12)?)?)?;
        let height = read_be_u32(window.get(at.checked_add(12)?..at.checked_add(16)?)?)?;
        if (1..=MAX_DECODE_EDGE).contains(&width) && (1..=MAX_DECODE_EDGE).contains(&height) {
            return Some((width, height));
        }
        offset = at.checked_add(4)?;
    }
    None
}

fn read_be_u32(bytes: &[u8]) -> Option<u32> {
    Some(u32::from_be_bytes(<[u8; 4]>::try_from(bytes).ok()?))
}

fn decode_raster(bytes: &[u8], mime: &str) -> FormatResult<DynamicImage> {
    if mime == MIME_JXL {
        return decode_jxl(bytes);
    }
    if mime == MIME_AVIF {
        return Err(FormatError::Unsupported(
            "AVIF raster decoding is not enabled in this build".to_owned(),
        ));
    }
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| FormatError::invalid(format!("image format probe failed: {error}")))?;
    let detected_format = reader.format();
    let (width, height) = reader
        .into_dimensions()
        .map_err(|error| FormatError::invalid(format!("image header is invalid: {error}")))?;
    check_decode_limits(width, height)?;
    let decode_reader = match detected_format {
        Some(fmt) => ImageReader::with_format(Cursor::new(bytes), fmt),
        None => ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .map_err(|error| FormatError::invalid(format!("image format probe failed: {error}")))?,
    };
    let image = decode_reader
        .decode()
        .map_err(|error| FormatError::invalid(format!("image decode failed: {error}")))?;
    check_decode_limits(image.width(), image.height())?;
    Ok(image)
}

pub(crate) fn decode_jxl(bytes: &[u8]) -> FormatResult<DynamicImage> {
    let image = jxl_oxide::JxlImage::builder()
        .read(Cursor::new(bytes))
        .map_err(|error| FormatError::invalid(format!("JPEG XL header is invalid: {error}")))?;
    let (width, height) = (image.width(), image.height());
    check_decode_limits(width, height)?;
    let render = image
        .render_frame(0)
        .map_err(|error| FormatError::invalid(format!("JPEG XL decode failed: {error}")))?;
    let mut stream = render.stream_no_alpha();
    let channels = usize::try_from(stream.channels()).unwrap_or(0);
    if channels == 0 {
        return Err(FormatError::invalid("JPEG XL render has no color channels"));
    }
    let pixel_count = usize::try_from(u64::from(width) * u64::from(height))
        .map_err(|_| FormatError::too_large("JPEG XL image dimensions overflow".to_owned()))?;
    let sample_count = pixel_count
        .checked_mul(channels)
        .ok_or_else(|| FormatError::too_large("JPEG XL image is too large".to_owned()))?;
    if u64::try_from(sample_count).unwrap_or(u64::MAX) > MAX_DECODE_BYTES {
        return Err(FormatError::too_large(
            "JPEG XL decoded sample buffer exceeds the decode cap".to_owned(),
        ));
    }
    let mut samples = vec![0u8; sample_count];
    let written = stream.write_to_buffer(&mut samples);
    if written != sample_count {
        return Err(FormatError::invalid(
            "JPEG XL render returned a short buffer",
        ));
    }
    let mut rgb: image::RgbImage = image::RgbImage::new(width, height);
    for (index, pixel) in rgb.pixels_mut().enumerate() {
        let offset = index * channels;
        let red = samples[offset];
        let green = if channels >= 2 {
            samples[offset + 1]
        } else {
            red
        };
        let blue = if channels >= 3 {
            samples[offset + 2]
        } else {
            red
        };
        *pixel = image::Rgb([red, green, blue]);
    }
    Ok(DynamicImage::ImageRgb8(rgb))
}

fn check_decode_limits(width: u32, height: u32) -> FormatResult<()> {
    if width == 0 || height == 0 {
        return Err(FormatError::invalid(format!(
            "image has invalid dimensions {width}x{height}"
        )));
    }
    if width > MAX_DECODE_EDGE || height > MAX_DECODE_EDGE {
        return Err(FormatError::too_large(format!(
            "image {width}x{height} exceeds the {MAX_DECODE_EDGE} px pre-decode edge cap"
        )));
    }
    let bytes = u64::from(width) * u64::from(height) * 4;
    if bytes > MAX_DECODE_BYTES {
        return Err(FormatError::too_large(format!(
            "image {width}x{height} needs {bytes} decoded bytes, above the {MAX_DECODE_BYTES} byte cap"
        )));
    }
    Ok(())
}

fn downscale_to_edge(image: DynamicImage, max_edge: u32) -> DynamicImage {
    let (width, height) = (image.width(), image.height());
    let longest = width.max(height);
    if longest <= max_edge || longest == 0 {
        return image;
    }
    let scale = max_edge as f32 / longest as f32;
    let target_width = ((width as f32 * scale).round() as u32).max(1);
    let target_height = ((height as f32 * scale).round() as u32).max(1);
    image.resize_exact(
        target_width,
        target_height,
        image::imageops::FilterType::Lanczos3,
    )
}

/// Encode a decoded image into one of the three transcode MIME types.
pub(crate) fn encode_dynamic(image: &DynamicImage, mime: &'static str) -> FormatResult<Vec<u8>> {
    let mut output = Cursor::new(Vec::new());
    let result = if mime == MIME_WEBP {
        if image.color().has_alpha() {
            let rgba = image.to_rgba8();
            WebPEncoder::new_lossless(&mut output).write_image(
                rgba.as_raw(),
                rgba.width(),
                rgba.height(),
                ExtendedColorType::Rgba8,
            )
        } else {
            let rgb = image.to_rgb8();
            WebPEncoder::new_lossless(&mut output).write_image(
                rgb.as_raw(),
                rgb.width(),
                rgb.height(),
                ExtendedColorType::Rgb8,
            )
        }
    } else if mime == MIME_PNG {
        let rgba = image.to_rgba8();
        PngEncoder::new(&mut output).write_image(
            rgba.as_raw(),
            rgba.width(),
            rgba.height(),
            ExtendedColorType::Rgba8,
        )
    } else if mime == MIME_JPEG {
        let rgb = image.to_rgb8();
        JpegEncoder::new_with_quality(&mut output, JPEG_QUALITY).write_image(
            rgb.as_raw(),
            rgb.width(),
            rgb.height(),
            ExtendedColorType::Rgb8,
        )
    } else {
        return Err(FormatError::Unsupported(format!(
            "no raster encoder for {mime}"
        )));
    };
    result.map_err(|error| FormatError::Other(anyhow::Error::new(error)))?;
    Ok(output.into_inner())
}
