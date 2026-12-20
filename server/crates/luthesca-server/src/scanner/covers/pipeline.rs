//! Cover decode/encode pipeline: pre-decode guard, source cap, thumbnail,
//! SHA-256 identity and the Material 3 palette.
//!
//! Every decode starts at [`guard_dimensions`], which reads only the image
//! header, so an 8192 px-busting "image bomb" is rejected before any pixel
//! buffer is allocated (threat T4). The palette is generated exclusively through
//! `luthesca-theme`; this module owns no colour math of its own.

use std::io::Cursor;

use luthesca_theme::{
    ColorMode, ColorScheme, MAX_SOURCE_EDGE as THEME_MAX_SOURCE_EDGE, SEED_ENGINE, SeedError,
    SourceMode, Spec, ThemeOptions, VariantChoice, argb,
};
use sha2::{Digest, Sha256};
use thiserror::Error;

use super::claim::claim_cover;
use super::storage::{CoverStore, StoredCover, store_cover};

/// Pre-decode pixel limit per edge (same value as the theme sampler's bound).
pub const MAX_SOURCE_EDGE: u32 = THEME_MAX_SOURCE_EDGE;
/// Longest edge the full-size cover source is stored at.
pub const MAX_STORED_EDGE: u32 = 4096;
/// Longest edge of the stored thumbnail (library cards, reader chrome).
pub const THUMBNAIL_EDGE: u32 = 320;
/// JPEG quality for thumbnails; invisible at painted row sizes (matches MUSIKA).
const THUMBNAIL_QUALITY: u8 = 82;
/// Edge of the RGBA sample handed to the theme engine (theme's own sample size).
const PALETTE_SAMPLE_EDGE: u32 = luthesca_theme::THUMBNAIL;

/// Encoded format of a stored thumbnail.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ThumbFormat {
    /// Lossless WebP (smaller than PNG, alpha-safe; larger than JPEG on photos).
    WebP,
    /// JPEG quality 82; the compact, universally decodable default.
    #[default]
    Jpeg,
}

impl ThumbFormat {
    /// Picks the format an `Accept` header allows, preferring WebP.
    ///
    /// Returns `None` when the client accepts neither format, which lets the
    /// media route answer `406 Not Acceptable` instead of guessing.
    pub fn negotiate(accept_webp: bool, accept_jpeg: bool) -> Option<Self> {
        if accept_webp {
            Some(Self::WebP)
        } else if accept_jpeg {
            Some(Self::Jpeg)
        } else {
            None
        }
    }

    /// File extension without the dot.
    pub fn extension(self) -> &'static str {
        match self {
            Self::WebP => "webp",
            Self::Jpeg => "jpg",
        }
    }

    /// HTTP content type.
    pub fn mime(self) -> &'static str {
        match self {
            Self::WebP => "image/webp",
            Self::Jpeg => "image/jpeg",
        }
    }
}

/// Pipeline knobs: theme generation options plus stored-thumbnail format.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CoverOptions {
    /// Palette generation options (spec/variant/contrast/saturation/source).
    pub theme: ThemeOptions,
    /// Encoded format of the stored thumbnail.
    pub thumb_format: ThumbFormat,
}

impl CoverOptions {
    /// Builds options from the raw `ui.*` config values (`env.yaml`:
    /// `color_spec`, `color_variant`, `color_contrast`).
    pub fn new(
        spec: Spec,
        variant: VariantChoice,
        contrast: f64,
        saturation: f64,
        source: SourceMode,
        thumb_format: ThumbFormat,
    ) -> Self {
        Self {
            theme: ThemeOptions {
                spec,
                variant,
                contrast,
                saturation,
                source,
            },
            thumb_format,
        }
    }

    /// The cache/generator tag for the produced palettes.
    pub fn generator(&self) -> String {
        self.theme.generator()
    }
}

/// One encoded cover extracted by a `FormatAdapter` (or fetched by a provider).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverSource {
    /// Stable job key (usually `works.id`); also the in-flight claim key.
    pub key: String,
    /// Original encoded image bytes.
    pub bytes: Vec<u8>,
    /// Declared MIME type, when known. The sniffed bytes always win.
    pub mime: Option<String>,
}

impl CoverSource {
    /// Build a cover source.
    pub fn new(key: impl Into<String>, bytes: Vec<u8>, mime: Option<String>) -> Self {
        Self {
            key: key.into(),
            bytes,
            mime,
        }
    }
}

/// A colour seed extracted for one `color_seed` cache row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CoverSeed {
    /// `dominant` or `colorful` (`color_seed.mode`).
    pub mode: &'static str,
    /// Extraction engine version (`color_seed.engine`, e.g. `seed-v1`).
    pub engine: &'static str,
    /// ARGB colour as stored in `color_seed.seed`.
    pub seed: u32,
    /// Hasler–Süsstrunk colorfulness used by the `Smart` variant.
    pub colorfulness: f64,
}

/// The complete `cover_color` payload for one cover.
#[derive(Debug, Clone, PartialEq)]
pub struct CoverColor {
    /// ARGB seed colour (`cover_color.seed`).
    pub seed: u32,
    /// Colorfulness of the sampled cover.
    pub colorfulness: f64,
    /// Resolved variant name (`smart` resolved to its concrete variant).
    pub variant: String,
    /// Palette spec name (`dms` / `2025` / `2021`).
    pub spec: String,
    /// Cache generator tag (`cover_color.generator`).
    pub generator: String,
    /// 32-role dark palette as a JSON object of `{"role": "#rrggbb"}`.
    pub dark_json: String,
    /// 32-role light palette as a JSON object.
    pub light_json: String,
}

/// All palette data produced for one cover: per-mode seeds + the scheme.
#[derive(Debug, Clone, PartialEq)]
pub struct CoverPalette {
    /// One row per [`SourceMode`], for the `color_seed` cache.
    pub seeds: Vec<CoverSeed>,
    /// The generated dark + light schemes.
    pub color: CoverColor,
}

/// Fully processed cover, not yet written to the cover cache.
#[derive(Debug, Clone, PartialEq)]
pub struct CoverArt {
    /// Job key from the [`CoverSource`].
    pub key: String,
    /// SHA-256 (lowercase hex) of the original cover bytes.
    pub hash: String,
    /// Stored source longest-edge dimensions.
    pub width: u32,
    /// Stored source shortest-edge dimensions.
    pub height: u32,
    /// Stored source content type.
    pub mime: String,
    /// Bytes to persist as the full-size source (original or capped re-encode).
    pub source_bytes: Vec<u8>,
    /// Bytes to persist as the thumbnail.
    pub thumb_bytes: Vec<u8>,
    /// Encoded format actually used for the thumbnail.
    pub thumb_format: ThumbFormat,
    /// Thumbnail width in pixels.
    pub thumb_width: u32,
    /// Thumbnail height in pixels.
    pub thumb_height: u32,
    /// Extracted Material 3 palette data.
    pub palette: CoverPalette,
}

impl CoverArt {
    /// The stored source filename (content-addressed by SHA-256).
    pub fn source_file_name(&self) -> String {
        let extension = match self.mime.as_str() {
            "image/png" => "png",
            "image/jpeg" => "jpg",
            "image/webp" => "webp",
            "image/gif" => "gif",
            "image/bmp" => "bmp",
            "image/tiff" => "tiff",
            "image/avif" => "avif",
            _ => "img",
        };
        format!("cover-{}.{extension}", self.hash)
    }

    /// The stored thumbnail filename (content-addressed by SHA-256).
    pub fn thumb_file_name(&self) -> String {
        format!("thumb-{}.{}", self.hash, self.thumb_format.extension())
    }
}

/// Cover pipeline failures. Callers degrade to the static/placeholder palette
/// instead of failing a request: `ColorScheme` can always be generated from
/// the rest-fallback seed without the image.
#[derive(Debug, Error)]
pub enum CoverError {
    /// The encoded payload is empty.
    #[error("cover payload is empty")]
    Empty,
    /// The cover declares dimensions above [`MAX_SOURCE_EDGE`]; rejected before
    /// the decoder allocates any pixels.
    #[error("cover is {width}x{height} px, over the {limit} px pre-decode limit")]
    TooLarge {
        /// Declared width.
        width: u32,
        /// Declared height.
        height: u32,
        /// The configured limit.
        limit: u32,
    },
    /// The bytes are not a raster format this build decodes (SVG included:
    /// adapters must rasterize it before handing it over).
    #[error("cover is not a supported raster image")]
    UnsupportedFormat,
    /// The header could not be parsed.
    #[error("failed to probe cover dimensions: {0}")]
    Probe(image::ImageError),
    /// Pixel decoding failed (truncated/corrupt image).
    #[error("failed to decode cover: {0}")]
    Decode(image::ImageError),
    /// Thumbnail/source encoding failed.
    #[error("failed to encode cover: {0}")]
    Encode(image::ImageError),
    /// The palette sampler found no opaque pixels.
    #[error("cover palette extraction failed: {0}")]
    Palette(#[from] SeedError),
    /// The palette role map could not be serialized for the cache.
    #[error("failed to serialize cover palette: {0}")]
    Serialize(serde_json::Error),
    /// Cover cache I/O failed.
    #[error("cover cache I/O failed: {0}")]
    Io(#[from] std::io::Error),
    /// The blocking cover worker panicked.
    #[error("cover worker panicked")]
    Worker,
    /// Another task already owns this cover/thumbnail job.
    #[error("cover job {0:?} is already in flight")]
    AlreadyInFlight(String),
}

/// Reads only the header and returns the encoded image's declared dimensions.
///
/// This is the pre-decode half of the image-bomb guard; it never allocates
/// decoded pixel buffers. Zero-sized or non-raster payloads are rejected.
pub fn probe_dimensions(bytes: &[u8]) -> Result<(u32, u32), CoverError> {
    if bytes.is_empty() {
        return Err(CoverError::Empty);
    }
    if crate::formats::images::is_jxl_bytes(bytes) {
        return crate::formats::images::jxl_dimensions(bytes).ok_or(CoverError::UnsupportedFormat);
    }
    let reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(CoverError::Io)?;
    let (width, height) = reader.into_dimensions().map_err(CoverError::Probe)?;
    if width == 0 || height == 0 {
        return Err(CoverError::UnsupportedFormat);
    }
    Ok((width, height))
}

/// The full pre-decode guard: probes dimensions and enforces
/// [`MAX_SOURCE_EDGE`]. Every decode in this module goes through this first.
pub fn guard_dimensions(bytes: &[u8]) -> Result<(u32, u32), CoverError> {
    let (width, height) = probe_dimensions(bytes)?;
    if width > MAX_SOURCE_EDGE || height > MAX_SOURCE_EDGE {
        return Err(CoverError::TooLarge {
            width,
            height,
            limit: MAX_SOURCE_EDGE,
        });
    }
    Ok((width, height))
}

/// Builds a full [`CoverArt`] from encoded cover bytes, without touching disk.
///
/// Order matters: the dimension guard runs before any pixel allocation, the
/// payload is downscaled only when it exceeds [`MAX_STORED_EDGE`], the
/// thumbnail is encoded at [`THUMBNAIL_EDGE`], and the palette is sampled from
/// a separately downscaled [`PALETTE_SAMPLE_EDGE`] copy.
pub fn build_cover(source: &CoverSource, options: &CoverOptions) -> Result<CoverArt, CoverError> {
    let (width, height) = guard_dimensions(&source.bytes)?;
    let is_jxl = crate::formats::images::is_jxl_bytes(&source.bytes);
    let (image, original_mime) = if is_jxl {
        let decoded = crate::formats::images::decode_jxl(&source.bytes)
            .map_err(|_| CoverError::UnsupportedFormat)?;
        (decoded, None)
    } else {
        let format = image::guess_format(&source.bytes).map_err(CoverError::Probe)?;
        if !is_raster_format(format) {
            return Err(CoverError::UnsupportedFormat);
        }
        let decoded = image::ImageReader::new(Cursor::new(&source.bytes))
            .with_guessed_format()
            .map_err(CoverError::Io)?
            .decode()
            .map_err(CoverError::Decode)?;
        (decoded, Some(format.to_mime_type().to_string()))
    };

    // Cap the stored source; small non-JXL covers keep their exact original bytes.
    let (source_bytes, mime, stored_width, stored_height) =
        if is_jxl || width > MAX_STORED_EDGE || height > MAX_STORED_EDGE {
            let capped = if width > MAX_STORED_EDGE || height > MAX_STORED_EDGE {
                image.thumbnail(MAX_STORED_EDGE, MAX_STORED_EDGE)
            } else {
                image.clone()
            };
            let (bytes, mime) = encode_stored(&capped)?;
            (bytes, mime.to_string(), capped.width(), capped.height())
        } else {
            (
                source.bytes.clone(),
                original_mime.unwrap_or_else(|| "image/jpeg".to_owned()),
                width,
                height,
            )
        };

    let thumbnail = image.thumbnail(THUMBNAIL_EDGE, THUMBNAIL_EDGE);
    let (thumb_bytes, thumb_format) = encode_thumbnail(&thumbnail, options.thumb_format)?;

    let palette = extract_palette(&image, options)?;

    Ok(CoverArt {
        key: source.key.clone(),
        hash: sha256_hex(&source.bytes),
        width: stored_width,
        height: stored_height,
        mime,
        source_bytes,
        thumb_bytes,
        thumb_format,
        thumb_width: thumbnail.width(),
        thumb_height: thumbnail.height(),
        palette,
    })
}

/// Whether `format` is a raster format this build decodes.
fn is_raster_format(format: image::ImageFormat) -> bool {
    matches!(
        format,
        image::ImageFormat::Jpeg
            | image::ImageFormat::Png
            | image::ImageFormat::WebP
            | image::ImageFormat::Gif
            | image::ImageFormat::Bmp
            | image::ImageFormat::Tiff
            | image::ImageFormat::Avif
    )
}

/// Re-encodes an oversized source as WebP (lossless, alpha-safe) with no
/// quality loss beyond the downscale itself.
fn encode_stored(image: &image::DynamicImage) -> Result<(Vec<u8>, &'static str), CoverError> {
    let rgba = image.to_rgba8();
    let mut bytes = Vec::new();
    image::codecs::webp::WebPEncoder::new_lossless(&mut bytes)
        .encode(
            rgba.as_raw(),
            rgba.width(),
            rgba.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(CoverError::Encode)?;
    Ok((bytes, "image/webp"))
}

/// Encodes the thumbnail, falling back from WebP to JPEG if the WebP encoder
/// rejects the image.
fn encode_thumbnail(
    image: &image::DynamicImage,
    requested: ThumbFormat,
) -> Result<(Vec<u8>, ThumbFormat), CoverError> {
    if requested == ThumbFormat::WebP {
        let rgba = image.to_rgba8();
        let mut bytes = Vec::new();
        if image::codecs::webp::WebPEncoder::new_lossless(&mut bytes)
            .encode(
                rgba.as_raw(),
                rgba.width(),
                rgba.height(),
                image::ExtendedColorType::Rgba8,
            )
            .is_ok()
        {
            return Ok((bytes, ThumbFormat::WebP));
        }
    }
    let rgb = image.to_rgb8();
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, THUMBNAIL_QUALITY)
        .encode_image(&rgb)
        .map_err(CoverError::Encode)?;
    Ok((bytes, ThumbFormat::Jpeg))
}

/// Samples the cover at [`PALETTE_SAMPLE_EDGE`] and produces both the per-mode
/// colour seeds and the dark/light scheme through `luthesca-theme`.
fn extract_palette(
    image: &image::DynamicImage,
    options: &CoverOptions,
) -> Result<CoverPalette, CoverError> {
    let sample = image
        .thumbnail(PALETTE_SAMPLE_EDGE, PALETTE_SAMPLE_EDGE)
        .to_rgba8();
    let mut seeds = Vec::with_capacity(SourceMode::ALL.len());
    for mode in SourceMode::ALL {
        let seed = luthesca_theme::extract_rgba8(sample.as_raw(), mode)?;
        seeds.push(CoverSeed {
            mode: mode.name(),
            engine: SEED_ENGINE,
            seed: argb(seed.color),
            colorfulness: seed.colorfulness,
        });
    }

    let scheme = ColorScheme::from_rgba8(sample.as_raw(), &options.theme)?;
    let dark_json =
        serde_json::to_string(&scheme.hex_map(ColorMode::Dark)).map_err(CoverError::Serialize)?;
    let light_json =
        serde_json::to_string(&scheme.hex_map(ColorMode::Light)).map_err(CoverError::Serialize)?;
    Ok(CoverPalette {
        seeds,
        color: CoverColor {
            seed: argb(scheme.seed),
            colorfulness: scheme.colorfulness,
            variant: scheme.variant_name().to_string(),
            spec: scheme.spec().name().to_string(),
            generator: options.generator(),
            dark_json,
            light_json,
        },
    })
}

/// SHA-256 of `bytes` as lowercase hex (the `covers.hash` value).
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write;
        // Writing into a `String` cannot fail; the result is discarded because
        // there is no reachable error path to surface.
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

// ---------------------------------------------------------------------------

/// Processes and stores one cover on a blocking worker, holding its in-flight
/// claim for the duration so concurrent requests coalesce.
///
/// Returns [`CoverError::AlreadyInFlight`] when another task is already
/// decoding the same `source.key`.
pub async fn process_cover(
    store: &CoverStore,
    source: CoverSource,
    options: &CoverOptions,
) -> Result<StoredCover, CoverError> {
    let key = source.key.clone();
    let claim = claim_cover(&key).ok_or(CoverError::AlreadyInFlight(key))?;
    let store = store.clone();
    let options = *options;
    let result = tokio::task::spawn_blocking(move || {
        let art = build_cover(&source, &options)?;
        store_cover(&store, art)
    })
    .await
    .map_err(|_| CoverError::Worker)?;
    drop(claim);
    result
}

/// Processes a batch with bounded concurrency (`scanner.parallel_workers`).
///
/// The order of the returned results matches `sources`; per-cover failures are
/// returned in place instead of aborting the batch (one bad cover must not stop
/// a scan).
pub async fn process_all(
    store: &CoverStore,
    sources: Vec<CoverSource>,
    options: &CoverOptions,
    concurrency: usize,
) -> Vec<Result<StoredCover, CoverError>> {
    use futures_util::StreamExt;
    let concurrency = concurrency.max(1);
    let options = *options;
    futures_util::stream::iter(sources)
        .map(|source| async move { process_cover(store, source, &options).await })
        .buffer_unordered(concurrency)
        .collect()
        .await
}
