//! LIBUI backend integration suite: admin-only listing, create, slug
//! derivation and the path/payload validation matrix.
//!
//! Part of the LIBUI admin-library suite (see `libui_support`); the management
//! and destructive-delete halves live in `admin_libraries_manage.rs` and
//! `admin_libraries_delete.rs` so every test binary stays under the 800-LOC
//! modularity ceiling.

mod common;
mod libui_support;

use axum::http::{Method, StatusCode};
use common::*;
use libui_support::*;
use serde_json::json;

// ---------------------------------------------------------------------------
// Authorization and path-leak boundary
// ---------------------------------------------------------------------------

#[tokio::test]
async fn admin_library_routes_require_admin_and_never_leak_paths() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    let root = root_dir(&app, "catalog-root");
    let body = library_body("My Library", "book", &[&root]);

    // Unauthenticated and non-admin callers never reach a handler.
    assert_eq!(
        call(&app, get(LIBRARIES_PATH, None)).await.status,
        StatusCode::UNAUTHORIZED
    );
    let bob = fixture_user(&app, "bob", "password123", &[]).await;
    assert_error(
        &call(&app, get(LIBRARIES_PATH, Some(&bob.cookie))).await,
        StatusCode::FORBIDDEN,
        "forbidden",
    );
    for request in [
        authed_json(Method::POST, LIBRARIES_PATH, &bob.cookie, &bob.csrf, &body),
        authed_json(
            Method::PATCH,
            &format!("{LIBRARIES_PATH}/lib-nope"),
            &bob.cookie,
            &bob.csrf,
            &json!({"enabled": false}),
        ),
        authed_empty(
            Method::DELETE,
            &format!("{LIBRARIES_PATH}/lib-nope"),
            &bob.cookie,
            &bob.csrf,
        ),
    ] {
        assert_error(
            &call(&app, request).await,
            StatusCode::FORBIDDEN,
            "forbidden",
        );
    }
    // The rejected calls changed nothing.
    assert_eq!(list_admin_libraries(&app, &admin).await["total"], 0);

    // An admin sees the library with paths on the admin route; the regular
    // catalog view stays path-free.
    let created = post_library(&app, &admin, &body).await;
    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
    let admin_list = list_admin_libraries(&app, &admin).await;
    let listed = find_library(&admin_list, "my-library");
    assert_eq!(
        listed["paths"][0].as_str().expect("canonical path"),
        root.canonicalize()
            .expect("canonical root")
            .display()
            .to_string()
    );
    let catalog = call(&app, get(CATALOG_LIBRARIES_PATH, Some(&admin.cookie))).await;
    let catalog_libraries = catalog.json()["libraries"]
        .as_array()
        .expect("catalog libraries")
        .clone();
    assert_eq!(catalog_libraries.len(), 1);
    assert!(catalog_libraries[0].get("paths").is_none());
    assert!(catalog_libraries[0].get("configured").is_none());
    assert!(catalog_libraries[0].get("created_at").is_none());
}

// ---------------------------------------------------------------------------
// Create
// ---------------------------------------------------------------------------

#[tokio::test]
async fn create_library_canonicalizes_paths_and_appears_in_the_catalog() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    let real = root_dir(&app, "manga-real");
    let alias = app.path().join("manga-alias");
    std::os::unix::fs::symlink(&real, &alias).expect("symlink root");
    let extra = root_dir(&app, "manga-extra");
    let canonical_real = real.canonicalize().expect("canonical real root");
    let canonical_extra = extra.canonicalize().expect("canonical extra root");
    let body = json!({
        "id": "my-manga",
        "name": "  My Manga  ",
        "media_type": "manga",
        "paths": [path_string(&alias), path_string(&extra)],
    });

    let created = post_library(&app, &admin, &body).await;
    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
    let library = created.json()["library"].clone();
    assert_eq!(library["id"], "my-manga");
    assert_eq!(library["name"], "My Manga");
    assert_eq!(library["media_type"], "manga");
    assert_eq!(library["enabled"], true);
    assert_eq!(library["configured"], false);
    assert_eq!(library["work_count"], 0);
    assert!(library["created_at"].as_i64().expect("created_at") > 0);
    assert!(library["last_scan_at"].is_null());
    assert!(library["last_scan_ms"].is_null());
    assert_eq!(
        library["paths"][0].as_str().expect("path"),
        canonical_real.display().to_string(),
        "the symlink must be stored as its canonical target"
    );
    assert_eq!(
        library["paths"][1].as_str().expect("path"),
        canonical_extra.display().to_string()
    );
    assert_eq!(
        scalar_i64(
            &app,
            "SELECT COUNT(*) FROM library_roots WHERE id = 'my-manga'",
            &[]
        )
        .await,
        1,
        "row persisted in library.db"
    );

    // It is a normal catalog library for the admin, with a live work count.
    insert_work(
        &app,
        &FixtureWork {
            id: "work-1",
            library_id: "my-manga",
            title: "First Work",
            sort_title: "first work",
            media_type: "manga",
            format: "cbz",
            pipeline: "pages",
            page_count: 2,
            chapter_count: 1,
            added_at: 1,
            ..FixtureWork::default()
        },
    )
    .await;
    assert_eq!(
        find_library(&list_admin_libraries(&app, &admin).await, "my-manga")["work_count"],
        1
    );
    let catalog = call(&app, get(CATALOG_LIBRARIES_PATH, Some(&admin.cookie))).await;
    let catalog_body = catalog.json();
    let listed = &catalog_body["libraries"][0];
    assert_eq!(listed["id"], "my-manga");
    assert_eq!(listed["work_count"], 1);
}

#[tokio::test]
async fn create_library_derives_unique_slug_ids() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    let first_root = root_dir(&app, "slug-first");
    let second_root = root_dir(&app, "slug-second");

    let first = post_library(
        &app,
        &admin,
        &library_body("Solo Leveling!", "manga", &[&first_root]),
    )
    .await;
    assert_eq!(first.status, StatusCode::CREATED, "{:?}", first.body);
    assert_eq!(first.json()["library"]["id"], "solo-leveling");

    let second = post_library(
        &app,
        &admin,
        &library_body("Solo Leveling!", "novel", &[&second_root]),
    )
    .await;
    assert_eq!(second.status, StatusCode::CREATED, "{:?}", second.body);
    assert_eq!(second.json()["library"]["id"], "solo-leveling-2");

    // Slug derivation handles names without ASCII alphanumerics.
    let third_root = root_dir(&app, "slug-third");
    let third = post_library(&app, &admin, &library_body("漫画", "manga", &[&third_root])).await;
    assert_eq!(third.status, StatusCode::CREATED, "{:?}", third.body);
    assert_eq!(third.json()["library"]["id"], "library");

    // Explicit ids follow the frozen `^[a-z0-9][a-z0-9_-]{0,63}$` contract.
    let duplicate = post_library(
        &app,
        &admin,
        &json!({"id": "solo-leveling", "name": "Dup", "media_type": "book", "paths": [path_string(&first_root)]}),
    )
    .await;
    assert_error(&duplicate, StatusCode::CONFLICT, "library_exists");
    let too_long_id = "x".repeat(65);
    for invalid_id in [
        "Bad-Id",
        "-leading",
        "with space",
        "ünïcode",
        too_long_id.as_str(),
    ] {
        let response = post_library(
            &app,
            &admin,
            &json!({"id": invalid_id, "name": "Bad Id", "media_type": "book", "paths": [path_string(&first_root)]}),
        )
        .await;
        assert_error(&response, StatusCode::BAD_REQUEST, "invalid_library");
    }
}

// ---------------------------------------------------------------------------
// Validation matrix
// ---------------------------------------------------------------------------

#[tokio::test]
async fn create_library_rejects_invalid_paths_and_payloads() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    let valid_root = root_dir(&app, "validation-valid");
    let file_path = app.path().join("not-a-directory.txt");
    std::fs::write(&file_path, "not a directory").expect("regular file fixture");
    let missing = app.path().join("does-not-exist");
    let data_dir = app.state.config.storage.data_dir.clone();
    let nested_data_dir = data_dir.join("nested");
    std::fs::create_dir_all(&nested_data_dir).expect("nested data dir");
    let cache_dir = app.state.config.storage.cache_dir.clone();
    let covers_dir = app.state.config.storage.covers_dir.clone();
    let many_paths: Vec<String> = (0..17).map(|_| path_string(&valid_root)).collect();

    let payload_cases = vec![
        (
            StatusCode::BAD_REQUEST,
            "invalid_library_path",
            json!({"name": "Empty entry", "media_type": "book", "paths": [""]}),
        ),
        (
            StatusCode::BAD_REQUEST,
            "invalid_library_path",
            json!({"name": "Relative", "media_type": "book", "paths": ["relative/library"]}),
        ),
        (
            StatusCode::BAD_REQUEST,
            "invalid_library_path",
            json!({"name": "Root", "media_type": "book", "paths": ["/"]}),
        ),
        (
            StatusCode::BAD_REQUEST,
            "invalid_library_path",
            json!({"name": "Missing", "media_type": "book", "paths": [path_string(&missing)]}),
        ),
        (
            StatusCode::BAD_REQUEST,
            "invalid_library_path",
            json!({"name": "File", "media_type": "book", "paths": [path_string(&file_path)]}),
        ),
        (
            StatusCode::BAD_REQUEST,
            "invalid_library_path",
            json!({"name": "Data dir", "media_type": "book", "paths": [path_string(&data_dir)]}),
        ),
        (
            StatusCode::BAD_REQUEST,
            "invalid_library_path",
            json!({"name": "Nested data dir", "media_type": "book", "paths": [path_string(&nested_data_dir)]}),
        ),
        (
            StatusCode::BAD_REQUEST,
            "invalid_library_path",
            json!({"name": "Cache dir", "media_type": "book", "paths": [path_string(&cache_dir)]}),
        ),
        (
            StatusCode::BAD_REQUEST,
            "invalid_library_path",
            json!({"name": "Covers dir", "media_type": "book", "paths": [path_string(&covers_dir)]}),
        ),
        (
            StatusCode::BAD_REQUEST,
            "invalid_library",
            json!({"name": "Duplicate", "media_type": "book", "paths": [path_string(&valid_root), path_string(&valid_root)]}),
        ),
        (
            StatusCode::BAD_REQUEST,
            "invalid_library",
            json!({"name": "Too many", "media_type": "book", "paths": many_paths}),
        ),
        (
            StatusCode::BAD_REQUEST,
            "invalid_library",
            json!({"name": "No paths", "media_type": "book", "paths": []}),
        ),
        (
            StatusCode::BAD_REQUEST,
            "invalid_library",
            json!({"name": "   ", "media_type": "book", "paths": [path_string(&valid_root)]}),
        ),
        (
            StatusCode::BAD_REQUEST,
            "invalid_library",
            json!({"name": "x".repeat(121), "media_type": "book", "paths": [path_string(&valid_root)]}),
        ),
        (
            StatusCode::BAD_REQUEST,
            "invalid_library",
            json!({"name": "Comic", "media_type": "comic", "paths": [path_string(&valid_root)]}),
        ),
        (
            StatusCode::BAD_REQUEST,
            "invalid_library",
            json!({"name": "Extra field", "media_type": "book", "paths": [path_string(&valid_root)], "enabled": false}),
        ),
        (
            StatusCode::BAD_REQUEST,
            "invalid_library",
            json!({"id": "Bad Id", "name": "Bad id", "media_type": "book", "paths": [path_string(&valid_root)]}),
        ),
    ];
    for (status, code, body) in payload_cases {
        let response = post_library(&app, &admin, &body).await;
        assert_error(&response, status, code);
    }
    // Missing required fields and malformed bodies are typed 400s, not generic
    // axum rejections.
    for body in [
        json!({"name": "No media type", "paths": [path_string(&valid_root)]}),
        json!({"media_type": "book", "paths": [path_string(&valid_root)]}),
    ] {
        assert_error(
            &post_library(&app, &admin, &body).await,
            StatusCode::BAD_REQUEST,
            "invalid_library",
        );
    }
    for raw in ["", "{not json", "[]"] {
        let response = call(
            &app,
            authed_raw(
                Method::POST,
                LIBRARIES_PATH,
                &admin.cookie,
                &admin.csrf,
                raw,
            ),
        )
        .await;
        assert_error(&response, StatusCode::BAD_REQUEST, "invalid_library");
    }
    // Nothing above created a row.
    assert_eq!(list_admin_libraries(&app, &admin).await["total"], 0);
}
