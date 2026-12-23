use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::config::Ao3Config;
use crate::crypto::{PlaintextTestCipher, SecretString};
use crate::db::Ao3Db;

use super::*;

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
async fn expired_cookie_auto_refreshes_token_and_retries_request() {
    let token_a = r#"{"token":"tok-a"}"#;
    let token_b = r#"{"token":"tok-b"}"#;
    let token_json = r#"{"token":"csrf-auto-2"}"#;
    let search_html = r#"<html><body><h2 class="heading">Search Results</h2></body></html>"#;

    let base_url = spawn_mock_http(vec![
        // 1-2. Initial login_password (GET /token_dispenser.json, POST /users/login)
        format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", token_a.len(), token_a),
        "HTTP/1.1 302 Found\r\nLocation: /users/alice\r\nSet-Cookie: _otwarchive_session=expired-sess; Path=/\r\nSet-Cookie: user_credentials=1; Path=/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
        // 3. User searches -> AO3 rejects expired cookie with 302 /users/login
        "HTTP/1.1 302 Found\r\nLocation: /users/login\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
        // 4-6. Luthesca auto-refreshes token (GET /token_dispenser.json, POST /users/login, GET /token_dispenser.json)
        format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", token_b.len(), token_b),
        "HTTP/1.1 302 Found\r\nLocation: /users/alice\r\nSet-Cookie: _otwarchive_session=fresh-sess; Path=/\r\nSet-Cookie: user_credentials=1; Path=/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
        format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", token_json.len(), token_json),
        // 7. Luthesca auto-retries the search -> 200 OK
        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", search_html.len(), search_html),
    ])
    .await;

    let db = Ao3Db::open_in_memory().await.unwrap();
    let cfg = Ao3Config {
        enabled: true,
        base_url,
        min_spacing_ms: 0,
        ..Ao3Config::default()
    };
    let svc = Ao3Service::from_db(db, cfg, Arc::new(PlaintextTestCipher))
        .await
        .unwrap();

    let status = svc
        .login_password(7, "alice", SecretString::new("pw123"))
        .await
        .unwrap();
    assert_eq!(status.state, SessionState::Active);
    assert!(status.has_stored_credentials);

    // User searches -> expired cookie -> auto-refresh -> auto-retry succeeds!
    let resp = svc
        .fetch_get(Some(7), "/works/search?work_search[query]=test")
        .await
        .unwrap();
    assert_eq!(resp.status, 200);
    assert!(resp.body.contains("Search Results"));

    // Verify the refreshed session cookie was persisted to SQLite.
    let sess_arc = svc.get_or_load_session(7).await.unwrap();
    let sess = sess_arc.lock().await;
    assert_eq!(
        sess.client().jar().get("_otwarchive_session"),
        Some("fresh-sess")
    );
}

fn json_http(body: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

#[tokio::test]
async fn solver_gate_throttles_burst_solves_and_falls_back_to_direct_clearance() {
    let solution = serde_json::json!({
        "status": "ok",
        "solution": {
            "url": "https://archiveofourown.org/works/1",
            "status": 200,
            "response": "<html><body>solved</body></html>",
            "userAgent": "Mozilla/5.0 Solver",
            "cookies": [{
                "name": "cf_clearance",
                "value": "cf-token",
                "domain": "127.0.0.1",
                "path": "/"
            }]
        }
    })
    .to_string();
    let solver_url = spawn_mock_http(vec![
        json_http(r#"{"status":"ok","version":"3.0.0","sessions":[]}"#),
        json_http(r#"{"status":"ok","session":"luthesca-ao3"}"#),
        json_http(&solution),
    ])
    .await;
    let direct_url = spawn_mock_http(vec![
        "HTTP/1.1 200 OK\r\nContent-Length: 18\r\nConnection: close\r\n\r\ndirect-fallback!!!"
            .into(),
    ])
    .await;

    let db = Ao3Db::open_in_memory().await.unwrap();
    let cfg = Ao3Config {
        enabled: true,
        base_url: direct_url,
        min_spacing_ms: 0,
        flaresolverr_mode: "auto".into(),
        flaresolverr_url: solver_url,
        ..Ao3Config::default()
    };
    let svc = Ao3Service::from_db(db, cfg, Arc::new(PlaintextTestCipher))
        .await
        .unwrap();

    let solved = svc.fetch_get(None, "/works/1").await.unwrap();
    assert_eq!(solved.status, 200);
    assert!(solved.body.contains("solved"));
    assert!(svc.anon_client.lock().await.has_active_clearance());

    // The second immediate read is throttled by the solver gate and uses
    // the direct client with the clearance instead of launching a browser.
    let direct = svc.fetch_get(None, "/works/2").await.unwrap();
    assert_eq!(direct.status, 200);
    assert!(direct.body.contains("direct-fallback"));
    let diag = svc.solver_diagnostics().await;
    assert_eq!(diag.solves_last_hour, 1);
    assert!(diag.last_error.is_none());
}

#[test]
fn cookie_domain_matching_uses_exact_suffix_boundaries() {
    assert_eq!(
        base_host("https://archiveofourown.org"),
        "archiveofourown.org"
    );
    assert!(cookie_domain_matches(
        Some(".archiveofourown.org"),
        "archiveofourown.org"
    ));
    assert!(cookie_domain_matches(None, "archiveofourown.org"));
    assert!(!cookie_domain_matches(
        Some(".example.org"),
        "archiveofourown.org"
    ));
    assert!(!cookie_domain_matches(
        Some(".archiveofourown.org"),
        "evilarchiveofourown.org"
    ));
}

async fn spawn_scripted_solver(
    responses: Vec<String>,
) -> (
    String,
    Arc<Mutex<Vec<serde_json::Value>>>,
    tokio::task::JoinHandle<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&recorded);
    let handle = tokio::spawn(async move {
        for response_body in responses {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let header_end = loop {
                let n = stream.read(&mut chunk).await.unwrap_or(0);
                if n == 0 {
                    break None;
                }
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break Some(pos + 4);
                }
            };
            let Some(header_end) = header_end else {
                continue;
            };
            let headers = String::from_utf8_lossy(&buf[..header_end]).to_string();
            let content_length = headers
                .lines()
                .find_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    key.trim()
                        .eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            let total = header_end + content_length;
            while buf.len() < total {
                let n = stream.read(&mut chunk).await.unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            let wire = &buf[header_end..buf.len().min(total)];
            if let Ok(value) = serde_json::from_slice::<serde_json::Value>(wire) {
                sink.lock().unwrap().push(value);
            }
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response_body.len(),
                response_body
            );
            let _ = stream.write_all(response.as_bytes()).await;
            let _ = stream.shutdown().await;
        }
    });
    (format!("http://{addr}"), recorded, handle)
}

#[tokio::test]
async fn login_via_solver_reuses_one_browser_session_for_get_and_post() {
    let get_solution = serde_json::json!({
        "status": "ok",
        "solution": {
            "url": "https://archiveofourown.org/users/login",
            "status": 200,
            "response": "<html><head><meta name=\"csrf-token\" content=\"tok-1\"></head></html>",
            "userAgent": "Mozilla/5.0 Solver",
            "cookies": [
                {"name": "_otwarchive_session", "value": "pre-cookie", "domain": ".archiveofourown.org", "path": "/"},
                {"name": "cf_clearance", "value": "cf-token", "domain": ".archiveofourown.org", "path": "/"}
            ]
        }
    })
    .to_string();
    let post_solution = serde_json::json!({
        "status": "ok",
        "solution": {
            "url": "https://archiveofourown.org/users/alice",
            "status": 200,
            "response": "<html><head><meta name=\"csrf-token\" content=\"tok-2\"></head><body>welcome</body></html>",
            "userAgent": "Mozilla/5.0 Solver",
            "cookies": [
                {"name": "_otwarchive_session", "value": "sess-1", "domain": ".archiveofourown.org", "path": "/"},
                {"name": "user_credentials", "value": "1", "domain": ".archiveofourown.org", "path": "/"},
                {"name": "cf_clearance", "value": "cf-token", "domain": ".archiveofourown.org", "path": "/"}
            ]
        }
    })
    .to_string();
    let (solver_url, recorded, handle) = spawn_scripted_solver(vec![
        r#"{"status":"ok","version":"3.0.0","sessions":[]}"#.to_string(),
        r#"{"status":"ok","session":"luthesca-ao3"}"#.to_string(),
        get_solution,
        post_solution,
    ])
    .await;

    let db = Ao3Db::open_in_memory().await.unwrap();
    let cfg = Ao3Config {
        enabled: true,
        base_url: "https://archiveofourown.org".into(),
        min_spacing_ms: 0,
        flaresolverr_mode: "auto".into(),
        flaresolverr_url: solver_url,
        ..Ao3Config::default()
    };
    let svc = Ao3Service::from_db(db, cfg, Arc::new(PlaintextTestCipher))
        .await
        .unwrap();

    let status = svc
        .login_password(1, "alice", SecretString::new("pw123"))
        .await
        .unwrap();
    assert_eq!(status.state, SessionState::Active);
    assert_eq!(status.ao3_username.as_deref(), Some("alice"));
    assert!(status.has_stored_credentials);

    let requests = recorded.lock().unwrap();
    let cmds: Vec<&str> = requests
        .iter()
        .filter_map(|value| value.get("cmd").and_then(|cmd| cmd.as_str()))
        .collect();
    assert_eq!(
        cmds,
        vec![
            "sessions.list",
            "sessions.create",
            "request.get",
            "request.post"
        ]
    );
    for request in requests
        .iter()
        .filter(|value| matches!(value["cmd"].as_str(), Some("request.get" | "request.post")))
    {
        assert_eq!(request["session"], serde_json::json!("luthesca-ao3"));
    }
    let post = requests
        .iter()
        .find(|value| value["cmd"] == "request.post")
        .unwrap();
    let post_data = post["postData"].as_str().unwrap_or_default();
    assert!(post_data.contains("alice"));
    assert!(post_data.contains("tok-1"));
    drop(requests);
    handle.abort();
}

fn ok_solution(url: &str, html: &str, cookies: serde_json::Value, ua: &str) -> String {
    serde_json::json!({
        "status": "ok",
        "solution": {
            "url": url,
            "status": 200,
            "response": html,
            "userAgent": ua,
            "cookies": cookies,
        }
    })
    .to_string()
}

#[tokio::test]
async fn solver_clears_stale_clearance_when_no_domain_matched_cf_cookies_return() {
    let cf_cookie = serde_json::json!([{
        "name": "cf_clearance",
        "value": "cf-token",
        "domain": ".archiveofourown.org",
        "path": "/"
    }]);
    let (solver_url, _recorded, handle) = spawn_scripted_solver(vec![
        r#"{"status":"ok","version":"3.0.0","sessions":[]}"#.to_string(),
        r#"{"status":"ok","session":"luthesca-ao3"}"#.to_string(),
        ok_solution(
            "https://archiveofourown.org/works/1",
            "<html>ok</html>",
            cf_cookie,
            "Mozilla/5.0 Solver",
        ),
        ok_solution(
            "https://archiveofourown.org/works/2",
            "<html>challenge</html>",
            serde_json::json!([{
                "name": "cf_clearance",
                "value": "wrong-domain",
                "domain": ".example.org",
                "path": "/"
            }]),
            "Mozilla/5.0 Solver",
        ),
    ])
    .await;

    let db = Ao3Db::open_in_memory().await.unwrap();
    let cfg = Ao3Config {
        enabled: true,
        base_url: "https://archiveofourown.org".into(),
        min_spacing_ms: 0,
        flaresolverr_mode: "auto".into(),
        flaresolverr_url: solver_url,
        ..Ao3Config::default()
    };
    let svc = Ao3Service::from_db(db, cfg.clone(), Arc::new(PlaintextTestCipher))
        .await
        .unwrap();

    let first = svc.try_solve_get(None, "/works/1", &cfg).await.unwrap();
    assert_eq!(first.status, 200);
    assert!(svc.anon_client.lock().await.has_active_clearance());

    let second = svc
        .try_solve_get_with_cookies(None, "/works/2", &[], &cfg, true)
        .await
        .unwrap();
    assert_eq!(second.status, 200);
    assert!(!svc.anon_client.lock().await.has_active_clearance());
    handle.abort();
}

#[tokio::test]
async fn login_via_solver_retries_csrf_expiry_then_falls_back_to_direct() {
    let login_html = |token: &str| {
        format!(r#"<html><head><meta name="csrf-token" content="{token}"></head></html>"#)
    };
    let auth_error = |token: &str| {
        ok_solution(
            "https://archiveofourown.org/auth_error",
            &login_html(token),
            serde_json::json!([]),
            "Mozilla/5.0 Solver",
        )
    };
    let (solver_url, recorded, handle) = spawn_scripted_solver(vec![
        // Attempt 0: sessions.list -> create session -> login GET -> auth_error POST.
        r#"{"status":"ok","version":"3.0.0","sessions":[]}"#.to_string(),
        r#"{"status":"ok","session":"luthesca-ao3"}"#.to_string(),
        ok_solution(
            "https://archiveofourown.org/users/login",
            &login_html("tok-1"),
            serde_json::json!([]),
            "Mozilla/5.0 Solver",
        ),
        auth_error("tok-1"),
        // Attempt 1: destroy stale session -> create fresh session -> GET -> auth_error POST.
        r#"{"status":"ok"}"#.to_string(),
        r#"{"status":"ok","session":"luthesca-ao3"}"#.to_string(),
        ok_solution(
            "https://archiveofourown.org/users/login",
            &login_html("tok-2"),
            serde_json::json!([]),
            "Mozilla/5.0 Solver",
        ),
        auth_error("tok-2"),
    ])
    .await;

    let direct_url = spawn_mock_http(vec![
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            r#"{"token":"direct-token"}"#.len(),
            r#"{"token":"direct-token"}"#
        ),
        "HTTP/1.1 302 Found\r\nLocation: /users/alice\r\nSet-Cookie: _otwarchive_session=sess-direct; Path=/\r\nSet-Cookie: user_credentials=1; Path=/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
    ])
    .await;

    let db = Ao3Db::open_in_memory().await.unwrap();
    let cfg = Ao3Config {
        enabled: true,
        base_url: direct_url,
        min_spacing_ms: 0,
        flaresolverr_mode: "auto".into(),
        flaresolverr_url: solver_url,
        ..Ao3Config::default()
    };
    let svc = Ao3Service::from_db(db, cfg, Arc::new(PlaintextTestCipher))
        .await
        .unwrap();

    let status = svc
        .login_password(1, "alice", SecretString::new("pw123"))
        .await
        .unwrap();
    assert_eq!(status.state, SessionState::Active);
    assert_eq!(
        svc.get_or_load_session(1)
            .await
            .unwrap()
            .lock()
            .await
            .client()
            .jar()
            .get("_otwarchive_session"),
        Some("sess-direct")
    );

    let requests = recorded.lock().unwrap();
    let cmds: Vec<&str> = requests
        .iter()
        .filter_map(|value| value.get("cmd").and_then(|cmd| cmd.as_str()))
        .collect();
    assert_eq!(
        cmds,
        vec![
            "sessions.list",
            "sessions.create",
            "request.get",
            "request.post",
            "sessions.destroy",
            "sessions.create",
            "request.get",
            "request.post",
        ]
    );
    drop(requests);
    handle.abort();
}
