//! Unit tests for the multi-account AO3 session state machine.

use super::*;
use crate::client::redirect_target;
use crate::crypto::PlaintextTestCipher;
use crate::db::Ao3Db;

#[tokio::test]
async fn multi_account_sessions_are_isolated_in_sqlite() {
    let db = Ao3Db::open_in_memory().await.unwrap();
    let cipher = PlaintextTestCipher;
    let cfg = Ao3Config::default();

    let mut s1 = AccountSession::new(1, &cfg, None).unwrap();
    s1.ao3_username = "alice".into();
    let mut jar1 = Jar::new();
    jar1.apply("_otwarchive_session=alice-sess; Path=/");
    jar1.apply("user_credentials=1; Path=/");
    s1.client.set_jar(jar1);
    s1.state = SessionState::Active;
    s1.save_to_db(db.pool(), &cipher).await.unwrap();

    let mut s2 = AccountSession::new(2, &cfg, None).unwrap();
    s2.ao3_username = "bob".into();
    let mut jar2 = Jar::new();
    jar2.apply("_otwarchive_session=bob-sess; Path=/");
    jar2.apply("user_credentials=1; Path=/");
    s2.client.set_jar(jar2);
    s2.state = SessionState::Active;
    s2.save_to_db(db.pool(), &cipher).await.unwrap();

    let loaded1 = AccountSession::load_from_db(1, db.pool(), &cipher, &cfg, None)
        .await
        .unwrap();
    assert_eq!(loaded1.ao3_username(), "alice");
    assert_eq!(
        loaded1.client().jar().get("_otwarchive_session"),
        Some("alice-sess")
    );
    assert_eq!(loaded1.state(), SessionState::Imported);

    let loaded2 = AccountSession::load_from_db(2, db.pool(), &cipher, &cfg, None)
        .await
        .unwrap();
    assert_eq!(loaded2.ao3_username(), "bob");
    assert_eq!(
        loaded2.client().jar().get("_otwarchive_session"),
        Some("bob-sess")
    );

    let loaded3 = AccountSession::load_from_db(3, db.pool(), &cipher, &cfg, None)
        .await
        .unwrap();
    assert_eq!(loaded3.state(), SessionState::LoggedOut);
}

#[test]
fn redirect_target_handles_same_origin_and_https_upgrade() {
    assert_eq!(
        redirect_target("/users/login?foo=1#bar", "https://archiveofourown.org"),
        Some((None, "/users/login?foo=1".into()))
    );
    assert_eq!(
        redirect_target(
            "https://archiveofourown.org/users/login",
            "https://archiveofourown.org"
        ),
        Some((None, "/users/login".into()))
    );
    assert_eq!(
        redirect_target(
            "https://archiveofourown.org/users/login",
            "http://archiveofourown.org"
        ),
        Some((
            Some("https://archiveofourown.org".into()),
            "/users/login".into()
        ))
    );
    assert_eq!(
        redirect_target("//evil.example/users/login", "https://archiveofourown.org"),
        None
    );
    assert_eq!(
        redirect_target(
            "https://evil.example/users/login",
            "https://archiveofourown.org"
        ),
        None
    );
    assert_eq!(
        redirect_target(
            "https://archiveofourown.org.evil.example/users/login",
            "https://archiveofourown.org"
        ),
        None
    );
}

async fn spawn_mock_http(responses: Vec<String>) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        for resp in responses {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf).await;
            let _ = stream.write_all(resp.as_bytes()).await;
            let _ = stream.shutdown().await;
        }
    });
    format!("http://{addr}")
}

#[tokio::test]
async fn login_follows_http_307_and_persists_encrypted_credentials_for_token_refresh() {
    let login_html =
        r#"<html><head><meta name="csrf-token" content="tok-1"></head><body></body></html>"#;
    let token_json_pre = r#"{"token":"tok-2"}"#;
    let token_json = r#"{"token":"csrf-fresh-99"}"#;

    let base_url = spawn_mock_http(vec![
        // 0. GET /token_dispenser.json -> 404 forces HTML fallback to /users/login
        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
        // 1. Initial GET /users/login -> HTTP 307 redirect with cookie
        "HTTP/1.1 307 Temporary Redirect\r\nLocation: /users/login?step=2\r\nSet-Cookie: __cf_bm=edge1; Path=/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
        // 2. Followed GET /users/login?step=2 -> 200 login form
        format!("HTTP/1.1 200 OK\r\nSet-Cookie: _otwarchive_session=pre1; Path=/\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", login_html.len(), login_html),
        // 3. POST /users/login -> 307 redirect to /users/login
        "HTTP/1.1 307 Temporary Redirect\r\nLocation: /users/login\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
        // 4. Re-POST /users/login -> 302 /users/alice with session cookies
        "HTTP/1.1 302 Found\r\nLocation: /users/alice\r\nSet-Cookie: _otwarchive_session=sess-v1; Path=/\r\nSet-Cookie: user_credentials=1; Path=/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
        // 5. refresh_token() -> GET /token_dispenser.json (200 fast path)
        format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", token_json_pre.len(), token_json_pre),
        // 6. refresh_token() -> POST /users/login (302 /users/alice with new session cookie)
        "HTTP/1.1 302 Found\r\nLocation: /users/alice\r\nSet-Cookie: _otwarchive_session=sess-v2; Path=/\r\nSet-Cookie: user_credentials=1; Path=/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
        // 7. refresh_token() -> GET /token_dispenser.json (200)
        format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", token_json.len(), token_json),
        // 8. Transient failure on subsequent refresh_token() -> 429 preserves existing session
        "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 5\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
    ])
    .await;

    let db = Ao3Db::open_in_memory().await.unwrap();
    let cipher = PlaintextTestCipher;
    let cfg = Ao3Config {
        base_url,
        min_spacing_ms: 0,
        ..Ao3Config::default()
    };

    let mut sess = AccountSession::new(42, &cfg, None).unwrap();
    let state = sess
        .login_password("alice@example.com", SecretString::new("s3cr3t"))
        .await
        .unwrap();
    assert_eq!(state, SessionState::Active);
    assert_eq!(sess.ao3_username(), "alice");
    assert_eq!(
        sess.client().user_agent(),
        format!("Luthesca-ao3/{}/alice", env!("CARGO_PKG_VERSION"))
    );
    assert!(sess.has_stored_credentials());
    assert_eq!(
        sess.client().jar().get("_otwarchive_session"),
        Some("sess-v1")
    );
    sess.save_to_db(db.pool(), &cipher).await.unwrap();

    // Reload from SQLite and verify stored credentials survive restart.
    let mut reloaded = AccountSession::load_from_db(42, db.pool(), &cipher, &cfg, None)
        .await
        .unwrap();
    assert_eq!(reloaded.ao3_username(), "alice");
    assert_eq!(
        reloaded.client().user_agent(),
        format!("Luthesca-ao3/{}/alice", env!("CARGO_PKG_VERSION"))
    );
    assert!(reloaded.has_stored_credentials());

    // "Get new token" re-authenticates and rotates session cookie + CSRF token.
    let refreshed = reloaded.refresh_token().await.unwrap();
    assert!(refreshed.ok);
    assert!(refreshed.refreshed_session);
    assert_eq!(
        reloaded.client().jar().get("_otwarchive_session"),
        Some("sess-v2")
    );
    assert_eq!(reloaded.csrf_token().unwrap(), "csrf-fresh-99");

    // Transient 429 on refresh must NOT wipe stored credentials or active cookies.
    let err = reloaded.refresh_token().await.unwrap_err();
    assert!(matches!(err, Ao3Error::RateLimited { .. }));
    assert!(reloaded.has_stored_credentials());
    assert_eq!(
        reloaded.client().jar().get("_otwarchive_session"),
        Some("sess-v2")
    );

    // Logout wipes both cookies and stored credentials from SQLite.
    reloaded.logout_local();
    reloaded.save_to_db(db.pool(), &cipher).await.unwrap();
    let after_logout = AccountSession::load_from_db(42, db.pool(), &cipher, &cfg, None)
        .await
        .unwrap();
    assert_eq!(after_logout.state(), SessionState::LoggedOut);
    assert_eq!(
        after_logout.client().user_agent(),
        format!("Luthesca-ao3/{}", env!("CARGO_PKG_VERSION"))
    );
    assert!(!after_logout.has_stored_credentials());
}

#[test]
fn redirect_target_allows_official_ao3_mirrors_ports_case_and_protocol_relative() {
    // Official AO3 mirror redirects update base_url to canonical target origin.
    for mirror in [
        "https://archiveofourown.gay",
        "https://ao3.org",
        "https://www.archiveofourown.org",
        "https://archiveofourown.com",
        "https://archiveofourown.net",
        "https://archive.transformativeworks.org",
    ] {
        assert_eq!(
            redirect_target("https://archiveofourown.org/users/login", mirror),
            Some((
                Some("https://archiveofourown.org".into()),
                "/users/login".into()
            )),
            "expected mirror {mirror} to redirect to archiveofourown.org"
        );
    }

    // Case-insensitive scheme/host and explicit default ports (:443 / :80).
    assert_eq!(
        redirect_target(
            "HTTPS://ArchiveOfOurOwn.ORG:443/users/login",
            "https://archiveofourown.org"
        ),
        Some((None, "/users/login".into()))
    );
    assert_eq!(
        redirect_target(
            "https://archiveofourown.org:443/users/login",
            "http://archiveofourown.org:80"
        ),
        Some((
            Some("https://archiveofourown.org".into()),
            "/users/login".into()
        ))
    );
    assert_eq!(
        redirect_target(
            "HTTPS://ARCHIVEOFOUROWN.ORG:443/users/login?foo=1#frag",
            "https://ArchiveOfOurOwn.GAY:443"
        ),
        Some((
            Some("https://archiveofourown.org".into()),
            "/users/login?foo=1".into()
        ))
    );

    // Protocol-relative same-origin and official-AO3 mirror redirects.
    assert_eq!(
        redirect_target(
            "//archiveofourown.org/users/login",
            "https://archiveofourown.org"
        ),
        Some((None, "/users/login".into()))
    );
    assert_eq!(
        redirect_target(
            "//archiveofourown.org/users/login",
            "https://archiveofourown.gay"
        ),
        Some((
            Some("https://archiveofourown.org".into()),
            "/users/login".into()
        ))
    );

    // Strict rejections: third-party hosts, spoofing, credentials, downgrade, non-official base.
    assert_eq!(
        redirect_target(
            "https://evil.example/users/login",
            "https://archiveofourown.gay"
        ),
        None
    );
    assert_eq!(
        redirect_target(
            "https://archiveofourown.org@evil.example/users/login",
            "https://archiveofourown.org"
        ),
        None
    );
    assert_eq!(
        redirect_target(
            "https://user:pass@archiveofourown.org/users/login",
            "https://archiveofourown.org"
        ),
        None
    );
    assert_eq!(
        redirect_target("/\\evil.example/users/login", "https://archiveofourown.org"),
        None
    );
    assert_eq!(
        redirect_target(
            "/\\archiveofourown.org/users/login",
            "https://archiveofourown.org"
        ),
        None
    );
    assert_eq!(redirect_target("éééé", "https://archiveofourown.org"), None);
    assert_eq!(
        redirect_target(
            "http://archiveofourown.org/users/login",
            "https://archiveofourown.gay"
        ),
        None
    );
    assert_eq!(
        redirect_target(
            "https://archiveofourown.org:8443/users/login",
            "https://archiveofourown.gay"
        ),
        None
    );
    assert_eq!(
        redirect_target(
            "https://archiveofourown.org/users/login",
            "http://127.0.0.1:8080"
        ),
        None
    );
}

#[test]
fn apply_login_redirect_updates_base_url_for_official_mirrors_and_sanitizes_rejections() {
    // https://archiveofourown.gay -> 307 -> https://archiveofourown.org/users/login
    let gay_cfg = Ao3Config {
        base_url: "https://archiveofourown.gay".into(),
        ..Ao3Config::default()
    };
    let mut gay_sess = AccountSession::new(1, &gay_cfg, None).unwrap();
    let next = gay_sess
        .apply_login_redirect(
            307,
            Some("https://archiveofourown.org/users/login"),
            "login page",
        )
        .unwrap();
    assert_eq!(next, "/users/login");
    assert_eq!(gay_sess.client().base_url(), "https://archiveofourown.org");

    // https://ao3.org -> 301 -> https://archiveofourown.org/users/login
    let ao3_cfg = Ao3Config {
        base_url: "https://ao3.org".into(),
        ..Ao3Config::default()
    };
    let mut ao3_sess = AccountSession::new(2, &ao3_cfg, None).unwrap();
    let next = ao3_sess
        .apply_login_redirect(
            301,
            Some("https://archiveofourown.org/users/login"),
            "login page",
        )
        .unwrap();
    assert_eq!(next, "/users/login");
    assert_eq!(ao3_sess.client().base_url(), "https://archiveofourown.org");

    // Off-origin rejection includes sanitized host + path without query or credentials.
    let err = ao3_sess
        .apply_login_redirect(
            307,
            Some("https://user:secret@evil.example/steal?token=abc#frag"),
            "login page",
        )
        .unwrap_err();
    let msg = err.to_string();
    assert!(matches!(err, Ao3Error::UpstreamChanged(_)));
    assert!(msg.contains("https://evil.example/steal"), "got: {msg}");
    assert!(!msg.contains("secret"), "leaked credentials: {msg}");
    assert!(!msg.contains("token=abc"), "leaked query: {msg}");
}

#[tokio::test]
async fn post_login_form_reports_explicit_307_errors_and_classify_handles_lost_cookie() {
    let token_json = r#"{"token":"tok-1"}"#;
    let token_ok = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        token_json.len(),
        token_json
    );

    // 1. POST 307 redirecting off-origin returns explicit off-origin UpstreamChanged.
    let base_off_origin = spawn_mock_http(vec![
        token_ok.clone(),
        "HTTP/1.1 307 Temporary Redirect\r\nLocation: https://user:pw@evil.example/phish?sid=99\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
    ])
    .await;
    let cfg = Ao3Config {
        base_url: base_off_origin,
        min_spacing_ms: 0,
        ..Ao3Config::default()
    };
    let mut sess = AccountSession::new(10, &cfg, None).unwrap();
    let err = sess
        .login_password("alice", SecretString::new("s3cr3t"))
        .await
        .unwrap_err();
    let msg = err.to_string();
    assert!(matches!(err, Ao3Error::UpstreamChanged(_)));
    assert!(
        msg.contains("login POST redirected off-origin")
            && msg.contains("https://evil.example/phish"),
        "unexpected error: {msg}"
    );
    assert!(!msg.contains("pw") && !msg.contains("sid=99"));

    // 2. POST 307 exceeding redirect limit returns explicit redirect-limit UpstreamChanged.
    let base_loop = spawn_mock_http(vec![
        token_ok.clone(),
        "HTTP/1.1 307 Temporary Redirect\r\nLocation: /users/login\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
        "HTTP/1.1 307 Temporary Redirect\r\nLocation: /users/login\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
        "HTTP/1.1 307 Temporary Redirect\r\nLocation: /users/login\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
    ])
    .await;
    let cfg = Ao3Config {
        base_url: base_loop,
        min_spacing_ms: 0,
        ..Ao3Config::default()
    };
    let mut sess = AccountSession::new(11, &cfg, None).unwrap();
    let err = sess
        .login_password("alice", SecretString::new("s3cr3t"))
        .await
        .unwrap_err();
    let msg = err.to_string();
    assert!(matches!(err, Ao3Error::UpstreamChanged(_)));
    assert!(
        msg.contains("login POST exceeded redirect limit"),
        "unexpected error: {msg}"
    );

    // 3. POST 307 without Location header returns explicit UpstreamChanged.
    let base_no_loc = spawn_mock_http(vec![
        token_ok.clone(),
        "HTTP/1.1 307 Temporary Redirect\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
    ])
    .await;
    let cfg = Ao3Config {
        base_url: base_no_loc,
        min_spacing_ms: 0,
        ..Ao3Config::default()
    };
    let mut sess = AccountSession::new(12, &cfg, None).unwrap();
    let err = sess
        .login_password("alice", SecretString::new("s3cr3t"))
        .await
        .unwrap_err();
    let msg = err.to_string();
    assert!(matches!(err, Ao3Error::UpstreamChanged(_)));
    assert!(
        msg.contains("without Location header"),
        "unexpected error: {msg}"
    );

    // 4. classify_login_redirect handles /lost_cookie as SessionIncomplete.
    let base_lost_cookie = spawn_mock_http(vec![
        token_ok,
        "HTTP/1.1 302 Found\r\nLocation: /lost_cookie\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
    ])
    .await;
    let cfg = Ao3Config {
        base_url: base_lost_cookie,
        min_spacing_ms: 0,
        ..Ao3Config::default()
    };
    let mut sess = AccountSession::new(13, &cfg, None).unwrap();
    let err = sess
        .login_password("alice", SecretString::new("s3cr3t"))
        .await
        .unwrap_err();
    assert!(matches!(err, Ao3Error::SessionIncomplete), "got: {err:?}");
}

#[tokio::test]
async fn remember_user_token_recovers_session_and_json_422_retries_csrf() {
    let subs_html = r#"<html><head><meta name="csrf-token" content="csrf-from-remember"></head><body></body></html>"#;
    let auth_err_json = r#"{"errors":{"auth_error":"Your current session has expired"}}"#;
    let fresh_tok = r#"{"token":"csrf-retried"}"#;
    let kudos_ok = r#"{"ok":true}"#;

    let base_url = spawn_mock_http(vec![
        // 1. remember_user_token recovery via GET /users/alice/subscriptions -> re-mints session
        format!(
            "HTTP/1.1 200 OK\r\nSet-Cookie: _otwarchive_session=reminted-1; Path=/\r\nSet-Cookie: user_credentials=1; Path=/\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            subs_html.len(),
            subs_html
        ),
        // 2. Write POST /kudos.js -> AO3 JSON 422 auth_error
        format!(
            "HTTP/1.1 422 Unprocessable Entity\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            auth_err_json.len(),
            auth_err_json
        ),
        // 3. Auto-CSRF refresh via GET /token_dispenser.json
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            fresh_tok.len(),
            fresh_tok
        ),
        // 4. Retried POST /kudos.js -> 201 Created
        format!(
            "HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            kudos_ok.len(),
            kudos_ok
        ),
        // 5. HTTP 429 with Retry-After arms cooldown so next call fails fast without hitting network
        "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 10\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
    ])
    .await;

    let cfg = Ao3Config {
        base_url,
        min_spacing_ms: 0,
        ..Ao3Config::default()
    };
    let mut sess = AccountSession::new(50, &cfg, None).unwrap();
    sess.ao3_username = "alice".into();
    let mut jar = Jar::new();
    jar.apply("remember_user_token=rem-secret; Path=/");
    sess.client.set_jar(jar);

    // Recover expired _otwarchive_session using remember_user_token (no password needed).
    let refreshed = sess.refresh_token().await.unwrap();
    assert!(refreshed.ok);
    assert!(refreshed.refreshed_session);
    assert_eq!(
        sess.client().jar().get("_otwarchive_session"),
        Some("reminted-1")
    );
    assert_eq!(sess.csrf_token().unwrap(), "csrf-from-remember");

    // JSON 422 auth_error triggers automatic CSRF refresh + single retry.
    let write_resp = sess
        .post_write("/kudos.js", &[("kudo[commentable_id]", "123")])
        .await
        .unwrap();
    assert_eq!(write_resp.status, 201);
    assert_eq!(sess.csrf_token().unwrap(), "csrf-retried");

    // First 429 arms cooldown; second request fails fast with RateLimited without network I/O.
    let r429 = sess.client_mut().get("/").await.unwrap();
    assert_eq!(r429.status, 429);
    let fast_fail = sess.client_mut().get("/").await.unwrap_err();
    assert!(matches!(
        fast_fail,
        Ao3Error::RateLimited {
            retry_after: Some(s)
        } if s >= 1
    ));
}

#[tokio::test]
async fn logout_remote_best_effort_hits_ao3_only_for_password_sessions() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_bg = Arc::clone(&hits);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            hits_bg.fetch_add(1, Ordering::SeqCst);
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf).await;
            let resp = "HTTP/1.1 302 Found\r\nLocation: /\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(resp.as_bytes()).await;
            let _ = stream.shutdown().await;
        }
    });
    let cfg = Ao3Config {
        base_url: format!("http://{addr}"),
        min_spacing_ms: 0,
        ..Ao3Config::default()
    };

    // Cookie-imported session (no stored credentials) -> local-only logout (0 remote hits).
    let mut imported = AccountSession::new(60, &cfg, None).unwrap();
    imported.ao3_username = "alice".into();
    let mut jar = Jar::new();
    jar.apply("_otwarchive_session=s1; Path=/");
    jar.apply("user_credentials=1; Path=/");
    imported.client.set_jar(jar.clone());
    imported.csrf = Some(SecretString::new("tok"));
    imported.logout_remote_best_effort().await;
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    assert_eq!(imported.state(), SessionState::LoggedOut);

    // Password-logged-in session -> sends DELETE /users/logout then wipes locally.
    let mut pw_sess = AccountSession::new(61, &cfg, None).unwrap();
    pw_sess.ao3_username = "alice".into();
    pw_sess.stored_password = Some(SecretString::new("s3cr3t"));
    pw_sess.client.set_jar(jar);
    pw_sess.csrf = Some(SecretString::new("tok"));
    pw_sess.logout_remote_best_effort().await;
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    assert_eq!(pw_sess.state(), SessionState::LoggedOut);
    assert!(!pw_sess.has_stored_credentials());
}
