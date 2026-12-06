//! Integration suite for config-gated self-service registration
//! (`POST /api/v1/auth/register`).
//!
//! Covers secure-by-default disabling, the setup gate, the created account's
//! shape (role `user`, active, empty prefs, **no** library grants), auto-login
//! session cookie + CSRF token, case-insensitive duplicate rejection, the
//! username/display-name/password policy, the cross-origin guard, the per-IP
//! rate limit and secret hygiene.
//!
//! Every test drives the real [`build_router`] router through
//! `tower::ServiceExt` (`oneshot`) against a fresh temporary
//! `library.db`/`media.db` pair — the same harness pattern as `tests/auth.rs`.

use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use luthesca_server::config::Config;
use luthesca_server::crypto::SecretKey;
use luthesca_server::db::{Databases, DbPaths};
use luthesca_server::server::{AppState, SESSION_COOKIE, build_router};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

const HOST: &str = "127.0.0.1:8088";
const ORIGIN: &str = "http://127.0.0.1:8088";
const ADMIN_USERNAME: &str = "admin";
const ADMIN_PASSWORD: &str = "correct horse battery staple";
const REGISTER_PASSWORD: &str = "a long enough registration password";

struct TestApp {
    _dir: TempDir,
    state: AppState,
    router: Router,
}

impl TestApp {
    async fn new() -> Self {
        Self::with_config(|_| {}).await
    }

    /// Registration enabled, everything else at the secure defaults.
    async fn with_registration_enabled() -> Self {
        Self::with_config(|config| config.security.allow_registration = true).await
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

/// Registration request with independently controlled fetch metadata.
fn register_request(
    username: &str,
    origin: Option<&str>,
    fetch_site: Option<&str>,
) -> Request<Body> {
    let body = json!({"username": username, "password": REGISTER_PASSWORD});
    let mut builder = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/auth/register")
        .header(header::HOST, HOST)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(origin) = origin {
        builder = builder.header(header::ORIGIN, origin);
    }
    if let Some(site) = fetch_site {
        builder = builder.header("sec-fetch-site", site);
    }
    builder
        .body(Body::from(body.to_string()))
        .expect("register request")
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

fn logout_request(cookie: &str, csrf: &str) -> Request<Body> {
    Request::builder()
        .method(Method::POST)
        .uri("/api/v1/auth/logout")
        .header(header::HOST, HOST)
        .header(header::ORIGIN, ORIGIN)
        .header("sec-fetch-site", "same-origin")
        .header(header::COOKIE, cookie)
        .header("x-luthesca-csrf", csrf)
        .body(Body::empty())
        .expect("logout request")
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

async fn register(app: &TestApp, username: &str) -> TestResponse {
    call(
        app,
        register_request(username, Some(ORIGIN), Some("same-origin")),
    )
    .await
}

async fn register_with(
    app: &TestApp,
    username: &str,
    display_name: Option<&str>,
    password: &str,
) -> TestResponse {
    let mut body = json!({"username": username, "password": password});
    if let Some(display_name) = display_name {
        body["display_name"] = json!(display_name);
    }
    call(
        app,
        browser_json(Method::POST, "/api/v1/auth/register", &body),
    )
    .await
}

async fn me(app: &TestApp, cookie: &str) -> TestResponse {
    call(app, get("/api/v1/auth/me", Some(cookie))).await
}

async fn setup_status(app: &TestApp) -> Value {
    call(app, get("/api/v1/setup", None)).await.json()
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

// ---- Secure by default ----

#[tokio::test]
async fn registration_is_disabled_by_default_and_creates_nothing() {
    let app = TestApp::new().await;
    assert_eq!(create_first_admin(&app).await.status, StatusCode::CREATED);
    assert_eq!(
        setup_status(&app).await,
        json!({"needs_setup": false, "registration_enabled": false})
    );

    let rejected = register(&app, "newcomer").await;
    assert_eq!(rejected.status, StatusCode::FORBIDDEN);
    assert_eq!(rejected.error_code(), "registration_disabled");
    assert!(
        rejected.headers.get(header::SET_COOKIE).is_none(),
        "a rejected registration must not mint a session"
    );
    let body = String::from_utf8_lossy(&rejected.body);
    assert!(!body.contains(REGISTER_PASSWORD));
    assert_eq!(count_rows(&app, "SELECT COUNT(*) FROM accounts").await, 1);
    assert_eq!(count_rows(&app, "SELECT COUNT(*) FROM sessions").await, 0);
}

#[tokio::test]
async fn registration_requires_completed_setup() {
    let app = TestApp::with_registration_enabled().await;
    assert_eq!(
        setup_status(&app).await,
        json!({"needs_setup": true, "registration_enabled": false}),
        "registration is unusable before an administrator exists"
    );

    let rejected = register(&app, "early-bird").await;
    assert_eq!(rejected.status, StatusCode::CONFLICT);
    assert_eq!(rejected.error_code(), "setup_required");
    assert!(rejected.headers.get(header::SET_COOKIE).is_none());
    assert_eq!(count_rows(&app, "SELECT COUNT(*) FROM accounts").await, 0);

    // `/setup` keeps working and exposes registration only afterwards.
    assert_eq!(create_first_admin(&app).await.status, StatusCode::CREATED);
    assert_eq!(
        setup_status(&app).await,
        json!({"needs_setup": false, "registration_enabled": true})
    );
}

#[tokio::test]
async fn setup_status_reflects_registration_config_in_every_state() {
    let disabled = TestApp::new().await;
    assert_eq!(
        setup_status(&disabled).await,
        json!({"needs_setup": true, "registration_enabled": false})
    );
    assert_eq!(
        create_first_admin(&disabled).await.status,
        StatusCode::CREATED
    );
    assert_eq!(
        setup_status(&disabled).await,
        json!({"needs_setup": false, "registration_enabled": false})
    );

    let enabled = TestApp::with_registration_enabled().await;
    assert_eq!(
        setup_status(&enabled).await,
        json!({"needs_setup": true, "registration_enabled": false})
    );
}

// ---- Happy path: role user, no grants, auto-login ----

#[tokio::test]
async fn registration_creates_role_user_account_with_auto_login_and_no_library_access() {
    let app = TestApp::with_registration_enabled().await;
    assert_eq!(create_first_admin(&app).await.status, StatusCode::CREATED);
    insert_library(&app, "lib-a", "Library A").await;

    let created = register(&app, "reader1").await;
    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
    let body = created.json();
    assert_eq!(body["account"]["username"], json!("reader1"));
    assert_eq!(
        body["account"]["display_name"],
        json!("reader1"),
        "display_name defaults to the username"
    );
    assert_eq!(body["account"]["role"], json!("user"));
    assert!(body["account"].get("password_hash").is_none());
    assert!(body["account"].get("password").is_none());
    let csrf = created.csrf_token();
    assert!(!csrf.is_empty());
    let cookie = created.cookie();
    assert!(cookie.starts_with(&format!("{SESSION_COOKIE}=")));
    for flag in ["HttpOnly", "SameSite=Lax", "Path=/", "Max-Age="] {
        assert!(
            created.set_cookie().contains(flag),
            "missing cookie flag {flag}: {}",
            created.set_cookie()
        );
    }
    let created_text = String::from_utf8_lossy(&created.body);
    assert!(!created_text.contains(REGISTER_PASSWORD));
    assert!(!created_text.contains("$osl-scrypt$"));
    assert!(!created_text.contains(&created.cookie_token()));

    // Auto-login: the session works, has no grants and keeps the CSRF token.
    let profile = me(&app, &cookie).await;
    assert_eq!(profile.status, StatusCode::OK);
    assert_eq!(profile.json()["account"]["role"], json!("user"));
    assert_eq!(profile.json()["account"]["username"], json!("reader1"));
    assert_eq!(profile.json()["csrf_token"], json!(csrf));
    assert_eq!(profile.json()["libraries"], json!([]));

    // The CSRF token is usable on a mutation.
    let logout = call(&app, logout_request(&cookie, &csrf)).await;
    assert_eq!(logout.status, StatusCode::OK);
    assert_eq!(me(&app, &cookie).await.status, StatusCode::UNAUTHORIZED);

    // Stored row: role user, active, empty prefs, scrypt hash, no grants.
    let (role, is_active, prefs, display_name, hash): (String, i64, String, String, String) =
        sqlx::query_as(
            "SELECT role, is_active, prefs_json, display_name, password_hash FROM accounts \
             WHERE username = 'reader1'",
        )
        .fetch_one(&app.state.databases.library_read)
        .await
        .expect("registered account row");
    assert_eq!(role, "user");
    assert_eq!(is_active, 1);
    assert_eq!(prefs, "{}");
    assert_eq!(display_name, "reader1");
    assert!(hash.starts_with("$osl-scrypt$"), "{hash}");
    assert!(!hash.contains(REGISTER_PASSWORD));
    assert_eq!(
        count_rows(
            &app,
            "SELECT COUNT(*) FROM account_library_access WHERE account_id = \
             (SELECT id FROM accounts WHERE username = 'reader1')"
        )
        .await,
        0,
        "self-service accounts get no library grants"
    );
    // ...even though a library exists and the admin can see it.
    let admin_login = call(
        &app,
        browser_json(
            Method::POST,
            "/api/v1/auth/login",
            &json!({"username": ADMIN_USERNAME, "password": ADMIN_PASSWORD}),
        ),
    )
    .await;
    assert_eq!(admin_login.status, StatusCode::OK);
    let admin_me = me(&app, &admin_login.cookie()).await;
    assert_eq!(
        admin_me.json()["libraries"]
            .as_array()
            .expect("libraries array")
            .len(),
        1
    );
}

#[tokio::test]
async fn registration_honours_an_explicit_display_name() {
    let app = TestApp::with_registration_enabled().await;
    assert_eq!(create_first_admin(&app).await.status, StatusCode::CREATED);

    let created = register_with(&app, "reader-two", Some("Reader Two"), REGISTER_PASSWORD).await;
    assert_eq!(created.status, StatusCode::CREATED);
    assert_eq!(
        created.json()["account"]["display_name"],
        json!("Reader Two")
    );
    assert_eq!(me(&app, &created.cookie()).await.status, StatusCode::OK);
}

// ---- Duplicates and policy ----

#[tokio::test]
async fn registration_rejects_duplicate_usernames_case_insensitively() {
    let app = TestApp::with_registration_enabled().await;
    assert_eq!(create_first_admin(&app).await.status, StatusCode::CREATED);
    assert_eq!(
        register(&app, "reader-one").await.status,
        StatusCode::CREATED
    );

    for username in ["reader-one", "Reader-One", "READER-ONE", "ADMIN", "Admin"] {
        let rejected = register(&app, username).await;
        assert_eq!(
            rejected.status,
            StatusCode::CONFLICT,
            "username {username:?} must be rejected"
        );
        assert_eq!(rejected.error_code(), "username_taken");
        assert!(
            rejected.headers.get(header::SET_COOKIE).is_none(),
            "a duplicate must not auto-login"
        );
    }
    assert_eq!(
        count_rows(&app, "SELECT COUNT(*) FROM accounts").await,
        2,
        "only the admin and one registered account exist"
    );
    assert_eq!(
        count_rows(&app, "SELECT COUNT(*) FROM sessions").await,
        1,
        "only the successful registration minted a session"
    );
}

#[tokio::test]
async fn registration_enforces_the_setup_username_and_password_policy() {
    let app = TestApp::with_registration_enabled().await;
    assert_eq!(create_first_admin(&app).await.status, StatusCode::CREATED);

    let long_username = "a".repeat(65);
    let long_display_name = "b".repeat(101);
    let invalid = [
        json!({"username": "short-pass", "password": "short"}),
        json!({"username": "empty-pass", "password": ""}),
        json!({"username": "   ", "password": REGISTER_PASSWORD}),
        json!({"username": "bad name", "password": REGISTER_PASSWORD}),
        json!({"username": long_username, "password": REGISTER_PASSWORD}),
        json!({
            "username": "long-display",
            "display_name": long_display_name,
            "password": REGISTER_PASSWORD,
        }),
    ];
    for body in invalid {
        let rejected = call(
            &app,
            browser_json(Method::POST, "/api/v1/auth/register", &body),
        )
        .await;
        assert_eq!(rejected.status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(rejected.error_code(), "invalid_request");
        assert!(rejected.headers.get(header::SET_COOKIE).is_none());
        let text = String::from_utf8_lossy(&rejected.body);
        assert!(!text.contains(REGISTER_PASSWORD));
    }

    // Unknown JSON fields are rejected, not silently ignored.
    let unknown_field = call(
        &app,
        browser_json(
            Method::POST,
            "/api/v1/auth/register",
            &json!({"username": "sneaky", "password": REGISTER_PASSWORD, "role": "admin"}),
        ),
    )
    .await;
    assert_eq!(unknown_field.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        count_rows(&app, "SELECT COUNT(*) FROM accounts").await,
        1,
        "no rejected request may create an account"
    );

    // The minimum accepted password length is the setup policy (8 characters).
    let accepted = register_with(&app, "exact-eight", None, "12345678").await;
    assert_eq!(accepted.status, StatusCode::CREATED, "{:?}", accepted.body);
    assert_eq!(accepted.json()["account"]["role"], json!("user"));
}

// ---- Browser-boundary guard ----

#[tokio::test]
async fn registration_rejects_cross_origin_and_cross_site_requests() {
    let app = TestApp::with_registration_enabled().await;
    assert_eq!(create_first_admin(&app).await.status, StatusCode::CREATED);

    for (origin, fetch_site) in [
        (Some("https://evil.example"), Some("same-origin")),
        (Some("null"), Some("same-origin")),
        (Some(ORIGIN), Some("cross-site")),
        (Some(ORIGIN), Some("same-site")),
    ] {
        let rejected = call(&app, register_request("csrf-attempt", origin, fetch_site)).await;
        assert_eq!(
            rejected.status,
            StatusCode::FORBIDDEN,
            "{origin:?}/{fetch_site:?}"
        );
        assert_eq!(rejected.error_code(), "cross_origin_blocked");
        assert!(rejected.headers.get(header::SET_COOKIE).is_none());
    }
    assert_eq!(
        count_rows(&app, "SELECT COUNT(*) FROM accounts").await,
        1,
        "rejected cross-origin requests must not create accounts"
    );

    // A cookie-less same-origin mutation is admitted (this is what the SPA does).
    assert_eq!(
        register(&app, "same-origin-user").await.status,
        StatusCode::CREATED
    );
}

// ---- Rate limiting ----

#[tokio::test]
async fn registration_is_rate_limited_per_ip_and_does_not_mint_sessions() {
    let app = TestApp::with_config(|config| {
        config.security.allow_registration = true;
        config.security.login_rate_limit_per_min = 2;
    })
    .await;
    assert_eq!(create_first_admin(&app).await.status, StatusCode::CREATED);

    assert_eq!(
        register(&app, "limited-one").await.status,
        StatusCode::CREATED
    );
    assert_eq!(
        register(&app, "limited-two").await.status,
        StatusCode::CREATED
    );

    let limited = register(&app, "limited-three").await;
    assert_eq!(limited.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(limited.error_code(), "rate_limited");
    assert!(limited.headers.get(header::SET_COOKIE).is_none());
    let retry_after = limited
        .headers
        .get(header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .expect("retry-after header")
        .parse::<u64>()
        .expect("numeric retry-after");
    assert!((1..=60).contains(&retry_after), "retry_after={retry_after}");
    assert_eq!(
        count_rows(&app, "SELECT COUNT(*) FROM accounts").await,
        3,
        "the rate-limited request must not create an account"
    );
}

// ---- Secret hygiene ----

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
async fn registration_never_leaks_the_password_or_session_secrets() {
    let app = TestApp::with_registration_enabled().await;
    assert_eq!(create_first_admin(&app).await.status, StatusCode::CREATED);

    let captured = CapturedLogs::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(captured.clone())
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .finish();
    let guard = tracing::subscriber::set_default(subscriber);

    let created = register(&app, "log-check").await;
    let duplicate = register(&app, "LOG-CHECK").await;
    let profile = me(&app, &created.cookie()).await;
    drop(guard);

    assert_eq!(created.status, StatusCode::CREATED);
    assert_eq!(duplicate.status, StatusCode::CONFLICT);
    assert_eq!(profile.status, StatusCode::OK);

    let token = created.cookie_token();
    let csrf = created.csrf_token();
    let logs = captured.text();
    for secret in [REGISTER_PASSWORD, token.as_str(), csrf.as_str()] {
        assert!(
            !logs.contains(secret),
            "secret reached the registration logs: {secret:?}\nlogs: {logs}"
        );
    }
    for body in [&created.body, &duplicate.body, &profile.body] {
        let text = String::from_utf8_lossy(body);
        for forbidden in [
            REGISTER_PASSWORD,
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
