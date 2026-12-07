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

// ---------------------------------------------------------------------------
// Re-homing of stat-gated works (bug fix: reconfigured library ownership/type)
// ---------------------------------------------------------------------------

/// Runs one scan (optionally restricted to one library) and returns its report.
async fn run_scan(deployment: &TestDeployment, library_id: Option<&str>) -> ScanReport {
    execute(
        &deployment.state,
        &deployment.services,
        library_id,
        "test-rehome-scan",
        now_ms(),
    )
    .await
    .expect("scan the synthetic tree")
}

/// Identity and owner of one persisted work, for the re-home assertions.
#[derive(Debug, Clone)]
struct WorkRecord {
    id: String,
    library_id: String,
    media_type: String,
    series_title: Option<String>,
    series_library_id: Option<String>,
}

async fn work_record(state: &AppState, path: &Path) -> Option<WorkRecord> {
    let row = sqlx::query(
        "SELECT w.id, w.library_id, w.media_type, s.title AS series_title, \
         s.library_id AS series_library_id FROM works w \
         LEFT JOIN series s ON s.id = w.series_id WHERE w.fs_path = ?1",
    )
    .bind(canonical_path(path))
    .fetch_optional(&state.databases.library_read)
    .await
    .expect("load persisted work");
    row.map(|row| WorkRecord {
        id: row.try_get("id").expect("work id"),
        library_id: row.try_get("library_id").expect("library id"),
        media_type: row.try_get("media_type").expect("media type"),
        series_title: row.try_get("series_title").expect("series title"),
        series_library_id: row.try_get("series_library_id").expect("series library id"),
    })
}

async fn work_count(state: &AppState) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM works")
        .fetch_one(&state.databases.library_read)
        .await
        .expect("count works")
}

#[tokio::test]
async fn stat_gate_snapshot_exposes_the_stored_owner_for_rehome_filtering() {
    let deployment = TestDeployment::new().await;
    let root = deployment.root("snapshot-root");
    std::fs::create_dir_all(&root).expect("snapshot root");
    deployment.add_library("legacy", "book", &root).await;
    let fs_path = root.join("Vol. 01.cbz");
    sqlx::query(
        "INSERT INTO works (id, library_id, media_type, format, render_pipeline, title, \
         sort_title, fs_path, fs_inode, fs_size, fs_mtime_ns, added_at, updated_at) \
         VALUES ('work-1', 'legacy', 'book', 'cbz', 'pages', 'Vol. 01', 'vol 01', ?1, \
         1, 2, 3, 0, 0)",
    )
    .bind(fs_path.to_string_lossy().into_owned())
    .execute(&deployment.state.databases.library_write)
    .await
    .expect("seed a catalogued work");

    // The snapshot exposes fingerprint, id **and** stored owner per `fs_path`;
    // rejecting the entry drops it from the gate but keeps its id for reuse.
    let inputs = write::load_stat_gate(&deployment.state.databases.library_read)
        .await
        .expect("load the catalog snapshot")
        .into_scan_inputs(|path, work| {
            assert_eq!(path, fs_path);
            assert_eq!(work.work_id, "work-1");
            assert_eq!(work.library_id, "legacy");
            assert_eq!(work.media_type, "book");
            assert_eq!(work.fingerprint.size, 2);
            false
        });
    assert_eq!(inputs.rehomed, 1, "the rejected gate entry is dropped");
    assert!(
        inputs.gate.is_empty(),
        "the gate excludes the re-homed path"
    );
    assert_eq!(
        inputs.work_ids.get(&fs_path).map(String::as_str),
        Some("work-1"),
        "the id reuse map keeps the dropped path"
    );
}

#[test]
fn root_owner_selection_prefers_the_most_specific_configured_root() {
    let parent = Path::new("/media/literature");
    let typed = Path::new("/media/literature/mangas");
    let owners = HashMap::from([
        (
            parent.to_path_buf(),
            ("literature".to_owned(), "book".to_owned()),
        ),
        (
            typed.to_path_buf(),
            ("Mangas".to_owned(), "manga".to_owned()),
        ),
    ]);
    assert_eq!(
        root_owner_for(&owners, &typed.join("Saga/Vol. 01.cbz")).map(|owner| owner.1.as_str()),
        Some("manga"),
        "the nested root is more specific than its parent"
    );
    assert_eq!(
        root_owner_for(&owners, &parent.join("novels/Book.epub")).map(|owner| owner.0.as_str()),
        Some("literature"),
        "a path only under the parent belongs to the parent"
    );
    assert!(
        root_owner_for(&owners, Path::new("/elsewhere/File.cbz")).is_none(),
        "paths outside every scanned root are not attributed"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scan_rehomes_stat_gated_work_when_the_owning_library_changes() {
    if !fd_available() {
        eprintln!("fd is not available; skipping the re-home scan test");
        return;
    }
    let deployment = TestDeployment::new().await;
    let root = deployment.root("shared-root");
    std::fs::create_dir_all(root.join("Rehomed Saga")).expect("series folder");
    let file = root.join("Rehomed Saga/Vol. 01.cbz");
    write_cbz(
        &file,
        Some("<ComicInfo><Series>Declared Saga</Series><Number>1</Number></ComicInfo>"),
    );
    // An old `book` root and the new typed `manga` root the user reconfigured to
    // claim the same path.
    deployment.add_library("legacy", "book", &root).await;
    deployment.add_library("typed", "manga", &root).await;

    // The old owner catalogues the file as a stat-gated book work.
    let first = run_scan(&deployment, Some("legacy")).await;
    assert_eq!(first.updated, 1, "{first:?}");
    let before = work_record(&deployment.state, &file)
        .await
        .expect("legacy work row");
    assert_eq!(before.library_id, "legacy");
    assert_eq!(before.media_type, "book");

    // Scanning the new typed owner must re-inspect the unchanged file instead of
    // reporting it stat-gate-unchanged, and re-home it without a duplicate row.
    let second = run_scan(&deployment, Some("typed")).await;
    assert_eq!(second.errors, 0, "{second:?}");
    assert_eq!(
        second.unchanged, 0,
        "the re-homed work is not stat-gate skipped: {second:?}"
    );
    assert_eq!(
        second.changed, 1,
        "the stat-gated work is re-inspected: {second:?}"
    );
    assert_eq!(second.updated, 1, "{second:?}");
    let after = work_record(&deployment.state, &file)
        .await
        .expect("re-homed work row");
    assert_eq!(after.id, before.id, "the existing work id is reused");
    assert_eq!(after.library_id, "typed");
    assert_eq!(after.media_type, "manga");
    assert_eq!(after.series_title.as_deref(), Some("Declared Saga"));
    assert_eq!(after.series_library_id.as_deref(), Some("typed"));
    assert_eq!(
        work_count(&deployment.state).await,
        1,
        "no duplicate work row"
    );

    // Same-owner fast path is restored for the next scan.
    let third = run_scan(&deployment, Some("typed")).await;
    assert_eq!(
        third.changed, 0,
        "same-owner scans keep the fast path: {third:?}"
    );
    assert_eq!(third.unchanged, 1, "{third:?}");
    assert_eq!(third.updated, 0, "{third:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scan_rehomes_work_when_only_the_library_media_type_changes() {
    if !fd_available() {
        eprintln!("fd is not available; skipping the media-type re-home test");
        return;
    }
    let deployment = TestDeployment::new().await;
    let root = deployment.root("media-type-root");
    std::fs::create_dir_all(root.join("Saga")).expect("series folder");
    let file = root.join("Saga/Vol. 01.cbz");
    write_cbz(&file, None);
    deployment.add_library("lib", "book", &root).await;

    let first = run_scan(&deployment, Some("lib")).await;
    assert_eq!(first.updated, 1, "{first:?}");
    let before = work_record(&deployment.state, &file)
        .await
        .expect("book work row");
    assert_eq!(before.media_type, "book");

    // Same library id and root, only the configured media family changes.
    sqlx::query("UPDATE library_roots SET media_type = 'manga' WHERE id = 'lib'")
        .execute(&deployment.state.databases.library_write)
        .await
        .expect("change the configured media type");

    let second = run_scan(&deployment, Some("lib")).await;
    assert_eq!(
        second.unchanged, 0,
        "a media-type-only change is re-inspected: {second:?}"
    );
    assert_eq!(second.updated, 1, "{second:?}");
    let after = work_record(&deployment.state, &file)
        .await
        .expect("manga work row");
    assert_eq!(after.id, before.id, "the existing work id is reused");
    assert_eq!(after.library_id, "lib");
    assert_eq!(after.media_type, "manga");
    assert_eq!(
        after.series_title.as_deref(),
        Some("Saga"),
        "the manga folder-series fallback now applies"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scan_leaves_works_outside_the_scanned_roots_untouched() {
    if !fd_available() {
        eprintln!("fd is not available; skipping the unrelated-library re-home test");
        return;
    }
    let deployment = TestDeployment::new().await;
    let scanned = deployment.root("scanned-root");
    let other = deployment.root("other-root");
    std::fs::create_dir_all(&scanned).expect("scanned root");
    std::fs::create_dir_all(&other).expect("other root");
    let scanned_file = scanned.join("Vol. 01.cbz");
    let other_file = other.join("Other.epub");
    write_cbz(&scanned_file, None);
    write_epub(&other_file, "Other Book", "Jane Doe");
    deployment.add_library("legacy", "book", &scanned).await;
    deployment.add_library("unrelated", "book", &other).await;

    let first = run_scan(&deployment, None).await;
    assert_eq!(first.updated, 2, "{first:?}");
    let untouched_before = work_record(&deployment.state, &other_file)
        .await
        .expect("unrelated work row");

    // A new typed owner for the scanned root must not touch the other library.
    deployment.add_library("typed", "manga", &scanned).await;
    let second = run_scan(&deployment, Some("typed")).await;
    assert_eq!(
        second.updated, 1,
        "only the scanned root is re-homed: {second:?}"
    );
    let rehomed = work_record(&deployment.state, &scanned_file)
        .await
        .expect("re-homed work row");
    assert_eq!(rehomed.library_id, "typed");
    assert_eq!(rehomed.media_type, "manga");
    let untouched_after = work_record(&deployment.state, &other_file)
        .await
        .expect("unrelated work row after the scan");
    assert_eq!(untouched_after.id, untouched_before.id);
    assert_eq!(untouched_after.library_id, "unrelated");
    assert_eq!(untouched_after.media_type, "book");
    assert_eq!(work_count(&deployment.state).await, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scan_attributes_nested_roots_to_the_most_specific_owner() {
    if !fd_available() {
        eprintln!("fd is not available; skipping the nested-root re-home test");
        return;
    }
    let deployment = TestDeployment::new().await;
    let parent = deployment.root("literature");
    let child = parent.join("mangas");
    std::fs::create_dir_all(child.join("Nested Saga")).expect("nested series folder");
    let file = child.join("Nested Saga/Vol. 01.cbz");
    write_cbz(&file, None);
    deployment.add_library("literature", "book", &parent).await;

    // The old parent library catalogues the file as a book work first.
    let first = run_scan(&deployment, Some("literature")).await;
    assert_eq!(first.updated, 1, "{first:?}");
    let before = work_record(&deployment.state, &file)
        .await
        .expect("old work row");

    // The declared typed root is nested below the old root; a full scan must
    // attribute the file to the deepest root and re-home it to the typed owner.
    deployment.add_library("Mangas", "manga", &child).await;
    let second = run_scan(&deployment, None).await;
    assert_eq!(second.errors, 0, "{second:?}");
    assert_eq!(
        second.updated, 1,
        "the nested typed root wins over the parent: {second:?}"
    );
    let after = work_record(&deployment.state, &file)
        .await
        .expect("re-homed work row");
    assert_eq!(after.id, before.id, "the existing work id is reused");
    assert_eq!(after.library_id, "Mangas");
    assert_eq!(after.media_type, "manga");
    assert_eq!(after.series_title.as_deref(), Some("Nested Saga"));
    assert_eq!(work_count(&deployment.state).await, 1);
}
