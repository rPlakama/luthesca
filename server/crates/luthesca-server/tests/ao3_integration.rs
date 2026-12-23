//! End-to-end integration and security tests for the AO3 server integration.

#[path = "ao3_integration/account_isolation.rs"]
mod account_isolation;
#[path = "ao3_integration/admin_writes.rs"]
mod admin_writes;
mod common;
#[path = "ao3_integration/search.rs"]
mod search;

use axum::http::{Method, StatusCode};
use common::{TestApp, authed_json, bootstrap_admin, call, fixture_user, get};
use serde_json::json;

#[tokio::test]
async fn ao3_disabled_by_default_and_lazy_open_on_enable() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    let user = fixture_user(&app, "reader", "correct horse battery staple", &[]).await;

    let ao3_db = app.services.ao3.db_path().to_path_buf();
    let known_tags_db = app.services.ao3.known_tags_db_path().to_path_buf();
    assert!(
        !ao3_db.exists(),
        "ao3.db must not exist on disk while AO3 is disabled"
    );
    assert!(
        !known_tags_db.exists(),
        "ao3_known_tags.db must not exist on disk while AO3 is disabled"
    );

    // /api/v1/auth/me advertises ao3_enabled == false
    let me = call(&app, get("/api/v1/auth/me", Some(&admin.cookie))).await;
    assert_eq!(me.status, StatusCode::OK);
    assert_eq!(me.json()["features"]["ao3_enabled"], json!(false));
    assert_eq!(me.json()["features"]["ao3_writes_enabled"], json!(false));

    // /api/v1/ao3/session is rejected when disabled and still does not create ao3.db
    let sess = call(&app, get("/api/v1/ao3/session", Some(&admin.cookie))).await;
    assert_eq!(sess.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(sess.error_code(), "ao3_disabled");
    assert!(
        !ao3_db.exists(),
        "disabled AO3 request must not create ao3.db"
    );

    // Non-admin user receives 403 on GET and PATCH /api/v1/admin/external/ao3
    let user_get = call(&app, get("/api/v1/admin/external/ao3", Some(&user.cookie))).await;
    assert_eq!(user_get.status, StatusCode::FORBIDDEN);
    let user_patch = call(
        &app,
        authed_json(
            Method::PATCH,
            "/api/v1/admin/external/ao3",
            &user.cookie,
            &user.csrf,
            &json!({ "enabled": true }),
        ),
    )
    .await;
    assert_eq!(user_patch.status, StatusCode::FORBIDDEN);

    // Admin enables AO3 -> ao3.db is lazily created
    let enable = call(
        &app,
        authed_json(
            Method::PATCH,
            "/api/v1/admin/external/ao3",
            &admin.cookie,
            &admin.csrf,
            &json!({ "enabled": true, "allow_writes": false }),
        ),
    )
    .await;
    assert_eq!(enable.status, StatusCode::OK);
    assert_eq!(enable.json()["config"]["enabled"], json!(true));
    assert_eq!(enable.json()["config"]["allow_writes"], json!(false));
    assert!(
        ao3_db.exists(),
        "ao3.db should be created once AO3 is enabled"
    );
    assert!(
        known_tags_db.exists(),
        "ao3_known_tags.db should be created alongside ao3.db once AO3 is enabled"
    );

    // /api/v1/auth/me now advertises ao3_enabled == true, ao3_writes_enabled == false
    let me2 = call(&app, get("/api/v1/auth/me", Some(&admin.cookie))).await;
    assert_eq!(me2.status, StatusCode::OK);
    assert_eq!(me2.json()["features"]["ao3_enabled"], json!(true));
    assert_eq!(me2.json()["features"]["ao3_writes_enabled"], json!(false));

    // /api/v1/ao3/session now succeeds
    let sess2 = call(&app, get("/api/v1/ao3/session", Some(&admin.cookie))).await;
    assert_eq!(sess2.status, StatusCode::OK);
    assert_eq!(sess2.json()["session"]["state"], json!("logged-out"));

    // Flush checkpoints ao3.db as well
    let flush = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/admin/flush",
            &admin.cookie,
            &admin.csrf,
            &json!({}),
        ),
    )
    .await;
    assert_eq!(flush.status, StatusCode::OK);
    let flush_json = flush.json();
    let dbs: Vec<&str> = flush_json["checkpoints"]
        .as_array()
        .expect("checkpoints array")
        .iter()
        .filter_map(|c| c["database"].as_str())
        .collect();
    assert!(dbs.contains(&"ao3.db"), "flush should checkpoint ao3.db");
    assert!(
        dbs.contains(&"ao3_known_tags.db"),
        "flush should checkpoint ao3_known_tags.db"
    );
}

#[tokio::test]
async fn ao3_writes_gated_by_admin_policy() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;

    // Enable AO3 with writes disabled
    let enable = call(
        &app,
        authed_json(
            Method::PATCH,
            "/api/v1/admin/external/ao3",
            &admin.cookie,
            &admin.csrf,
            &json!({ "enabled": true, "allow_writes": false }),
        ),
    )
    .await;
    assert_eq!(enable.status, StatusCode::OK);

    // Kudos rejected with ao3_writes_disabled
    let kudos_blocked = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/ao3/works/12345/kudos",
            &admin.cookie,
            &admin.csrf,
            &json!({}),
        ),
    )
    .await;
    assert_eq!(kudos_blocked.status, StatusCode::FORBIDDEN);
    assert_eq!(kudos_blocked.error_code(), "ao3_writes_disabled");

    // Admin enables allow_writes
    let enable_writes = call(
        &app,
        authed_json(
            Method::PATCH,
            "/api/v1/admin/external/ao3",
            &admin.cookie,
            &admin.csrf,
            &json!({ "allow_writes": true }),
        ),
    )
    .await;
    assert_eq!(enable_writes.status, StatusCode::OK);
    assert_eq!(enable_writes.json()["config"]["allow_writes"], json!(true));

    // Now the writes gate passes and the logged-out AO3 session guard triggers instead
    let kudos_logged_out = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/ao3/works/12345/kudos",
            &admin.cookie,
            &admin.csrf,
            &json!({}),
        ),
    )
    .await;
    assert_eq!(kudos_logged_out.status, StatusCode::FORBIDDEN);
    assert_eq!(kudos_logged_out.error_code(), "forbidden");
}
