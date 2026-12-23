//! Auth-flow regressions for the browser login boundary.
//!
//! Covers three real-world lockout paths:
//! * a disabled account still answers the documented anti-enumeration `401
//!   unauthorized` (never `403 account_disabled`);
//! * `POST /api/v1/auth/login` succeeds while a still-valid session cookie is
//!   present without that session's CSRF token, while every other mutation
//!   keeps requiring CSRF and cross-origin logins stay blocked;
//! * a same-Host `Origin` on another scheme (LAN HTTP while `base_url` is a
//!   public HTTPS origin, or an HTTPS reverse proxy in front of a loopback
//!   default) is not rejected as cross-origin;
//! * `--recover-admin` re-enables the only administrator and revokes sessions.

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use serde_json::json;

use super::security_tests::{send, session_for, test_app};
use crate::server::{CSRF_HEADER, admin};

const PASSWORD: &str = "correct horse battery staple";

async fn insert_account(
    state: &crate::server::AppState,
    id: &str,
    username: &str,
    role: &str,
    active: bool,
) {
    let hash = state
        .password_hasher
        .hash_password(PASSWORD)
        .await
        .expect("hash test password");
    sqlx::query(
        "INSERT INTO accounts (id, username, display_name, password_hash, role, is_active, \
         prefs_json, created_at, updated_at) VALUES (?1, ?2, ?2, ?3, ?4, ?5, '{}', 1, 1)",
    )
    .bind(id)
    .bind(username)
    .bind(&hash)
    .bind(role)
    .bind(i64::from(active))
    .execute(&state.databases.library_write)
    .await
    .expect("insert test account");
}

fn login_request(origin: Option<&str>, cookie: Option<&str>, host: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/auth/login")
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(origin) = origin {
        builder = builder
            .header(header::ORIGIN, origin)
            .header("sec-fetch-site", "same-origin");
    }
    if let Some(cookie) = cookie {
        builder = builder.header(header::COOKIE, cookie);
    }
    if let Some(host) = host {
        builder = builder.header(header::HOST, host);
    }
    builder
        .body(Body::from(
            json!({ "username": "rPlakama", "password": PASSWORD }).to_string(),
        ))
        .expect("build login request")
}

#[tokio::test]
async fn disabled_account_login_keeps_the_documented_401() {
    let app = test_app().await;
    insert_account(&app.state, "acc-disabled", "rPlakama", "admin", false).await;
    insert_account(&app.state, "acc-active", "alice", "admin", true).await;

    let (status, body, _) = send(&app.router, login_request(None, None, None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"]["code"], "unauthorized");

    // Same status/code as an unknown username or an active account's wrong
    // password: the disabled state must never become an oracle.
    let unknown = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/auth/login")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({ "username": "nobody", "password": PASSWORD }).to_string(),
        ))
        .expect("build request");
    let (unknown_status, unknown_body, _) = send(&app.router, unknown).await;
    assert_eq!(unknown_status, StatusCode::UNAUTHORIZED);
    assert_eq!(unknown_body["error"]["code"], "unauthorized");

    let wrong = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/auth/login")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({ "username": "alice", "password": "wrong-password" }).to_string(),
        ))
        .expect("build request");
    let (wrong_status, wrong_body, _) = send(&app.router, wrong).await;
    assert_eq!(wrong_status, StatusCode::UNAUTHORIZED);
    assert_eq!(wrong_body["error"]["code"], "unauthorized");
}

#[tokio::test]
async fn login_skips_cookie_csrf_but_other_mutations_keep_it() {
    let app = test_app().await;
    insert_account(&app.state, "acc-alice", "rPlakama", "admin", true).await;
    let session = session_for(&app.state, "acc-alice").await;

    // Login while a valid session cookie is present, without its CSRF token.
    let (status, body, _) = send(
        &app.router,
        login_request(Some("http://127.0.0.1:8088"), Some(&session.cookie), None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["csrf_token"].as_str().is_some_and(|t| t.len() == 64));
    assert!(body["account"]["username"] == "rPlakama");

    // Cross-origin login is still rejected before the handler runs.
    let (blocked, blocked_body, _) = send(
        &app.router,
        login_request(Some("https://evil.example"), Some(&session.cookie), None),
    )
    .await;
    assert_eq!(blocked, StatusCode::FORBIDDEN, "{blocked_body}");
    assert_eq!(blocked_body["error"]["code"], "cross_origin_blocked");

    // A non-login mutation with the same cookie still requires CSRF.
    let logout = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/auth/logout")
        .header(header::COOKIE, &session.cookie)
        .header(header::ORIGIN, "http://127.0.0.1:8088")
        .header("sec-fetch-site", "same-origin")
        .body(Body::empty())
        .expect("build logout request");
    let (logout_status, logout_body, _) = send(&app.router, logout).await;
    assert_eq!(logout_status, StatusCode::FORBIDDEN);
    assert_eq!(logout_body["error"]["code"], "csrf_rejected");

    // Explicit CSRF still works for that mutation.
    let logout_with_csrf = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/auth/logout")
        .header(header::COOKIE, &session.cookie)
        .header(CSRF_HEADER, &session.csrf)
        .header(header::ORIGIN, "http://127.0.0.1:8088")
        .header("sec-fetch-site", "same-origin")
        .body(Body::empty())
        .expect("build logout request");
    let (status, _, _) = send(&app.router, logout_with_csrf).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn reverse_proxy_host_origin_is_not_blocked_by_base_url_scheme() {
    let app = test_app().await;
    insert_account(&app.state, "acc-admin", "rPlakama", "admin", true).await;

    // Browser reached https://luthesca.example.test through a TLS-terminating
    // reverse proxy while server.base_url keeps the loopback HTTP default.
    let (status, body, _) = send(
        &app.router,
        login_request(
            Some("https://luthesca.example.test"),
            None,
            Some("luthesca.example.test"),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // LAN HTTP access while base_url names a public HTTPS origin.
    let (status, body, _) = send(
        &app.router,
        login_request(
            Some("http://192.0.2.10:8088"),
            None,
            Some("192.0.2.10:8088"),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // Misconfigured scheme for the configured public authority stays rejected.
    let (status, body, _) = send(
        &app.router,
        login_request(
            Some("https://evil.example"),
            None,
            Some("luthesca.example.test"),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"]["code"], "cross_origin_blocked");
}

#[tokio::test]
async fn recover_admin_reenables_promotes_and_revokes_sessions() {
    let app = test_app().await;
    insert_account(&app.state, "acc-admin", "rPlakama", "admin", true).await;
    let _session = session_for(&app.state, "acc-admin").await;

    // Simulate a locked database: the only admin is demoted and disabled
    // directly (the HTTP API refuses to do this to the last active admin).
    sqlx::query("UPDATE accounts SET role = 'user', is_active = 0 WHERE id = 'acc-admin'")
        .execute(&app.state.databases.library_write)
        .await
        .expect("lock out admin");
    assert!(
        admin::recover_admin_account(&app.state.databases, "rPlakama")
            .await
            .expect("recover")
    );

    let row: (String, i64) =
        sqlx::query_as("SELECT role, is_active FROM accounts WHERE id = 'acc-admin'")
            .fetch_one(&app.state.databases.library_write)
            .await
            .expect("read recovered account");
    assert_eq!(row, ("admin".to_owned(), 1));

    let sessions: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM sessions WHERE account_id = 'acc-admin'")
            .fetch_one(&app.state.databases.library_write)
            .await
            .expect("count sessions");
    assert_eq!(sessions, 0, "recovery must revoke old sessions");

    // Case-insensitive lookup, unknown and empty usernames are no-ops.
    assert!(
        admin::recover_admin_account(&app.state.databases, "rplakama")
            .await
            .expect("case-insensitive recover")
    );
    assert!(
        !admin::recover_admin_account(&app.state.databases, "nobody")
            .await
            .expect("unknown user")
    );
    assert!(
        !admin::recover_admin_account(&app.state.databases, "   ")
            .await
            .expect("empty user")
    );
}
