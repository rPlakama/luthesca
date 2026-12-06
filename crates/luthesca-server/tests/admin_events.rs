//! T3.6 admin + SSE integration suite.
//!
//! Covers `POST /api/v1/admin/scan` end to end (real `fd` scan of a temporary
//! library, stat-gate skip, prune, search refresh), the SSE stream contract
//! (hello/scan/checkpoint/shutdown, admin-only scan visibility, clean client
//! disconnect), admin authorization/account management and the WAL flush +
//! diagnostics endpoints.

mod common;

use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{HeaderMap, Method, StatusCode, header};
use common::*;
use http_body_util::BodyExt;
use luthesca_server::fsync_batcher::{FsyncBatcher, FsyncBatcherConfig};
use luthesca_server::scanner::{ScanProgress, ScanStage};
use luthesca_server::server::events::CheckpointNotice;
use serde_json::json;
use std::sync::Arc;
use tower::ServiceExt;

// ---------------------------------------------------------------------------
// Admin accounts, authorization, diagnostics, flush
// ---------------------------------------------------------------------------

#[tokio::test]
async fn admin_routes_require_admin_and_manage_accounts() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    insert_library(&app, "lib-a", "Library A", &[]).await;
    let bob = fixture_user(&app, "bob", "password123", &[]).await;

    // Non-admin accounts cannot reach any admin route.
    for request in [
        get("/api/v1/admin/accounts", Some(&bob.cookie)),
        get("/api/v1/admin/diagnostics", Some(&bob.cookie)),
        authed_empty(Method::POST, "/api/v1/admin/flush", &bob.cookie, &bob.csrf),
        authed_json(
            Method::POST,
            "/api/v1/admin/scan",
            &bob.cookie,
            &bob.csrf,
            &json!({}),
        ),
        authed_json(
            Method::POST,
            "/api/v1/admin/accounts",
            &bob.cookie,
            &bob.csrf,
            &json!({"username": "x", "password": "password123"}),
        ),
    ] {
        let response = call(&app, request).await;
        assert_eq!(response.status, StatusCode::FORBIDDEN);
        assert_eq!(response.error_code(), "forbidden");
    }
    // Unauthenticated admin requests are 401, not 403.
    assert_eq!(
        call(&app, get("/api/v1/admin/accounts", None)).await.status,
        StatusCode::UNAUTHORIZED
    );

    // Create a user with an explicit grant.
    let created = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/admin/accounts",
            &admin.cookie,
            &admin.csrf,
            &json!({
                "username": "carol",
                "display_name": "Carol",
                "password": "password123",
                "role": "user",
                "libraries": [{"library_id": "lib-a"}],
            }),
        ),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
    let body = created.json();
    assert_eq!(body["account"]["role"], "user");
    assert_eq!(body["account"]["libraries"][0]["library_id"], "lib-a");
    assert!(
        body["account"].get("password_hash").is_none(),
        "no secret material in account responses"
    );
    assert!(!String::from_utf8_lossy(&created.body).contains("$osl-scrypt$"));
    let carol_id = body["account"]["id"].as_str().expect("id").to_owned();

    // Duplicate usernames conflict; invalid input is a typed 400.
    assert_eq!(
        call(
            &app,
            authed_json(
                Method::POST,
                "/api/v1/admin/accounts",
                &admin.cookie,
                &admin.csrf,
                &json!({"username": "carol", "password": "password123"}),
            )
        )
        .await
        .status,
        StatusCode::CONFLICT
    );
    for bad in [
        json!({"username": "dave", "password": "short"}),
        json!({"username": "dave", "password": "password123", "role": "root"}),
        json!({"username": "dave", "password": "password123", "libraries": [{"library_id": "nope"}]}),
    ] {
        assert_eq!(
            call(
                &app,
                authed_json(
                    Method::POST,
                    "/api/v1/admin/accounts",
                    &admin.cookie,
                    &admin.csrf,
                    &bad
                )
            )
            .await
            .status,
            StatusCode::BAD_REQUEST,
            "{bad}"
        );
    }

    // The list includes the fixture accounts with their grants.
    let list = call(&app, get("/api/v1/admin/accounts", Some(&admin.cookie))).await;
    assert_eq!(list.status, StatusCode::OK);
    let list_json = list.json();
    let usernames: Vec<&str> = list_json["accounts"]
        .as_array()
        .expect("accounts")
        .iter()
        .map(|account| account["username"].as_str().expect("username"))
        .collect();
    assert!(usernames.contains(&ADMIN_USERNAME));
    assert!(usernames.contains(&"carol"));

    // Promote, then deactivate a regular account.
    let promoted = call(
        &app,
        authed_json(
            Method::PATCH,
            &format!("/api/v1/admin/accounts/{carol_id}"),
            &admin.cookie,
            &admin.csrf,
            &json!({"role": "admin"}),
        ),
    )
    .await;
    assert_eq!(promoted.status, StatusCode::OK, "{:?}", promoted.body);
    assert_eq!(promoted.json()["account"]["role"], "admin");
    let deactivated = call(
        &app,
        authed_json(
            Method::PATCH,
            &format!("/api/v1/admin/accounts/{carol_id}"),
            &admin.cookie,
            &admin.csrf,
            &json!({"is_active": false}),
        ),
    )
    .await;
    assert_eq!(deactivated.status, StatusCode::OK);
    assert_eq!(deactivated.json()["account"]["is_active"], false);

    // Review A4: a disabled library is rejected up front (400, not 202).
    sqlx::query("UPDATE library_roots SET enabled = 0 WHERE id = 'lib-a'")
        .execute(&app.state.databases.library_write)
        .await
        .expect("disable fixture library");
    let disabled_scan = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/admin/scan?library_id=lib-a",
            &admin.cookie,
            &admin.csrf,
            &json!({}),
        ),
    )
    .await;
    assert_eq!(disabled_scan.status, StatusCode::BAD_REQUEST);
    assert_eq!(disabled_scan.error_code(), "invalid_request");

    // The last active administrator cannot be demoted or deactivated.
    let admin_id = admin.account_id.clone();
    for patch in [json!({"is_active": false}), json!({"role": "user"})] {
        assert_eq!(
            call(
                &app,
                authed_json(
                    Method::PATCH,
                    &format!("/api/v1/admin/accounts/{admin_id}"),
                    &admin.cookie,
                    &admin.csrf,
                    &patch
                )
            )
            .await
            .status,
            StatusCode::CONFLICT,
            "{patch}"
        );
    }
    assert_eq!(
        call(
            &app,
            authed_json(
                Method::PATCH,
                "/api/v1/admin/accounts/unknown",
                &admin.cookie,
                &admin.csrf,
                &json!({"is_active": false})
            )
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn diagnostics_and_flush_report_runtime_state() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;

    // Attach a (disabled) T1.2 batcher the way `main` will.
    let batcher = Arc::new(FsyncBatcher::new(
        FsyncBatcherConfig {
            enabled: false,
            ..FsyncBatcherConfig::default()
        },
        app.state.databases.clone(),
    ));
    let handle = Arc::new(batcher.start());
    app.services.set_fsync(Arc::clone(&handle));

    let diagnostics = call(&app, get("/api/v1/admin/diagnostics", Some(&admin.cookie))).await;
    assert_eq!(diagnostics.status, StatusCode::OK, "{:?}", diagnostics.body);
    let body = diagnostics.json();
    assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));
    assert!(
        body["rss_kib"].is_u64(),
        "RSS is reported on Linux: {}",
        body["rss_kib"]
    );
    assert!(body["write_epoch"].is_u64());
    assert!(
        body["databases"]["library"]["path"]
            .as_str()
            .expect("library path")
            .ends_with("library.db")
    );
    assert_eq!(body["fsync"]["enabled"], false);
    assert!(body["formats"].as_array().expect("formats").len() > 4);
    assert_eq!(body["scan"]["running"], false);
    assert_eq!(body["scan"]["last"], json!(null));

    // Flush runs a TRUNCATE checkpoint on both databases and announces it.
    let mut events = app.services.events.subscribe();
    let flush = call(
        &app,
        authed_empty(
            Method::POST,
            "/api/v1/admin/flush",
            &admin.cookie,
            &admin.csrf,
        ),
    )
    .await;
    assert_eq!(flush.status, StatusCode::OK, "{:?}", flush.body);
    let body = flush.json();
    assert_eq!(body["ok"], true);
    let checkpoints = body["checkpoints"].as_array().expect("checkpoints");
    assert_eq!(checkpoints.len(), 2);
    for checkpoint in checkpoints {
        assert_eq!(checkpoint["mode"], "truncate");
        assert!(checkpoint["wal_bytes"].is_u64());
    }
    let mut saw_checkpoint = false;
    while let Ok(event) = events.try_recv() {
        if event.name() == "checkpoint" {
            saw_checkpoint = true;
        }
    }
    assert!(saw_checkpoint, "flush publishes a checkpoint SSE event");
}

// ---------------------------------------------------------------------------
// SSE stream
// ---------------------------------------------------------------------------

/// Minimal SSE client over the router's streaming response body.
struct SseClient {
    body: Body,
    buffer: String,
}

impl SseClient {
    async fn open(app: &TestApp, cookie: Option<&str>) -> (StatusCode, HeaderMap, Self) {
        let response = app
            .router
            .clone()
            .oneshot(get("/api/v1/events", cookie))
            .await
            .expect("sse response");
        let status = response.status();
        let headers = response.headers().clone();
        let body = response.into_body();
        (
            status,
            headers,
            Self {
                body,
                buffer: String::new(),
            },
        )
    }

    /// Next complete SSE frame (`event:`/`data:` lines joined by a blank line).
    async fn next_frame(&mut self) -> String {
        loop {
            if let Some(index) = self.buffer.find("\n\n") {
                let frame = self.buffer[..index].to_owned();
                self.buffer.drain(..index + 2);
                return frame;
            }
            let frame = tokio::time::timeout(Duration::from_secs(10), self.body.frame())
                .await
                .expect("sse frame timeout")
                .expect("sse body ended unexpectedly")
                .expect("sse frame");
            if let Some(data) = frame.data_ref() {
                self.buffer
                    .push_str(std::str::from_utf8(data).expect("sse frames are valid UTF-8"));
            }
        }
    }
}

fn sse_event_name(frame: &str) -> &str {
    frame
        .lines()
        .find_map(|line| line.strip_prefix("event: "))
        .unwrap_or("")
}

#[tokio::test]
async fn sse_stream_emits_hello_scan_checkpoint_and_shutdown() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;

    let (status, headers, mut stream) = SseClient::open(&app, Some(&admin.cookie)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        headers
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .starts_with("text/event-stream")
    );
    let hello = stream.next_frame().await;
    assert_eq!(sse_event_name(&hello), "hello");
    assert!(hello.contains("\"write_epoch\""));

    // Operational events are pushed to the connected admin.
    app.services
        .events
        .publish_checkpoint(CheckpointNotice::new("library.db", "truncate", 0, 3, 3, 0));
    let checkpoint = stream.next_frame().await;
    assert_eq!(sse_event_name(&checkpoint), "checkpoint");
    assert!(checkpoint.contains("\"database\":\"library.db\""));

    app.services
        .events
        .publish_scan(ScanProgress::ScanStarted { roots: 2 });
    let scan = stream.next_frame().await;
    assert_eq!(sse_event_name(&scan), "scan");
    assert!(scan.contains("\"type\":\"scan_started\""));

    app.services.events.publish_shutdown("SIGTERM");
    let shutdown = stream.next_frame().await;
    assert_eq!(sse_event_name(&shutdown), "shutdown");
    assert!(shutdown.contains("\"reason\":\"SIGTERM\""));

    // Dropping the client must release the broadcast subscription.
    drop(stream);
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.services.events.subscriber_count() > 0 {
        assert!(Instant::now() < deadline, "sse subscription leaked");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Scan events (which embed library paths) are admin-only; regular accounts
    // still receive operational events.
    let alice = fixture_user(&app, "alice", "password123", &[]).await;
    let (status, _, mut user_stream) = SseClient::open(&app, Some(&alice.cookie)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(sse_event_name(&user_stream.next_frame().await), "hello");
    app.services
        .events
        .publish_scan(ScanProgress::StageProgress {
            stage: ScanStage::Extract,
            processed: 1,
            total: 1,
        });
    app.services.events.publish_shutdown("restart");
    let next = user_stream.next_frame().await;
    assert_eq!(
        sse_event_name(&next),
        "shutdown",
        "scan events are filtered for non-admins, shutdown still arrives"
    );
    assert_eq!(
        call(&app, get("/api/v1/events", None)).await.status,
        StatusCode::UNAUTHORIZED
    );
}

// ---------------------------------------------------------------------------
// Background scan end to end
// ---------------------------------------------------------------------------

async fn wait_for_scan_with_session(
    app: &TestApp,
    cookie: &str,
    previous_scan_id: Option<&str>,
) -> serde_json::Value {
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        let diagnostics = call(app, get("/api/v1/admin/diagnostics", Some(cookie))).await;
        assert_eq!(diagnostics.status, StatusCode::OK);
        let body = diagnostics.json();
        let running = body["scan"]["running"].as_bool().unwrap_or(true);
        let last = &body["scan"]["last"];
        let finished = last["finished_at"].as_i64().unwrap_or(0) > 0;
        let new_scan = match previous_scan_id {
            Some(previous) => last["scan_id"].as_str() != Some(previous),
            None => true,
        };
        if !running && finished && new_scan {
            return last.clone();
        }
        assert!(Instant::now() < deadline, "scan did not finish in time");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn admin_scan_indexes_library_prunes_and_streams_progress() {
    // The gate runs inside `nix develop`, which pins `fd`; skip cleanly if a
    // bare environment lacks it (e.g. a reviewer's minimal shell).
    if std::process::Command::new("fd")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("fd is not available; skipping the end-to-end scan test");
        return;
    }
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    let library_root = app.path().join("scan-library");
    std::fs::create_dir_all(&library_root).expect("library root");
    let first_book = write_text_book(&library_root, "first.txt");
    let second_book = write_text_book(&library_root, "second.txt");
    insert_library(
        &app,
        "lib-scan",
        "Scan Library",
        std::slice::from_ref(&library_root),
    )
    .await;

    let mut events = app.services.events.subscribe();
    let trigger = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/admin/scan",
            &admin.cookie,
            &admin.csrf,
            &json!({}),
        ),
    )
    .await;
    assert_eq!(trigger.status, StatusCode::ACCEPTED, "{:?}", trigger.body);
    let first_scan_id = trigger.json()["scan_id"]
        .as_str()
        .expect("scan id")
        .to_owned();

    let report = wait_for_scan_with_session(&app, &admin.cookie, None).await;
    assert_eq!(report["updated"], 2, "{report}");
    assert_eq!(report["errors"], 0, "{report}");
    assert!(report["discovered"].as_u64().unwrap_or(0) >= 2);

    // Progress events were broadcast during the scan.
    let mut event_kinds = Vec::new();
    while let Ok(event) = events.try_recv() {
        let payload = event.payload();
        if let Some(kind) = serde_json::from_str::<serde_json::Value>(&payload)
            .ok()
            .and_then(|value| value["type"].as_str().map(str::to_owned))
        {
            event_kinds.push(kind);
        }
    }
    assert!(
        event_kinds.iter().any(|kind| kind == "scan_started"),
        "scan_started emitted: {event_kinds:?}"
    );
    assert!(
        event_kinds.iter().any(|kind| kind == "files_discovered"),
        "files_discovered emitted: {event_kinds:?}"
    );
    assert!(
        event_kinds.iter().any(|kind| kind == "stage_progress"),
        "extraction stage progress emitted: {event_kinds:?}"
    );
    assert!(
        event_kinds.iter().any(|kind| kind == "scan_completed"),
        "scan_completed emitted: {event_kinds:?}"
    );

    // Catalog visibility + media endpoints for the indexed text works.
    let works = call(&app, get("/api/v1/works", Some(&admin.cookie))).await;
    assert_eq!(works.status, StatusCode::OK);
    let items = works.json()["items"].as_array().expect("items").clone();
    assert_eq!(items.len(), 2, "both text files indexed");
    let work_id = items[0]["id"].as_str().expect("work id").to_owned();
    assert_eq!(items[0]["format"], "txt");
    let detail = call(
        &app,
        get(&format!("/api/v1/works/{work_id}"), Some(&admin.cookie)),
    )
    .await;
    assert_eq!(detail.status, StatusCode::OK);
    assert!(detail.json()["work"]["chapter_count"].as_i64().unwrap_or(0) >= 1);
    let chapter = call(
        &app,
        get(
            &format!("/api/v1/works/{work_id}/chapters/1"),
            Some(&admin.cookie),
        ),
    )
    .await;
    assert_eq!(chapter.status, StatusCode::OK, "{:?}", chapter.body);
    assert!(
        chapter.json()["chapter"]["html"]
            .as_str()
            .expect("html")
            .contains("chapter")
    );
    let libraries = call(&app, get("/api/v1/libraries", Some(&admin.cookie))).await;
    assert_eq!(libraries.json()["libraries"][0]["work_count"], 2);

    // A second scan skips unchanged files through the stat gate.
    let second = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/admin/scan?library_id=lib-scan",
            &admin.cookie,
            &admin.csrf,
            &json!({}),
        ),
    )
    .await;
    assert_eq!(second.status, StatusCode::ACCEPTED);
    let second_id = second.json()["scan_id"]
        .as_str()
        .expect("scan id")
        .to_owned();
    assert_ne!(second_id, first_scan_id);
    let report = wait_for_scan_with_session(&app, &admin.cookie, Some(&first_scan_id)).await;
    assert_eq!(
        report["updated"], 0,
        "unchanged files are skipped: {report}"
    );
    assert!(
        report["unchanged"].as_u64().unwrap_or(0) >= 2,
        "stat gate skipped both files: {report}"
    );

    // Deleting one file prunes it from the catalog on the next scan.
    std::fs::remove_file(&first_book).expect("remove first book");
    assert!(second_book.exists());
    let third = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/admin/scan",
            &admin.cookie,
            &admin.csrf,
            &json!({}),
        ),
    )
    .await;
    assert_eq!(third.status, StatusCode::ACCEPTED);
    let report = wait_for_scan_with_session(&app, &admin.cookie, Some(&second_id)).await;
    assert_eq!(report["pruned"], 1, "missing file pruned: {report}");
    let works = call(&app, get("/api/v1/works", Some(&admin.cookie))).await;
    assert_eq!(works.json()["items"].as_array().expect("items").len(), 1);
    assert_eq!(works.json()["items"][0]["title"], "Fixture Book");

    // Unknown scan filters are 404, and the SSE scan event schema is stable.
    assert_eq!(
        call(
            &app,
            authed_json(
                Method::POST,
                "/api/v1/admin/scan?library_id=missing",
                &admin.cookie,
                &admin.csrf,
                &json!({}),
            )
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn scan_keeps_work_and_user_state_when_reextraction_fails() {
    if std::process::Command::new("fd")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("fd is not available; skipping the data-loss regression scan test");
        return;
    }
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    let library_root = app.path().join("corrupt-library");
    std::fs::create_dir_all(&library_root).expect("library root");
    let comic = write_comic_archive(&library_root, "comic.cbz");
    insert_library(
        &app,
        "lib-corrupt",
        "Corrupt Library",
        std::slice::from_ref(&library_root),
    )
    .await;

    // First scan indexes the comic.
    let trigger = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/admin/scan",
            &admin.cookie,
            &admin.csrf,
            &json!({}),
        ),
    )
    .await;
    assert_eq!(trigger.status, StatusCode::ACCEPTED);
    let first_scan_id = trigger.json()["scan_id"]
        .as_str()
        .expect("scan id")
        .to_owned();
    let report = wait_for_scan_with_session(&app, &admin.cookie, None).await;
    assert_eq!(report["updated"], 1, "{report}");
    let works = call(&app, get("/api/v1/works", Some(&admin.cookie))).await;
    let items = works.json()["items"].as_array().expect("items").clone();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["format"], "cbz");
    let work_id = items[0]["id"].as_str().expect("work id").to_owned();

    // Record per-account reading state that a wrong prune would cascade-delete.
    let progress = call(
        &app,
        authed_json(
            Method::PUT,
            &format!("/api/v1/progress/{work_id}"),
            &admin.cookie,
            &admin.csrf,
            &json!({"chapter_idx": 1, "page_idx": 1, "pct": 0.5}),
        ),
    )
    .await;
    assert_eq!(progress.status, StatusCode::OK, "{:?}", progress.body);

    // Corrupt the archive in place: the next scan can no longer classify or
    // re-extract it, but the file still exists and must never be pruned.
    std::fs::write(&comic, b"this is no longer a zip archive").expect("corrupt comic");
    let second = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/admin/scan",
            &admin.cookie,
            &admin.csrf,
            &json!({}),
        ),
    )
    .await;
    assert_eq!(second.status, StatusCode::ACCEPTED);
    let report = wait_for_scan_with_session(&app, &admin.cookie, Some(&first_scan_id)).await;
    assert_eq!(
        report["pruned"], 0,
        "a present-but-unreadable file must never cascade-delete user state: {report}"
    );

    // Work + reading progress survived the failed re-extraction.
    let detail = call(
        &app,
        get(&format!("/api/v1/works/{work_id}"), Some(&admin.cookie)),
    )
    .await;
    assert_eq!(detail.status, StatusCode::OK, "{:?}", detail.body);
    assert_eq!(detail.json()["work"]["progress"]["pct"], json!(0.5));
    let works = call(&app, get("/api/v1/works", Some(&admin.cookie))).await;
    assert_eq!(works.json()["items"].as_array().expect("items").len(), 1);
}

#[tokio::test]
async fn sse_scan_events_are_visible_on_the_http_stream() {
    if std::process::Command::new("fd")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("fd is not available; skipping the SSE scan test");
        return;
    }
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    let library_root = app.path().join("sse-library");
    std::fs::create_dir_all(&library_root).expect("library root");
    write_text_book(&library_root, "book.txt");
    insert_library(&app, "lib-sse", "SSE Library", &[library_root]).await;

    let (status, _, mut stream) = SseClient::open(&app, Some(&admin.cookie)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(sse_event_name(&stream.next_frame().await), "hello");

    let trigger = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/admin/scan",
            &admin.cookie,
            &admin.csrf,
            &json!({}),
        ),
    )
    .await;
    assert_eq!(trigger.status, StatusCode::ACCEPTED);

    // Wait for the terminal scan event on the live HTTP stream.
    let deadline = Instant::now() + Duration::from_secs(90);
    let mut saw_started = false;
    let mut saw_completed = false;
    while !saw_completed {
        assert!(Instant::now() < deadline, "scan SSE stream timed out");
        let frame = stream.next_frame().await;
        if sse_event_name(&frame) != "scan" {
            continue;
        }
        if frame.contains("\"type\":\"scan_started\"") {
            saw_started = true;
        }
        if frame.contains("\"type\":\"scan_completed\"") {
            saw_completed = true;
            assert!(frame.contains("\"discovered\""));
            assert!(frame.contains("\"duration_ms\""));
        }
    }
    assert!(saw_started);
}
