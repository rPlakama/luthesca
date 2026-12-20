//! LIBUI backend integration suite: destructive DELETE (FK cascade, FTS
//! cleanup, `works_removed`, files untouched) and the end-to-end `fd` scan of a
//! library created through the admin API.
//!
//! Part of the LIBUI admin-library suite (see `libui_support`).

mod common;
mod libui_support;

use axum::http::{Method, StatusCode};
use common::*;
use libui_support::*;
use serde_json::json;

// ---------------------------------------------------------------------------
// Delete: cascade and file safety
// ---------------------------------------------------------------------------

#[tokio::test]
async fn delete_library_cascades_catalog_rows_and_never_touches_files() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    let doomed_root = root_dir(&app, "doomed-library");
    let nested = doomed_root.join("nested");
    std::fs::create_dir_all(&nested).expect("nested directory");
    let keep_file = write_text_book(&doomed_root, "keep.txt");
    let nested_file = nested.join("also-kept.txt");
    std::fs::write(&nested_file, "still here").expect("nested fixture file");
    let created = post_library(
        &app,
        &admin,
        &json!({"id": "lib-delete", "name": "Delete Me", "media_type": "book", "paths": [path_string(&doomed_root)]}),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
    // A second, unrelated library with one work must survive the delete.
    let safe_root = root_dir(&app, "safe-library");
    assert_eq!(
        post_library(
            &app,
            &admin,
            &json!({"id": "lib-safe", "name": "Safe", "media_type": "book", "paths": [path_string(&safe_root)]}),
        )
        .await
        .status,
        StatusCode::CREATED
    );
    insert_work(
        &app,
        &FixtureWork {
            id: "safe-work",
            library_id: "lib-safe",
            title: "Safe Work",
            sort_title: "safe work",
            ..FixtureWork::default()
        },
    )
    .await;

    insert_work(
        &app,
        &FixtureWork {
            id: "doomed-work",
            library_id: "lib-delete",
            title: "Doomed Work",
            sort_title: "doomed work",
            series_title: Some("Doomed Series"),
            chapter_count: 2,
            ..FixtureWork::default()
        },
    )
    .await;
    insert_tag(&app, "doomed-work", "genre-a").await;
    insert_search_row(
        &app,
        "doomed-work",
        "lib-delete",
        "Doomed Work",
        "Author",
        "tag",
    )
    .await;
    let bob = fixture_user(&app, "bob", "password123", &["lib-delete", "lib-safe"]).await;
    app.execute(
        "INSERT INTO reading_progress (account_id, work_id, chapter_idx, page_idx, block_idx, \
         char_offset, pct, completed, updated_at) VALUES (?1, 'doomed-work', 1, 0, 0, 0, 0.5, 0, 1)",
        &[&bob.account_id],
    )
    .await;
    app.execute(
        "INSERT INTO bookmarks (id, account_id, work_id, label, created_at) \
         VALUES ('bookmark-1', ?1, 'doomed-work', '', 1)",
        &[&bob.account_id],
    )
    .await;
    app.execute(
        "INSERT INTO collections (id, account_id, name, description, created_at, updated_at) \
         VALUES ('collection-1', ?1, 'Shelf', '', 1, 1)",
        &[&bob.account_id],
    )
    .await;
    app.execute(
        "INSERT INTO collection_items (collection_id, work_id, position, added_at) \
         VALUES ('collection-1', 'doomed-work', 0, 1)",
        &[],
    )
    .await;
    app.execute(
        "INSERT INTO read_history (account_id, work_id, chapter_idx, opened_at) \
         VALUES (?1, 'doomed-work', 1, 1)",
        &[&bob.account_id],
    )
    .await;

    let deleted = delete_library(&app, &admin, "lib-delete").await;
    assert_eq!(deleted.status, StatusCode::OK, "{:?}", deleted.body);
    let body = deleted.json();
    assert_eq!(body["deleted"], true);
    assert_eq!(body["works_removed"], 1);

    // Every catalogue row of the deleted library is gone (FK cascade) ...
    assert_eq!(
        scalar_i64(
            &app,
            "SELECT COUNT(*) FROM library_roots WHERE id = 'lib-delete'",
            &[]
        )
        .await,
        0
    );
    assert_eq!(
        scalar_i64(
            &app,
            "SELECT COUNT(*) FROM works WHERE library_id = 'lib-delete'",
            &[]
        )
        .await,
        0
    );
    assert_eq!(
        scalar_i64(
            &app,
            "SELECT COUNT(*) FROM series WHERE library_id = 'lib-delete'",
            &[]
        )
        .await,
        0
    );
    assert_eq!(
        scalar_i64(
            &app,
            "SELECT COUNT(*) FROM chapters WHERE work_id = 'doomed-work'",
            &[]
        )
        .await,
        0
    );
    assert_eq!(
        scalar_i64(
            &app,
            "SELECT COUNT(*) FROM work_tags WHERE work_id = 'doomed-work'",
            &[]
        )
        .await,
        0
    );
    assert_eq!(
        scalar_i64(
            &app,
            "SELECT COUNT(*) FROM reading_progress WHERE work_id = 'doomed-work'",
            &[]
        )
        .await,
        0
    );
    assert_eq!(
        scalar_i64(
            &app,
            "SELECT COUNT(*) FROM bookmarks WHERE work_id = 'doomed-work'",
            &[]
        )
        .await,
        0
    );
    assert_eq!(
        scalar_i64(
            &app,
            "SELECT COUNT(*) FROM collection_items WHERE work_id = 'doomed-work'",
            &[]
        )
        .await,
        0
    );
    assert_eq!(
        scalar_i64(
            &app,
            "SELECT COUNT(*) FROM read_history WHERE work_id = 'doomed-work'",
            &[]
        )
        .await,
        0
    );
    assert_eq!(
        scalar_i64(
            &app,
            "SELECT COUNT(*) FROM account_library_access WHERE library_id = 'lib-delete'",
            &[]
        )
        .await,
        0
    );
    // ... including the standalone FTS projection.
    assert_eq!(
        scalar_i64(
            &app,
            "SELECT COUNT(*) FROM work_search WHERE library_id = 'lib-delete'",
            &[]
        )
        .await,
        0
    );
    // The unrelated library/works are untouched.
    assert_eq!(
        scalar_i64(
            &app,
            "SELECT COUNT(*) FROM works WHERE library_id = 'lib-safe'",
            &[]
        )
        .await,
        1
    );
    assert_eq!(
        scalar_i64(
            &app,
            "SELECT COUNT(*) FROM account_library_access WHERE library_id = 'lib-safe'",
            &[]
        )
        .await,
        1
    );
    // The destructive operation never touches the filesystem.
    assert!(doomed_root.is_dir(), "library root directory must survive");
    assert!(keep_file.is_file(), "library file must survive");
    assert_eq!(
        std::fs::read_to_string(&nested_file).expect("nested file"),
        "still here"
    );
    // A second delete is a plain typed 404.
    assert_error(
        &delete_library(&app, &admin, "lib-delete").await,
        StatusCode::NOT_FOUND,
        "not_found",
    );
    assert!(
        !catalog_library_ids(&app, &admin)
            .await
            .contains(&"lib-delete".to_owned())
    );
}

// ---------------------------------------------------------------------------
// End-to-end scan of an API-created library
// ---------------------------------------------------------------------------

#[tokio::test]
async fn scan_indexes_an_api_created_library_and_skips_disabled_ones() {
    // The gate runs inside `nix develop`, which pins `fd`; skip cleanly if a
    // bare environment lacks it (same policy as the admin_events suite).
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
    let root = root_dir(&app, "scanned-library");
    write_text_book(&root, "first-book.txt");
    write_text_book(&root, "second-book.txt");
    let created = post_library(
        &app,
        &admin,
        &json!({"id": "scanned-lib", "name": "Scanned Library", "media_type": "book", "paths": [path_string(&root)]}),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);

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
    let report = wait_for_scan(&app, &admin.cookie).await;
    assert_eq!(report["updated"], 2, "{report}");

    let listed = list_admin_libraries(&app, &admin).await;
    let library = find_library(&listed, "scanned-lib");
    assert_eq!(library["work_count"], 2);
    assert!(library["last_scan_at"].as_i64().expect("last_scan_at") > 0);
    let last_scan_ms = library["last_scan_ms"].as_i64().expect("last_scan_ms");
    assert!(last_scan_ms >= 0);
    let catalog = call(&app, get(CATALOG_LIBRARIES_PATH, Some(&admin.cookie))).await;
    assert_eq!(catalog.json()["libraries"][0]["work_count"], 2);

    // Disabling the library hides it from the catalog and the scan candidate
    // set (the trigger rejects a scan of a disabled root up front).
    let disabled = patch_library(&app, &admin, "scanned-lib", &json!({"enabled": false})).await;
    assert_eq!(disabled.status, StatusCode::OK, "{:?}", disabled.body);
    assert!(
        !catalog_library_ids(&app, &admin)
            .await
            .contains(&"scanned-lib".to_owned())
    );
    let scan = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/admin/scan?library_id=scanned-lib",
            &admin.cookie,
            &admin.csrf,
            &json!({}),
        ),
    )
    .await;
    assert_error(&scan, StatusCode::BAD_REQUEST, "invalid_request");
}
