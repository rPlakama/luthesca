//! Shared integration-test harness for the T3.6 HTTP API suites.
//!
//! Builds the real [`build_router_with_services`] router over temporary
//! `library.db`/`media.db`/cache/key files, exactly like `main` will, so the
//! tests exercise production SQL, the T2.2 auth/CSRF layer and the T3.6 route
//! modules end to end. Helpers cover the browser request shapes the SPA sends
//! (JSON + CSRF header, `sendBeacon` query-token fallback) and direct fixture
//! inserts for catalog/media/user-state rows.

#![allow(
    dead_code,
    reason = "shared integration-test harness: helpers are not used by every test binary"
)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use luthesca_server::config::Config;
use luthesca_server::crypto::SecretKey;
use luthesca_server::db::{Databases, DbPaths};
use luthesca_server::server::services::Services;
use luthesca_server::server::{AppState, build_router_with_services};
use serde_json::Value;
use tempfile::TempDir;
use tower::ServiceExt;

pub const HOST: &str = "127.0.0.1:8088";
pub const ORIGIN: &str = "http://127.0.0.1:8088";
pub const ADMIN_USERNAME: &str = "admin";
pub const ADMIN_PASSWORD: &str = "correct horse battery staple";

/// A fully wired application under a temporary data directory.
pub struct TestApp {
    pub dir: TempDir,
    pub state: AppState,
    pub services: Arc<Services>,
    pub router: Router,
}

impl TestApp {
    pub async fn new() -> Self {
        Self::with_config(|_, _| {}).await
    }

    pub async fn with_config(configure: impl FnOnce(&mut Config, &Path)) -> Self {
        if std::env::var_os("RUST_LOG").is_some() {
            let _ = tracing_subscriber::fmt()
                .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
                .with_test_writer()
                .try_init();
        }
        let dir = TempDir::new().expect("temporary data directory");
        let mut config = Config::default();
        config.storage.data_dir = dir.path().join("data");
        config.storage.cache_dir = dir.path().join("cache");
        config.storage.covers_dir = dir.path().join("cache/covers");
        config.storage.key_file = dir.path().join("key");
        config.database.library_db = dir.path().join("data/library.db");
        config.database.media_db = dir.path().join("data/media.db");
        configure(&mut config, dir.path());
        for directory in [
            &config.storage.data_dir,
            &config.storage.cache_dir,
            &config.storage.covers_dir,
        ] {
            std::fs::create_dir_all(directory).expect("create test directory");
        }
        let paths = DbPaths {
            library: config.database.library_db.clone(),
            media: config.database.media_db.clone(),
        };
        let databases = Databases::open(paths).await.expect("open sqlite engine");
        let secret_key = SecretKey::load_or_create(&config.storage.key_file)
            .expect("create private test key file");
        let state =
            AppState::new(Arc::new(config), databases, secret_key).expect("build app state");
        let services = Services::new(&state);
        let router = build_router_with_services(state.clone(), Arc::clone(&services));
        Self {
            dir,
            state,
            services,
            router,
        }
    }

    /// The temporary data directory (library roots live here).
    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    /// Raw SQL on the write connection (fixture setup).
    pub async fn execute(&self, sql: &'static str, binds: &[&str]) {
        let mut query = sqlx::query(sql);
        for bind in binds {
            query = query.bind(*bind);
        }
        query
            .execute(&self.state.databases.library_write)
            .await
            .expect("fixture sql");
    }
}

/// One captured HTTP response.
pub struct TestResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl TestResponse {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("json response body")
    }

    pub fn error_code(&self) -> String {
        self.json()["error"]["code"]
            .as_str()
            .expect("typed error code")
            .to_owned()
    }

    pub fn header(&self, name: HeaderName) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }

    /// Header lookup by lower-case name (`x-page-count`, …).
    pub fn header_str(&self, name: &str) -> Option<&str> {
        let name = HeaderName::from_bytes(name.as_bytes()).ok()?;
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }

    pub fn set_cookie(&self) -> &str {
        self.headers
            .get(header::SET_COOKIE)
            .and_then(|value| value.to_str().ok())
            .expect("set-cookie header")
    }

    pub fn cookie(&self) -> String {
        self.set_cookie()
            .split(';')
            .next()
            .expect("cookie pair")
            .trim()
            .to_owned()
    }

    pub fn csrf_token(&self) -> String {
        self.json()["csrf_token"]
            .as_str()
            .expect("csrf token")
            .to_owned()
    }
}

pub async fn call(app: &TestApp, request: Request<Body>) -> TestResponse {
    let response = app
        .router
        .clone()
        .oneshot(request)
        .await
        .expect("router response");
    let status = response.status();
    let headers = response.headers().clone();
    let body = to_bytes(response).await;
    TestResponse {
        status,
        headers,
        body,
    }
}

pub async fn to_bytes(response: axum::response::Response) -> Vec<u8> {
    response
        .into_body()
        .collect()
        .await
        .expect("response body")
        .to_bytes()
        .to_vec()
}

/// Same-origin browser request carrying JSON (the SPA's normal write shape).
pub fn browser_json(method: Method, path: &str, body: &Value) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, HOST)
        .header(header::ORIGIN, ORIGIN)
        .header("sec-fetch-site", "same-origin")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .expect("request")
}

/// Authenticated browser JSON write with the session CSRF header.
pub fn authed_json(
    method: Method,
    path: &str,
    cookie: &str,
    csrf: &str,
    body: &Value,
) -> Request<Body> {
    let mut request = browser_json(method, path, body);
    request.headers_mut().insert(
        header::COOKIE,
        HeaderValue::from_str(cookie).expect("cookie"),
    );
    request.headers_mut().insert(
        HeaderName::from_static("x-luthesca-csrf"),
        HeaderValue::from_str(csrf).expect("csrf"),
    );
    request
}

/// Authenticated write without a body (DELETE / some POSTs).
pub fn authed_empty(method: Method, path: &str, cookie: &str, csrf: &str) -> Request<Body> {
    authed_json(method, path, cookie, csrf, &Value::Null)
}

/// GET with the session cookie and optional extra headers.
pub fn get_with(path: &str, cookie: Option<&str>, headers: &[(HeaderName, &str)]) -> Request<Body> {
    let mut builder = Request::builder()
        .method(Method::GET)
        .uri(path)
        .header(header::HOST, HOST);
    for (name, value) in headers {
        builder = builder.header(name.clone(), *value);
    }
    if let Some(cookie) = cookie {
        builder = builder.header(header::COOKIE, cookie);
    }
    builder.body(Body::empty()).expect("request")
}

pub fn get(path: &str, cookie: Option<&str>) -> Request<Body> {
    get_with(path, cookie, &[])
}

/// Anonymous mutating request (fetch metadata only, no credentials).
pub fn anonymous_mutation(method: Method, path: &str, body: &Value) -> Request<Body> {
    browser_json(method, path, body)
}

/// An authenticated `navigator.sendBeacon` style write.
///
/// `content_type` is `text/plain` for the default string body or
/// `application/json` for a Blob; the CSRF token rides the query string because
/// beacons cannot set headers.
pub fn beacon(
    path: &str,
    cookie: &str,
    csrf: &str,
    content_type: &str,
    body: &str,
) -> Request<Body> {
    let separator = if path.contains('?') { '&' } else { '?' };
    Request::builder()
        .method(Method::POST)
        .uri(format!("{path}{separator}csrf_token={csrf}"))
        .header(header::HOST, HOST)
        .header(header::ORIGIN, ORIGIN)
        .header("sec-fetch-site", "same-origin")
        .header(header::COOKIE, cookie)
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from(body.to_owned()))
        .expect("beacon request")
}

/// A logged-in session.
#[derive(Debug, Clone)]
pub struct Session {
    pub cookie: String,
    pub csrf: String,
    pub account_id: String,
    pub role: String,
}

pub async fn create_first_admin(app: &TestApp) -> TestResponse {
    call(
        app,
        browser_json(
            Method::POST,
            "/api/v1/setup",
            &serde_json::json!({"username": ADMIN_USERNAME, "password": ADMIN_PASSWORD}),
        ),
    )
    .await
}

pub async fn login(app: &TestApp, username: &str, password: &str) -> TestResponse {
    call(
        app,
        browser_json(
            Method::POST,
            "/api/v1/auth/login",
            &serde_json::json!({"username": username, "password": password}),
        ),
    )
    .await
}

/// Creates the first admin and returns its logged-in session.
pub async fn bootstrap_admin(app: &TestApp) -> Session {
    assert_eq!(create_first_admin(app).await.status, StatusCode::CREATED);
    let login_response = login(app, ADMIN_USERNAME, ADMIN_PASSWORD).await;
    assert_eq!(
        login_response.status,
        StatusCode::OK,
        "{:?}",
        login_response.body
    );
    let account_id = login_response.json()["account"]["id"]
        .as_str()
        .expect("account id")
        .to_owned();
    Session {
        cookie: login_response.cookie(),
        csrf: login_response.csrf_token(),
        account_id,
        role: "admin".to_owned(),
    }
}

/// Inserts a non-admin account directly and logs it in.
pub async fn fixture_user(
    app: &TestApp,
    username: &str,
    password: &str,
    grants: &[&str],
) -> Session {
    let account_id = uuid_like(username);
    let hash = app
        .state
        .password_hasher
        .hash_password(password)
        .await
        .expect("hash fixture password");
    sqlx::query(
        "INSERT INTO accounts (id, username, display_name, password_hash, role, is_active, \
         prefs_json, created_at, updated_at) VALUES (?1, ?2, ?2, ?3, 'user', 1, '{}', 0, 0)",
    )
    .bind(&account_id)
    .bind(username)
    .bind(&hash)
    .execute(&app.state.databases.library_write)
    .await
    .expect("insert fixture account");
    for library_id in grants {
        grant_library(app, &account_id, library_id).await;
    }
    let response = login(app, username, password).await;
    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    Session {
        cookie: response.cookie(),
        csrf: response.csrf_token(),
        account_id,
        role: "user".to_owned(),
    }
}

fn uuid_like(seed: &str) -> String {
    // A deterministic id keeps fixture rows reproducible across assertions.
    format!("account-{seed}")
}

pub async fn grant_library(app: &TestApp, account_id: &str, library_id: &str) {
    sqlx::query(
        "INSERT INTO account_library_access (account_id, library_id, can_read) \
         VALUES (?1, ?2, 1)",
    )
    .bind(account_id)
    .bind(library_id)
    .execute(&app.state.databases.library_write)
    .await
    .expect("grant library access");
}

pub async fn insert_library(app: &TestApp, id: &str, name: &str, paths: &[PathBuf]) {
    let paths_json = serde_json::to_string(paths).expect("serialize paths");
    sqlx::query(
        "INSERT INTO library_roots (id, name, media_type, paths_json, enabled, created_at) \
         VALUES (?1, ?2, 'manga', ?3, 1, 0)",
    )
    .bind(id)
    .bind(name)
    .bind(paths_json)
    .execute(&app.state.databases.library_write)
    .await
    .expect("insert library root");
}

/// A catalog row fixture.
pub struct FixtureWork<'a> {
    pub id: &'a str,
    pub library_id: &'a str,
    pub title: &'a str,
    pub sort_title: &'a str,
    pub format: &'a str,
    pub pipeline: &'a str,
    pub fs_path: &'a str,
    pub media_type: &'a str,
    pub page_count: i64,
    pub chapter_count: i64,
    pub added_at: i64,
    pub series_title: Option<&'a str>,
    pub series_order: Option<f64>,
    pub cover_id: Option<&'a str>,
}

impl Default for FixtureWork<'_> {
    fn default() -> Self {
        Self {
            id: "work-1",
            library_id: "lib-a",
            title: "Work",
            sort_title: "work",
            format: "txt",
            pipeline: "text",
            fs_path: "",
            media_type: "book",
            page_count: 0,
            chapter_count: 1,
            added_at: 1,
            series_title: None,
            series_order: None,
            cover_id: None,
        }
    }
}

pub async fn insert_work(app: &TestApp, work: &FixtureWork<'_>) {
    // Unique synthetic path unless the test supplies a real one (media tests).
    let fs_path = if work.fs_path.is_empty() {
        format!("/fixtures/{}.txt", work.id)
    } else {
        work.fs_path.to_owned()
    };
    sqlx::query(
        "INSERT INTO works (id, library_id, series_order, media_type, format, render_pipeline, \
         title, sort_title, author, summary, language, fs_path, fs_inode, fs_size, fs_mtime_ns, \
         page_count, chapter_count, cover_id, added_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'Author', 'Summary', 'en', ?9, 1, 1, 1, ?10, \
         ?11, ?12, ?13, ?13)",
    )
    .bind(work.id)
    .bind(work.library_id)
    .bind(work.series_order)
    .bind(work.media_type)
    .bind(work.format)
    .bind(work.pipeline)
    .bind(work.title)
    .bind(work.sort_title)
    .bind(&fs_path)
    .bind(work.page_count)
    .bind(work.chapter_count)
    .bind(work.cover_id)
    .bind(work.added_at)
    .execute(&app.state.databases.library_write)
    .await
    .expect("insert fixture work");
    if let Some(series_title) = work.series_title {
        let series_id = format!("series-{}", work.library_id);
        sqlx::query(
            "INSERT OR IGNORE INTO series (id, library_id, title, sort_title, updated_at) \
             VALUES (?1, ?2, ?3, ?3, 0)",
        )
        .bind(&series_id)
        .bind(work.library_id)
        .bind(series_title)
        .execute(&app.state.databases.library_write)
        .await
        .expect("insert fixture series");
        sqlx::query("UPDATE works SET series_id = ?1 WHERE id = ?2")
            .bind(&series_id)
            .bind(work.id)
            .execute(&app.state.databases.library_write)
            .await
            .expect("link fixture series");
    }
    for idx in 1..=work.chapter_count {
        insert_chapter(app, work.id, idx, &format!("Chapter {idx}")).await;
    }
}

pub async fn insert_chapter(app: &TestApp, work_id: &str, idx: i64, title: &str) {
    insert_chapter_with_word_count(app, work_id, idx, title, 10).await;
}

/// Like [`insert_chapter`] but lets a test pick the `word_count` weight used by
/// the server-side whole-work progress formula.
pub async fn insert_chapter_with_word_count(
    app: &TestApp,
    work_id: &str,
    idx: i64,
    title: &str,
    word_count: i64,
) {
    sqlx::query(
        "INSERT INTO chapters (id, work_id, idx, title, href, page_count, word_count) \
         VALUES (?1, ?2, ?3, ?4, '', 0, ?5)",
    )
    .bind(format!("{work_id}-chapter-{idx}"))
    .bind(work_id)
    .bind(idx)
    .bind(title)
    .bind(word_count)
    .execute(&app.state.databases.library_write)
    .await
    .expect("insert fixture chapter");
}

pub async fn insert_tag(app: &TestApp, work_id: &str, tag: &str) {
    sqlx::query(
        "INSERT INTO tags (kind, name) VALUES ('genre', ?1) \
         ON CONFLICT(kind, name) DO NOTHING",
    )
    .bind(tag)
    .execute(&app.state.databases.library_write)
    .await
    .expect("insert fixture tag");
    let tag_id: i64 = sqlx::query_scalar("SELECT id FROM tags WHERE kind = 'genre' AND name = ?1")
        .bind(tag)
        .fetch_one(&app.state.databases.library_write)
        .await
        .expect("fixture tag id");
    sqlx::query("INSERT OR IGNORE INTO work_tags (work_id, tag_id) VALUES (?1, ?2)")
        .bind(work_id)
        .bind(tag_id)
        .execute(&app.state.databases.library_write)
        .await
        .expect("link fixture tag");
}

pub async fn insert_search_row(
    app: &TestApp,
    work_id: &str,
    library_id: &str,
    title: &str,
    author: &str,
    tags: &str,
) {
    sqlx::query(
        "INSERT INTO work_search (work_id, library_id, media_type, title, author, \
         series_title, tags_text) VALUES (?1, ?2, 'book', ?3, ?4, '', ?5)",
    )
    .bind(work_id)
    .bind(library_id)
    .bind(title)
    .bind(author)
    .bind(tags)
    .execute(&app.state.databases.library_write)
    .await
    .expect("insert fixture search row");
}

/// Writes a real cache file under the configured cover cache directory.
pub fn write_cover_file(app: &TestApp, thumb: bool, name: &str, bytes: &[u8]) {
    let directory = if thumb {
        app.state.config.storage.covers_dir.join("thumbs")
    } else {
        app.state.config.storage.covers_dir.clone()
    };
    std::fs::create_dir_all(&directory).expect("cover cache dir");
    std::fs::write(directory.join(name), bytes).expect("cover cache file");
}

/// Inserts one `media.db` cover row.
pub async fn insert_cover_row(
    app: &TestApp,
    id: &str,
    file_orig: Option<&str>,
    file_thumb: &str,
    hash: &str,
    mime: &str,
) {
    sqlx::query(
        "INSERT INTO covers (id, file_orig, file_thumb, hash, width, height, mime, size_bytes, \
         fetched_at) VALUES (?1, ?2, ?3, ?4, 10, 20, ?5, 4, 0)",
    )
    .bind(id)
    .bind(file_orig)
    .bind(file_thumb)
    .bind(hash)
    .bind(mime)
    .execute(&app.state.databases.media)
    .await
    .expect("insert fixture cover");
}

/// A minimal 1x1 PNG produced by the `image` crate (real decodable bytes).
pub fn tiny_png() -> Vec<u8> {
    use image::ImageEncoder;
    let mut bytes = Vec::new();
    image::codecs::png::PngEncoder::new(&mut bytes)
        .write_image(&[255_u8, 0, 0, 255], 1, 1, image::ExtendedColorType::Rgba8)
        .expect("encode png");
    bytes
}

/// Writes a two-page `img_dir` fixture and returns its directory.
pub fn write_image_dir(root: &Path) -> PathBuf {
    let directory = root.join("manga-pages");
    std::fs::create_dir_all(&directory).expect("image dir");
    let png = tiny_png();
    std::fs::write(directory.join("001.png"), &png).expect("page 1");
    std::fs::write(directory.join("002.png"), &png).expect("page 2");
    directory
}

/// Writes a minimal two-page `.cbz` comic archive and returns its path.
///
/// Used by the scan data-loss regression test (review B1): the archive can be
/// corrupted in place so the next scan fails to classify/extract it while the
/// file still exists.
pub fn write_comic_archive(root: &Path, name: &str) -> PathBuf {
    use std::io::Write as _;

    let path = root.join(name);
    let file = std::fs::File::create(&path).expect("create comic archive");
    let mut writer = zip::ZipWriter::new(file);
    let png = tiny_png();
    for entry in ["001.png", "002.png"] {
        writer
            .start_file(entry, zip::write::SimpleFileOptions::default())
            .expect("start comic page entry");
        writer.write_all(&png).expect("write comic page");
    }
    writer.finish().expect("finish comic archive");
    path
}

/// Writes a minimal one-page PDF (Helvetica "Hello Luthesca") and returns it.
///
/// Hand-built with a correct xref table so MuPDF can open it without repair;
/// used by the `/pages/{idx}/text` text-box integration test.
pub fn write_pdf_document(root: &Path, name: &str) -> PathBuf {
    let path = root.join(name);
    let content: &[u8] = b"BT /F1 12 Tf 20 50 Td (Hello Luthesca) Tj ET";
    let mut content_object = format!("<< /Length {} >>\nstream\n", content.len()).into_bytes();
    content_object.extend_from_slice(content);
    content_object.extend_from_slice(b"\nendstream");
    let objects: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R \
           /Resources << /Font << /F1 5 0 R >> >> >>"
            .to_vec(),
        content_object,
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
    ];
    let mut pdf: Vec<u8> = Vec::new();
    pdf.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");
    let mut offsets = Vec::with_capacity(objects.len());
    for (index, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
        pdf.extend_from_slice(object);
        pdf.extend_from_slice(b"\nendobj\n");
    }
    let xref_offset = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
    pdf.extend_from_slice(b"0000000000 65535 f \n");
    for offset in &offsets {
        pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    std::fs::write(&path, pdf).expect("write pdf fixture");
    path
}

/// Writes a `.txt` fixture with two chapters and returns its path.
pub fn write_text_book(root: &Path, name: &str) -> PathBuf {
    let path = root.join(name);
    std::fs::write(
        &path,
        "Title: Fixture Book\nAuthor: Tester\n\nChapter 1\n\nFirst chapter body.\n\n\
         Chapter 2\n\nSecond chapter body with <script>alert(1)</script> text.\n",
    )
    .expect("text fixture");
    path
}
