use std::sync::{Arc, Mutex};

use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;

#[test]
fn loopback_guard_rejects_remote_urls_by_default() {
    assert_eq!(
        validate_solver_url("http://127.0.0.1:8191/", false).unwrap(),
        "http://127.0.0.1:8191"
    );
    assert_eq!(
        validate_solver_url("http://localhost:8191", false).unwrap(),
        "http://localhost:8191"
    );
    assert_eq!(
        validate_solver_url("http://[::1]:8191", false).unwrap(),
        "http://[::1]:8191"
    );

    assert!(matches!(
        validate_solver_url("http://10.0.0.5:8191", false),
        Err(Ao3Error::SsrfBlocked(_))
    ));
    assert!(matches!(
        validate_solver_url("https://solver.example.org", false),
        Err(Ao3Error::SsrfBlocked(_))
    ));

    // Explicit opt-in allows remote hosts.
    assert_eq!(
        validate_solver_url("https://solver.example.org/", true).unwrap(),
        "https://solver.example.org"
    );

    // Credentials and non-HTTP schemes are always rejected.
    assert!(validate_solver_url("http://user:pass@127.0.0.1:8191", false).is_err());
    assert!(validate_solver_url("ftp://127.0.0.1:8191", false).is_err());
}

#[test]
fn detects_cloudflare_challenges() {
    assert!(is_cloudflare_challenge(
        403,
        "<html><title>Just a moment...</title></html>",
        None,
        None
    ));
    assert!(is_cloudflare_challenge(
        503,
        "<html>blocked</html>",
        Some("cloudflare"),
        None
    ));
    assert!(is_cloudflare_challenge(
        403,
        "<html>blocked</html>",
        None,
        Some("abc123-IAD")
    ));
    assert!(!is_cloudflare_challenge(
        200,
        "Just a moment...",
        Some("cloudflare"),
        Some("ray")
    ));
    assert!(!is_cloudflare_challenge(
        404,
        "Not found",
        Some("nginx"),
        None
    ));
}

#[test]
fn solver_gate_enforces_cooldown_and_hourly_budget() {
    let mut gate = SolverGate {
        hourly_budget: 2,
        min_cooldown: Duration::ZERO,
        failure_cooldown: Duration::from_secs(30),
        ..SolverGate::default()
    };
    gate.check_and_reserve().unwrap();
    gate.check_and_reserve().unwrap();
    let err = gate.check_and_reserve().unwrap_err();
    assert!(matches!(
        err,
        Ao3Error::RateLimited {
            retry_after: Some(_)
        }
    ));

    gate.record_failure("solver down");
    let diag = gate.diagnostics(&Ao3Config::default());
    assert_eq!(diag.solves_last_hour, 2);
    assert!(diag.cooldown_remaining_secs > 0);
    assert_eq!(diag.last_error.as_deref(), Some("solver down"));
}

#[test]
fn cookies_and_outcomes_redact_secrets_in_debug() {
    let cookie = SolverCookie {
        name: "cf_clearance".into(),
        value: SecretString::new("top-secret-token"),
        domain: Some(".archiveofourown.org".into()),
        path: Some("/".into()),
        expires: Some(1.0),
        http_only: true,
        secure: true,
    };
    let text = format!("{cookie:?}");
    assert!(text.contains("cf_clearance"));
    assert!(!text.contains("top-secret-token"));
    assert!(text.contains("[redacted]"));
}

#[tokio::test]
async fn off_mode_probe_returns_unreachable_without_network() {
    let solver = Solver::new("http://127.0.0.1:8191", false, SolverMode::Off).unwrap();
    let status = solver.probe().await;
    assert_eq!(status.mode, SolverMode::Off);
    assert!(!status.reachable);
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

fn ok_solution(url: &str, html: &str, clearance: &str, ua: &str) -> String {
    json!({
        "status": "ok",
        "solution": {
            "url": url,
            "status": 200,
            "response": html,
            "userAgent": ua,
            "cookies": [{
                "name": "cf_clearance",
                "value": clearance,
                "domain": ".archiveofourown.org",
                "path": "/"
            }]
        }
    })
    .to_string()
}

#[tokio::test]
async fn persistent_session_is_created_reused_and_recreated_after_eviction() {
    let (base, recorded, handle) = spawn_scripted_solver(vec![
        json!({"status": "ok", "version": "3.0.0", "sessions": []}).to_string(),
        json!({"status": "ok", "session": FLARESOLVERR_SESSION_ID}).to_string(),
        ok_solution(
            "https://archiveofourown.org/works/1",
            "<html>first</html>",
            "cf-1",
            "Mozilla/5.0 Solver",
        ),
        ok_solution(
            "https://archiveofourown.org/works/2",
            "<html>second</html>",
            "cf-1",
            "Mozilla/5.0 Solver",
        ),
        json!({"status": "error", "message": "Session luthesca-ao3 not found"}).to_string(),
        json!({"status": "ok", "session": FLARESOLVERR_SESSION_ID}).to_string(),
        ok_solution(
            "https://archiveofourown.org/works/3",
            "<html>third</html>",
            "cf-2",
            "Mozilla/5.0 Solver",
        ),
    ])
    .await;

    let solver = Solver::new(&base, false, SolverMode::Auto).unwrap();
    let first = solver
        .solve_get("https://archiveofourown.org/works/1", &[])
        .await
        .unwrap();
    assert_eq!(first.html, "<html>first</html>");
    let second = solver
        .solve_get("https://archiveofourown.org/works/2", &[])
        .await
        .unwrap();
    assert_eq!(second.html, "<html>second</html>");
    let third = solver
        .solve_get("https://archiveofourown.org/works/3", &[])
        .await
        .unwrap();
    assert_eq!(third.html, "<html>third</html>");

    {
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
                "request.get",
                "request.get",
                "sessions.create",
                "request.get",
            ]
        );
        for request in requests
            .iter()
            .filter(|value| value["cmd"] == "request.get")
        {
            assert_eq!(request["session"], json!(FLARESOLVERR_SESSION_ID));
            assert_eq!(request["disableMedia"], json!(true));
            assert_eq!(request["returnScreenshot"], json!(false));
        }
    }
    handle.abort();
}

#[tokio::test]
async fn reset_session_destroys_existing_browser_session() {
    let (base, recorded, handle) = spawn_scripted_solver(vec![
        json!({"status": "ok", "version": "3.0.0", "sessions": [FLARESOLVERR_SESSION_ID]})
            .to_string(),
        json!({"status": "ok"}).to_string(),
        json!({"status": "ok", "session": FLARESOLVERR_SESSION_ID}).to_string(),
        ok_solution(
            "https://archiveofourown.org/works/1",
            "<html>fresh</html>",
            "cf-fresh",
            "Mozilla/5.0 Solver",
        ),
    ])
    .await;

    let solver = Solver::new(&base, false, SolverMode::Auto).unwrap();
    let status = solver.probe().await;
    assert!(status.reachable);
    solver.reset_session().await;
    let outcome = solver
        .solve_get("https://archiveofourown.org/works/1", &[])
        .await
        .unwrap();
    assert_eq!(outcome.html, "<html>fresh</html>");

    let requests = recorded.lock().unwrap();
    let cmds: Vec<&str> = requests
        .iter()
        .filter_map(|value| value.get("cmd").and_then(|cmd| cmd.as_str()))
        .collect();
    assert_eq!(
        cmds,
        vec![
            "sessions.list",
            "sessions.destroy",
            "sessions.create",
            "request.get"
        ]
    );
    assert_eq!(requests[1]["session"], json!(FLARESOLVERR_SESSION_ID));
    drop(requests);
    handle.abort();
}

#[test]
fn solver_gate_allows_login_followup_but_enforces_budget_and_failure_cooldown() {
    let mut gate = SolverGate {
        hourly_budget: 2,
        min_cooldown: Duration::from_secs(60),
        failure_cooldown: Duration::from_secs(30),
        ..SolverGate::default()
    };
    gate.check_and_reserve().unwrap();
    assert!(gate.check_and_reserve().is_err());
    gate.check_and_reserve_followup().unwrap();
    assert!(gate.check_and_reserve_followup().is_err());

    let mut failed = SolverGate {
        hourly_budget: 5,
        min_cooldown: Duration::from_secs(60),
        failure_cooldown: Duration::from_secs(30),
        ..SolverGate::default()
    };
    failed.record_failure("solver down");
    assert!(failed.check_and_reserve_followup().is_err());
}
