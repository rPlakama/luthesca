//! LIBUI backend integration suite: PATCH (rename/re-type/re-path/enable),
//! read-only declarative (`env.yaml`) roots and restart/resync persistence.
//!
//! Part of the LIBUI admin-library suite (see `libui_support`).

mod common;
mod libui_support;

use axum::http::{Method, StatusCode};
use common::*;
use libui_support::*;
use luthesca_server::config::{LibraryConfig, MediaType};
use luthesca_server::server::services::sync_configured_libraries;
use serde_json::json;

// ---------------------------------------------------------------------------
// Patch
// ---------------------------------------------------------------------------

#[tokio::test]
async fn patch_library_updates_fields_and_toggles_enabled() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    let first_root = root_dir(&app, "patch-first");
    let second_root = root_dir(&app, "patch-second");
    let canonical_second = second_root.canonicalize().expect("canonical second root");
    let created = post_library(
        &app,
        &admin,
        &json!({"id": "lib-patch", "name": "Patch Me", "media_type": "book", "paths": [path_string(&first_root)]}),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
    let created_at = created.json()["library"]["created_at"]
        .as_i64()
        .expect("created_at");
    insert_work(
        &app,
        &FixtureWork {
            id: "patch-work",
            library_id: "lib-patch",
            title: "Patch Work",
            sort_title: "patch work",
            ..FixtureWork::default()
        },
    )
    .await;

    // Rename, re-type and replace the path list; the id stays immutable.
    let patched = patch_library(
        &app,
        &admin,
        "lib-patch",
        &json!({"name": "  Renamed  ", "media_type": "novel", "paths": [path_string(&second_root)]}),
    )
    .await;
    assert_eq!(patched.status, StatusCode::OK, "{:?}", patched.body);
    let library = patched.json()["library"].clone();
    assert_eq!(library["id"], "lib-patch");
    assert_eq!(library["name"], "Renamed");
    assert_eq!(library["media_type"], "novel");
    assert_eq!(
        library["paths"][0].as_str().expect("path"),
        canonical_second.display().to_string()
    );
    assert_eq!(library["created_at"], created_at);
    assert_eq!(library["work_count"], 1);

    // Bad patch bodies are typed; unknown ids are 404; the id cannot change.
    assert_error(
        &patch_library(&app, &admin, "lib-patch", &json!({})).await,
        StatusCode::BAD_REQUEST,
        "invalid_library",
    );
    assert_error(
        &patch_library(&app, &admin, "lib-patch", &json!({"id": "other"})).await,
        StatusCode::BAD_REQUEST,
        "invalid_library",
    );
    assert_error(
        &patch_library(&app, &admin, "lib-patch", &json!({"media_type": "comic"})).await,
        StatusCode::BAD_REQUEST,
        "invalid_library",
    );
    assert_error(
        &patch_library(&app, &admin, "lib-missing", &json!({"name": "Nope"})).await,
        StatusCode::NOT_FOUND,
        "not_found",
    );
    assert_error(
        &patch_library(
            &app,
            &admin,
            "lib-patch",
            &json!({"paths": ["relative/path"]}),
        )
        .await,
        StatusCode::BAD_REQUEST,
        "invalid_library_path",
    );
    // Failed patches left the row untouched.
    assert_eq!(
        find_library(&list_admin_libraries(&app, &admin).await, "lib-patch")["name"],
        "Renamed"
    );

    // `enabled=false` removes it from the catalog/auth view and the scan
    // candidate set while the admin list still reports it.
    let disabled = patch_library(&app, &admin, "lib-patch", &json!({"enabled": false})).await;
    assert_eq!(disabled.status, StatusCode::OK, "{:?}", disabled.body);
    assert_eq!(disabled.json()["library"]["enabled"], false);
    assert_eq!(
        find_library(&list_admin_libraries(&app, &admin).await, "lib-patch")["enabled"],
        false
    );
    assert!(
        !catalog_library_ids(&app, &admin)
            .await
            .contains(&"lib-patch".to_owned())
    );
    let scan = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/admin/scan?library_id=lib-patch",
            &admin.cookie,
            &admin.csrf,
            &json!({}),
        ),
    )
    .await;
    assert_error(&scan, StatusCode::BAD_REQUEST, "invalid_request");

    // Re-enabling restores the catalog entry.
    let enabled = patch_library(&app, &admin, "lib-patch", &json!({"enabled": true})).await;
    assert_eq!(enabled.status, StatusCode::OK, "{:?}", enabled.body);
    assert!(
        catalog_library_ids(&app, &admin)
            .await
            .contains(&"lib-patch".to_owned())
    );
}

// ---------------------------------------------------------------------------
// Declarative (`env.yaml`) roots are read-only
// ---------------------------------------------------------------------------

#[tokio::test]
async fn configured_libraries_are_read_only() {
    let app = TestApp::with_config(|config, dir| {
        let env_root = dir.join("env-manga");
        std::fs::create_dir_all(&env_root).expect("configured root");
        config.scanner.libraries = vec![LibraryConfig {
            id: "env-manga".to_owned(),
            name: "Env Manga".to_owned(),
            media_type: MediaType::Manga,
            paths: vec![env_root],
        }];
    })
    .await;
    let admin = bootstrap_admin(&app).await;
    sync_configured_libraries(&app.state)
        .await
        .expect("seed configured libraries");

    let listed = list_admin_libraries(&app, &admin).await;
    let configured = find_library(&listed, "env-manga");
    assert_eq!(configured["configured"], true);
    assert_eq!(configured["enabled"], true);
    assert_eq!(configured["name"], "Env Manga");
    assert!(
        catalog_library_ids(&app, &admin)
            .await
            .contains(&"env-manga".to_owned())
    );

    // Both mutations are refused with the typed config-managed conflict.
    assert_error(
        &patch_library(&app, &admin, "env-manga", &json!({"name": "Renamed"})).await,
        StatusCode::CONFLICT,
        "configured_library",
    );
    assert_error(
        &delete_library(&app, &admin, "env-manga").await,
        StatusCode::CONFLICT,
        "configured_library",
    );
    // The row is untouched and still visible.
    let after = list_admin_libraries(&app, &admin).await;
    assert_eq!(find_library(&after, "env-manga")["name"], "Env Manga");
    assert_eq!(after["total"], 1);
}

// ---------------------------------------------------------------------------
// Restart persistence / configured resync
// ---------------------------------------------------------------------------

#[tokio::test]
async fn database_managed_library_survives_a_configured_resync() {
    let app = TestApp::with_config(|config, dir| {
        let env_root = dir.join("env-novels");
        std::fs::create_dir_all(&env_root).expect("configured root");
        config.scanner.libraries = vec![LibraryConfig {
            id: "env-novels".to_owned(),
            name: "Env Novels".to_owned(),
            media_type: MediaType::Novel,
            paths: vec![env_root],
        }];
    })
    .await;
    let admin = bootstrap_admin(&app).await;
    sync_configured_libraries(&app.state)
        .await
        .expect("seed configured libraries");
    let runtime_root = root_dir(&app, "runtime-library");
    let created = post_library(
        &app,
        &admin,
        &json!({"id": "runtime-books", "name": "Runtime Books", "media_type": "book", "paths": [path_string(&runtime_root)]}),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
    let runtime_created_at = created.json()["library"]["created_at"]
        .as_i64()
        .expect("created_at");

    // Simulate a restart: `main` re-runs the declarative seeding pass against
    // the same data directory (UPSERT only, never deletes).
    sync_configured_libraries(&app.state)
        .await
        .expect("restart resync");
    let listed = list_admin_libraries(&app, &admin).await;
    assert_eq!(listed["total"], 2, "{listed}");
    let runtime = find_library(&listed, "runtime-books");
    assert_eq!(runtime["name"], "Runtime Books");
    assert_eq!(runtime["configured"], false);
    assert_eq!(runtime["created_at"], runtime_created_at);
    assert_eq!(
        runtime["paths"][0],
        runtime_root
            .canonicalize()
            .expect("root")
            .display()
            .to_string()
    );

    // The declarative row is re-forced to the env.yaml definition: a manual
    // DB tamper (disable + rename) is repaired by the startup sync.
    app.execute(
        "UPDATE library_roots SET enabled = 0, name = 'tampered' WHERE id = 'env-novels'",
        &[],
    )
    .await;
    sync_configured_libraries(&app.state)
        .await
        .expect("restart resync after tamper");
    assert_eq!(
        scalar_i64(
            &app,
            "SELECT enabled FROM library_roots WHERE id = 'env-novels'",
            &[]
        )
        .await,
        1
    );
    assert_eq!(
        scalar_string(
            &app,
            "SELECT name FROM library_roots WHERE id = 'env-novels'",
            &[]
        )
        .await,
        "Env Novels"
    );
}
