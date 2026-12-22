//! T2.2 integration suite: bootstrap, sessions, login/logout/me, rate limiting,
//! CSRF/Origin rejection, cookie flags, RBAC isolation and secret hygiene.
//!
//! Every test drives the real [`build_router`] router through `tower::ServiceExt`
//! (`oneshot`) against a fresh temporary `library.db`/`media.db` pair, so the
//! production SQL, scrypt work, AES-GCM session material and limiter logic are
//! exercised end-to-end.

use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use luthesca_server::config::{Config, CookieSecure};
use luthesca_server::crypto::{AAD_SESSION_CSRF, SecretKey};
use luthesca_server::db::{Databases, DbPaths};
use luthesca_server::server::{
    Account, AppState, Role, SESSION_COOKIE, build_router, can_read_library,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

const HOST: &str = "127.0.0.1:8088";
const ORIGIN: &str = "http://127.0.0.1:8088";
const ADMIN_USERNAME: &str = "admin";
const ADMIN_PASSWORD: &str = "correct horse battery staple";

struct TestApp {
    _dir: TempDir,
    state: AppState,
    router: Router,
}

impl TestApp {
    async fn new() -> Self {
        Self::with_config(|_| {}).await
    }

    async fn with_config(configure: impl FnOnce(&mut Config)) -> Self {
        let mut config = Config::default();
        configure(&mut config);
        let dir = TempDir::new().expect("temporary data directory");
        let databases = Databases::open(DbPaths::under(dir.path()))
            .await
            .expect("open sqlite engine");
        let secret_key = SecretKey::load_or_create(&dir.path().join("key"))
            .expect("create private test key file");
        let state =
            AppState::new(Arc::new(config), databases, secret_key).expect("build app state");
        let router = build_router(state.clone());
        Self {
            _dir: dir,
            state,
            router,
        }
    }
}

struct TestResponse {
    status: StatusCode,
    headers: HeaderMap,
    body: Vec<u8>,
}

impl TestResponse {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("json response body")
    }

    fn error_code(&self) -> String {
        self.json()["error"]["code"]
            .as_str()
            .expect("typed error code")
            .to_owned()
    }

    fn set_cookie(&self) -> &str {
        self.headers
            .get(header::SET_COOKIE)
            .and_then(|value| value.to_str().ok())
            .expect("set-cookie header")
    }

    fn cookie(&self) -> String {
        self.set_cookie()
            .split(';')
            .next()
            .expect("cookie pair")
            .trim()
            .to_owned()
    }

    fn cookie_token(&self) -> String {
        self.cookie()
            .split_once('=')
            .expect("cookie value")
            .1
            .to_owned()
    }

    fn csrf_token(&self) -> String {
        self.json()["csrf_token"]
            .as_str()
            .expect("csrf token")
            .to_owned()
    }
}

async fn call(app: &TestApp, request: Request<Body>) -> TestResponse {
    let response = app
        .router
        .clone()
        .oneshot(request)
        .await
        .expect("router response");
    let status = response.status();
    let headers = response.headers().clone();
    let body = to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("response body");
    TestResponse {
        status,
        headers,
        body: body.to_vec(),
    }
}

/// Same-origin browser request carrying JSON, as the SPA sends it.
fn browser_json(method: Method, path: &str, body: &Value) -> Request<Body> {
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

fn get(path: &str, cookie: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder()
        .method(Method::GET)
        .uri(path)
        .header(header::HOST, HOST);
    if let Some(cookie) = cookie {
        builder = builder.header(header::COOKIE, cookie);
    }
    builder.body(Body::empty()).expect("request")
}

/// Mutating request with independently controlled CSRF token and fetch
/// metadata, so each guard dimension is exercised in isolation.
fn post_session(
    cookie: &str,
    csrf: Option<&str>,
    origin: Option<&str>,
    fetch_site: Option<&str>,
) -> Request<Body> {
    let mut builder = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/auth/logout")
        .header(header::HOST, HOST)
        .header(header::COOKIE, cookie);
    if let Some(csrf) = csrf {
        builder = builder.header("x-luthesca-csrf", csrf);
    }
    if let Some(origin) = origin {
        builder = builder.header(header::ORIGIN, origin);
    }
    if let Some(site) = fetch_site {
        builder = builder.header("sec-fetch-site", site);
    }
    builder.body(Body::empty()).expect("request")
}

fn setup_body(username: &str) -> Value {
    json!({"username": username, "password": ADMIN_PASSWORD})
}

async fn create_first_admin(app: &TestApp) -> TestResponse {
    call(
        app,
        browser_json(Method::POST, "/api/v1/setup", &setup_body(ADMIN_USERNAME)),
    )
    .await
}

async fn login(app: &TestApp, username: &str, password: &str) -> TestResponse {
    call(
        app,
        browser_json(
            Method::POST,
            "/api/v1/auth/login",
            &json!({"username": username, "password": password}),
        ),
    )
    .await
}

async fn bootstrap_session(app: &TestApp) -> (String, String) {
    assert_eq!(create_first_admin(app).await.status, StatusCode::CREATED);
    let login_response = login(app, ADMIN_USERNAME, ADMIN_PASSWORD).await;
    assert_eq!(
        login_response.status,
        StatusCode::OK,
        "{:?}",
        login_response.body
    );
    (login_response.cookie(), login_response.csrf_token())
}

async fn me(app: &TestApp, cookie: &str) -> TestResponse {
    call(app, get("/api/v1/auth/me", Some(cookie))).await
}

async fn count_rows(app: &TestApp, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql)
        .fetch_one(&app.state.databases.library_read)
        .await
        .expect("scalar query")
}

async fn insert_library(app: &TestApp, id: &str, name: &str) {
    sqlx::query(
        "INSERT INTO library_roots (id, name, media_type, paths_json, enabled, created_at) \
         VALUES (?1, ?2, 'manga', '[]', 1, 0)",
    )
    .bind(id)
    .bind(name)
    .execute(&app.state.databases.library_write)
    .await
    .expect("insert library root");
}

async fn insert_user(app: &TestApp, id: &str, username: &str, password: &str) {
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
    .bind(id)
    .bind(username)
    .bind(&hash)
    .execute(&app.state.databases.library_write)
    .await
    .expect("insert non-admin account");
}

async fn grant_library(app: &TestApp, account_id: &str, library_id: &str) {
    sqlx::query(
        "INSERT INTO account_library_access (account_id, library_id, can_read) VALUES (?1, ?2, 1)",
    )
    .bind(account_id)
    .bind(library_id)
    .execute(&app.state.databases.library_write)
    .await
    .expect("grant library access");
}

fn fixture_account(id: &str, role: Role) -> Account {
    Account {
        id: id.to_owned(),
        username: format!("fixture-{id}"),
        display_name: "Fixture".to_owned(),
        role,
        prefs: json!({}),
    }
}

// ---- Health & /setup bootstrap ----

#[tokio::test]
async fn setup_is_one_time_and_concurrent_posts_create_exactly_one_admin() {
    let app = TestApp::new().await;
    let health = call(&app, get("/health", None)).await;
    assert_eq!(health.status, StatusCode::OK);
    assert_eq!(health.body, b"ok");
    assert_eq!(
        call(&app, get("/api/v1/setup", None)).await.json()["needs_setup"],
        json!(true)
    );

    // Five racing bootstrap attempts: SQLite's single writer + the guarded
    // INSERT mean exactly one creates the administrator.
    let attempts: Vec<_> = (0..5)
        .map(|index| {
            let app = &app;
            async move {
                let body = setup_body(&format!("admin-{index}"));
                call(app, browser_json(Method::POST, "/api/v1/setup", &body))
                    .await
                    .status
            }
        })
        .collect();
    let statuses = futures_util::future::join_all(attempts).await;
    assert_eq!(
        statuses
            .iter()
            .filter(|status| **status == StatusCode::CREATED)
            .count(),
        1,
        "exactly one bootstrap request may win: {statuses:?}"
    );
    assert!(
        statuses
            .iter()
            .all(|status| *status == StatusCode::CREATED || *status == StatusCode::GONE),
        "losers must be 410 setup_locked: {statuses:?}"
    );
    assert_eq!(count_rows(&app, "SELECT COUNT(*) FROM accounts").await, 1);
    assert_eq!(
        call(&app, get("/api/v1/setup", None)).await.json()["needs_setup"],
        json!(false)
    );

    let locked = call(
        &app,
        browser_json(Method::POST, "/api/v1/setup", &setup_body("another-admin")),
    )
    .await;
    assert_eq!(locked.status, StatusCode::GONE);
    assert_eq!(locked.error_code(), "setup_locked");
}

#[tokio::test]
async fn setup_rejects_invalid_input_and_hashes_the_password() {
    let app = TestApp::new().await;
    for body in [
        json!({"username": "admin", "password": "short"}),
        json!({"username": "   ", "password": ADMIN_PASSWORD}),
    ] {
        let rejected = call(&app, browser_json(Method::POST, "/api/v1/setup", &body)).await;
        assert_eq!(rejected.status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(rejected.error_code(), "invalid_request");
    }
    // Unknown JSON fields are rejected, not silently ignored.
    let unknown_field = call(
        &app,
        browser_json(
            Method::POST,
            "/api/v1/setup",
            &json!({"username": "admin", "password": ADMIN_PASSWORD, "role": "admin"}),
        ),
    )
    .await;
    assert_eq!(unknown_field.status, StatusCode::UNPROCESSABLE_ENTITY);

    let created = create_first_admin(&app).await;
    assert_eq!(created.status, StatusCode::CREATED);
    let created_body = String::from_utf8_lossy(&created.body);
    assert!(!created_body.contains(ADMIN_PASSWORD));
    assert!(!created_body.contains("$osl-scrypt$"));

    let (hash, role): (String, String) =
        sqlx::query_as("SELECT password_hash, role FROM accounts WHERE username = ?1")
            .bind(ADMIN_USERNAME)
            .fetch_one(&app.state.databases.library_read)
            .await
            .expect("stored admin row");
    assert!(
        hash.starts_with("$osl-scrypt$ln=15,r=8,p=1$"),
        "password must be a versioned scrypt hash: {hash}"
    );
    assert!(!hash.contains(ADMIN_PASSWORD));
    assert_eq!(role, "admin");
}

// ---- Login / logout / me / session rotation ----

#[tokio::test]
async fn login_me_logout_happy_path_rotates_sessions() {
    let app = TestApp::new().await;
    assert_eq!(create_first_admin(&app).await.status, StatusCode::CREATED);

    let first = login(&app, ADMIN_USERNAME, ADMIN_PASSWORD).await;
    assert_eq!(first.status, StatusCode::OK);
    let first_cookie = first.cookie();
    let csrf = first.csrf_token();
    assert!(first_cookie.starts_with(&format!("{SESSION_COOKIE}=")));
    let body = String::from_utf8_lossy(&first.body);
    assert!(!body.contains(ADMIN_PASSWORD));
    assert!(!body.contains("$osl-scrypt$"));
    assert!(!body.contains(&first.cookie_token()));

    let profile = me(&app, &first_cookie).await;
    assert_eq!(profile.status, StatusCode::OK);
    assert_eq!(profile.json()["account"]["username"], json!(ADMIN_USERNAME));
    assert_eq!(profile.json()["account"]["role"], json!("admin"));
    assert!(profile.json()["account"].get("password_hash").is_none());
    assert!(profile.json()["account"].get("password").is_none());
    assert_eq!(profile.json()["csrf_token"], json!(csrf));
    assert!(profile.json()["libraries"].is_array());

    // Logging in on another device keeps the earlier session valid (bounded
    // multi-device sessions) and mints a distinct session row.
    let second = login(&app, ADMIN_USERNAME, ADMIN_PASSWORD).await;
    assert_eq!(second.status, StatusCode::OK);
    assert_ne!(first_cookie, second.cookie());
    assert_eq!(me(&app, &first_cookie).await.status, StatusCode::OK);
    assert_eq!(me(&app, &second.cookie()).await.status, StatusCode::OK);
    let sessions = "SELECT COUNT(*) FROM sessions WHERE account_id = \
                    (SELECT id FROM accounts WHERE username = 'admin')";
    assert_eq!(count_rows(&app, sessions).await, 2);

    let logout = call(
        &app,
        post_session(
            &second.cookie(),
            Some(&second.csrf_token()),
            Some(ORIGIN),
            Some("same-origin"),
        ),
    )
    .await;
    assert_eq!(logout.status, StatusCode::OK);
    assert_eq!(logout.json()["ok"], json!(true));
    assert!(logout.set_cookie().contains("Max-Age=0"));
    assert!(logout.set_cookie().contains("HttpOnly"));
    assert_eq!(
        me(&app, &second.cookie()).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(me(&app, &first_cookie).await.status, StatusCode::OK);
    // Logout without a session stays idempotent and still clears the cookie.
    let anonymous = call(
        &app,
        post_session(
            &format!("{SESSION_COOKIE}={}", "0".repeat(64)),
            None,
            Some(ORIGIN),
            Some("same-origin"),
        ),
    )
    .await;
    assert_eq!(anonymous.status, StatusCode::OK);
}

#[tokio::test]
async fn login_failures_are_generic_and_rate_limited() {
    let app = TestApp::with_config(|config| {
        config.security.login_rate_limit_per_min = 2;
    })
    .await;
    assert_eq!(create_first_admin(&app).await.status, StatusCode::CREATED);

    let wrong_password = login(&app, ADMIN_USERNAME, "definitely not the password").await;
    let unknown_user = login(&app, "nobody-here", "definitely not the password").await;
    assert_eq!(wrong_password.status, StatusCode::UNAUTHORIZED);
    assert_eq!(unknown_user.status, StatusCode::UNAUTHORIZED);
    assert_eq!(wrong_password.error_code(), "unauthorized");
    assert_eq!(unknown_user.error_code(), "unauthorized");
    // Identical bodies: no user enumeration through the response.
    assert_eq!(wrong_password.body, unknown_user.body);

    let limited = login(&app, ADMIN_USERNAME, "wrong password").await;
    assert_eq!(limited.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(limited.error_code(), "rate_limited");
    let retry_after = limited
        .headers
        .get(header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .expect("retry-after header")
        .parse::<u64>()
        .expect("numeric retry-after");
    assert!((1..=60).contains(&retry_after), "retry_after={retry_after}");
    // The per-IP bucket throttles a different username from the same address.
    assert_eq!(
        login(&app, "somebody-else", "wrong password").await.status,
        StatusCode::TOO_MANY_REQUESTS
    );
}

// ---- Cookie flags (S6) ----

#[tokio::test]
async fn session_cookie_flags_are_http_only_lax_and_secure_when_configured() {
    let secure_app = TestApp::with_config(|config| {
        config.server.cookie_secure = CookieSecure::True;
    })
    .await;
    assert_eq!(
        create_first_admin(&secure_app).await.status,
        StatusCode::CREATED
    );
    let secure_login = login(&secure_app, ADMIN_USERNAME, ADMIN_PASSWORD).await;
    for flag in ["HttpOnly", "SameSite=Lax", "Path=/", "Secure", "Max-Age="] {
        assert!(
            secure_login.set_cookie().contains(flag),
            "missing {flag}: {}",
            secure_login.set_cookie()
        );
    }

    // `cookie_secure: auto` on plain-HTTP loopback leaves Secure off (browsers
    // would drop the cookie); every other flag is still set.
    let plain = TestApp::new().await;
    assert_eq!(create_first_admin(&plain).await.status, StatusCode::CREATED);
    let plain_cookie = login(&plain, ADMIN_USERNAME, ADMIN_PASSWORD).await;
    assert!(plain_cookie.set_cookie().contains("HttpOnly"));
    assert!(plain_cookie.set_cookie().contains("SameSite=Lax"));
    assert!(!plain_cookie.set_cookie().contains("Secure"));
}

// ---- CSRF / Origin guard (S6, T6) ----

#[tokio::test]
async fn csrf_guard_rejects_cross_origin_requests() {
    let app = TestApp::new().await;
    let (cookie, csrf) = bootstrap_session(&app).await;

    for (origin, fetch_site) in [
        (Some("https://evil.example"), Some("same-origin")),
        (Some("null"), Some("same-origin")),
        (Some(ORIGIN), Some("cross-site")),
        (Some(ORIGIN), Some("same-site")),
    ] {
        let rejected = call(&app, post_session(&cookie, Some(&csrf), origin, fetch_site)).await;
        assert_eq!(
            rejected.status,
            StatusCode::FORBIDDEN,
            "{origin:?}/{fetch_site:?}"
        );
        assert_eq!(rejected.error_code(), "cross_origin_blocked");
    }
    // Rejected attempts never revoked the session.
    assert_eq!(me(&app, &cookie).await.status, StatusCode::OK);
}

#[tokio::test]
async fn csrf_guard_rejects_missing_or_wrong_token() {
    let app = TestApp::new().await;
    let (cookie, csrf) = bootstrap_session(&app).await;

    let missing = call(
        &app,
        post_session(&cookie, None, Some(ORIGIN), Some("same-origin")),
    )
    .await;
    assert_eq!(missing.status, StatusCode::FORBIDDEN);
    assert_eq!(missing.error_code(), "csrf_rejected");

    let wrong = call(
        &app,
        post_session(
            &cookie,
            Some(&"0".repeat(64)),
            Some(ORIGIN),
            Some("same-origin"),
        ),
    )
    .await;
    assert_eq!(wrong.status, StatusCode::FORBIDDEN);
    assert_eq!(wrong.error_code(), "csrf_rejected");

    // Non-browser clients may omit fetch metadata, but a cookie-bearing
    // mutation still needs the CSRF token.
    let no_metadata_no_csrf = call(&app, post_session(&cookie, None, None, None)).await;
    assert_eq!(no_metadata_no_csrf.status, StatusCode::FORBIDDEN);
    assert_eq!(no_metadata_no_csrf.error_code(), "csrf_rejected");

    // The `?csrf_token=` query fallback is restricted to beacon/form progress
    // endpoints: a non-progress mutation such as logout must reject it.
    let query_logout = call(
        &app,
        Request::builder()
            .method(Method::POST)
            .uri(format!("/api/v1/auth/logout?csrf_token={csrf}"))
            .header(header::HOST, HOST)
            .header(header::ORIGIN, ORIGIN)
            .header("sec-fetch-site", "same-origin")
            .header(header::COOKIE, &cookie)
            .body(Body::empty())
            .expect("query-token request"),
    )
    .await;
    assert_eq!(query_logout.status, StatusCode::FORBIDDEN);
    assert_eq!(query_logout.error_code(), "csrf_rejected");
    assert_eq!(me(&app, &cookie).await.status, StatusCode::OK);
    let logout = call(
        &app,
        post_session(&cookie, Some(&csrf), Some(ORIGIN), Some("same-origin")),
    )
    .await;
    assert_eq!(logout.status, StatusCode::OK);
    assert_eq!(me(&app, &cookie).await.status, StatusCode::UNAUTHORIZED);

    // A non-browser client may omit fetch metadata when it sends the header.
    let second = login(&app, ADMIN_USERNAME, ADMIN_PASSWORD).await;
    let second_cookie = second.cookie();
    let second_csrf = second.csrf_token();
    let no_metadata_with_csrf = call(
        &app,
        post_session(&second_cookie, Some(&second_csrf), None, None),
    )
    .await;
    assert_eq!(no_metadata_with_csrf.status, StatusCode::OK);
    assert_eq!(
        me(&app, &second_cookie).await.status,
        StatusCode::UNAUTHORIZED
    );
}

// ---- Session/token storage hardening (T3/T6) ----

#[tokio::test]
async fn session_rows_store_only_a_token_hash_and_encrypted_csrf_secret() {
    let app = TestApp::new().await;
    let login_response = bootstrap_session(&app).await;
    let (cookie, csrf) = login_response;
    let raw_token = cookie.split_once('=').expect("cookie pair").1;

    let (token_hash, csrf_secret_enc): (String, String) =
        sqlx::query_as("SELECT token_hash, csrf_secret_enc FROM sessions")
            .fetch_one(&app.state.databases.library_read)
            .await
            .expect("session row");
    assert_ne!(token_hash, raw_token, "raw token must not be stored");
    assert_eq!(
        token_hash,
        app.state
            .session_pepper
            .hash_token(raw_token)
            .expect("hash token"),
        "stored value must be HMAC-SHA256(pepper, token)"
    );
    assert!(
        !csrf_secret_enc.contains(&csrf),
        "csrf secret must be encrypted at rest"
    );
    let decrypted = app
        .state
        .key
        .decrypt(AAD_SESSION_CSRF, &csrf_secret_enc)
        .expect("decrypt stored csrf secret");
    assert_eq!(decrypted.expose(), csrf);

    let hashes: Vec<String> = sqlx::query_scalar("SELECT password_hash FROM accounts")
        .fetch_all(&app.state.databases.library_read)
        .await
        .expect("account hashes");
    for hash in hashes {
        assert!(hash.starts_with("$osl-scrypt$"));
        assert!(!hash.contains(ADMIN_PASSWORD));
    }
}

// ---- RBAC / account_library_access (T5) ----

#[tokio::test]
async fn admin_bypasses_acl_and_non_admin_is_library_scoped() {
    let app = TestApp::new().await;
    // Bootstrap locks `/setup` once any account exists, so the first admin is
    // created before the fixture accounts are appended directly.
    assert_eq!(create_first_admin(&app).await.status, StatusCode::CREATED);
    insert_library(&app, "lib-a", "Library A").await;
    insert_library(&app, "lib-b", "Library B").await;
    insert_user(&app, "user-1", "reader", "reader password").await;
    grant_library(&app, "user-1", "lib-a").await;

    let admin_login = login(&app, ADMIN_USERNAME, ADMIN_PASSWORD).await;
    let admin_me = me(&app, &admin_login.cookie()).await;
    assert_eq!(admin_me.status, StatusCode::OK);
    assert_eq!(
        admin_me.json()["libraries"]
            .as_array()
            .expect("libraries array")
            .len(),
        2
    );

    let user_login = login(&app, "reader", "reader password").await;
    assert_eq!(user_login.status, StatusCode::OK);
    let user_me = me(&app, &user_login.cookie()).await;
    assert_eq!(user_me.status, StatusCode::OK);
    assert_eq!(user_me.json()["account"]["role"], json!("user"));
    let visible = user_me.json()["libraries"].clone();
    let visible = visible.as_array().expect("libraries array");
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0]["id"], json!("lib-a"));

    // Direct ACL helper reused by the catalog/media routes.
    let user = fixture_account("user-1", Role::User);
    assert!(
        can_read_library(&app.state.databases, &user, "lib-a")
            .await
            .expect("acl check")
    );
    assert!(
        !can_read_library(&app.state.databases, &user, "lib-b")
            .await
            .expect("acl check")
    );
    let admin = fixture_account("admin-id", Role::Admin);
    assert!(
        can_read_library(&app.state.databases, &admin, "lib-b")
            .await
            .expect("admin bypass")
    );
}

// ---- Secret hygiene (T7) ----

#[derive(Clone, Default)]
struct CapturedLogs(Arc<std::sync::Mutex<Vec<u8>>>);

impl CapturedLogs {
    fn text(&self) -> String {
        let bytes = self.0.lock().expect("log buffer").clone();
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

struct LogWriter(CapturedLogs);

impl std::io::Write for LogWriter {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        self.0
            .0
            .lock()
            .map_err(|_| std::io::Error::other("log mutex poisoned"))?
            .extend_from_slice(buffer);
        Ok(buffer.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for CapturedLogs {
    type Writer = LogWriter;

    fn make_writer(&'a self) -> Self::Writer {
        LogWriter(self.clone())
    }
}

#[tokio::test]
async fn secrets_never_reach_logs_or_json_bodies() {
    let app = TestApp::new().await;
    let captured = CapturedLogs::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(captured.clone())
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .finish();
    let guard = tracing::subscriber::set_default(subscriber);

    let created = create_first_admin(&app).await;
    let login_response = login(&app, ADMIN_USERNAME, ADMIN_PASSWORD).await;
    let rejected = login(&app, "unknown-user", "also not the password").await;
    let profile = me(&app, &login_response.cookie()).await;
    drop(guard);

    assert_eq!(created.status, StatusCode::CREATED);
    assert_eq!(login_response.status, StatusCode::OK);
    assert_eq!(profile.status, StatusCode::OK);
    assert_eq!(rejected.status, StatusCode::UNAUTHORIZED);

    let token = login_response.cookie_token();
    let csrf = login_response.csrf_token();
    let logs = captured.text();
    for secret in [ADMIN_PASSWORD, "also not the password", &token, &csrf] {
        assert!(
            !logs.contains(secret),
            "secret reached the logs: {secret:?}\nlogs: {logs}"
        );
    }
    for body in [
        &created.body,
        &login_response.body,
        &profile.body,
        &rejected.body,
    ] {
        let text = String::from_utf8_lossy(body);
        for forbidden in [
            ADMIN_PASSWORD,
            token.as_str(),
            "$osl-scrypt$",
            "csrf_secret_enc",
        ] {
            assert!(
                !text.contains(forbidden),
                "secret field leaked into JSON: {forbidden:?} in {text}"
            );
        }
    }
}
