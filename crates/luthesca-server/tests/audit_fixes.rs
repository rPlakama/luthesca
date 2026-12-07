//! Regression tests for backend audit fixes (B1, B4, B5, B12, B13, B14, B16, B20, B22, F18).

mod common;

use axum::http::{Method, StatusCode};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use common::*;
use serde_json::json;

#[tokio::test]
async fn disabled_library_blocks_direct_work_progress_and_bookmark_access() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    let root_dir = tempfile::tempdir().expect("temp library dir");
    let root_path = root_dir.path().to_str().expect("utf8 path");

    let created = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/admin/libraries",
            &admin.cookie,
            &admin.csrf,
            &json!({
                "id": "lib-dis",
                "name": "Toggleable",
                "media_type": "manga",
                "paths": [root_path],
            }),
        ),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
    insert_work(
        &app,
        &FixtureWork {
            id: "w-dis",
            library_id: "lib-dis",
            ..Default::default()
        },
    )
    .await;

    // Accessible while enabled.
    assert_eq!(
        call(&app, get("/api/v1/works/w-dis", Some(&admin.cookie)))
            .await
            .status,
        StatusCode::OK
    );

    // Disable library: direct detail, progress, and bookmark writes must be 403.
    let disabled = call(
        &app,
        authed_json(
            Method::PATCH,
            "/api/v1/admin/libraries/lib-dis",
            &admin.cookie,
            &admin.csrf,
            &json!({ "enabled": false }),
        ),
    )
    .await;
    assert_eq!(disabled.status, StatusCode::OK, "{:?}", disabled.body);

    assert_eq!(
        call(&app, get("/api/v1/works/w-dis", Some(&admin.cookie)))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(
            &app,
            authed_json(
                Method::PUT,
                "/api/v1/progress/w-dis",
                &admin.cookie,
                &admin.csrf,
                &json!({ "pct": 0.5 }),
            ),
        )
        .await
        .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(
            &app,
            authed_json(
                Method::POST,
                "/api/v1/bookmarks",
                &admin.cookie,
                &admin.csrf,
                &json!({ "work_id": "w-dis", "label": "nope" }),
            ),
        )
        .await
        .status,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn admin_password_reset_revokes_sessions_and_rejects_blank_display_name() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    let alice = fixture_user(&app, "alice", "password123", &[]).await;

    // Blank display_name is rejected (400), never silently overwritten with "account".
    let blank = call(
        &app,
        authed_json(
            Method::PATCH,
            &format!("/api/v1/admin/accounts/{}", alice.account_id),
            &admin.cookie,
            &admin.csrf,
            &json!({ "display_name": "   " }),
        ),
    )
    .await;
    assert_eq!(blank.status, StatusCode::BAD_REQUEST, "{:?}", blank.body);

    // Alice's session works before password reset.
    assert_eq!(
        call(&app, get("/api/v1/auth/me", Some(&alice.cookie)))
            .await
            .status,
        StatusCode::OK
    );

    // Resetting Alice's password invalidates her active sessions.
    let reset = call(
        &app,
        authed_json(
            Method::PATCH,
            &format!("/api/v1/admin/accounts/{}", alice.account_id),
            &admin.cookie,
            &admin.csrf,
            &json!({ "password": "new-password-456" }),
        ),
    )
    .await;
    assert_eq!(reset.status, StatusCode::OK, "{:?}", reset.body);
    assert_eq!(
        call(&app, get("/api/v1/auth/me", Some(&alice.cookie)))
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn library_path_denylist_rejects_parent_of_data_dir_and_prunes_removed_paths() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;

    // Parent of storage.data_dir must be rejected (B12).
    let parent_of_data = app
        .state
        .config
        .storage
        .data_dir
        .parent()
        .expect("data_dir parent")
        .to_str()
        .expect("utf8");
    let rejected = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/admin/libraries",
            &admin.cookie,
            &admin.csrf,
            &json!({
                "id": "lib-bad",
                "name": "Parent",
                "media_type": "book",
                "paths": [parent_of_data],
            }),
        ),
    )
    .await;
    assert_eq!(
        rejected.status,
        StatusCode::BAD_REQUEST,
        "{:?}",
        rejected.body
    );

    // Removing a path from a library immediately prunes works under that path (B4).
    let dir_a = tempfile::tempdir().expect("dir a");
    let dir_b = tempfile::tempdir().expect("dir b");
    let path_a = std::fs::canonicalize(dir_a.path()).expect("canon a");
    let path_b = std::fs::canonicalize(dir_b.path()).expect("canon b");
    let created = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/admin/libraries",
            &admin.cookie,
            &admin.csrf,
            &json!({
                "id": "lib-paths",
                "name": "Paths",
                "media_type": "book",
                "paths": [path_a.to_str().expect("a"), path_b.to_str().expect("b")],
            }),
        ),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);

    let file_a = path_a.join("keep.txt");
    let file_b = path_b.join("drop.txt");
    std::fs::write(&file_a, "Hello chapter one.\n\nSecond paragraph.").expect("write file a");
    std::fs::write(&file_b, "Dropped chapter.\n\nStill on disk.").expect("write file b");
    insert_work(
        &app,
        &FixtureWork {
            id: "w-keep",
            library_id: "lib-paths",
            fs_path: file_a.to_str().expect("file a"),
            ..Default::default()
        },
    )
    .await;
    insert_work(
        &app,
        &FixtureWork {
            id: "w-drop",
            library_id: "lib-paths",
            fs_path: file_b.to_str().expect("file b"),
            ..Default::default()
        },
    )
    .await;

    let patched = call(
        &app,
        authed_json(
            Method::PATCH,
            "/api/v1/admin/libraries/lib-paths",
            &admin.cookie,
            &admin.csrf,
            &json!({ "paths": [path_a.to_str().expect("a")] }),
        ),
    )
    .await;
    assert_eq!(patched.status, StatusCode::OK, "{:?}", patched.body);

    // Triggering a scan prunes w-drop (outside remaining paths) while keeping w-keep.
    let scan = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/admin/scan",
            &admin.cookie,
            &admin.csrf,
            &json!({ "library_id": "lib-paths" }),
        ),
    )
    .await;
    assert_eq!(scan.status, StatusCode::ACCEPTED, "{:?}", scan.body);
    for _ in 0..100 {
        let diag = call(&app, get("/api/v1/admin/diagnostics", Some(&admin.cookie))).await;
        if diag.json()["scan"]["running"] == false {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    }
    assert_eq!(
        call(&app, get("/api/v1/works/w-keep", Some(&admin.cookie)))
            .await
            .status,
        StatusCode::OK
    );
    assert_eq!(
        call(&app, get("/api/v1/works/w-drop", Some(&admin.cookie)))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn type_mismatched_cursor_returns_400_and_account_timestamps_use_milliseconds() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;

    // B20: string key for integer sort ("added") must be 400, not silently page 1.
    let bad_cursor = URL_SAFE_NO_PAD.encode(r#"{"s":"added","k":["not-an-int"],"i":"w1"}"#);
    let resp = call(
        &app,
        get(
            &format!("/api/v1/works?sort=added&cursor={bad_cursor}"),
            Some(&admin.cookie),
        ),
    )
    .await;
    assert_eq!(resp.status, StatusCode::BAD_REQUEST, "{:?}", resp.body);

    // B13: admin created_at is in Unix milliseconds (>= 1_000_000_000_000).
    let accounts = call(&app, get("/api/v1/admin/accounts", Some(&admin.cookie))).await;
    assert_eq!(accounts.status, StatusCode::OK);
    let created_at = accounts.json()["accounts"][0]["created_at"]
        .as_i64()
        .expect("created_at");
    assert!(
        created_at >= 1_000_000_000_000,
        "expected ms timestamp, got {created_at}"
    );
}
