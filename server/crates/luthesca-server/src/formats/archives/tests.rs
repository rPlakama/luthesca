//! In-module fixture tests for the comic archive adapters (synthetic fixtures).

use super::cache::{cache_key, sanitize_key};
use super::*;
use image::{ImageFormat, Rgb, RgbImage};
use std::io::{Cursor, Write};
use tempfile::TempDir;

fn png_bytes(seed: u8) -> Vec<u8> {
    let image = RgbImage::from_fn(4, 3, |x, y| Rgb([seed, (x % 256) as u8, (y % 256) as u8]));
    let mut output = Cursor::new(Vec::new());
    image
        .write_to(&mut output, ImageFormat::Png)
        .expect("png fixture");
    output.into_inner()
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = flate2::Crc::new();
    crc.update(bytes);
    crc.sum()
}

fn rar_block(block_type: u8, body: &[u8]) -> Vec<u8> {
    let mut raw = vec![block_type];
    raw.extend_from_slice(&0u16.to_le_bytes());
    raw.extend_from_slice(&u16::try_from(7 + body.len()).unwrap().to_le_bytes());
    raw.extend_from_slice(body);
    let mut block = Vec::new();
    block.extend_from_slice(&u16::try_from(crc32(&raw) & 0xffff).unwrap().to_le_bytes());
    block.extend_from_slice(&raw);
    block
}

fn rar4_archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut archive = vec![0x52, 0x61, 0x72, 0x21, 0x1a, 0x07, 0x00];
    archive.extend_from_slice(&rar_block(0x73, &[0u8; 6]));
    for (name, data) in entries {
        let size = u32::try_from(data.len()).unwrap();
        let mut body = Vec::new();
        body.extend_from_slice(&size.to_le_bytes());
        body.extend_from_slice(&size.to_le_bytes());
        body.push(3);
        body.extend_from_slice(&crc32(data).to_le_bytes());
        body.extend_from_slice(&0x5a1f_2c00u32.to_le_bytes());
        body.push(20);
        body.push(0x30);
        body.extend_from_slice(&u16::try_from(name.len()).unwrap().to_le_bytes());
        body.extend_from_slice(&0x20u32.to_le_bytes());
        body.extend_from_slice(name.as_bytes());
        archive.extend_from_slice(&rar_block(0x74, &body));
        archive.extend_from_slice(data);
    }
    archive.extend_from_slice(&rar_block(0x7b, &[]));
    archive
}

fn zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in entries {
        writer
            .start_file(*name, zip::write::SimpleFileOptions::default())
            .expect("zip entry");
        writer.write_all(data).expect("zip bytes");
    }
    writer.finish().expect("zip finish").into_inner()
}

fn tar_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for (name, data) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_size(u64::try_from(data.len()).unwrap());
        header.set_mode(0o644);
        header.set_cksum();
        builder
            .append_data(&mut header, *name, *data)
            .expect("tar entry");
    }
    builder.finish().expect("tar finish");
    builder.into_inner().expect("tar bytes")
}

fn fixture(dir: &TempDir, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.path().join(name);
    std::fs::write(&path, bytes).expect("fixture write");
    path
}

fn adapter(dir: &TempDir) -> ArchiveAdapter {
    ArchiveAdapter::with_budget(dir.path().join("unpacked"), 1024).expect("adapter")
}

#[tokio::test]
async fn cbz_natural_order_comic_info_pages_and_slip() {
    let dir = TempDir::new().unwrap();
    let comic = b"<ComicInfo><Title>Volume 1</Title><Series>Saga</Series><Number>2</Number><Writer>Ada</Writer></ComicInfo>";
    let path = fixture(
        &dir,
        "vol.cbz",
        &zip_bytes(&[
            ("Ch. 10.png", &png_bytes(10)),
            ("Ch. 2.png", &png_bytes(2)),
            ("ComicInfo.xml", comic),
        ]),
    );
    let archive = probe(&path).expect("probe cbz");
    let order: Vec<&str> = archive
        .pages
        .iter()
        .map(|page| page.name.as_str())
        .collect();
    assert_eq!(order, ["Ch. 2.png", "Ch. 10.png"]);
    let info = archive.comic_info.expect("comic info");
    assert_eq!(info.title.as_deref(), Some("Volume 1"));
    assert_eq!(info.writer.as_deref(), Some("Ada"));
    let adapter = adapter(&dir);
    let work = adapter.inspect(&path).await.expect("inspect");
    assert_eq!((work.format_id, work.page_count), ("cbz", 2));
    assert_eq!(work.author.as_deref(), Some("Ada"));
    assert!(work.cover.is_some());
    let record = WorkRecord::new("w", "cbz", RenderPipeline::Pages, &path);
    let page = adapter
        .read_page(&record, 1, &AcceptCaps::browser())
        .await
        .expect("page");
    assert_eq!(page.mime, crate::formats::MIME_PNG);
    assert_eq!((page.width, page.height), (4, 3));
    assert!(matches!(
        adapter.read_page(&record, 5, &AcceptCaps::browser()).await,
        Err(FormatError::PageOutOfRange { .. })
    ));
    let slip = fixture(&dir, "slip.cbz", &zip_bytes(&[("../evil.png", b"x")]));
    assert!(matches!(probe(&slip), Err(FormatError::PathTraversal(_))));
    assert!(validate_entry_name("/etc/passwd").is_err());
    assert!(validate_entry_name("C:/evil").is_err());
    assert!(validate_entry_name("a\0b").is_err());
    assert!(validate_entry_name("nested/ok.png").is_ok());
}

#[tokio::test]
async fn cbt_tar_pages_are_read_by_scan() {
    let dir = TempDir::new().unwrap();
    let path = fixture(
        &dir,
        "vol.tar",
        &tar_bytes(&[("001.png", &png_bytes(1)), ("002.png", &png_bytes(2))]),
    );
    let adapter = adapter(&dir);
    let work = adapter.inspect(&path).await.expect("inspect tar");
    assert_eq!((work.format_id, work.page_count), ("cbt", 2));
    let record = WorkRecord::new("t", "cbt", RenderPipeline::Pages, &path);
    let page = adapter
        .read_page(&record, 1, &AcceptCaps::browser())
        .await
        .expect("tar page");
    assert_eq!(page.mime, crate::formats::MIME_PNG);
}

#[tokio::test]
async fn cb7_sevenz_unpacks_once() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("vol.cb7");
    let mut writer = sevenz_rust2::ArchiveWriter::create(&path).expect("7z writer");
    for seed in [1u8, 2] {
        let data = png_bytes(seed);
        writer
            .push_archive_entry(
                sevenz_rust2::ArchiveEntry::new_file(&format!("00{seed}.png")),
                Some(data.as_slice()),
            )
            .expect("7z entry");
    }
    writer.finish().expect("7z finish");
    let adapter = adapter(&dir);
    let work = adapter.inspect(&path).await.expect("inspect 7z");
    assert_eq!((work.format_id, work.page_count), ("cb7", 2));
    let record = WorkRecord::new("s", "cb7", RenderPipeline::Pages, &path);
    adapter
        .read_page(&record, 0, &AcceptCaps::browser())
        .await
        .expect("7z page");
    assert_eq!(adapter.cache().resident_works(), 1);
    assert!(adapter.cache().resident_bytes() > 0);
    adapter
        .read_page(&record, 1, &AcceptCaps::browser())
        .await
        .expect("cached page");

    // Simulate a concurrent work evicting this one from the hot cache: the
    // page read must re-unpack instead of failing with ENOENT.
    for index in 0..4u32 {
        let staging = adapter.cache().begin().expect("staging");
        std::fs::create_dir_all(staging.join("pages")).expect("page dir");
        std::fs::write(
            staging.join("pages").join(page_file_name(index)),
            vec![0u8; 1024],
        )
        .expect("dummy page");
        adapter
            .cache()
            .commit(&format!("evict-{index}"), &staging, 1024)
            .expect("dummy commit");
    }
    adapter
        .read_page(&record, 0, &AcceptCaps::browser())
        .await
        .expect("re-unpack after eviction");
}

#[tokio::test]
async fn cbr_rar_synthetic_archive_reads_pages() {
    let dir = TempDir::new().unwrap();
    let first = png_bytes(7);
    let second = png_bytes(8);
    let path = fixture(
        &dir,
        "vol.cbr",
        &rar4_archive(&[("Ch. 1.png", &first), ("Ch. 2.png", &second)]),
    );
    let adapter = adapter(&dir);
    let work = adapter.inspect(&path).await.expect("inspect cbr");
    assert_eq!((work.format_id, work.page_count), ("cbr", 2));
    let record = WorkRecord::new("r", "cbr", RenderPipeline::Pages, &path);
    adapter
        .read_page(&record, 0, &AcceptCaps::browser())
        .await
        .expect("cbr page 0");
    let page = adapter
        .read_page(&record, 1, &AcceptCaps::browser())
        .await
        .expect("cbr page 1");
    assert_eq!(page.mime, crate::formats::MIME_PNG);
    assert_eq!(adapter.cache().resident_works(), 1);
}

#[tokio::test]
async fn container_magic_overrides_extension() {
    let dir = TempDir::new().unwrap();
    let first = png_bytes(1);

    // RAR bytes behind a `.cbz` name (scanner classifies by magic -> cbr).
    let rar_path = fixture(
        &dir,
        "vol.cbz",
        &rar4_archive(&[("Ch. 1.png", &first), ("Ch. 2.png", &png_bytes(2))]),
    );
    let archive = probe(&rar_path).expect("probe magic rar");
    assert_eq!(archive.kind, ArchiveKind::Rar);
    let adapter = adapter(&dir);
    let record = WorkRecord::new("magic-1", "cbr", RenderPipeline::Pages, &rar_path);
    let page = adapter
        .read_page(&record, 0, &AcceptCaps::browser())
        .await
        .expect("rar page served from a .cbz-named file");
    assert_eq!(page.mime, crate::formats::MIME_PNG);

    // 7z bytes behind a `.zip` name (scanner classifies by magic -> cb7).
    let sevenz_path = dir.path().join("vol.zip");
    let mut writer = sevenz_rust2::ArchiveWriter::create(&sevenz_path).expect("7z writer");
    writer
        .push_archive_entry(
            sevenz_rust2::ArchiveEntry::new_file("001.png"),
            Some(first.as_slice()),
        )
        .expect("7z entry");
    writer.finish().expect("7z finish");
    let archive = probe(&sevenz_path).expect("probe magic 7z");
    assert_eq!(archive.kind, ArchiveKind::SevenZ);
    let record = WorkRecord::new("magic-2", "cb7", RenderPipeline::Pages, &sevenz_path);
    adapter
        .read_page(&record, 0, &AcceptCaps::browser())
        .await
        .expect("7z page served from a .zip-named file");
}

#[test]
fn bomb_ratio_is_rejected_before_decompression() {
    let dir = TempDir::new().unwrap();
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    writer
        .start_file("bomb.png", zip::write::SimpleFileOptions::default())
        .expect("bomb start");
    let zeros = [0u8; STREAM_CHUNK];
    for _ in 0..128 {
        writer.write_all(&zeros).expect("bomb zeros");
    }
    let bytes = writer.finish().expect("bomb finish").into_inner();
    let path = fixture(&dir, "bomb.cbz", &bytes);
    assert!(matches!(probe(&path), Err(FormatError::TooLarge(_))));
    assert!(matches!(
        check_entry_limits("page.png", MAX_PAGE_ENTRY_BYTES + 1, 1),
        Err(FormatError::TooLarge(_))
    ));
    assert!(matches!(
        check_entry_limits("ComicInfo.xml", MAX_META_ENTRY_BYTES + 1, 1),
        Err(FormatError::TooLarge(_))
    ));
}

#[test]
fn hot_cache_evicts_lru_and_keys_are_safe() {
    let dir = TempDir::new().unwrap();
    let cache = HotUnpackCache::new(dir.path().join("unpacked"), 100).expect("cache");
    for (key, bytes) in [("first", 60u64), ("second", 60u64)] {
        let staging = cache.begin().expect("begin");
        std::fs::create_dir_all(staging.join(PAGE_DIR)).expect("page dir");
        std::fs::write(
            staging.join(PAGE_DIR).join(page_file_name(0)),
            vec![0u8; 60],
        )
        .expect("page bytes");
        cache.commit(key, &staging, bytes).expect("commit");
    }
    assert_eq!((cache.resident_bytes(), cache.resident_works()), (60, 1));
    assert!(!cache.contains("first"));
    assert!(cache.contains("second"));
    let path = fixture(&dir, "a b.cbz", b"data");
    let key = cache_key(&path).expect("key");
    assert_eq!(key, cache_key(&path).expect("stable key"));
    assert!(key.chars().all(|character| character.is_ascii_hexdigit()));
    assert!(!sanitize_key("../weird key").contains(".."));
    std::fs::write(&path, b"changed").expect("rewrite");
    assert_ne!(key, cache_key(&path).expect("changed key"));
}

#[test]
fn malformed_archives_and_comic_info_helpers() {
    let dir = TempDir::new().unwrap();
    let broken = fixture(&dir, "broken.cbr", b"Rar!\x1a\x07\x00garbage");
    assert!(matches!(probe(&broken), Err(FormatError::InvalidData(_))));
    let text = fixture(&dir, "plain.txt", b"hi");
    assert!(matches!(probe(&text), Err(FormatError::Unsupported(_))));
    assert_eq!(ArchiveKind::from_extension("ZIP"), Some(ArchiveKind::Zip));
    let info = parse_comic_info(
        b"<ComicInfo><Title>A &amp; B</Title><X>y</X><Writer>W</Writer></ComicInfo>",
    );
    assert_eq!(info.title.as_deref(), Some("A & B"));
    assert_eq!(info.writer.as_deref(), Some("W"));
}

#[tokio::test]
async fn comic_info_genre_tags_language_and_cleaned_fallback_title() {
    let dir = TempDir::new().unwrap();
    let comic = b"<ComicInfo><Title>Cap\xC3\xADtulo 1</Title><Series>Tokyo Ghoul</Series>\
<Number>1</Number><Writer>Sui Ishida</Writer>\
<Genre>Horror, Supernatural, Drama</Genre>\
<Tags>Seinen; Mature</Tags>\
<Language>ES</Language></ComicInfo>";
    let path = fixture(
        &dir,
        "Tokyo Ghoul - Capitulo 1 [ShadowCam].cbz",
        &zip_bytes(&[("001.png", &png_bytes(1)), ("ComicInfo.xml", comic)]),
    );
    let work = adapter(&dir)
        .inspect(&path)
        .await
        .expect("inspect enriched");
    assert_eq!(work.title, "Capítulo 1");
    assert_eq!(
        work.tags,
        [
            "Horror".to_string(),
            "Supernatural".to_string(),
            "Drama".to_string(),
            "Seinen".to_string(),
            "Mature".to_string()
        ]
    );
    // Declared language is normalized to a lowercase-ish tag.
    assert_eq!(work.language.as_deref(), Some("es"));

    // Metadata-free archives fall back to the documented cleaned stem.
    let fallback = fixture(
        &dir,
        "Blood on the Tracks v01 (2020) (Digital) (LuCaZ).cbz",
        &zip_bytes(&[("001.png", &png_bytes(2))]),
    );
    let work = adapter(&dir)
        .inspect(&fallback)
        .await
        .expect("inspect fallback");
    assert_eq!(work.title, "Blood on the Tracks v01");
    assert!(work.tags.is_empty());
    assert_eq!(work.language, None);
}

#[tokio::test]
async fn cbr_rar_probes_comic_info_and_extracts_first_page_cover() {
    let dir = TempDir::new().unwrap();
    let first = png_bytes(11);
    let comic = b"<ComicInfo><Title>RAR Chapter 1</Title><Series>JoJolion</Series>\
<Number>3</Number><Writer>Hirohiko Araki</Writer>\
<Genre>Action, Mystery</Genre><Language>pt-BR</Language></ComicInfo>";
    let path = fixture(
        &dir,
        "JoJolion - Vol. 03 [Caps. 010 - 013].cbr",
        &rar4_archive(&[
            ("ComicInfo.xml", comic),
            ("Ch. 1.png", &first),
            ("Ch. 2.png", &png_bytes(12)),
        ]),
    );
    let work = adapter(&dir)
        .inspect(&path)
        .await
        .expect("inspect cbr extras");
    assert_eq!(work.format_id, "cbr");
    assert_eq!(work.title, "RAR Chapter 1");
    assert_eq!(work.series_title.as_deref(), Some("JoJolion"));
    assert_eq!(work.series_order, Some(3.0));
    assert_eq!(work.author.as_deref(), Some("Hirohiko Araki"));
    assert_eq!(work.tags, ["Action".to_string(), "Mystery".to_string()]);
    assert_eq!(work.language.as_deref(), Some("pt-br"));
    let cover = work.cover.expect("cbr cover extracted from the first page");
    assert_eq!(cover.mime, crate::formats::MIME_PNG);
    assert_eq!(cover.bytes, first);
}

// ---------------------------------------------------------------------------
// Bounded probe cache (reader latency): caps, eviction, change invalidation
// and behavior equivalence with the uncached listing path.
// ---------------------------------------------------------------------------

/// A CBZ fixture with `count` deterministic raster pages.
fn cbz_with_pages(count: u8) -> Vec<u8> {
    let pages: Vec<(String, Vec<u8>)> = (0..count)
        .map(|index| (format!("{index:03}.png"), png_bytes(index)))
        .collect();
    let refs: Vec<(&str, &[u8])> = pages
        .iter()
        .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
        .collect();
    zip_bytes(&refs)
}

fn page_record(path: &Path) -> WorkRecord {
    WorkRecord::new("w", "cbz", RenderPipeline::Pages, path)
}

#[tokio::test]
async fn probe_cache_serves_repeated_page_reads_and_matches_uncached_probe() {
    let dir = TempDir::new().unwrap();
    let path = fixture(&dir, "vol.cbz", &cbz_with_pages(3));
    let adapter =
        ArchiveAdapter::with_probe_cache_caps(dir.path().join("unpacked"), 1024, 8, 1 << 20)
            .expect("adapter");
    assert_eq!(adapter.probe_cache_stats().misses, 0, "cold cache");

    let record = page_record(&path);
    let first = adapter
        .read_page(&record, 0, &AcceptCaps::browser())
        .await
        .expect("page 0");
    let cold = adapter.probe_cache_stats();
    assert_eq!(
        (cold.misses, cold.hits),
        (1, 0),
        "one listing on a cold read"
    );
    assert_eq!(first.page_count, 3);

    let second = adapter
        .read_page(&record, 1, &AcceptCaps::browser())
        .await
        .expect("page 1");
    let warm = adapter.probe_cache_stats();
    assert_eq!(
        (warm.misses, warm.hits),
        (1, 1),
        "second read reuses the probe"
    );
    assert_eq!(second.page_count, 3);

    // The cached probe is exactly what a fresh listing produces.
    let cached = super::cached_probe(&path, &adapter.probes).expect("cached probe");
    let direct = probe(&path).expect("direct probe");
    assert_eq!(*cached, direct, "cache hit equals the miss-path listing");
    assert_eq!(adapter.probe_cache_stats().hits, 2);
}

#[tokio::test]
async fn inspect_seeds_the_probe_cache_for_page_reads() {
    let dir = TempDir::new().unwrap();
    let path = fixture(&dir, "vol.cbz", &cbz_with_pages(2));
    let adapter =
        ArchiveAdapter::with_probe_cache_caps(dir.path().join("unpacked"), 1024, 8, 1 << 20)
            .expect("adapter");
    let inspected = adapter.inspect(&path).await.expect("inspect");
    assert_eq!(inspected.page_count, 2);
    assert_eq!(adapter.probe_cache_stats().misses, 1, "inspect listed once");

    let page = adapter
        .read_page(&page_record(&path), 0, &AcceptCaps::browser())
        .await
        .expect("page 0");
    assert_eq!(page.page_count, 2);
    let stats = adapter.probe_cache_stats();
    assert_eq!(
        (stats.misses, stats.hits),
        (1, 1),
        "page read hits the inspect probe"
    );
}

#[tokio::test]
async fn rewritten_archive_invalidates_the_cached_probe() {
    let dir = TempDir::new().unwrap();
    let path = fixture(&dir, "vol.cbz", &cbz_with_pages(2));
    let adapter =
        ArchiveAdapter::with_probe_cache_caps(dir.path().join("unpacked"), 1024, 8, 1 << 20)
            .expect("adapter");
    let record = page_record(&path);
    let first = adapter
        .read_page(&record, 0, &AcceptCaps::browser())
        .await
        .expect("page 0 before rewrite");
    assert_eq!(first.page_count, 2);

    // Same path, new bytes: a size change is a new version, so the cached probe
    // must not be served for the rewritten container.
    std::fs::write(&path, cbz_with_pages(4)).expect("rewrite cbz");
    let rewritten = adapter
        .read_page(&record, 3, &AcceptCaps::browser())
        .await
        .expect("page 3 after rewrite");
    assert_eq!(rewritten.page_count, 4, "must list the rewritten archive");
    let stats = adapter.probe_cache_stats();
    assert_eq!(stats.misses, 2, "rewrite is a miss");
    assert_eq!(stats.hits, 0);
    assert_eq!(stats.entries, 1, "the stale version of the path is dropped");
}

#[tokio::test]
async fn probe_cache_entry_cap_evicts_lru_and_still_serves_correct_pages() {
    let dir = TempDir::new().unwrap();
    let path_a = fixture(&dir, "a.cbz", &cbz_with_pages(2));
    let path_b = fixture(&dir, "b.cbz", &cbz_with_pages(3));
    let adapter =
        ArchiveAdapter::with_probe_cache_caps(dir.path().join("unpacked"), 1024, 1, 1 << 20)
            .expect("adapter");
    let record_a = page_record(&path_a);
    let record_b = page_record(&path_b);
    adapter
        .read_page(&record_a, 0, &AcceptCaps::browser())
        .await
        .expect("page a0");
    adapter
        .read_page(&record_b, 0, &AcceptCaps::browser())
        .await
        .expect("page b0");
    assert_eq!(adapter.probe_cache_stats().entries, 1, "entry cap holds");
    // `a` was evicted: the read misses, re-lists and returns the same payload.
    let page = adapter
        .read_page(&record_a, 1, &AcceptCaps::browser())
        .await
        .expect("page a1");
    assert_eq!(page.page_count, 2);
    let stats = adapter.probe_cache_stats();
    assert_eq!(stats.misses, 3);
    assert_eq!(stats.entries, 1);
}

#[tokio::test]
async fn removed_archive_is_a_cache_miss_with_the_original_error() {
    let dir = TempDir::new().unwrap();
    let path = fixture(&dir, "vol.cbz", &cbz_with_pages(2));
    let adapter =
        ArchiveAdapter::with_probe_cache_caps(dir.path().join("unpacked"), 1024, 8, 1 << 20)
            .expect("adapter");
    let record = page_record(&path);
    adapter
        .read_page(&record, 0, &AcceptCaps::browser())
        .await
        .expect("page 0");
    std::fs::remove_file(&path).expect("remove fixture");
    let error = adapter
        .read_page(&record, 0, &AcceptCaps::browser())
        .await
        .expect_err("deleted archive cannot be served from a stale probe");
    assert!(
        matches!(error, FormatError::Io(_)),
        "the miss path reports the same I/O error: {error}"
    );
}
