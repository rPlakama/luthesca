//! Tests for the background scan pipeline: warning bounding plus a hermetic
//! end-to-end scan of a synthetic library tree (folder/filename series
//! fallbacks, metadata precedence and series-row enrichment).
//!
//! The integration test drives the real [`execute`] pipeline — `fd` discovery,
//! format adapters, the cover pipeline, the scan writer and the resolved
//! series/order fallbacks — over a temporary tree with generated CBZ/EPUB
//! fixtures, then asserts on the persisted `library.db` rows.

use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sqlx::Row;

use super::*;

#[test]
fn bounded_messages_stay_small() {
    let long = "x".repeat(1000);
    assert_eq!(bounded(&long).chars().count(), 240);
    assert_eq!(bounded("ok"), "ok");
}

// ---------------------------------------------------------------------------
// Synthetic library fixtures
// ---------------------------------------------------------------------------

/// A wired temporary application (databases migrated, temp dirs created).
struct TestDeployment {
    dir: tempfile::TempDir,
    state: AppState,
    services: Arc<Services>,
}

impl TestDeployment {
    async fn new() -> Self {
        let dir = tempfile::tempdir().expect("temporary deployment root");
        let mut config = crate::config::Config::default();
        config.storage.data_dir = dir.path().join("data");
        config.storage.cache_dir = dir.path().join("cache");
        config.storage.covers_dir = dir.path().join("cache/covers");
        config.storage.key_file = dir.path().join("key");
        config.database.library_db = dir.path().join("data/library.db");
        config.database.media_db = dir.path().join("data/media.db");
        for directory in [
            &config.storage.data_dir,
            &config.storage.cache_dir,
            &config.storage.covers_dir,
        ] {
            std::fs::create_dir_all(directory).expect("create deployment directory");
        }
        let paths = crate::db::DbPaths {
            library: config.database.library_db.clone(),
            media: config.database.media_db.clone(),
        };
        let databases = crate::db::Databases::open(paths)
            .await
            .expect("open test databases");
        let secret_key = crate::crypto::SecretKey::load_or_create(&config.storage.key_file)
            .expect("create test secret key");
        let state =
            AppState::new(Arc::new(config), databases, secret_key).expect("build test app state");
        let services = Services::new(&state);
        Self {
            dir,
            state,
            services,
        }
    }

    fn root(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    async fn add_library(&self, id: &str, media_type: &str, root: &Path) {
        let paths_json = serde_json::json!([root.to_string_lossy()]).to_string();
        sqlx::query(
            "INSERT INTO library_roots (id, name, media_type, paths_json, enabled, created_at) \
             VALUES (?1, ?2, ?3, ?4, 1, ?5)",
        )
        .bind(id)
        .bind(id)
        .bind(media_type)
        .bind(paths_json)
        .bind(now_ms())
        .execute(&self.state.databases.library_write)
        .await
        .expect("insert test library root");
    }
}

/// Fail fast instead of hanging if `fd` is not on `PATH` (outside the Nix devShell).
fn fd_available() -> bool {
    std::process::Command::new("fd")
        .arg("--version")
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

/// 48x72 RGBA PNG page/cover fixture with a deterministic gradient.
fn png_bytes() -> Vec<u8> {
    use image::ImageEncoder as _;
    let mut pixels = Vec::with_capacity(48 * 72 * 4);
    for y in 0..72_u32 {
        for x in 0..48_u32 {
            pixels.extend_from_slice(&[(x % 48) as u8, (y % 72) as u8, 200, 255]);
        }
    }
    let mut bytes = Vec::new();
    image::codecs::png::PngEncoder::new(&mut bytes)
        .write_image(&pixels, 48, 72, image::ExtendedColorType::Rgba8)
        .expect("encode fixture PNG");
    bytes
}

/// Writes a two-page `.cbz`; `comic_info` embeds a `ComicInfo.xml` manifest.
fn write_cbz(path: &Path, comic_info: Option<&str>) {
    let file = std::fs::File::create(path).expect("create fixture cbz");
    let mut writer = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default();
    for name in ["001.png", "002.png"] {
        writer
            .start_file(name, options)
            .expect("start cbz page entry");
        writer.write_all(&png_bytes()).expect("write cbz page");
    }
    if let Some(info) = comic_info {
        writer
            .start_file("ComicInfo.xml", options)
            .expect("start ComicInfo entry");
        writer
            .write_all(info.as_bytes())
            .expect("write ComicInfo payload");
    }
    writer.finish().expect("finish fixture cbz");
}

/// Writes a minimal, valid reflowable EPUB 3 with one chapter.
fn write_epub(path: &Path, title: &str, author: &str) {
    const CONTAINER: &str = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;
    let opf = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="uid">urn:uuid:luthesca-scan-test</dc:identifier>
    <dc:title>{title}</dc:title>
    <dc:creator>{author}</dc:creator>
    <dc:language>en</dc:language>
  </metadata>
  <manifest>
    <item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine><itemref idref="ch1"/></spine>
</package>"#
    );
    const CHAPTER: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml"><head><title>One</title></head>
<body><h1>Chapter One</h1><p>Fallback fixture text.</p></body></html>"#;
    let file = std::fs::File::create(path).expect("create fixture epub");
    let mut writer = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default();
    for (name, bytes) in [
        ("META-INF/container.xml", CONTAINER.as_bytes()),
        ("OEBPS/content.opf", opf.as_bytes()),
        ("OEBPS/ch1.xhtml", CHAPTER.as_bytes()),
    ] {
        writer.start_file(name, options).expect("start epub entry");
        writer.write_all(bytes).expect("write epub entry");
    }
    writer.finish().expect("finish fixture epub");
}

/// Canonical `fs_path` string, as the scan persists it.
fn canonical_path(path: &Path) -> String {
    std::fs::canonicalize(path)
        .expect("canonical fixture path")
        .to_string_lossy()
        .into_owned()
}

/// One persisted work row as the fallback assertions need it.
#[derive(Debug)]
struct StoredWork {
    series_title: Option<String>,
    series_id: Option<String>,
    series_order: Option<f64>,
}

type StoredWorks = HashMap<String, StoredWork>;

async fn load_works(state: &AppState) -> StoredWorks {
    let rows = sqlx::query(
        "SELECT w.fs_path, w.series_order, w.series_id, s.title AS series_title \
         FROM works w LEFT JOIN series s ON s.id = w.series_id",
    )
    .fetch_all(&state.databases.library_read)
    .await
    .expect("load persisted works");
    let mut works = StoredWorks::new();
    for row in rows {
        let fs_path: String = row.try_get("fs_path").expect("fs_path");
        works.insert(
            fs_path,
            StoredWork {
                series_title: row.try_get("series_title").expect("series title"),
                series_id: row.try_get("series_id").expect("series id"),
                series_order: row.try_get("series_order").expect("series order"),
            },
        );
    }
    works
}

/// Series-row columns needed by the enrichment assertions.
async fn series_columns(
    state: &AppState,
    library_id: &str,
    title: &str,
) -> (Option<String>, Option<String>, Option<String>) {
    let row = sqlx::query(
        "SELECT author, summary, cover_id FROM series WHERE library_id = ?1 AND title = ?2",
    )
    .bind(library_id)
    .bind(title)
    .fetch_one(&state.databases.library_read)
    .await
    .expect("load series row");
    (
        row.try_get("author").expect("series author"),
        row.try_get("summary").expect("series summary"),
        row.try_get("cover_id").expect("series cover"),
    )
}

// ---------------------------------------------------------------------------
// Hermetic end-to-end scan
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scan_derives_folder_series_filename_order_and_enriches_series_rows() {
    if !fd_available() {
        eprintln!("fd is not available; skipping the fallback scan integration test");
        return;
    }
    let deployment = TestDeployment::new().await;
    let mangas = deployment.root("mangas");
    let novels = deployment.root("novels");
    let books = deployment.root("books");

    // Folder-derived series + filename volume order; `[Caps.]` ranges must not
    // become orders.
    std::fs::create_dir_all(mangas.join("Series (2020) (Digital)")).expect("manga folder");
    write_cbz(&mangas.join("Series (2020) (Digital)/Vol. 01.cbz"), None);
    write_cbz(
        &mangas.join("Series (2020) (Digital)/Vol. 02 [Caps. 001-010].cbz"),
        None,
    );

    // Container metadata wins over both the folder name and the filename:
    // series `Declared Series` and order 7 beat the `Declared Folder` folder and
    // the `Chapter 003` filename.
    std::fs::create_dir_all(mangas.join("Declared Folder")).expect("declared folder");
    write_cbz(
        &mangas.join("Declared Folder/Chapter 003.cbz"),
        Some(
            "<ComicInfo><Title>Chapter Three</Title><Series>Declared Series</Series>\
             <Number>7</Number><Writer>Ada Lovelace</Writer>\
             <Summary>A series summary</Summary></ComicInfo>",
        ),
    );

    // Two of three works declare `Canonical Saga` (66 % >= 60 %), so the
    // undeclared `Vol 01` inherits that majority spelling instead of creating a
    // second series under the folder name.
    std::fs::create_dir_all(mangas.join("Mixed Release")).expect("mixed folder");
    write_cbz(&mangas.join("Mixed Release/Vol 01.cbz"), None);
    write_cbz(
        &mangas.join("Mixed Release/Vol 02.cbz"),
        Some("<ComicInfo><Series>Canonical Saga</Series><Number>2</Number></ComicInfo>"),
    );
    write_cbz(
        &mangas.join("Mixed Release/Vol 03.cbz"),
        Some("<ComicInfo><Series>Canonical Saga</Series><Number>3</Number></ComicInfo>"),
    );

    // Nested novel folder: `novels/<Series>/EPUB/*.epub` → the first component
    // below the root is the series folder; `Volume 3` gives the order.
    std::fs::create_dir_all(novels.join("Novel Series/EPUB")).expect("novel folder");
    write_epub(
        &novels.join("Novel Series/EPUB/Volume 3.epub"),
        "Volume Three",
        "Jane Doe",
    );

    // A book inside a folder with a volume-looking filename must stay standalone.
    std::fs::create_dir_all(books.join("local")).expect("book folder");
    write_epub(
        &books.join("local/Volume 9.epub"),
        "Standalone",
        "Book Author",
    );

    deployment.add_library("lib-mangas", "manga", &mangas).await;
    deployment.add_library("lib-novels", "novel", &novels).await;
    deployment.add_library("lib-books", "book", &books).await;

    let report = execute(
        &deployment.state,
        &deployment.services,
        None,
        "test-scan",
        now_ms(),
    )
    .await
    .expect("scan the synthetic tree");
    assert_eq!(report.errors, 0, "{report:?}");
    assert_eq!(
        report.updated, 8,
        "every fixture work is catalogued: {report:?}"
    );

    let works = load_works(&deployment.state).await;
    assert_eq!(works.len(), 8, "eight works persisted: {works:?}");

    let series_vol_1 = works
        .get(&canonical_path(
            &mangas.join("Series (2020) (Digital)/Vol. 01.cbz"),
        ))
        .expect("vol 1 work");
    let series_vol_2 = works
        .get(&canonical_path(
            &mangas.join("Series (2020) (Digital)/Vol. 02 [Caps. 001-010].cbz"),
        ))
        .expect("vol 2 work");
    assert_eq!(series_vol_1.series_title.as_deref(), Some("Series"));
    assert_eq!(series_vol_1.series_order, Some(1.0));
    assert_eq!(series_vol_2.series_title.as_deref(), Some("Series"));
    assert_eq!(
        series_vol_2.series_order,
        Some(2.0),
        "the volume prefix wins over the [Caps. 001-010] range"
    );
    assert_eq!(
        series_vol_1.series_id, series_vol_2.series_id,
        "both volumes share one folder-derived series row"
    );

    let declared = works
        .get(&canonical_path(
            &mangas.join("Declared Folder/Chapter 003.cbz"),
        ))
        .expect("declared work");
    assert_eq!(
        declared.series_title.as_deref(),
        Some("Declared Series"),
        "container metadata wins over the folder fallback"
    );
    assert_eq!(
        declared.series_order,
        Some(7.0),
        "container Number wins over the filename chapter number"
    );

    let mut mixed_series = Vec::new();
    for volume in ["Vol 01.cbz", "Vol 02.cbz", "Vol 03.cbz"] {
        let work = works
            .get(&canonical_path(&mangas.join("Mixed Release").join(volume)))
            .expect("mixed work");
        assert_eq!(
            work.series_title.as_deref(),
            Some("Canonical Saga"),
            "the folder's declared majority spelling names the series: {volume}"
        );
        mixed_series.push(work.series_id.clone());
    }
    assert_eq!(mixed_series[0], mixed_series[1]);
    assert_eq!(mixed_series[1], mixed_series[2]);

    let novel = works
        .get(&canonical_path(
            &novels.join("Novel Series/EPUB/Volume 3.epub"),
        ))
        .expect("novel work");
    assert_eq!(novel.series_title.as_deref(), Some("Novel Series"));
    assert_eq!(novel.series_order, Some(3.0));

    let book = works
        .get(&canonical_path(&books.join("local/Volume 9.epub")))
        .expect("book work");
    assert_eq!(
        book.series_title, None,
        "books never get an invented series"
    );
    assert_eq!(book.series_order, None, "books never get an invented order");

    let series_rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM series")
        .fetch_one(&deployment.state.databases.library_read)
        .await
        .expect("count series rows");
    assert_eq!(
        series_rows, 4,
        "Series, Declared Series, Canonical Saga and Novel Series"
    );
    let standalone: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM works WHERE series_id IS NULL")
        .fetch_one(&deployment.state.databases.library_read)
        .await
        .expect("count standalone works");
    assert_eq!(standalone, 1, "only the book stays standalone");

    // Series-row enrichment: columns are backfilled from the work's metadata
    // and the work cover (G8). The declared CBZ carries Writer/Summary and a
    // first-page cover.
    let (author, summary, cover_id) =
        series_columns(&deployment.state, "lib-mangas", "Declared Series").await;
    assert_eq!(author.as_deref(), Some("Ada Lovelace"));
    assert_eq!(summary.as_deref(), Some("A series summary"));
    assert!(
        cover_id.is_some(),
        "the work cover backfills series.cover_id"
    );

    let (author, _, _) = series_columns(&deployment.state, "lib-novels", "Novel Series").await;
    assert_eq!(author.as_deref(), Some("Jane Doe"));
}

// ---------------------------------------------------------------------------
// Raster-skip diagnostic
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scan_report_exposes_skipped_raster_images_without_changing_non_media() {
    if !fd_available() {
        eprintln!("fd is not available; skipping the raster diagnostic scan test");
        return;
    }
    let deployment = TestDeployment::new().await;
    let mangas = deployment.root("mangas");
    std::fs::create_dir_all(&mangas).expect("manga root");
    // One catalogued CBZ plus one loose raster sidecar (the reference
    // collection's 43 loose art files are exactly this shape: discovered,
    // classified as RasterImage, never catalogued, re-classified every scan).
    write_cbz(&mangas.join("Vol. 01.cbz"), None);
    std::fs::write(mangas.join("cover-art.png"), png_bytes()).expect("write loose raster");
    deployment.add_library("lib-mangas", "manga", &mangas).await;

    let report = execute(
        &deployment.state,
        &deployment.services,
        None,
        "test-raster-scan",
        now_ms(),
    )
    .await
    .expect("scan the raster fixture tree");

    assert_eq!(report.updated, 1, "only the CBZ is catalogued: {report:?}");
    assert_eq!(
        report.raster_images, 1,
        "the loose raster image is counted in the diagnostic: {report:?}"
    );
    assert_eq!(
        report.non_media, 0,
        "raster skips must not change non_media semantics: {report:?}"
    );

    // `GET /api/v1/admin/diagnostics` serializes the scan report verbatim.
    let json = serde_json::to_value(&report).expect("serialize scan report");
    assert_eq!(json["raster_images"], 1);
    assert_eq!(json["non_media"], 0);
}
