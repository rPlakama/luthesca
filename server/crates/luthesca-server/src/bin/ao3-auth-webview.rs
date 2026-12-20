//! Native WebView AO3 sign-in helper (`webview-auth` feature).
//!
//! Opens a real WebKitGTK/WKWebView/WebView2 window on archiveofourown.org,
//! waits until the AO3 shell is rendered behind Cloudflare and the user is
//! signed in, then reads the complete native cookie store (including
//! `HttpOnly` cookies such as `_otwarchive_session`) plus the exact
//! `navigator.userAgent` and CSRF token, and POSTs that handoff to Luthesca.
//!
//! Building this binary requires the `webview-auth` Cargo feature:
//! `cargo build -p luthesca-server --features webview-auth --bin ao3-auth-webview`.

#[cfg(not(target_os = "linux"))]
compile_error!("luthesca-server only supports target_os = \"linux\"");

use std::env;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::platform::run_return::EventLoopExtRunReturn;
use tao::platform::unix::WindowExtUnix;
use tao::window::WindowBuilder;
use wry::{WebViewBuilder, WebViewBuilderExtUnix};

use luthesca_server::server::SESSION_COOKIE;

const DEFAULT_BASE_URL: &str = "http://127.0.0.1:8088";
const AO3_HOME: &str = "https://archiveofourown.org/";

/// Runs on every page load. It deliberately ignores Cloudflare challenge
/// interstitials and incomplete shell loads, and only reports `ao3_ready` once
/// AO3's own header/main shell exists and the browser session is logged in.
const READY_SCRIPT: &str = r##"
(function () {
  function isChallenge() {
    var title = document.title || "";
    if (/Just a moment|Attention Required/i.test(title)) return true;
    return document.querySelector("#cf-wrapper, #challenge-running") !== null;
  }
  function isLoggedIn() {
    var body = document.body;
    if (body && body.classList && body.classList.contains("logged-in")) return true;
    var links = document.querySelectorAll('a[href*="/users/"]');
    for (var i = 0; i < links.length; i++) {
      var href = links[i].getAttribute("href") || "";
      if (/\/users\/[^\/?#]+\/pseuds(?:[\/?#]|$)/.test(href)) return true;
    }
    return false;
  }
  function check() {
    try {
      if (isChallenge()) return;
      if (!document.querySelector("#header, #main")) return;
      if (!isLoggedIn()) return;
      var meta = document.querySelector('meta[name="csrf-token"]');
      var csrf = meta ? (meta.getAttribute("content") || "") : "";
      var payload = {
        type: "ao3_ready",
        logged_in: true,
        csrf_token: csrf,
        user_agent: navigator.userAgent,
        url: location.href
      };
      if (window.ipc && typeof window.ipc.postMessage === "function") {
        window.ipc.postMessage(JSON.stringify(payload));
      }
    } catch (err) {
      // Transient DOM states during Cloudflare/AO3 transitions are expected.
    }
  }
  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", check, { once: true });
  } else {
    check();
  }
})();
"##;

#[derive(Debug)]
struct ReadyInfo {
    user_agent: String,
    csrf_token: String,
}

enum HelperEvent {
    Ready(ReadyInfo),
}

#[derive(Debug, Default)]
struct Cli {
    base_url: String,
    session_cookie: Option<String>,
    csrf_token: Option<String>,
    username_hint: Option<String>,
    start_url: String,
    print_only: bool,
    help: bool,
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ao3-auth-webview: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let cli = parse_args(env::args().skip(1))?;
    if cli.help {
        print_help();
        return Ok(());
    }

    if !url_host_is_ao3(&cli.start_url) {
        bail!("--start-url must be an https archiveofourown.org URL");
    }
    prepare_linux_wayland_env();
    let session = open_ao3_window(&cli.start_url)?;
    let payload = build_handoff_payload(&cli, &session)?;
    if cli.print_only {
        println!("{}", serde_json::to_string_pretty(&payload)?);
        return Ok(());
    }
    post_handoff(&cli, &payload)
}

fn parse_args(args: impl Iterator<Item = String>) -> Result<Cli> {
    let mut cli = Cli {
        base_url: DEFAULT_BASE_URL.to_string(),
        start_url: AO3_HOME.to_string(),
        ..Cli::default()
    };
    let mut iter = args.peekable();
    while let Some(arg) = iter.next() {
        let mut take_value = |name: &str| -> Result<String> {
            iter.next()
                .ok_or_else(|| anyhow!("{name} requires a value"))
        };
        match arg.as_str() {
            "-h" | "--help" => cli.help = true,
            "--print" => cli.print_only = true,
            "--base-url" | "--server" => cli.base_url = take_value("--base-url")?,
            "--start-url" => cli.start_url = take_value("--start-url")?,
            "--session-cookie" => cli.session_cookie = Some(take_value("--session-cookie")?),
            "--csrf-token" => cli.csrf_token = Some(take_value("--csrf-token")?),
            "--username" | "--username-hint" => {
                cli.username_hint = Some(take_value("--username")?);
            }
            other => bail!("unknown argument: {other} (try --help)"),
        }
    }
    Ok(cli)
}

fn print_help() {
    println!(
        "Usage: ao3-auth-webview [OPTIONS]\n\
         \n\
         Opens an AO3 sign-in WebView, waits for a logged-in page behind Cloudflare,\n\
         then hands the native cookie store + exact User-Agent to Luthesca.\n\
         \n\
         Options:\n\
         \x20 --base-url URL         Luthesca server origin (default: {DEFAULT_BASE_URL})\n\
         \x20 --session-cookie VAL   Luthesca session cookie (or LUTHESCA_SESSION_COOKIE)\n\
         \x20 --csrf-token VAL       Luthesca CSRF token (or LUTHESCA_CSRF_TOKEN)\n\
         \x20 --username NAME        Optional AO3 username hint\n\
         \x20 --start-url URL        Page to open initially (default: {AO3_HOME})\n\
         \x20 --print                Print the handoff JSON payload instead of POSTing\n\
         \x20 -h, --help             Show this help\n\
         \n\
         Sign in to Luthesca first, then copy the session cookie and CSRF token from\n\
         DevTools (Application → Cookies and the `csrf_token` returned by /api/v1/auth/me)."
    );
}

/// WebKitGTK's DMA-BUF renderer can freeze or show a blank window on some
/// Wayland compositors. Set the documented workaround before GTK/WebKit starts.
fn prepare_linux_wayland_env() {
    if env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        // SAFETY: Called once at startup on the main thread before GTK/WebKit
        // initialization and before the event loop or any worker threads exist.
        unsafe {
            env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
        }
    }
}

fn open_ao3_window(start_url: &str) -> Result<luthesca_ao3::StoredSession> {
    let mut event_loop = EventLoopBuilder::<HelperEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let window = WindowBuilder::new()
        .with_title("AO3 Sign In — Luthesca")
        .with_inner_size(LogicalSize::new(980.0, 780.0))
        .build(&event_loop)
        .map_err(|error| anyhow!("failed to create the sign-in window: {error}"))?;
    let vbox = window
        .default_vbox()
        .ok_or_else(|| anyhow!("GTK window has no default container for the WebView"))?;

    let builder = WebViewBuilder::new()
        .with_url(start_url)
        .with_initialization_script(READY_SCRIPT)
        .with_navigation_handler(|url| url.starts_with("https://") && url_host_is_ao3(&url))
        .with_ipc_handler(move |request| {
            if let Ok(value) = serde_json::from_str::<Value>(request.body())
                && value.get("type").and_then(Value::as_str) == Some("ao3_ready")
                && value
                    .get("logged_in")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                && value
                    .get("url")
                    .and_then(Value::as_str)
                    .is_some_and(url_host_is_ao3)
            {
                let ready = ReadyInfo {
                    user_agent: value
                        .get("user_agent")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .trim()
                        .to_string(),
                    csrf_token: value
                        .get("csrf_token")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .trim()
                        .to_string(),
                };
                let _ = proxy.send_event(HelperEvent::Ready(ready));
            }
        });
    let webview = builder
        .build_gtk(vbox)
        .map_err(|error| anyhow!("failed to create the WebKit WebView: {error}"))?;

    let result: Arc<Mutex<Option<luthesca_ao3::StoredSession>>> = Arc::new(Mutex::new(None));
    let result_slot = Arc::clone(&result);
    let exit_code = event_loop.run_return(|event, _target, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                *control_flow = ControlFlow::ExitWithCode(1);
            }
            Event::UserEvent(HelperEvent::Ready(ready)) => {
                let mut slot = match result_slot.lock() {
                    Ok(guard) => guard,
                    Err(_) => {
                        *control_flow = ControlFlow::ExitWithCode(1);
                        return;
                    }
                };
                if slot.is_some() {
                    return;
                }
                match extract_session(&webview, &ready) {
                    Ok(session) => {
                        *slot = Some(session);
                        *control_flow = ControlFlow::ExitWithCode(0);
                    }
                    Err(error) => {
                        eprintln!("ao3-auth-webview: {error:#}");
                        *control_flow = ControlFlow::ExitWithCode(1);
                    }
                }
            }
            _ => {}
        }
    });
    drop(webview);
    if exit_code != 0 {
        return Err(anyhow!(
            "AO3 sign-in was closed or failed before a logged-in session could be captured"
        ));
    }
    let slot = result
        .lock()
        .map_err(|_| anyhow!("internal result lock was poisoned"))?;
    slot.clone()
        .ok_or_else(|| anyhow!("AO3 sign-in finished without capturing a session"))
}

fn extract_session(
    webview: &wry::WebView,
    ready: &ReadyInfo,
) -> Result<luthesca_ao3::StoredSession> {
    if ready.user_agent.trim().is_empty() {
        bail!("could not capture navigator.userAgent from the AO3 WebView");
    }
    let raw_cookies = webview
        .cookies()
        .map_err(|error| anyhow!("failed to read the native WebView cookie store: {error}"))?;
    let mut cookies = Vec::new();
    for raw in raw_cookies {
        let domain = raw.domain().unwrap_or(".archiveofourown.org").to_string();
        if !host_is_ao3(domain.trim_start_matches('.')) {
            continue;
        }
        let expires = raw.expires_datetime().map(|time| time.unix_timestamp());
        let cookie = luthesca_ao3::SessionCookie::new(raw.name(), raw.value(), domain)
            .with_path(raw.path().unwrap_or("/"))
            .with_expires(expires)
            .with_http_only(raw.http_only().unwrap_or(false))
            .with_secure(raw.secure().unwrap_or(false));
        cookies.push(cookie);
    }
    let mut session = luthesca_ao3::StoredSession::new(ready.user_agent.trim())
        .with_cookies(cookies)
        .with_authenticated(true);
    if !ready.csrf_token.trim().is_empty() {
        session.csrf_token = Some(ready.csrf_token.trim().to_string());
    }
    if !session.to_jar().is_complete() {
        bail!(
            "AO3 login did not expose _otwarchive_session and user_credentials — sign in with Remember Me enabled and try again"
        );
    }
    Ok(session)
}

fn build_handoff_payload(cli: &Cli, session: &luthesca_ao3::StoredSession) -> Result<Value> {
    let mut object = serde_json::Map::new();
    object.insert("source".to_string(), json!("webview"));
    if let Some(hint) = cli
        .username_hint
        .as_deref()
        .map(str::trim)
        .filter(|hint| !hint.is_empty())
    {
        object.insert("username_hint".to_string(), json!(hint));
    }
    object.insert("session".to_string(), serde_json::to_value(session)?);
    Ok(Value::Object(object))
}

fn post_handoff(cli: &Cli, payload: &Value) -> Result<()> {
    let cookie = cli
        .session_cookie
        .clone()
        .or_else(|| env::var("LUTHESCA_SESSION_COOKIE").ok())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            anyhow!(
                "--session-cookie (or LUTHESCA_SESSION_COOKIE) is required to POST the handoff — use --print to inspect the payload"
            )
        })?;
    let cookie_header = if cookie.contains('=') {
        cookie
    } else {
        format!("{SESSION_COOKIE}={cookie}")
    };
    let csrf = cli
        .csrf_token
        .clone()
        .or_else(|| env::var("LUTHESCA_CSRF_TOKEN").ok())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            anyhow!("--csrf-token (or LUTHESCA_CSRF_TOKEN) is required to POST the handoff")
        })?;
    let url = format!(
        "{}/api/v1/ao3/session/handoff",
        cli.base_url.trim_end_matches('/')
    );
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("failed to start the HTTP runtime")?;
    runtime.block_on(async move {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .context("failed to build the HTTP client")?;
        let response = client
            .post(&url)
            .header("cookie", cookie_header)
            .header("x-luthesca-csrf", csrf)
            .json(payload)
            .send()
            .await
            .context("failed to reach Luthesca")?;
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        if !status.is_success() {
            bail!(
                "Luthesca rejected the handoff (HTTP {status}): {}",
                body.trim()
            );
        }
        if let Ok(value) = serde_json::from_str::<Value>(&body)
            && let Some(user) = value
                .pointer("/session/ao3_username")
                .and_then(Value::as_str)
        {
            println!("AO3 session handed off for {user}.");
            return Ok(());
        }
        println!("AO3 session handed off to Luthesca.");
        Ok(())
    })
}

fn url_host_is_ao3(raw: &str) -> bool {
    reqwest::Url::parse(raw)
        .ok()
        .and_then(|url| url.host_str().map(host_is_ao3))
        .unwrap_or(false)
}

fn host_is_ao3(host: &str) -> bool {
    let clean = host.trim().trim_start_matches('.').to_ascii_lowercase();
    clean == "localhost"
        || clean == "127.0.0.1"
        || luthesca_ao3::consts::is_official_ao3_host(&clean)
        || clean.ends_with(".archiveofourown.org")
        || clean.ends_with(".archiveofourown.gay")
}
