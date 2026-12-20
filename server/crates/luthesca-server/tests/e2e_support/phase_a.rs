//! Phase A of the real-server E2E: embedded store, auth bootstrap, pinned
//! contract ids, the production scan pipeline and the assembled `/api/v1`
//! contract (catalog, detail/palette, chapters, pages/ETag, search, progress,
//! diagnostics, flush and the ordered SIGTERM drain).
//!
//! Extracted from `tests/integration_e2e.rs` to keep every authored file under
//! the 800-LOC modularity ceiling; the functions stay `pub` so the test crate's
//! orchestrator can drive them.

#![allow(dead_code, reason = "shared E2E harness helpers")]

use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::db::DirectDb;
use super::http::{self, HttpResponse};
use super::server::{Fixture, ServerProcess, TIMEOUT, send_sigterm};

use luthesca_server::server::{CSRF_HEADER, SESSION_COOKIE};

/// Admin credentials shared with the T4.3 shell E2E's `/setup` form.
pub const ADMIN_USERNAME: &str = "admin";
pub const ADMIN_PASSWORD: &str = "luthesca-dev";
/// The eight T4.2/T5.x CSS layers embedded from `web/css/`.
const CSS_LAYERS: [&str; 8] = [
    "tokens.css",
    "layout.css",
    "components.css",
    "shell.css",
    "views.css",
    "surfaces.css",
    "reader.css",
    "reader_manga.css",
];

/// A logged-in browser session (cookie + session CSRF token).
pub struct Session {
    pub cookie: String,
    pub csrf: String,
    pub account_id: String,
}

pub fn get_with_session(fixture: &Fixture, session: &Session, path: &str) -> HttpResponse {
    let headers = [("Cookie", session.cookie.as_str())];
    http::get(fixture.port, path, &headers)
}

pub fn mutation(
    fixture: &Fixture,
    session: &Session,
    method: &str,
    path: &str,
    body: &str,
) -> HttpResponse {
    let origin = fixture.origin();
    let mut headers = http::same_origin(&origin, Some("application/json"));
    headers.push(("Cookie", session.cookie.as_str()));
    headers.push((CSRF_HEADER, session.csrf.as_str()));
    http::request(fixture.port, method, path, &headers, Some(body))
        .unwrap_or_else(|error| panic!("{method} {path} failed: {error}"))
}

pub fn assert_status(label: &str, response: &HttpResponse, expected: u16) {
    assert_eq!(
        response.status,
        expected,
        "{label}: expected HTTP {expected}, body: {}",
        response.text()
    );
}

/* ------------------------------------------------------------------------- */
/* Phase A — embedded store, bootstrap, real scan and the full API contract   */
/* ------------------------------------------------------------------------- */

pub fn assert_embedded_assets(fixture: &Fixture) {
    let embedded = luthesca_server::server::assets::assets();
    let result = luthesca_server::server::assets::validate();
    assert!(
        result.is_ok(),
        "embedded asset store is incomplete: {:?}",
        result.err()
    );
    assert!(
        embedded.len() >= 20,
        "embedded store looks too small: {} assets",
        embedded.len()
    );
    println!(
        "assets: embedded store staged ({} assets, validate() ok)",
        embedded.len()
    );

    let origin = fixture.origin();
    let index = http::get(fixture.port, "/", &[]);
    assert_status("GET /", &index, 200);
    let body = index.text();
    assert!(
        body.len() > 1024 && body.to_ascii_lowercase().contains("<!doctype html"),
        "GET / must serve the SPA shell, got {} bytes",
        body.len()
    );
    assert!(
        index
            .header("content-type")
            .is_some_and(|value| value.starts_with("text/html")),
        "GET / content-type: {:?}",
        index.header("content-type")
    );

    for layer in CSS_LAYERS {
        let path = format!("/css/{layer}");
        let response = http::get(fixture.port, &path, &[]);
        assert_status(&format!("GET {path}"), &response, 200);
        assert!(
            response
                .header("content-type")
                .is_some_and(|value| value.starts_with("text/css")),
            "{path} content-type: {:?}",
            response.header("content-type")
        );
        assert!(body.contains(&path), "index.html must reference {path}");
        assert!(!response.body.is_empty(), "{path} is empty");
    }
    println!(
        "assets: GET / 200 text/html ({} bytes); all 8 CSS layers 200",
        body.len()
    );

    for (label, path, content_type) in [
        ("app.js", "/js/app.js", "text/javascript"),
        ("wasm glue", "/wasm/luthesca_wasm.js", "text/javascript"),
    ] {
        let response = http::get(fixture.port, path, &[]);
        assert_status(&format!("GET {path}"), &response, 200);
        assert!(
            response
                .header("content-type")
                .is_some_and(|value| value.starts_with(content_type)),
            "{path} content-type: {:?}",
            response.header("content-type")
        );
        assert!(!response.body.is_empty(), "{path} is empty");
        let etag = response
            .header("etag")
            .unwrap_or_else(|| panic!("{path} must carry an ETag"))
            .to_owned();
        let conditional = http::request(
            fixture.port,
            "GET",
            path,
            &[("If-None-Match", etag.as_str())],
            None,
        )
        .unwrap_or_else(|error| panic!("conditional GET {path} failed: {error}"));
        assert_status(&format!("conditional GET {path}"), &conditional, 304);
        assert!(
            conditional.body.is_empty(),
            "304 for {path} must be bodyless"
        );
        println!("assets: {label} {path} 200 + ETag/304");
    }

    let wasm = http::get(fixture.port, "/wasm/luthesca_wasm_bg.wasm", &[]);
    assert_status("GET /wasm/luthesca_wasm_bg.wasm", &wasm, 200);
    assert_eq!(
        wasm.header("content-type"),
        Some("application/wasm"),
        "wasm binary content-type"
    );
    assert!(!wasm.body.is_empty(), "wasm binary is empty");
    println!(
        "assets: /wasm/luthesca_wasm_bg.wasm 200 application/wasm ({} bytes, origin {origin})",
        wasm.body.len()
    );
}

pub fn bootstrap_admin(fixture: &Fixture) -> Session {
    let origin = fixture.origin();
    let setup_body = format!(
        r#"{{"username":"{ADMIN_USERNAME}","display_name":"Library Admin","password":"{ADMIN_PASSWORD}"}}"#
    );
    let created = http::request(
        fixture.port,
        "POST",
        "/api/v1/setup",
        &http::same_origin(&origin, Some("application/json")),
        Some(&setup_body),
    )
    .unwrap_or_else(|error| panic!("POST /api/v1/setup failed: {error}"));
    assert_status("POST /api/v1/setup", &created, 201);
    println!(
        "auth: POST /api/v1/setup -> 201 admin {} (display_name={})",
        created.json()["account"]["username"],
        created.json()["account"]["display_name"]
    );

    let login = http::request(
        fixture.port,
        "POST",
        "/api/v1/auth/login",
        &http::same_origin(&origin, Some("application/json")),
        Some(&format!(
            r#"{{"username":"{ADMIN_USERNAME}","password":"{ADMIN_PASSWORD}"}}"#
        )),
    )
    .unwrap_or_else(|error| panic!("POST /api/v1/auth/login failed: {error}"));
    assert_status("POST /api/v1/auth/login", &login, 200);
    let login_json = login.json();
    let cookie = http::session_cookie(
        login
            .header("set-cookie")
            .unwrap_or_else(|| panic!("login must set the session cookie")),
        SESSION_COOKIE,
    );
    let csrf = login_json["csrf_token"]
        .as_str()
        .unwrap_or_else(|| panic!("login must return a CSRF token: {}", login.text()))
        .to_owned();
    assert!(
        csrf.len() == 64 && csrf.chars().all(|ch| ch.is_ascii_hexdigit()),
        "CSRF token must be 256-bit hex, got {csrf:?}"
    );
    let account_id = login_json["account"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("login must return the account: {}", login.text()))
        .to_owned();
    let session = Session {
        cookie,
        csrf,
        account_id,
    };

    let me = get_with_session(fixture, &session, "/api/v1/auth/me");
    assert_status("GET /api/v1/auth/me", &me, 200);
    assert_eq!(me.json()["account"]["role"], "admin");
    println!(
        "auth: login -> session cookie + 64-hex CSRF; /auth/me 200 account={}",
        session.account_id
    );
    session
}

pub fn pin_contract_ids(fixture: &Fixture) -> DirectDb {
    let db = DirectDb::open(&fixture.database("library.db"));
    db.seed_alias_works(fixture.aliases());
    println!(
        "scan: pinned {} contract ids ({}) before the first scan",
        fixture.aliases().len(),
        fixture
            .aliases()
            .iter()
            .map(|alias| alias.id)
            .collect::<Vec<_>>()
            .join(", ")
    );
    db
}

pub fn trigger_scan(fixture: &Fixture, session: &Session) {
    let scan = mutation(fixture, session, "POST", "/api/v1/admin/scan", "{}");
    assert_status("POST /api/v1/admin/scan", &scan, 202);
    println!(
        "scan: POST /admin/scan -> 202 scan_id={} library={}",
        scan.json()["scan_id"],
        scan.json()["library_id"]
    );
}

pub fn wait_for_scan(fixture: &Fixture, session: &Session) -> Value {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let diagnostics = get_with_session(fixture, session, "/api/v1/admin/diagnostics");
        assert_status("GET /api/v1/admin/diagnostics", &diagnostics, 200);
        let json = diagnostics.json();
        let running = json["scan"]["running"].as_bool().unwrap_or(false);
        let last = &json["scan"]["last"];
        if !running && last["finished_at"].as_i64().unwrap_or(0) > 0 {
            assert!(
                last["error"].is_null(),
                "the real scan failed: {}",
                last["error"]
            );
            println!(
                "scan: finished discovered={} changed={} updated={} unchanged={} non_media={} errors={} pruned={} in {}ms",
                last["discovered"],
                last["changed"],
                last["updated"],
                last["unchanged"],
                last["non_media"],
                last["errors"],
                last["pruned"],
                last["duration_ms"]
            );
            return json;
        }
        if Instant::now() >= deadline {
            panic!(
                "real scan did not finish within 120s\n--- server log ---\n{}",
                fixture.log_contents()
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Loads the full catalog (limit=500) and indexes it by id and title.
pub fn load_catalog(fixture: &Fixture, session: &Session) -> (Vec<Value>, HashMap<String, Value>) {
    let response = get_with_session(fixture, session, "/api/v1/works?limit=500");
    assert_status("GET /api/v1/works", &response, 200);
    let json = response.json();
    let items = json["items"]
        .as_array()
        .unwrap_or_else(|| panic!("works response has no items array: {}", response.text()))
        .clone();
    assert!(
        items.len() >= 70,
        "expected the seeded catalog (>=70 works), got {}",
        items.len()
    );
    let mut by_id = HashMap::new();
    for item in &items {
        let id = item["id"]
            .as_str()
            .unwrap_or_else(|| panic!("work without id: {item}"))
            .to_owned();
        by_id.insert(id, item.clone());
    }
    (items, by_id)
}

pub fn work_id_by_title(items: &[Value], title: &str) -> String {
    items
        .iter()
        .find(|item| item["title"].as_str() == Some(title))
        .and_then(|item| item["id"].as_str())
        .unwrap_or_else(|| {
            panic!(
                "no catalogued work titled {title:?}; titles: {:?}",
                items
                    .iter()
                    .filter_map(|item| item["title"].as_str())
                    .take(80)
                    .collect::<Vec<_>>()
            )
        })
        .to_owned()
}

pub fn assert_catalog_contract(
    fixture: &Fixture,
    session: &Session,
) -> (Vec<Value>, HashMap<String, Value>) {
    let libraries = get_with_session(fixture, session, "/api/v1/libraries");
    assert_status("GET /api/v1/libraries", &libraries, 200);
    let library_list = libraries.json()["libraries"]
        .as_array()
        .unwrap_or_else(|| panic!("libraries response shape: {}", libraries.text()))
        .clone();
    let library_ids: BTreeSet<String> = library_list
        .iter()
        .filter_map(|library| library["id"].as_str())
        .map(str::to_owned)
        .collect();
    for expected in ["manga", "novels", "extras"] {
        assert!(
            library_ids.contains(expected),
            "GET /libraries must expose the seeded root {expected:?}: {library_ids:?}"
        );
    }
    println!("catalog: GET /libraries -> 200 roots={library_ids:?}");

    let (items, by_id) = load_catalog(fixture, session);
    let formats: BTreeSet<&str> = items
        .iter()
        .filter_map(|item| item["format"].as_str())
        .collect();
    for expected in ["cbz", "epub", "txt", "pdf"] {
        assert!(
            formats.contains(expected),
            "the real scan must catalogue {expected} works, got {formats:?}"
        );
    }
    println!(
        "catalog: GET /works -> 200 {} works, formats={:?}",
        items.len(),
        formats
    );
    // The T4.3 shell refetches with these exact query shapes; a mismatch here
    // is an integration bug the browser phase would surface as an empty grid.
    for media_type in ["manga", "novel", "book"] {
        let filtered = get_with_session(
            fixture,
            session,
            &format!("/api/v1/works?limit=60&media_type={media_type}"),
        );
        assert_status(
            &format!("GET /works?media_type={media_type}"),
            &filtered,
            200,
        );
        let filtered_items = filtered.json()["items"]
            .as_array()
            .unwrap_or_else(|| panic!("filtered works response: {}", filtered.text()))
            .clone();
        assert!(
            !filtered_items.is_empty(),
            "media_type={media_type} filter must return the seeded works"
        );
        for item in &filtered_items {
            assert_eq!(item["media_type"], media_type, "filtered row media type");
        }
        println!(
            "catalog: GET /works?media_type={media_type} -> 200 {} works",
            filtered_items.len()
        );
    }
    for sort in ["title", "updated", "added", "series"] {
        let sorted = get_with_session(
            fixture,
            session,
            &format!("/api/v1/works?limit=20&sort={sort}"),
        );
        assert_status(&format!("GET /works?sort={sort}"), &sorted, 200);
        assert!(
            !sorted.json()["items"]
                .as_array()
                .is_some_and(|array| array.is_empty()),
            "sort={sort} must return works"
        );
    }
    println!("catalog: GET /works sort=title|updated|added|series -> 200");

    for (id, expected_title, expected_format, expected_pipeline) in [
        ("w0001", "The Lantern Sea", "cbz", "pages"),
        ("w0002", "Ash and Petal", "epub", "text"),
        ("w0003", "Quiet Machines", "epub", "text"),
        ("w0005", "Night Market Vol. 1", "epub", "text"),
    ] {
        let work = by_id
            .get(id)
            .unwrap_or_else(|| panic!("pinned contract id {id} missing from /works"));
        assert_eq!(work["title"], expected_title, "{id} title");
        assert_eq!(work["format"], expected_format, "{id} format");
        assert_eq!(work["render_pipeline"], expected_pipeline, "{id} pipeline");
        assert!(
            work["cover_url"].as_str().is_some(),
            "{id} must carry a cover_url"
        );
        println!(
            "catalog: pinned {id} -> {} [{} / {}] chapter_count={} page_count={}",
            work["title"],
            work["format"],
            work["render_pipeline"],
            work["chapter_count"],
            work["page_count"]
        );
    }
    assert_eq!(by_id["w0001"]["page_count"], 2, "cbz page count");
    assert_eq!(by_id["w0002"]["chapter_count"], 3, "epub chapter count");
    (items, by_id)
}

pub fn assert_detail_and_media(fixture: &Fixture, session: &Session, items: &[Value]) {
    // ---- /works/{id} detail: metadata + palette + chapters + progress ------
    let detail = get_with_session(fixture, session, "/api/v1/works/w0002");
    assert_status("GET /works/w0002", &detail, 200);
    let work = &detail.json()["work"];
    assert_eq!(work["title"], "Ash and Petal");
    let chapters = work["chapters"]
        .as_array()
        .unwrap_or_else(|| panic!("detail has no chapters: {}", detail.text()));
    assert_eq!(chapters.len(), 3, "epub chapter rows");
    let palette = &work["palette"];
    assert!(
        palette["dark"]
            .as_object()
            .is_some_and(|map| !map.is_empty()),
        "server palette must expose a dark role map: {palette}"
    );
    assert!(
        palette["light"]
            .as_object()
            .is_some_and(|map| !map.is_empty()),
        "server palette must expose a light role map: {palette}"
    );
    assert!(
        work["progress"].is_null(),
        "progress must start null before the PUT: {}",
        work["progress"]
    );
    println!(
        "detail: GET /works/w0002 -> 200 chapters={} palette_roles={} seed={}",
        chapters.len(),
        palette["dark"].as_object().map_or(0, serde_json::Map::len),
        palette["seed"]
    );

    // ---- sanitized chapters (txt + epub) -----------------------------------
    let txt_id = work_id_by_title(items, "The Lighthouse Keeper");
    let w0002 = "w0002".to_owned();
    for (work_id, label) in [(&txt_id, "txt"), (&w0002, "epub")] {
        let path = format!("/api/v1/works/{work_id}/chapters/1");
        let response = get_with_session(fixture, session, &path);
        assert_status(&format!("GET {path}"), &response, 200);
        assert!(
            response
                .header("content-type")
                .is_some_and(|value| value.contains("json")),
            "chapter content-type: {:?}",
            response.header("content-type")
        );
        let chapter = &response.json()["chapter"];
        assert_eq!(chapter["work_id"], work_id.as_str());
        assert_eq!(chapter["chapter_idx"], 1);
        let html = chapter["html"]
            .as_str()
            .unwrap_or_else(|| panic!("{label} chapter has no html: {}", response.text()));
        assert!(!html.is_empty(), "{label} chapter html is empty");
        assert!(
            !html.to_ascii_lowercase().contains("<script"),
            "{label} chapter html must be sanitized: {html}"
        );
        let blocks = chapter["blocks"]
            .as_array()
            .unwrap_or_else(|| panic!("{label} chapter has no blocks: {}", response.text()));
        assert!(
            blocks.len() >= 2,
            "{label} chapter must expose deterministic block anchors, got {}",
            blocks.len()
        );
        assert!(blocks[0]["block_idx"].is_u64(), "block_idx anchor shape");
        assert!(
            blocks[0]["char_offset"].is_u64(),
            "char_offset anchor shape"
        );
        let etag = response
            .header("etag")
            .unwrap_or_else(|| panic!("{label} chapter must carry an ETag"))
            .to_owned();
        let conditional = http::request(
            fixture.port,
            "GET",
            &path,
            &[
                ("Cookie", session.cookie.as_str()),
                ("If-None-Match", etag.as_str()),
            ],
            None,
        )
        .unwrap_or_else(|error| panic!("conditional GET {path} failed: {error}"));
        assert_status(&format!("conditional GET {path}"), &conditional, 304);
        println!(
            "chapters: {label} GET {path} -> 200 sanitized html ({} chars) + {} blocks; ETag/304",
            html.len(),
            blocks.len()
        );
    }
    let txt_chapter = get_with_session(
        fixture,
        session,
        &format!("/api/v1/works/{txt_id}/chapters/2"),
    );
    assert_status("GET /works/{txt}/chapters/2", &txt_chapter, 200);
    assert_eq!(txt_chapter.json()["chapter"]["chapter_idx"], 2);

    let wrong_pipeline = get_with_session(fixture, session, "/api/v1/works/w0001/chapters/1");
    assert_status("GET /works/w0001/chapters/1", &wrong_pipeline, 400);
    assert_eq!(wrong_pipeline.error_code(), "invalid_request");
    println!("chapters: cbz work rejects /chapters/1 -> 400 invalid_request");

    // ---- fixed-page bytes: CBZ and PDF -------------------------------------
    let page = get_with_session(fixture, session, "/api/v1/works/w0001/pages/0");
    assert_status("GET /works/w0001/pages/0", &page, 200);
    assert!(
        page.header("content-type")
            .is_some_and(|value| value.starts_with("image/")),
        "page content-type: {:?}",
        page.header("content-type")
    );
    assert!(!page.body.is_empty(), "page 0 bytes are empty");
    assert_eq!(page.header("x-page-count"), Some("2"), "page count header");
    let page_etag = page
        .header("etag")
        .unwrap_or_else(|| panic!("page response must carry an ETag"))
        .to_owned();
    let conditional = http::request(
        fixture.port,
        "GET",
        "/api/v1/works/w0001/pages/0",
        &[
            ("Cookie", session.cookie.as_str()),
            ("If-None-Match", page_etag.as_str()),
        ],
        None,
    )
    .unwrap_or_else(|error| panic!("conditional page GET failed: {error}"));
    assert_status("conditional GET /works/w0001/pages/0", &conditional, 304);
    assert!(conditional.body.is_empty(), "304 page must be bodyless");
    println!(
        "pages: GET /works/w0001/pages/0 -> 200 {} ({} bytes, etag {page_etag}); 304 revalidated",
        page.header("content-type").unwrap_or("?"),
        page.body.len()
    );
    let page_2 = get_with_session(fixture, session, "/api/v1/works/w0001/pages/1");
    assert_status("GET /works/w0001/pages/1", &page_2, 200);
    let out_of_range = get_with_session(fixture, session, "/api/v1/works/w0001/pages/2");
    assert_status("GET /works/w0001/pages/2", &out_of_range, 404);
    let cbz_text = get_with_session(fixture, session, "/api/v1/works/w0001/pages/0/text");
    assert_status("GET /works/w0001/pages/0/text", &cbz_text, 400);
    assert_eq!(cbz_text.error_code(), "invalid_request");
    println!("pages: cbz /pages/1 200, /pages/2 404, /pages/0/text 400 invalid_request");

    let pdf_id = work_id_by_title(items, "Sample Document");
    let pdf_page = get_with_session(fixture, session, &format!("/api/v1/works/{pdf_id}/pages/0"));
    assert_status("GET /works/{pdf}/pages/0", &pdf_page, 200);
    assert!(
        !pdf_page.body.is_empty(),
        "rendered PDF page bytes are empty"
    );
    let pdf_text = get_with_session(
        fixture,
        session,
        &format!("/api/v1/works/{pdf_id}/pages/0/text"),
    );
    assert_status("GET /works/{pdf}/pages/0/text", &pdf_text, 200);
    let text_json = pdf_text.json();
    let boxes = text_json["boxes"]
        .as_array()
        .unwrap_or_else(|| panic!("pdf text layer shape: {}", pdf_text.text()));
    assert!(!boxes.is_empty(), "pdf text layer must expose text boxes");
    println!(
        "pages: pdf GET /pages/0 -> 200 ({} bytes); /pages/0/text -> 200 {} text boxes",
        pdf_page.body.len(),
        boxes.len()
    );

    // ---- hybrid search -----------------------------------------------------
    let lighthouse = get_with_session(fixture, session, "/api/v1/search?q=Lighthouse");
    assert_status("GET /search?q=Lighthouse", &lighthouse, 200);
    let hits = lighthouse.json()["hits"]
        .as_array()
        .unwrap_or_else(|| panic!("search response shape: {}", lighthouse.text()))
        .clone();
    assert!(
        hits.iter()
            .any(|hit| hit["work_id"].as_str() == Some(txt_id.as_str())),
        "search must find the seeded .txt novel: {hits:?}"
    );
    let lantern = get_with_session(fixture, session, "/api/v1/search?q=Lantern");
    let lantern_hits = lantern.json()["hits"].as_array().map_or(0, Vec::len);
    assert!(
        lantern_hits >= 2,
        "the T4.3 shell expects >=2 'lantern' search hits, got {lantern_hits}"
    );
    println!(
        "search: q=Lighthouse -> 200 hit {}; q=Lantern -> 200 {} hits (nucleo={} fts={})",
        txt_id,
        lantern_hits,
        lantern.json()["nucleo_used"],
        lantern.json()["fts_used"]
    );

    // ---- progress round-trip ----------------------------------------------
    let progress = mutation(
        fixture,
        session,
        "PUT",
        "/api/v1/progress/w0002",
        r#"{"chapter_idx":2,"page_idx":0,"block_idx":1,"char_offset":7,"pct":0.35}"#,
    );
    assert_status("PUT /progress/w0002", &progress, 200);
    assert_eq!(progress.json()["progress"]["pct"], 0.35);
    let detail_after = get_with_session(fixture, session, "/api/v1/works/w0002");
    let reflected = &detail_after.json()["work"]["progress"];
    assert_eq!(
        reflected["pct"], 0.35,
        "detail must reflect the PUT progress"
    );
    assert_eq!(reflected["chapter_idx"], 2);
    assert_eq!(reflected["block_idx"], 1);
    assert_eq!(reflected["char_offset"], 7);
    println!(
        "progress: PUT /progress/w0002 pct=0.35 -> 200; GET /works/w0002 progress={}",
        reflected
    );
}

pub fn assert_admin_diagnostics_and_flush(fixture: &Fixture, session: &Session) {
    let diagnostics = get_with_session(fixture, session, "/api/v1/admin/diagnostics");
    assert_status("GET /api/v1/admin/diagnostics", &diagnostics, 200);
    let json = diagnostics.json();
    assert_eq!(json["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(json["fsync"]["enabled"], true, "fsync batcher wiring");
    let formats: BTreeSet<&str> = json["formats"]
        .as_array()
        .map(|array| array.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    for expected in ["cbz", "epub", "txt", "pdf"] {
        assert!(
            formats.contains(expected),
            "diagnostics formats must include {expected}: {formats:?}"
        );
    }
    println!(
        "admin: diagnostics -> 200 fsync.enabled=true write_epoch={} formats={} sse_subscribers={}",
        json["write_epoch"],
        formats.len(),
        json["sse_subscribers"]
    );
    let flush = mutation(fixture, session, "POST", "/api/v1/admin/flush", "{}");
    assert_status("POST /api/v1/admin/flush", &flush, 200);
    let flush_json = flush.json();
    assert_eq!(flush_json["ok"], true);
    let checkpoints = flush_json["checkpoints"]
        .as_array()
        .unwrap_or_else(|| panic!("flush response shape: {}", flush.text()));
    assert_eq!(checkpoints.len(), 2, "flush must checkpoint both databases");
    println!(
        "admin: POST /admin/flush -> 200 ok=true checkpoints={} wal=({} B, {} B)",
        checkpoints.len(),
        checkpoints[0]["wal_bytes"],
        checkpoints[1]["wal_bytes"]
    );
}

pub fn graceful_shutdown(server: &mut ServerProcess, fixture: &Fixture, label: &str) {
    let library_before = fixture.wal_size("library.db");
    let media_before = fixture.wal_size("media.db");
    assert!(send_sigterm(server.pid()), "could not deliver SIGTERM");
    let status = server.wait_for_exit(TIMEOUT).unwrap_or_else(|| {
        panic!(
            "{label}: server did not exit within {TIMEOUT:?} after SIGTERM\n--- server log ---\n{}",
            fixture.log_contents()
        )
    });
    assert_eq!(
        status.code(),
        Some(0),
        "{label}: graceful SIGTERM shutdown must exit 0, got {status:?}\n--- server log ---\n{}",
        fixture.log_contents()
    );
    assert_eq!(
        fixture.wal_size("library.db"),
        0,
        "{label}: library.db-wal must be truncated to 0 bytes\n--- server log ---\n{}",
        fixture.log_contents()
    );
    assert_eq!(
        fixture.wal_size("media.db"),
        0,
        "{label}: media.db-wal must be truncated to 0 bytes\n--- server log ---\n{}",
        fixture.log_contents()
    );
    println!(
        "{label}: SIGTERM -> exit 0; wal library {library_before} -> 0, media {media_before} -> 0"
    );
}

/* ------------------------------------------------------------------------- */
/* Test                                                                      */
/* ------------------------------------------------------------------------- */
