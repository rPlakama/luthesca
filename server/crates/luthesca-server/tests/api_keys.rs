//! API-key authentication, scopes, policy, likes and progress integration tests.

mod common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use common::*;
use serde_json::{Value, json};

fn bearer_request(method: Method, path: &str, token: &str, body: Option<&Value>) -> Request<Body> {
    let builder = Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, HOST)
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
    match body {
        Some(body) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .expect("bearer request"),
        None => builder.body(Body::empty()).expect("bearer request"),
    }
}

async fn create_key(
    app: &TestApp,
    session: &Session,
    name: &str,
    scopes: &[&str],
    expires_in_days: Option<i64>,
) -> (String, String) {
    let mut payload = json!({ "name": name, "scopes": scopes });
    if let Some(days) = expires_in_days {
        payload["expires_in_days"] = json!(days);
    }
    let response = call(
        app,
        authed_json(
            Method::POST,
            "/api/v1/api-keys",
            &session.cookie,
            &session.csrf,
            &payload,
        ),
    )
    .await;
    assert_eq!(response.status, StatusCode::CREATED, "{:?}", response.body);
    let body = response.json();
    (
        body["key"]["id"].as_str().expect("key id").to_owned(),
        body["token"].as_str().expect("plaintext token").to_owned(),
    )
}

#[tokio::test]
async fn keys_store_only_hashes_and_client_me_never_exposes_csrf() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    let (key_id, token) = create_key(
        &app,
        &admin,
        "Reader",
        &["catalog:read", "progress:read"],
        Some(30),
    )
    .await;
    assert!(token.starts_with("ltc_"), "{token}");
    assert_eq!(token.len(), 12 + 1 + 64);

    let row = sqlx::query_as::<_, (String, String, String)>(
        "SELECT prefix, token_hash, scopes_json FROM api_keys WHERE id = ?1",
    )
    .bind(&key_id)
    .fetch_one(&app.state.databases.library_read)
    .await
    .expect("stored api key row");
    assert_eq!(row.0, token[..12]);
    assert_eq!(row.1.len(), 64);
    assert_ne!(row.1, token);
    assert!(!row.1.contains(&token[12..]));
    assert_eq!(row.2, "[\"catalog:read\",\"progress:read\"]");

    let list = call(&app, get("/api/v1/api-keys", Some(&admin.cookie))).await;
    assert_eq!(list.status, StatusCode::OK);
    let list_text = String::from_utf8_lossy(&list.body);
    assert!(!list_text.contains(&token), "listing leaked plaintext");
    assert!(!list_text.contains(&row.1), "listing leaked token hash");

    let me = call(
        &app,
        bearer_request(Method::GET, "/api/v1/client/me", &token, None),
    )
    .await;
    assert_eq!(me.status, StatusCode::OK, "{:?}", me.body);
    let me_json = me.json();
    assert_eq!(me_json["auth"]["type"], "api_key");
    assert_eq!(me_json["auth"]["key"]["id"], key_id);
    assert_eq!(me_json["auth"]["key"]["prefix"], token[..12]);
    assert_eq!(me_json["rate_limit"]["requests_per_minute"], 120);
    let me_text = String::from_utf8_lossy(&me.body);
    assert!(!me_text.contains("csrf_token"));

    // Browser-session routes and auth/me are not available to API keys.
    let auth_me = call(
        &app,
        bearer_request(Method::GET, "/api/v1/auth/me", &token, None),
    )
    .await;
    assert_eq!(auth_me.status, StatusCode::FORBIDDEN);
    let manage = call(
        &app,
        bearer_request(Method::GET, "/api/v1/api-keys", &token, None),
    )
    .await;
    assert_eq!(manage.status, StatusCode::FORBIDDEN);

    // Malformed tokens and unknown paths fail closed.
    let malformed = call(
        &app,
        bearer_request(Method::GET, "/api/v1/client/me", "not-a-token", None),
    )
    .await;
    assert_eq!(malformed.status, StatusCode::UNAUTHORIZED);
    let unknown = call(
        &app,
        bearer_request(Method::GET, "/api/v1/not-a-route", &token, None),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::FORBIDDEN);

    // Sending both credentials is rejected rather than picking one.
    let mut mixed = bearer_request(Method::GET, "/api/v1/client/me", &token, None);
    mixed.headers_mut().insert(
        header::COOKIE,
        axum::http::HeaderValue::from_str(&admin.cookie).expect("cookie"),
    );
    let mixed_response = call(&app, mixed).await;
    assert_eq!(mixed_response.status, StatusCode::BAD_REQUEST);

    let empty_name = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/api-keys",
            &admin.cookie,
            &admin.csrf,
            &json!({ "name": "  ", "scopes": ["catalog:read"] }),
        ),
    )
    .await;
    assert_eq!(empty_name.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn scopes_gate_each_endpoint_family_and_likes_work() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    insert_library(&app, "lib-a", "Library A", &[]).await;
    insert_work(
        &app,
        &FixtureWork {
            id: "w-a",
            title: "Work A",
            sort_title: "work a",
            library_id: "lib-a",
            ..Default::default()
        },
    )
    .await;

    let (_, catalog_only) = create_key(&app, &admin, "Catalog", &["catalog:read"], None).await;
    let works = call(
        &app,
        bearer_request(Method::GET, "/api/v1/works", &catalog_only, None),
    )
    .await;
    assert_eq!(works.status, StatusCode::OK);
    let cover = call(
        &app,
        bearer_request(Method::GET, "/api/v1/works/w-a/cover", &catalog_only, None),
    )
    .await;
    assert_eq!(cover.status, StatusCode::FORBIDDEN);
    assert_eq!(cover.error_code(), "insufficient_scope");
    let progress_denied = call(
        &app,
        bearer_request(
            Method::PUT,
            "/api/v1/progress/w-a",
            &catalog_only,
            Some(&json!({ "chapter_idx": 1, "pct": 0.5 })),
        ),
    )
    .await;
    assert_eq!(progress_denied.status, StatusCode::FORBIDDEN);
    assert_eq!(progress_denied.error_code(), "insufficient_scope");
    let likes_denied = call(
        &app,
        bearer_request(Method::GET, "/api/v1/likes", &catalog_only, None),
    )
    .await;
    assert_eq!(likes_denied.status, StatusCode::FORBIDDEN);
    assert_eq!(likes_denied.error_code(), "insufficient_scope");

    let prefs_denied = call(
        &app,
        bearer_request(Method::GET, "/api/v1/prefs", &catalog_only, None),
    )
    .await;
    assert_eq!(prefs_denied.status, StatusCode::FORBIDDEN);
    assert_eq!(prefs_denied.error_code(), "insufficient_scope");

    let (_, reader_key) = create_key(
        &app,
        &admin,
        "Reader",
        &[
            "catalog:read",
            "progress:read",
            "progress:write",
            "likes:read",
            "likes:write",
            "prefs:read",
        ],
        None,
    )
    .await;

    let prefs = call(
        &app,
        bearer_request(Method::GET, "/api/v1/prefs", &reader_key, None),
    )
    .await;
    assert_eq!(prefs.status, StatusCode::OK);
    assert!(prefs.json()["prefs"].is_object());

    let put = call(
        &app,
        bearer_request(
            Method::PUT,
            "/api/v1/progress/w-a",
            &reader_key,
            Some(&json!({ "chapter_idx": 1, "pct": 0.5 })),
        ),
    )
    .await;
    assert_eq!(put.status, StatusCode::OK, "{:?}", put.body);
    let get = call(
        &app,
        bearer_request(Method::GET, "/api/v1/progress/w-a", &reader_key, None),
    )
    .await;
    assert_eq!(get.status, StatusCode::OK);
    assert_eq!(get.json()["progress"]["chapter_idx"], 1);
    let list = call(
        &app,
        bearer_request(Method::GET, "/api/v1/progress", &reader_key, None),
    )
    .await;
    assert_eq!(list.status, StatusCode::OK);
    assert_eq!(list.json()["items"][0]["work_id"], "w-a");

    // Looks/progress writes still work with a Bearer token and no CSRF header,
    // while the same request with a cookie but no CSRF token is rejected.
    let mut cookie_write = browser_json(
        Method::PUT,
        "/api/v1/progress/w-a",
        &json!({ "chapter_idx": 1, "pct": 0.6 }),
    );
    cookie_write.headers_mut().insert(
        header::COOKIE,
        axum::http::HeaderValue::from_str(&admin.cookie).expect("cookie"),
    );
    let csrf_rejected = call(&app, cookie_write).await;
    assert_eq!(csrf_rejected.status, StatusCode::FORBIDDEN);
    assert_eq!(csrf_rejected.error_code(), "csrf_rejected");

    let like = call(
        &app,
        bearer_request(Method::PUT, "/api/v1/works/w-a/like", &reader_key, None),
    )
    .await;
    assert_eq!(like.status, StatusCode::OK);
    assert_eq!(like.json()["liked"], true);
    let like_again = call(
        &app,
        bearer_request(Method::PUT, "/api/v1/works/w-a/like", &reader_key, None),
    )
    .await;
    assert_eq!(like_again.json()["liked"], true);
    assert_eq!(
        like.json()["liked_at"].as_i64(),
        like_again.json()["liked_at"].as_i64()
    );
    let like_state = call(
        &app,
        bearer_request(Method::GET, "/api/v1/works/w-a/like", &reader_key, None),
    )
    .await;
    assert_eq!(like_state.json()["liked"], true);
    let likes = call(
        &app,
        bearer_request(Method::GET, "/api/v1/likes", &reader_key, None),
    )
    .await;
    assert_eq!(likes.status, StatusCode::OK);
    assert_eq!(likes.json()["items"][0]["id"], "w-a");
    let unlike = call(
        &app,
        bearer_request(Method::DELETE, "/api/v1/works/w-a/like", &reader_key, None),
    )
    .await;
    assert_eq!(unlike.json()["liked"], false);
    let likes_after = call(
        &app,
        bearer_request(Method::GET, "/api/v1/likes", &reader_key, None),
    )
    .await;
    assert_eq!(
        likes_after.json()["items"].as_array().expect("items").len(),
        0
    );

    let user = fixture_user(&app, "alice", "password123", &["lib-a"]).await;
    let admin_scope_denied = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/api-keys",
            &user.cookie,
            &user.csrf,
            &json!({ "name": "Too broad", "scopes": ["admin:read"] }),
        ),
    )
    .await;
    assert_eq!(admin_scope_denied.status, StatusCode::FORBIDDEN);
    let bad_scope = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/api-keys",
            &user.cookie,
            &user.csrf,
            &json!({ "name": "Unknown", "scopes": ["bogus"] }),
        ),
    )
    .await;
    assert_eq!(bad_scope.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn key_lifecycle_and_fresh_acl_role_enforcement() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    insert_library(&app, "lib-a", "Library A", &[]).await;
    insert_library(&app, "lib-b", "Library B", &[]).await;
    insert_work(
        &app,
        &FixtureWork {
            id: "w-a",
            title: "Work A",
            sort_title: "work a",
            library_id: "lib-a",
            ..Default::default()
        },
    )
    .await;
    insert_work(
        &app,
        &FixtureWork {
            id: "w-b",
            title: "Work B",
            sort_title: "work b",
            library_id: "lib-b",
            ..Default::default()
        },
    )
    .await;

    let alice = fixture_user(&app, "alice", "password123", &["lib-a"]).await;
    let (key_id, token) = create_key(
        &app,
        &alice,
        "Alice client",
        &[
            "catalog:read",
            "media:read",
            "progress:read",
            "progress:write",
            "likes:read",
            "likes:write",
        ],
        None,
    )
    .await;

    let works = call(
        &app,
        bearer_request(Method::GET, "/api/v1/works", &token, None),
    )
    .await;
    assert_eq!(works.status, StatusCode::OK);
    let items = works.json()["items"].as_array().expect("items").to_vec();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], "w-a");

    let forbidden_work = call(
        &app,
        bearer_request(Method::GET, "/api/v1/works/w-b", &token, None),
    )
    .await;
    assert_eq!(forbidden_work.status, StatusCode::FORBIDDEN);
    let forbidden_like = call(
        &app,
        bearer_request(Method::PUT, "/api/v1/works/w-b/like", &token, None),
    )
    .await;
    assert_eq!(forbidden_like.status, StatusCode::FORBIDDEN);
    let allowed_like = call(
        &app,
        bearer_request(Method::PUT, "/api/v1/works/w-a/like", &token, None),
    )
    .await;
    assert_eq!(allowed_like.status, StatusCode::OK);
    let progress = call(
        &app,
        bearer_request(
            Method::PUT,
            "/api/v1/progress/w-a",
            &token,
            Some(&json!({ "chapter_idx": 1, "pct": 0.25 })),
        ),
    )
    .await;
    assert_eq!(progress.status, StatusCode::OK);

    // Revoking library access takes effect on the very next key request.
    sqlx::query("UPDATE account_library_access SET can_read = 0 WHERE account_id = ?1 AND library_id = 'lib-a'")
        .bind(&alice.account_id)
        .execute(&app.state.databases.library_write)
        .await
        .expect("revoke library grant");
    let after_acl = call(
        &app,
        bearer_request(Method::GET, "/api/v1/works/w-a", &token, None),
    )
    .await;
    assert_eq!(after_acl.status, StatusCode::FORBIDDEN);
    let list_after_acl = call(
        &app,
        bearer_request(Method::GET, "/api/v1/works", &token, None),
    )
    .await;
    assert_eq!(
        list_after_acl.json()["items"]
            .as_array()
            .expect("items")
            .len(),
        0
    );
    let progress_after_acl = call(
        &app,
        bearer_request(Method::GET, "/api/v1/progress/w-a", &token, None),
    )
    .await;
    assert_eq!(progress_after_acl.status, StatusCode::FORBIDDEN);
    let likes_after_acl = call(
        &app,
        bearer_request(Method::GET, "/api/v1/likes", &token, None),
    )
    .await;
    assert_eq!(likes_after_acl.status, StatusCode::OK);
    assert_eq!(
        likes_after_acl.json()["items"]
            .as_array()
            .expect("items")
            .len(),
        0
    );
    let like_state_after_acl = call(
        &app,
        bearer_request(Method::GET, "/api/v1/works/w-a/like", &token, None),
    )
    .await;
    assert_eq!(like_state_after_acl.status, StatusCode::FORBIDDEN);

    // Rotation invalidates the old secret and idempotent revocation kills the new one.
    let rotate = call(
        &app,
        authed_json(
            Method::POST,
            &format!("/api/v1/api-keys/{key_id}/rotate"),
            &alice.cookie,
            &alice.csrf,
            &json!({}),
        ),
    )
    .await;
    assert_eq!(rotate.status, StatusCode::OK, "{:?}", rotate.body);
    let rotated = rotate.json()["token"]
        .as_str()
        .expect("rotated token")
        .to_owned();
    assert_ne!(rotated, token);
    let old = call(
        &app,
        bearer_request(Method::GET, "/api/v1/client/me", &token, None),
    )
    .await;
    assert_eq!(old.status, StatusCode::UNAUTHORIZED);
    let new = call(
        &app,
        bearer_request(Method::GET, "/api/v1/client/me", &rotated, None),
    )
    .await;
    assert_eq!(new.status, StatusCode::OK);

    // An expired key is rejected.
    sqlx::query("UPDATE api_keys SET expires_at = 1 WHERE id = ?1")
        .bind(&key_id)
        .execute(&app.state.databases.library_write)
        .await
        .expect("expire key");
    let expired = call(
        &app,
        bearer_request(Method::GET, "/api/v1/client/me", &rotated, None),
    )
    .await;
    assert_eq!(expired.status, StatusCode::UNAUTHORIZED);

    // Rotating the expired key gives a fresh expiry again, then revocation works.
    let rotate_again = call(
        &app,
        authed_json(
            Method::POST,
            &format!("/api/v1/api-keys/{key_id}/rotate"),
            &alice.cookie,
            &alice.csrf,
            &json!({}),
        ),
    )
    .await;
    assert_eq!(rotate_again.status, StatusCode::OK);
    let fresh = rotate_again.json()["token"]
        .as_str()
        .expect("token")
        .to_owned();
    let revoke = call(
        &app,
        authed_empty(
            Method::DELETE,
            &format!("/api/v1/api-keys/{key_id}"),
            &alice.cookie,
            &alice.csrf,
        ),
    )
    .await;
    assert_eq!(revoke.status, StatusCode::OK);
    let revoked = call(
        &app,
        bearer_request(Method::GET, "/api/v1/client/me", &fresh, None),
    )
    .await;
    assert_eq!(revoked.status, StatusCode::UNAUTHORIZED);

    // Unknown key ids are 404 (and never another account's key).
    let missing = call(
        &app,
        authed_empty(
            Method::DELETE,
            "/api/v1/api-keys/does-not-exist",
            &admin.cookie,
            &admin.csrf,
        ),
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    // Disabling the account also disables every key immediately.
    let (deactivate_id, deactivate_token) = create_key(
        &app,
        &admin,
        "Admin temp",
        &["catalog:read", "admin:read"],
        None,
    )
    .await;
    sqlx::query("UPDATE accounts SET role = 'user', is_active = 0 WHERE id = ?1")
        .bind(&admin.account_id)
        .execute(&app.state.databases.library_write)
        .await
        .expect("deactivate admin");
    let inactive = call(
        &app,
        bearer_request(
            Method::GET,
            "/api/v1/admin/api/settings",
            &deactivate_token,
            None,
        ),
    )
    .await;
    assert_eq!(inactive.status, StatusCode::UNAUTHORIZED);
    let _ = deactivate_id;
}

#[tokio::test]
async fn admin_policy_controls_rate_limits_and_all_key_oversight() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;

    let initial = call(&app, get("/api/v1/admin/api/settings", Some(&admin.cookie))).await;
    assert_eq!(initial.status, StatusCode::OK);
    assert_eq!(initial.json()["policy"]["max_requests_per_minute"], 120);

    let invalid = call(
        &app,
        authed_json(
            Method::PATCH,
            "/api/v1/admin/api/settings",
            &admin.cookie,
            &admin.csrf,
            &json!({ "max_keys_per_account": 0 }),
        ),
    )
    .await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);

    let patched = call(
        &app,
        authed_json(
            Method::PATCH,
            "/api/v1/admin/api/settings",
            &admin.cookie,
            &admin.csrf,
            &json!({
                "max_requests_per_minute": 2,
                "max_keys_per_account": 1,
                "default_expiry_days": 7
            }),
        ),
    )
    .await;
    assert_eq!(patched.status, StatusCode::OK, "{:?}", patched.body);
    assert_eq!(patched.json()["policy"]["max_requests_per_minute"], 2);

    let (key_id, token) = create_key(&app, &admin, "Rate limited", &["catalog:read"], None).await;
    let second = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/api-keys",
            &admin.cookie,
            &admin.csrf,
            &json!({ "name": "Second", "scopes": ["catalog:read"] }),
        ),
    )
    .await;
    assert_eq!(second.status, StatusCode::CONFLICT);

    for _ in 0..2 {
        let ok = call(
            &app,
            bearer_request(Method::GET, "/api/v1/client/me", &token, None),
        )
        .await;
        assert_eq!(ok.status, StatusCode::OK);
    }
    let limited = call(
        &app,
        bearer_request(Method::GET, "/api/v1/client/me", &token, None),
    )
    .await;
    assert_eq!(limited.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(limited.header_str("retry-after").is_some());

    let keys = call(&app, get("/api/v1/admin/api/keys", Some(&admin.cookie))).await;
    assert_eq!(keys.status, StatusCode::OK);
    let keys_json = keys.json();
    assert_eq!(keys_json["keys"][0]["id"], key_id);
    assert_eq!(keys_json["keys"][0]["username"], ADMIN_USERNAME);
    assert!(!String::from_utf8_lossy(&keys.body).contains(&token));

    // Admin oversight can revoke any key; afterward the key is dead.
    let revoke = call(
        &app,
        authed_empty(
            Method::POST,
            &format!("/api/v1/admin/api/keys/{key_id}"),
            &admin.cookie,
            &admin.csrf,
        ),
    )
    .await;
    assert_eq!(revoke.status, StatusCode::OK);
    let dead = call(
        &app,
        bearer_request(Method::GET, "/api/v1/client/me", &token, None),
    )
    .await;
    assert_eq!(dead.status, StatusCode::UNAUTHORIZED);

    // Global disable returns 503 for existing keys.
    let (_, disabled_token) = create_key(&app, &admin, "Disabled", &["catalog:read"], None).await;
    let disable = call(
        &app,
        authed_json(
            Method::PATCH,
            "/api/v1/admin/api/settings",
            &admin.cookie,
            &admin.csrf,
            &json!({ "enabled": false }),
        ),
    )
    .await;
    assert_eq!(disable.status, StatusCode::OK);
    let disabled = call(
        &app,
        bearer_request(Method::GET, "/api/v1/client/me", &disabled_token, None),
    )
    .await;
    assert_eq!(disabled.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(disabled.error_code(), "api_disabled");

    let user = fixture_user(&app, "bob", "password123", &[]).await;
    let non_admin = call(&app, get("/api/v1/admin/api/settings", Some(&user.cookie))).await;
    assert_eq!(non_admin.status, StatusCode::FORBIDDEN);
    let user_creation_disabled = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/api-keys",
            &user.cookie,
            &user.csrf,
            &json!({ "name": "Blocked", "scopes": ["catalog:read"] }),
        ),
    )
    .await;
    assert_eq!(user_creation_disabled.status, StatusCode::FORBIDDEN);
    assert_eq!(user_creation_disabled.error_code(), "api_keys_disabled");
}

#[tokio::test]
async fn admin_bearer_keys_require_admin_scopes_and_fresh_admin_role() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    let (_, read_token) = create_key(&app, &admin, "Admin read", &["admin:read"], None).await;
    let (_, write_token) = create_key(&app, &admin, "Admin write", &["admin:write"], None).await;

    let settings = call(
        &app,
        bearer_request(Method::GET, "/api/v1/admin/api/settings", &read_token, None),
    )
    .await;
    assert_eq!(settings.status, StatusCode::OK);

    let denied_write = call(
        &app,
        bearer_request(
            Method::PATCH,
            "/api/v1/admin/api/settings",
            &read_token,
            Some(&json!({ "max_keys_per_account": 5 })),
        ),
    )
    .await;
    assert_eq!(denied_write.status, StatusCode::FORBIDDEN);
    assert_eq!(denied_write.error_code(), "insufficient_scope");

    let patched = call(
        &app,
        bearer_request(
            Method::PATCH,
            "/api/v1/admin/api/settings",
            &write_token,
            Some(&json!({ "max_keys_per_account": 5 })),
        ),
    )
    .await;
    assert_eq!(patched.status, StatusCode::OK, "{:?}", patched.body);
    assert_eq!(patched.json()["policy"]["max_keys_per_account"], 5);

    // Demoting the owning account revokes admin access even for keys that
    // still carry admin scopes.
    sqlx::query("UPDATE accounts SET role = 'user' WHERE id = ?1")
        .bind(&admin.account_id)
        .execute(&app.state.databases.library_write)
        .await
        .expect("demote admin");
    let demoted = call(
        &app,
        bearer_request(Method::GET, "/api/v1/admin/api/settings", &read_token, None),
    )
    .await;
    assert_eq!(demoted.status, StatusCode::FORBIDDEN);
}
