//! In-module fixture tests for the raster/`img_dir` adapters.

use std::io::Cursor;
use std::sync::Arc;

use super::raster::{MAX_DECODE_EDGE, image_mime_for_name};
use crate::formats::types::{MIME_JPEG, MIME_JXL, MIME_PNG, MIME_WEBP};

use super::*;
use image::{ImageFormat, Rgb, RgbImage};
use tempfile::TempDir;

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = flate2::Crc::new();
    crc.update(bytes);
    crc.sum()
}

fn broken_png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = Vec::new();
    header.extend_from_slice(b"IHDR");
    header.extend_from_slice(&width.to_be_bytes());
    header.extend_from_slice(&height.to_be_bytes());
    header.extend_from_slice(&[8, 2, 0, 0, 0]);
    bytes.extend_from_slice(&(13u32).to_be_bytes());
    bytes.extend_from_slice(&header);
    bytes.extend_from_slice(&crc32(&header).to_be_bytes());
    bytes.extend_from_slice(&0u32.to_be_bytes());
    bytes.extend_from_slice(b"IDAT");
    bytes.extend_from_slice(&crc32(b"IDAT").to_be_bytes());
    bytes.extend_from_slice(&0u32.to_be_bytes());
    bytes.extend_from_slice(b"IEND");
    bytes.extend_from_slice(&crc32(b"IEND").to_be_bytes());
    bytes
}

fn png_bytes(width: u32, height: u32, seed: u8) -> Vec<u8> {
    let image = RgbImage::from_fn(width, height, |x, y| {
        Rgb([seed, (x % 256) as u8, (y % 256) as u8])
    });
    let mut output = Cursor::new(Vec::new());
    image
        .write_to(&mut output, ImageFormat::Png)
        .expect("encode png fixture");
    output.into_inner()
}

fn bmp_bytes(width: u32, height: u32) -> Vec<u8> {
    let image = RgbImage::from_fn(width, height, |x, y| {
        Rgb([(x % 256) as u8, (y % 256) as u8, 64])
    });
    let mut output = Cursor::new(Vec::new());
    image
        .write_to(&mut output, ImageFormat::Bmp)
        .expect("encode bmp fixture");
    output.into_inner()
}

fn write(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).expect("write fixture");
    path
}

#[test]
fn scan_keeps_natural_order_and_excludes_cover() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), "page 10.png", &png_bytes(2, 2, 10));
    write(dir.path(), "page 2.png", &png_bytes(2, 2, 2));
    write(dir.path(), "Cover.png", &png_bytes(2, 2, 9));
    write(dir.path(), "notes.txt", b"not a page");
    let images = ImageDirAdapter::new()
        .scan(dir.path())
        .expect("scan img_dir");
    let names: Vec<String> = images
        .pages
        .iter()
        .map(|page| file_name_lossy(page))
        .collect();
    assert_eq!(names, ["page 2.png", "page 10.png"]);
    assert_eq!(images.page_count(), 2);
    assert_eq!(
        images.cover.as_deref().map(file_name_lossy).as_deref(),
        Some("Cover.png")
    );
}

#[test]
fn scan_requires_at_least_two_sequential_images() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), "only.png", &png_bytes(2, 2, 1));
    write(dir.path(), "Cover.png", &png_bytes(2, 2, 1));
    let error = ImageDirAdapter::new()
        .scan(dir.path())
        .expect_err("one page must not form a work");
    assert!(matches!(error, FormatError::InvalidData(_)), "{error}");
}

#[test]
fn single_image_file_is_a_one_page_work() {
    let dir = TempDir::new().unwrap();
    let path = write(dir.path(), "solo.png", &png_bytes(3, 2, 1));
    let images = ImageDirAdapter::new().scan(&path).expect("single image");
    assert_eq!(images.page_count(), 1);
    assert_eq!(images.cover.as_deref(), Some(path.as_path()));
}

#[tokio::test]
async fn inspect_reports_pages_cover_and_title() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), "001.png", &png_bytes(4, 4, 1));
    write(dir.path(), "002.png", &png_bytes(4, 4, 2));
    write(dir.path(), "Cover.png", &png_bytes(8, 8, 3));
    let work = ImageDirAdapter::new()
        .inspect(dir.path())
        .await
        .expect("inspect img_dir");
    assert_eq!(work.format_id, "img_dir");
    assert_eq!(work.pipeline, RenderPipeline::Pages);
    assert_eq!(work.page_count, 2);
    assert_eq!(work.title, file_name_lossy(dir.path()));
    let cover = work.cover.expect("cover");
    assert_eq!(cover.mime, MIME_PNG);
    assert!(cover.bytes.starts_with(b"\x89PNG"));
}

#[tokio::test]
async fn read_page_serves_native_and_transcodes_webp() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), "001.png", &png_bytes(6, 4, 1));
    write(dir.path(), "002.bmp", &bmp_bytes(6, 4));
    let id = "work";
    let record = WorkRecord::new(id, "img_dir", RenderPipeline::Pages, dir.path());

    let native = ImageDirAdapter::new()
        .read_page(&record, 0, &AcceptCaps::browser())
        .await
        .expect("page 1");
    assert_eq!(native.mime, MIME_PNG);
    assert_eq!((native.width, native.height), (6, 4));
    assert_eq!(native.page_count, 2);

    // BMP is not in the browser baseline MIME set, so it is transcoded.
    let webp = ImageDirAdapter::new()
        .read_page(&record, 1, &AcceptCaps::browser())
        .await
        .expect("page 2");
    assert_eq!(webp.mime, MIME_WEBP);
    assert!(webp.bytes.starts_with(b"RIFF"));
    let decoded = image::load_from_memory(&webp.bytes).expect("webp decode");
    assert_eq!((decoded.width(), decoded.height()), (6, 4));
}

#[test]
fn accept_without_webp_or_png_falls_back_to_jpeg() {
    let dir = TempDir::new().unwrap();
    let path = write(dir.path(), "page.bmp", &bmp_bytes(5, 3));
    let bytes = std::fs::read(&path).unwrap();
    let accept = AcceptCaps {
        webp: false,
        png: false,
        jpeg: true,
        ..AcceptCaps::browser()
    };
    let rendered = render_page_bytes(&bytes, "page.bmp", &accept).expect("jpeg transcode");
    assert_eq!(rendered.mime, MIME_JPEG);
    assert!(rendered.bytes.starts_with(&[0xff, 0xd8, 0xff]));
    assert_eq!((rendered.width, rendered.height), (5, 3));
}

#[test]
fn oversized_native_page_is_downscaled_to_accept_edge() {
    let dir = TempDir::new().unwrap();
    let path = write(dir.path(), "big.png", &png_bytes(400, 200, 1));
    let bytes = std::fs::read(&path).unwrap();
    let accept = AcceptCaps {
        max_edge: 100,
        ..AcceptCaps::browser()
    };
    let rendered = render_page_bytes(&bytes, "big.png", &accept).expect("downscale");
    assert_eq!(rendered.mime, MIME_WEBP);
    assert_eq!((rendered.width, rendered.height), (100, 50));
}

#[test]
fn decode_bomb_dimensions_are_rejected_before_allocation() {
    let bytes = broken_png(MAX_DECODE_EDGE + 1, 100);
    let error = render_page_bytes(&bytes, "bomb.png", &AcceptCaps::browser())
        .expect_err("oversized png must be rejected");
    assert!(matches!(error, FormatError::TooLarge(_)), "{error}");
}

#[test]
fn invalid_jxl_page_reports_typed_decode_error() {
    let error = render_page_bytes(
        b"not a jpeg xl codestream",
        "page.jxl",
        &AcceptCaps::browser(),
    )
    .expect_err("invalid jxl");
    assert!(
        matches!(
            error,
            FormatError::InvalidData(_) | FormatError::Unsupported(_)
        ),
        "{error}"
    );
    assert!(is_page_image_name("page.jxl"));
    assert_eq!(image_mime_for_name("page.JXL"), Some(MIME_JXL));
}

#[test]
fn tile_cache_evicts_least_recently_used() {
    let cache = TileCache::new(100);
    let tile = |len: usize| Tile {
        bytes: Arc::new(vec![0u8; len]),
        mime: MIME_PNG,
        width: 1,
        height: 1,
    };
    cache.insert("a".to_owned(), tile(60));
    cache.insert("b".to_owned(), tile(60));
    assert_eq!(cache.resident_bytes(), 60);
    assert_eq!(cache.len(), 1);
    assert!(
        cache.get("a").is_none(),
        "first insertion is the eviction victim"
    );
    assert!(cache.get("b").is_some());
    cache.insert("c".to_owned(), tile(60));
    assert_eq!(cache.len(), 1);
    assert!(cache.get("b").is_none());
    assert!(cache.get("c").is_some());
}

#[test]
fn file_name_and_mime_helpers() {
    assert!(is_page_image_name("a.JPEG"));
    assert!(!is_page_image_name("a.txt"));
    assert!(!is_page_image_name("no-extension"));
    assert_eq!(
        sniff_image_mime(b"\x89PNG\r\n\x1a\nrest", "x.bin"),
        MIME_PNG
    );
    assert_eq!(sniff_image_mime(b"", "x.webp"), MIME_WEBP);
    assert_eq!(
        sniff_image_mime(b"???", "x.bin"),
        "application/octet-stream"
    );
}
