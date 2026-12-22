//! End-to-end cover pipeline tests: image-bomb rejection, source capping,
//! thumbnail dimensions/format, atomicity, RAII claim dedup and palette output.

use super::*;
use std::io::Cursor;

use crate::crypto::sha256_hex;
use image::{ImageFormat, Rgb, RgbImage};
use luthesca_theme::SourceMode;

fn solid_png(width: u32, height: u32, color: [u8; 3]) -> Vec<u8> {
    let image = RgbImage::from_pixel(width, height, Rgb(color));
    let mut bytes = Vec::new();
    image
        .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
        .expect("encode synthetic png");
    bytes
}

/// Standard CRC-32/ISO-HDLC used by PNG chunks (no extra crate dependency).
fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB_88320 & mask);
        }
    }
    !crc
}

/// A PNG declaring 20000x20000 in its IHDR chunk, with a valid header CRC
/// and no pixel data: header probing succeeds, full decode never occurs.
fn image_bomb_png(width: u32, height: u32) -> Vec<u8> {
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    bytes.extend_from_slice(&13u32.to_be_bytes());
    bytes.extend_from_slice(b"IHDR");
    bytes.extend_from_slice(&ihdr);
    let mut ihdr_crc = b"IHDR".to_vec();
    ihdr_crc.extend_from_slice(&ihdr);
    bytes.extend_from_slice(&crc32(&ihdr_crc).to_be_bytes());
    // Empty IDAT: header probing stops right after seeing it; the missing
    // pixel data is never reached because the guard rejects the dimensions.
    bytes.extend_from_slice(&0u32.to_be_bytes());
    bytes.extend_from_slice(b"IDAT");
    bytes.extend_from_slice(&crc32(b"IDAT").to_be_bytes());
    bytes.extend_from_slice(&0u32.to_be_bytes());
    bytes.extend_from_slice(b"IEND");
    bytes.extend_from_slice(&crc32(b"IEND").to_be_bytes());
    bytes
}

#[test]
fn image_bomb_over_8192_px_is_rejected_before_decode() {
    let bomb = image_bomb_png(20000, 20000);
    // The header is readable, so this is a real guard rejection, not a parse
    // failure: exactly the T4 20000x20000 cover threat.
    assert_eq!(probe_dimensions(&bomb).expect("probe bomb"), (20000, 20000));
    match build_cover(
        &CoverSource::new("bomb", bomb, Some("image/jpeg".into())),
        &CoverOptions::default(),
    ) {
        Err(CoverError::TooLarge {
            width,
            height,
            limit,
        }) => {
            assert_eq!((width, height, limit), (20000, 20000, MAX_SOURCE_EDGE));
        }
        other => panic!("expected TooLarge, got {other:?}"),
    }
    assert!(matches!(
        guard_dimensions(&solid_png(8193, 1, [0, 0, 0])),
        Err(CoverError::TooLarge { .. })
    ));
    assert!(guard_dimensions(&solid_png(8192, 1, [0, 0, 0])).is_ok());
}

#[test]
fn valid_cover_yields_sha256_hash_and_bounded_thumbnail() {
    let source = CoverSource::new(
        "work-1",
        solid_png(640, 480, [200, 30, 40]),
        Some("image/png".into()),
    );
    let art = build_cover(&source, &CoverOptions::default()).expect("cover art");
    assert_eq!(art.hash, sha256_hex(&source.bytes));
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!((art.width, art.height), (640, 480));
    assert_eq!(art.mime, "image/png");
    assert_eq!((art.thumb_width, art.thumb_height), (320, 240));
    assert_eq!(art.thumb_format, ThumbFormat::Jpeg);
    let thumb = image::load_from_memory_with_format(&art.thumb_bytes, ImageFormat::Jpeg)
        .expect("decode jpeg thumbnail");
    assert_eq!((thumb.width(), thumb.height()), (320, 240));
    assert!(art.source_file_name().ends_with(".png"));
    assert!(art.thumb_file_name().ends_with(".jpg"));
}

#[test]
fn oversize_but_within_guard_is_capped_to_4096() {
    let source = CoverSource::new("wide", solid_png(4200, 16, [0, 200, 0]), None);
    let art = build_cover(&source, &CoverOptions::default()).expect("cover art");
    assert!(art.width <= MAX_STORED_EDGE && art.height <= MAX_STORED_EDGE);
    assert_eq!(art.width, MAX_STORED_EDGE);
    assert_eq!(art.mime, "image/webp");
    assert_ne!(
        art.source_bytes, source.bytes,
        "oversized source must be re-encoded"
    );
    let stored = image::load_from_memory(&art.source_bytes).expect("decode capped source");
    assert!(stored.width() <= MAX_STORED_EDGE && stored.height() <= MAX_STORED_EDGE);
}

#[test]
fn webp_negotiation_and_encoding() {
    assert_eq!(ThumbFormat::negotiate(true, true), Some(ThumbFormat::WebP));
    assert_eq!(ThumbFormat::negotiate(false, true), Some(ThumbFormat::Jpeg));
    assert_eq!(ThumbFormat::negotiate(false, false), None);
    let options = CoverOptions {
        thumb_format: ThumbFormat::WebP,
        ..CoverOptions::default()
    };
    let art = build_cover(
        &CoverSource::new("w", solid_png(640, 480, [10, 20, 30]), None),
        &options,
    )
    .expect("webp art");
    assert_eq!(art.thumb_format, ThumbFormat::WebP);
    let thumb = image::load_from_memory_with_format(&art.thumb_bytes, ImageFormat::WebP)
        .expect("decode webp thumbnail");
    assert_eq!((thumb.width(), thumb.height()), (320, 240));
}

#[test]
fn palette_comes_from_the_shared_theme_crate() {
    let source = CoverSource::new("palette", solid_png(400, 400, [204, 34, 34]), None);
    let options = CoverOptions::default();
    let art = build_cover(&source, &options).expect("palette art");
    let palette = &art.palette;
    assert_eq!(palette.seeds.len(), SourceMode::ALL.len());
    assert!(palette.seeds.iter().any(|seed| seed.mode == "dominant"));
    assert!(palette.seeds.iter().any(|seed| seed.mode == "colorful"));
    assert!(
        palette
            .seeds
            .iter()
            .all(|seed| seed.engine == "seed-v1" && seed.seed != 0)
    );

    let color = &palette.color;
    assert_eq!(
        color.variant, "tonal_spot",
        "a saturated red resolves Smart to a chromatic variant"
    );
    assert_eq!(color.spec, "dms");
    assert_eq!(color.generator, options.generator());
    assert!(color.generator.contains("dms"));
    for json in [&color.dark_json, &color.light_json] {
        let map: std::collections::BTreeMap<String, String> =
            serde_json::from_str(json).expect("palette json");
        assert_eq!(map.len(), luthesca_theme::ROLE_COUNT);
        assert!(
            map.values()
                .all(|hex| hex.starts_with('#') && hex.len() == 7)
        );
    }
    // Same bytes + same options => identical palette (cache-friendly).
    let again = build_cover(&source, &options).expect("repeat");
    assert_eq!(again.palette, art.palette);
}

#[test]
fn unsupported_payloads_are_rejected_cleanly() {
    assert!(matches!(
        build_cover(
            &CoverSource::new("empty", Vec::new(), None),
            &CoverOptions::default()
        ),
        Err(CoverError::Empty)
    ));
    assert!(matches!(
        build_cover(
            &CoverSource::new("garbage", b"not an image".to_vec(), None),
            &CoverOptions::default()
        ),
        Err(CoverError::Probe(_) | CoverError::UnsupportedFormat)
    ));
    assert_eq!(
        probe_dimensions(&solid_png(4, 4, [1, 2, 3])).expect("probe"),
        (4, 4)
    );
}

#[test]
fn write_atomic_replaces_without_leaving_temp_files() {
    let directory = tempfile::tempdir().expect("tempdir");
    write_atomic(directory.path(), "thumb.jpg", b"first").expect("first write");
    write_atomic(directory.path(), "thumb.jpg", b"second").expect("second write");
    assert_eq!(
        std::fs::read(directory.path().join("thumb.jpg")).expect("read"),
        b"second"
    );
    let leftovers: Vec<_> = std::fs::read_dir(directory.path())
        .expect("list")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".tmp"))
        .collect();
    assert!(leftovers.is_empty(), "temp files leaked: {leftovers:?}");
}

#[tokio::test]
async fn thumbnail_generation_is_atomic_under_concurrency() {
    let directory = tempfile::tempdir().expect("tempdir");
    let dir = directory.path().to_path_buf();
    let handles: Vec<_> = (0..4u8)
        .map(|index| {
            let dir = dir.clone();
            std::thread::spawn(move || {
                let payload = vec![index; 4096 + usize::from(index)];
                write_atomic(&dir, "thumb.jpg", &payload).expect("atomic write");
            })
        })
        .collect();
    for handle in handles {
        handle.join().expect("writer thread");
    }
    let written = std::fs::read(dir.join("thumb.jpg")).expect("read winner");
    assert!(
        (4096..=4100).contains(&written.len()),
        "a complete write must win"
    );
    assert!(written.iter().all(|byte| *byte == written[0]));
    let names: Vec<String> = std::fs::read_dir(&dir)
        .expect("list")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names.len(), 1, "only the final file may remain: {names:?}");
}

#[tokio::test]
async fn claim_dedupes_concurrent_cover_jobs() {
    let key = "cover:claim-concurrency-test";
    let first = claim_cover(key).expect("first claim wins");
    assert!(cover_in_flight(key));
    assert!(claim_cover(key).is_none(), "second concurrent claim loses");
    assert_eq!(first.key(), key);
    drop(first);
    assert!(!cover_in_flight(key));
    // The RAII guard releases the key when its owner drops (or panics).
    let first = claim_cover("cover:claim-concurrency-test-2").expect("fresh key");
    assert!(claim_cover("cover:claim-concurrency-test-2").is_none());
    drop(first);
    assert!(!cover_in_flight("cover:claim-concurrency-test-2"));
    assert!(claim_cover("cover:claim-concurrency-test-2").is_some());

    // Exactly one of two racing tasks wins.
    use std::sync::Arc;
    use tokio::sync::Barrier;
    // Both tasks attempt while the winner still holds its RAII claim.
    let barrier = Arc::new(Barrier::new(3));
    let mut tasks = Vec::new();
    for _ in 0..2 {
        let barrier = Arc::clone(&barrier);
        tasks.push(tokio::spawn(async move {
            barrier.wait().await;
            let claim = claim_thumbnail("thumb:race");
            let won = claim.is_some();
            barrier.wait().await;
            drop(claim);
            won
        }));
    }
    barrier.wait().await;
    barrier.wait().await;
    let mut winners = 0;
    for task in tasks {
        if task.await.expect("claim task") {
            winners += 1;
        }
    }
    assert_eq!(winners, 1, "exactly one racing task may win");

    // A pipeline call must report, not duplicate, an in-flight job.
    let directory = tempfile::tempdir().expect("tempdir");
    let store = CoverStore::new(
        directory.path().join("covers"),
        directory.path().join("thumbs"),
    )
    .expect("store");
    let source = CoverSource::new("pipeline-key", solid_png(64, 64, [9, 9, 9]), None);
    let held = claim_cover("pipeline-key").expect("hold claim");
    match process_cover(&store, source.clone(), &CoverOptions::default()).await {
        Err(CoverError::AlreadyInFlight(key)) => assert_eq!(key, "pipeline-key"),
        other => panic!("expected AlreadyInFlight, got {other:?}"),
    }
    drop(held);
    let stored = process_cover(&store, source, &CoverOptions::default())
        .await
        .expect("claimed after release");
    assert!(stored.source_path.is_file() && stored.thumb_path.is_file());
}

#[tokio::test]
async fn bounded_batch_processes_every_cover() {
    let directory = tempfile::tempdir().expect("tempdir");
    let store = CoverStore::new(
        directory.path().join("covers"),
        directory.path().join("thumbs"),
    )
    .expect("store");
    let sources = (0..4)
        .map(|index| {
            CoverSource::new(
                format!("work-{index}"),
                solid_png(80 + index, 60, [index as u8, 20, 30]),
                None,
            )
        })
        .collect();
    let results = process_all(&store, sources, &CoverOptions::default(), 2).await;
    assert_eq!(results.len(), 4);
    for result in results {
        let stored = result.expect("processed cover");
        assert!(stored.source_path.is_file() && stored.thumb_path.is_file());
        assert!(stored.art.thumb_width <= THUMBNAIL_EDGE);
        assert!(stored.art.thumb_height <= THUMBNAIL_EDGE);
    }
}
