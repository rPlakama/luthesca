//! Regression tests for the Wave 0/1 server hardening: multi-device sessions,
//! transactional prefs, policy caching, bearer/IP-bucket ordering, CSRF query
//! fallback restriction, strict forwarded-IP parsing, deterministic limiter
//! sweeps, progress/animation bounds and collection validation ordering.

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use serde_json::{Value, json};
use tower::ServiceExt as _;

use crate::config::Config;
use crate::db::{Databases, DbPaths};
use crate::server::api;
use crate::server::auth::{self, CreatedSession};
use crate::server::middleware::{self, LoginRateLimiter};
use crate::server::rate_limit::SlidingWindowLimiter;
use crate::server::{ApiError, AppState, CSRF_HEADER, SESSION_COOKIE, build_router};

pub(super) struct TestApp {
    pub(super) _dir: tempfile::TempDir,
    pub(super) state: AppState,
    pub(super) router: Router,
}

pub(super) async fn test_app() -> TestApp {
    let dir = tempfile::tempdir().expect("temporary deployment root");
    let mut config = Config::default();
    config.storage.data_dir = dir.path().join("data");
    config.storage.cache_dir = dir.path().join("cache");
    config.storage.covers_dir = dir.path().join("cache/covers");
    config.storage.key_file = dir.path().join("key");
    for directory in [
        &config.storage.data_dir,
        &config.storage.cache_dir,
        &config.storage.covers_dir,
    ] {
        std::fs::create_dir_all(directory).expect("create deployment directory");
    }
    let databases = Databases::open(DbPaths::under(&config.storage.data_dir))
        .await
        .expect("open test databases");
    let secret_key =
        crate::crypto::SecretKey::load_or_create(&config.storage.key_file).expect("secret key");
    let state =
        AppState::new(Arc::new(config), databases, secret_key).expect("build test app state");
    let router = build_router(state.clone());
    TestApp {
        _dir: dir,
        state,
        router,
    }
}

pub(super) struct TestSession {
    pub(super) cookie: String,
    pub(super) csrf: String,
}

pub(super) async fn make_account(
    state: &AppState,
    id: &str,
    username: &str,
    role: &str,
) -> TestSession {
    sqlx::query(
        "INSERT INTO accounts (id, username, display_name, password_hash, role, is_active, \
         prefs_json, created_at, updated_at) VALUES (?1, ?2, ?2, 'hash', ?3, 1, '{}', 1, 1)",
    )
    .bind(id)
    .bind(username)
    .bind(role)
    .execute(&state.databases.library_write)
    .await
    .expect("insert test account");
    session_for(state, id).await
}

pub(super) async fn session_for(state: &AppState, account_id: &str) -> TestSession {
    let created: CreatedSession = auth::create_session(state, account_id, None)
        .await
        .expect("create session");
    TestSession {
        cookie: format!("{SESSION_COOKIE}={}", created.token.expose()),
        csrf: created.csrf_token.expose().to_owned(),
    }
}

pub(super) fn authed_request(
    method: Method,
    uri: &str,
    session: &TestSession,
    body: Option<Value>,
) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::COOKIE, &session.cookie)
        .header(CSRF_HEADER, &session.csrf);
    let body = match body {
        Some(value) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(value.to_string())
        }
        None => Body::empty(),
    };
    builder.body(body).expect("build request")
}

pub(super) async fn send(router: &Router, request: Request<Body>) -> (StatusCode, Value, String) {
    let response = router
        .clone()
        .oneshot(request)
        .await
        .expect("router response");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read response body");
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let json = serde_json::from_str(&text).unwrap_or(Value::Null);
    (status, json, text)
}

pub(super) async fn insert_library_and_work(state: &AppState) {
    sqlx::query(
        "INSERT INTO library_roots (id, name, media_type, paths_json, enabled, created_at) \
         VALUES ('lib-1', 'Main', 'book', '[]', 1, 0)",
    )
    .execute(&state.databases.library_write)
    .await
    .expect("insert library root");
    for id in ["w-1", "w-2"] {
        sqlx::query(
            "INSERT INTO works (id, library_id, media_type, format, render_pipeline, title, \
             sort_title, fs_path, fs_inode, fs_size, fs_mtime_ns, page_count, chapter_count, \
             added_at, updated_at) \
             VALUES (?1, 'lib-1', 'book', 'txt', 'text', ?1, ?1, ?2, 1, 1, 1, 0, 2, 1, 1)",
        )
        .bind(id)
        .bind(format!("/fixtures/{id}.txt"))
        .execute(&state.databases.library_write)
        .await
        .expect("insert work");
    }
}

// ---------------------------------------------------------------------------
// Middleware helpers moved from `middleware.rs`'s unit tests
// ---------------------------------------------------------------------------

#[test]
fn request_scheme_prefers_trusted_forwarded_proto() {
    use axum::http::{HeaderMap, HeaderValue};
    let mut headers = HeaderMap::new();
    headers.insert("x-forwarded-proto", HeaderValue::from_static("https, http"));
    assert_eq!(
        middleware::request_scheme(&headers, "http://127.0.0.1:8099", true),
        "https"
    );
    assert_eq!(
        middleware::request_scheme(&headers, "http://127.0.0.1:8099", false),
        "http",
        "untrusted X-Forwarded-Proto is ignored"
    );
    assert_eq!(
        middleware::request_scheme(&HeaderMap::new(), "https://luthesca.example.test", true),
        "https"
    );
}

#[test]
fn session_cookie_scan_skips_malformed_and_finds_any_valid_cookie() {
    use axum::http::{HeaderMap, HeaderValue};
    let valid = "ab".repeat(32);
    let mut headers = HeaderMap::new();
    headers.append(
        header::COOKIE,
        HeaderValue::from_str(&format!("{SESSION_COOKIE}=not-a-token; other=1")).expect("cookie"),
    );
    headers.append(
        header::COOKIE,
        HeaderValue::from_str(&format!("{SESSION_COOKIE}={valid}; other=2")).expect("cookie"),
    );
    assert_eq!(
        middleware::session_token_from_headers(&headers),
        Some(valid.as_str())
    );

    let mut single = HeaderMap::new();
    single.insert(
        header::COOKIE,
        HeaderValue::from_str(&format!("{SESSION_COOKIE}=bad; {SESSION_COOKIE}={valid}"))
            .expect("cookie"),
    );
    assert_eq!(
        middleware::session_token_from_headers(&single),
        Some(valid.as_str()),
        "later luthesca_session cookie in the same header is still scanned"
    );

    let mut invalid = HeaderMap::new();
    invalid.insert(
        header::COOKIE,
        HeaderValue::from_str(&format!("{SESSION_COOKIE}=bad")).expect("cookie"),
    );
    assert_eq!(middleware::session_token_from_headers(&invalid), None);
}

#[test]
fn rejected_login_attempts_never_allocate_or_extend_a_bucket() {
    let limiter = LoginRateLimiter::new(1);
    assert_eq!(limiter.check_and_record(&[String::from("ip:a")]), Ok(()));
    assert!(limiter.check_and_record(&[String::from("ip:a")]).is_err());
    assert!(limiter.check_and_record(&[String::from("ip:a")]).is_err());
    assert_eq!(
        limiter.check_and_record(&[String::from("user:never")]),
        Ok(())
    );
    // The shared core applies the same per-key window to a standalone limiter.
    let core = SlidingWindowLimiter::new(std::time::Duration::from_secs(60), 1);
    assert_eq!(core.check_and_record(&[String::from("ip:b")], 1), Ok(()));
    assert!(core.check_and_record(&[String::from("ip:b")], 1).is_err());
}

// ---------------------------------------------------------------------------
// Multi-device sessions
// ---------------------------------------------------------------------------

#[tokio::test]
async fn multi_device_sessions_stay_valid_and_are_bounded() {
    let app = test_app().await;
    sqlx::query(
        "INSERT INTO accounts (id, username, display_name, password_hash, role, is_active, \
         prefs_json, created_at, updated_at) VALUES ('acc-1', 'alice', 'Alice', 'hash', 'user', \
         1, '{}', 1, 1)",
    )
    .execute(&app.state.databases.library_write)
    .await
    .expect("insert account");

    let first = auth::create_session(&app.state, "acc-1", None)
        .await
        .expect("first session");
    let second = auth::create_session(&app.state, "acc-1", None)
        .await
        .expect("second session");
    assert!(
        auth::load_session(&app.state, first.token.expose())
            .await
            .expect("load first")
            .is_some(),
        "logging in on a second device must not revoke the first"
    );
    assert!(
        auth::load_session(&app.state, second.token.expose())
            .await
            .expect("load second")
            .is_some()
    );
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sessions WHERE account_id = 'acc-1'")
        .fetch_one(&app.state.databases.library_read)
        .await
        .expect("count sessions");
    assert_eq!(count, 2, "both devices keep their sessions");

    let mut tokens = vec![
        first.token.expose().to_owned(),
        second.token.expose().to_owned(),
    ];
    for _ in 0..12 {
        let created = auth::create_session(&app.state, "acc-1", None)
            .await
            .expect("extra session");
        tokens.push(created.token.expose().to_owned());
    }
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sessions WHERE account_id = 'acc-1'")
        .fetch_one(&app.state.databases.library_read)
        .await
        .expect("count bounded sessions");
    assert!(count <= 10, "sessions must stay bounded, got {count}");
    assert!(
        auth::load_session(&app.state, &tokens[0])
            .await
            .expect("load oldest")
            .is_none(),
        "the oldest session is pruned first"
    );
    assert!(
        auth::load_session(&app.state, tokens.last().expect("latest token"))
            .await
            .expect("load newest")
            .is_some(),
        "the newest session must survive"
    );
}

// ---------------------------------------------------------------------------
// Transactional prefs PATCH
// ---------------------------------------------------------------------------

#[tokio::test]
async fn concurrent_prefs_patches_do_not_lose_keys() {
    let app = test_app().await;
    let session = make_account(&app.state, "acc-prefs", "prefsuser", "user").await;

    let mut tasks = Vec::new();
    for index in 0..8 {
        let router = app.router.clone();
        let request = authed_request(
            Method::PATCH,
            "/api/v1/prefs",
            &session,
            Some(json!({ format!("key{index}"): index, "reader": { format!("f{index}"): index } })),
        );
        tasks.push(tokio::spawn(async move { send(&router, request).await }));
    }
    for task in tasks {
        let (status, body, text) = task.await.expect("patch task");
        assert_eq!(status, StatusCode::OK, "{text}");
        assert!(body["prefs"].is_object(), "{text}");
    }

    let (status, body, text) = send(
        &app.router,
        Request::builder()
            .method(Method::GET)
            .uri("/api/v1/prefs")
            .header(header::COOKIE, &session.cookie)
            .body(Body::empty())
            .expect("get prefs"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    for index in 0..8 {
        assert_eq!(
            body["prefs"][format!("key{index}")],
            json!(index),
            "top-level key{index} lost under concurrent PATCHes: {text}"
        );
        assert_eq!(
            body["prefs"]["reader"][format!("f{index}")],
            json!(index),
            "nested reader key f{index} lost under concurrent PATCHes: {text}"
        );
    }
}

// ---------------------------------------------------------------------------
// API policy cache + bearer/IP bucket ordering
// ---------------------------------------------------------------------------

#[tokio::test]
async fn api_policy_is_cached_and_invalidated_on_update() {
    let app = test_app().await;
    let initial = api::runtime::load_policy(&app.state)
        .await
        .expect("load policy");
    assert_eq!(initial.max_requests_per_minute, 120);

    // A direct DB edit is not observed while the cached snapshot is live.
    sqlx::query("UPDATE api_settings SET max_requests_per_minute = 77 WHERE id = 1")
        .execute(&app.state.databases.library_write)
        .await
        .expect("direct policy update");
    let cached = api::runtime::load_policy(&app.state)
        .await
        .expect("load cached policy");
    assert_eq!(
        cached.max_requests_per_minute, 120,
        "load_policy must answer from the in-memory cache"
    );

    app.state.api_rate_limiter.invalidate_policy();
    let fresh = api::runtime::load_policy(&app.state)
        .await
        .expect("load fresh policy");
    assert_eq!(fresh.max_requests_per_minute, 77);

    let mut next = fresh.clone();
    next.max_requests_per_minute = 33;
    let saved = api::runtime::save_policy(&app.state, &next)
        .await
        .expect("save policy");
    assert_eq!(saved.max_requests_per_minute, 33);
    let after_save = api::runtime::load_policy(&app.state)
        .await
        .expect("load after save");
    assert_eq!(
        after_save.max_requests_per_minute, 33,
        "save_policy must invalidate the cached policy"
    );
}

#[tokio::test]
async fn invalid_bearer_tokens_do_not_consume_the_ip_bucket() {
    let app = test_app().await;
    let admin = make_account(&app.state, "acc-admin", "admin", "admin").await;
    let (status, body, text) = send(
        &app.router,
        authed_request(
            Method::POST,
            "/api/v1/api-keys",
            &admin,
            Some(json!({ "name": "cli", "scopes": ["catalog:read"] })),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{text}");
    let token = body["token"].as_str().expect("api key token").to_owned();

    // The per-IP limit is clamp(4 * max_requests_per_minute, 300, 400000).
    let mut policy = api::runtime::load_policy(&app.state)
        .await
        .expect("load policy");
    policy.max_requests_per_minute = 1;
    api::runtime::save_policy(&app.state, &policy)
        .await
        .expect("tighten policy");

    let client_ip = "203.0.113.77";
    let bogus_prefix = "ltc_deadbeef_";
    for _ in 0..305 {
        let bogus = format!("{bogus_prefix}{}", "a".repeat(64));
        let result = api::runtime::authenticate_bearer(
            &app.state,
            &bogus,
            client_ip,
            &Method::GET,
            "/api/v1/client/me",
        )
        .await;
        assert!(
            matches!(result, Err(ApiError::Unauthorized)),
            "a bogus bearer token must be rejected as 401"
        );
    }

    let valid = api::runtime::authenticate_bearer(
        &app.state,
        &token,
        client_ip,
        &Method::GET,
        "/api/v1/client/me",
    )
    .await;
    assert!(
        valid.is_ok(),
        "invalid tokens must not exhaust the shared IP bucket: {:?}",
        valid.err()
    );
    // The per-key bucket still enforces the policy limit (1 request/minute).
    let limited = api::runtime::authenticate_bearer(
        &app.state,
        &token,
        client_ip,
        &Method::GET,
        "/api/v1/client/me",
    )
    .await;
    assert!(
        matches!(limited, Err(ApiError::TooManyRequests { .. })),
        "per-key rate limiting must still apply"
    );
}

// ---------------------------------------------------------------------------
// Progress + annotation validation
// ---------------------------------------------------------------------------

#[tokio::test]
async fn progress_rejects_out_of_range_chapter_and_decodes_form_payloads() {
    let app = test_app().await;
    insert_library_and_work(&app.state).await;
    let admin = make_account(&app.state, "acc-admin", "admin", "admin").await;

    let (status, _body, text) = send(
        &app.router,
        authed_request(
            Method::PUT,
            "/api/v1/progress/w-1",
            &admin,
            Some(json!({ "chapter_idx": 5, "pct": 0.5 })),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");

    let (status, body, text) = send(
        &app.router,
        authed_request(
            Method::PUT,
            "/api/v1/progress/w-1",
            &admin,
            Some(json!({ "chapter_idx": 2, "pct": 0.5 })),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(body["progress"]["chapter_idx"], json!(2));
    assert_eq!(body["progress"]["pct"], json!(0.5));

    // Beacon/form progress writes may carry `?csrf_token=` and percent-encoded
    // values; the middleware accepts the query token only on progress paths.
    let request = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/v1/progress/w-1?csrf_token={}", admin.csrf))
        .header(header::COOKIE, &admin.cookie)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from("chapter_idx=2&pct=0%2E25&completed=1"))
        .expect("beacon request");
    let (status, body, text) = send(&app.router, request).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(body["progress"]["chapter_idx"], json!(2));
    assert_eq!(body["progress"]["pct"], json!(0.25));
    assert_eq!(body["progress"]["completed"], json!(true));
}

#[tokio::test]
async fn annotations_validate_length_bounds_and_count() {
    let app = test_app().await;
    insert_library_and_work(&app.state).await;
    let admin = make_account(&app.state, "acc-admin", "admin", "admin").await;

    let base = json!({
        "chapter_idx": 2,
        "start_block": 1,
        "start_offset": 2,
        "end_block": 1,
        "end_offset": 6,
        "selected_text": "hello",
    });
    let (status, _body, text) = send(
        &app.router,
        authed_request(
            Method::POST,
            "/api/v1/works/w-1/annotations",
            &admin,
            Some(base.clone()),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{text}");

    let mut inverted = base.clone();
    inverted["start_block"] = json!(3);
    inverted["end_block"] = json!(2);
    let (status, _body, text) = send(
        &app.router,
        authed_request(
            Method::POST,
            "/api/v1/works/w-1/annotations",
            &admin,
            Some(inverted),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");

    let mut too_long = base.clone();
    too_long["note_md"] = json!("x".repeat(16 * 1024 + 1));
    let (status, _body, text) = send(
        &app.router,
        authed_request(
            Method::POST,
            "/api/v1/works/w-1/annotations",
            &admin,
            Some(too_long),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");

    let mut bad_chapter = base.clone();
    bad_chapter["chapter_idx"] = json!(9);
    let (status, _body, text) = send(
        &app.router,
        authed_request(
            Method::POST,
            "/api/v1/works/w-1/annotations",
            &admin,
            Some(bad_chapter),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");

    // Seed up to the per-work cap; the next create is rejected.
    sqlx::query(
        "WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < 499) \
         INSERT INTO annotations (id, account_id, work_id, chapter_idx, start_block, \
             start_offset, end_block, end_offset, selected_text, note_md, color_slot, \
             created_at, updated_at) \
         SELECT 'seed-' || n, 'acc-admin', 'w-1', 1, 0, 0, 0, 1, 'x', '', 0, 1, 1 FROM seq",
    )
    .execute(&app.state.databases.library_write)
    .await
    .expect("seed annotations");
    let (status, _body, text) = send(
        &app.router,
        authed_request(
            Method::POST,
            "/api/v1/works/w-1/annotations",
            &admin,
            Some(base),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "the 501st annotation must be rejected: {text}"
    );
}

// ---------------------------------------------------------------------------
// Collections: ACL validation before writes + batched item inserts
// ---------------------------------------------------------------------------

#[tokio::test]
async fn collection_reorder_batches_items_and_validates_before_mutation() {
    let app = test_app().await;
    insert_library_and_work(&app.state).await;
    let admin = make_account(&app.state, "acc-admin", "admin", "admin").await;

    let (status, body, text) = send(
        &app.router,
        authed_request(
            Method::POST,
            "/api/v1/collections",
            &admin,
            Some(json!({ "name": "Mine" })),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{text}");
    let collection_id = body["collection"]["id"]
        .as_str()
        .expect("collection id")
        .to_owned();

    let (status, body, text) = send(
        &app.router,
        authed_request(
            Method::PATCH,
            &format!("/api/v1/collections/{collection_id}"),
            &admin,
            Some(json!({ "items": ["w-2", "w-1", "ao3:77", "w-2"] })),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let items = body["items"].as_array().expect("collection items");
    assert_eq!(items.len(), 3, "duplicates are dropped: {text}");
    assert_eq!(items[0]["work_id"], json!("w-2"));
    assert_eq!(items[1]["work_id"], json!("w-1"));
    assert_eq!(items[2]["work_id"], json!("ao3:77"));
    for (position, item) in items.iter().enumerate() {
        assert_eq!(item["position"], json!(position as i64));
    }

    // Bob has no library grant: renaming + adding a foreign work must fail with
    // 403 and leave the collection untouched (validation happens before writes).
    let bob = make_account(&app.state, "acc-bob", "bob", "user").await;
    let (status, body, text) = send(
        &app.router,
        authed_request(
            Method::POST,
            "/api/v1/collections",
            &bob,
            Some(json!({ "name": "Bob's list" })),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{text}");
    let bob_collection = body["collection"]["id"]
        .as_str()
        .expect("bob collection")
        .to_owned();
    let (status, _body, text) = send(
        &app.router,
        authed_request(
            Method::PATCH,
            &format!("/api/v1/collections/{bob_collection}"),
            &bob,
            Some(json!({ "name": "Renamed", "items": ["w-1"] })),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
    let (status, body, text) = send(
        &app.router,
        Request::builder()
            .method(Method::GET)
            .uri(format!("/api/v1/collections/{bob_collection}"))
            .header(header::COOKIE, &bob.cookie)
            .body(Body::empty())
            .expect("get collection"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(body["collection"]["name"], json!("Bob's list"));
    assert!(body["items"].as_array().expect("items").is_empty());
}

// ---------------------------------------------------------------------------
// Admin account batching
// ---------------------------------------------------------------------------

#[tokio::test]
async fn admin_account_grants_are_deduplicated_and_validated() {
    let app = test_app().await;
    insert_library_and_work(&app.state).await;
    let admin = make_account(&app.state, "acc-admin", "admin", "admin").await;

    let (status, _body, text) = send(
        &app.router,
        authed_request(
            Method::POST,
            "/api/v1/admin/accounts",
            &admin,
            Some(json!({
                "username": "newbie",
                "password": "password123",
                "libraries": [
                    { "library_id": "lib-1" },
                    { "library_id": "lib-1" },
                    { "library_id": "missing" }
                ]
            })),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");

    let (status, _body, text) = send(
        &app.router,
        authed_request(
            Method::POST,
            "/api/v1/admin/accounts",
            &admin,
            Some(json!({
                "username": "newbie",
                "password": "password123",
                "libraries": [{ "library_id": "lib-1" }, { "library_id": "lib-1" }]
            })),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{text}");

    let (status, body, text) = send(
        &app.router,
        Request::builder()
            .method(Method::GET)
            .uri("/api/v1/admin/accounts")
            .header(header::COOKIE, &admin.cookie)
            .body(Body::empty())
            .expect("list accounts"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let accounts = body["accounts"].as_array().expect("accounts");
    let newbie = accounts
        .iter()
        .find(|account| account["username"] == json!("newbie"))
        .expect("created account listed");
    let grants = newbie["libraries"].as_array().expect("grants");
    assert_eq!(grants.len(), 1, "duplicate grants are deduplicated");
    assert_eq!(grants[0]["library_id"], json!("lib-1"));
}
