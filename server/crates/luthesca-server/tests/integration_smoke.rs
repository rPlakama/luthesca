//! End-to-end smoke test for the *assembled* server binary.
//!
//! Where `tests/fsync_sigterm.rs` proves the T1.2 durability engine, this test
//! proves the release-gate integration itself: the real `luthesca-server`
//! process loads a temporary `env.yaml`, opens both SQLite databases, binds an
//! ephemeral port, and serves the embedded SPA, the WASM package, the health
//! probe, the assembled T3.6 API and the T2.2 auth flow over real HTTP/1.1
//! sockets. It then sends a real `SIGTERM` and asserts the ordered shutdown
//! left both `-wal` files truncated at 0 bytes and exited `0`.
//!
//! The client side is plain `std` (`TcpStream` + `serde_json` only): every
//! request uses `Connection: close`, so no keep-alive stream can delay the
//! graceful drain. Run it via `scripts/integration-smoke.sh`.

use std::fs;
use std::io::{Error, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use luthesca_server::server::{CSRF_HEADER, SESSION_COOKIE};
use serde_json::Value;
use tempfile::TempDir;

/// Generous bound for migrations, the scrypt bootstrap and the shutdown drain.
const TIMEOUT: Duration = Duration::from_secs(120);
/// Admin credentials created by the smoke run.
const ADMIN_USERNAME: &str = "admin";
const ADMIN_PASSWORD: &str = "correct horse battery staple";
/// Temporary deployment: config, data/cache directories and the child log.
struct Fixture {
    _temp: TempDir,
    data: PathBuf,
    cache: PathBuf,
    config: PathBuf,
    log: PathBuf,
    port: u16,
}

impl Fixture {
    fn new() -> Self {
        let temp = match tempfile::tempdir() {
            Ok(temp) => temp,
            Err(error) => panic!("create the temporary deployment root: {error}"),
        };
        let data = temp.path().join("data");
        let cache = temp.path().join("cache");
        for directory in [&data, &cache] {
            if let Err(error) = fs::create_dir_all(directory) {
                panic!("create {}: {error}", directory.display());
            }
        }
        let fixture = Self {
            config: temp.path().join("env.yaml"),
            log: temp.path().join("server.log"),
            data,
            cache,
            port: free_port(),
            _temp: temp,
        };
        fixture.write_config();
        fixture
    }

    /// Writes the minimal valid `env.yaml` with owner-private mode 0600.
    fn write_config(&self) {
        let yaml = format!(
            "# Temporary end-to-end smoke-test configuration (S5: mode 0600).\n\
             server:\n\
             \x20 bind: \"127.0.0.1\"\n\
             \x20 port: {port}\n\
             \x20 base_url: \"http://127.0.0.1:{port}\"\n\
             \x20 shutdown_drain_secs: 5\n\
             storage:\n\
             \x20 data_dir: \"{data}\"\n\
             \x20 cache_dir: \"{cache}\"\n\
             \x20 key_file: \"{data}/key\"\n\
             \x20 covers_dir: \"{cache}/covers\"\n\
             database:\n\
             \x20 library_db: \"{data}/library.db\"\n\
             \x20 media_db: \"{data}/media.db\"\n\
             write_batch:\n\
             \x20 enabled: true\n\
             \x20 fsync_interval_secs: 5\n\
             \x20 max_wal_mib: 1\n\
             \x20 checkpoint_on_shutdown: true\n\
             \x20 idle_skip_checkpoint: true\n\
             scanner:\n\
             \x20 libraries: []\n",
            port = self.port,
            data = self.data.display(),
            cache = self.cache.display(),
        );
        if let Err(error) = fs::write(&self.config, yaml) {
            panic!("write smoke-test env.yaml: {error}");
        }
        let mut permissions = match fs::metadata(&self.config) {
            Ok(metadata) => metadata.permissions(),
            Err(error) => panic!("stat smoke-test env.yaml: {error}"),
        };
        permissions.set_mode(0o600);
        if let Err(error) = fs::set_permissions(&self.config, permissions) {
            panic!("chmod 0600 smoke-test env.yaml: {error}");
        }
    }

    /// Origin the browser would send for this deployment.
    fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Size in bytes of `<database>-wal`; an absent WAL is 0 bytes.
    fn wal_size(&self, database: &str) -> u64 {
        let mut raw = self.data.join(database).into_os_string();
        raw.push("-wal");
        fs::metadata(PathBuf::from(raw)).map_or(0, |metadata| metadata.len())
    }

    fn log_contents(&self) -> String {
        fs::read_to_string(&self.log).unwrap_or_else(|error| format!("<cannot read log: {error}>"))
    }
}

/// One parsed HTTP/1.1 response.
struct HttpResponse {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl HttpResponse {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(header, _)| header.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    fn json(&self) -> Value {
        match serde_json::from_slice(&self.body) {
            Ok(value) => value,
            Err(error) => panic!("response body is not JSON ({error}): {}", self.text()),
        }
    }

    fn error_code(&self) -> String {
        self.json()["error"]["code"]
            .as_str()
            .unwrap_or_else(|| panic!("typed error code missing: {}", self.text()))
            .to_owned()
    }
}

/// Picks a currently free loopback port for the child process.
fn free_port() -> u16 {
    let listener = match TcpListener::bind(("127.0.0.1", 0)) {
        Ok(listener) => listener,
        Err(error) => panic!("bind an ephemeral port: {error}"),
    };
    match listener.local_addr() {
        Ok(address) => address.port(),
        Err(error) => panic!("read the ephemeral port: {error}"),
    }
}

/// Sends one HTTP/1.1 request on a fresh `Connection: close` socket.
fn request(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> std::io::Result<HttpResponse> {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(5))?;
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;

    let mut request =
        format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n");
    for (name, value) in headers {
        request.push_str(name);
        request.push_str(": ");
        request.push_str(value);
        request.push_str("\r\n");
    }
    if let Some(body) = body {
        request.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
        request.push_str(body);
    } else {
        request.push_str("\r\n");
    }
    stream.write_all(request.as_bytes())?;
    stream.flush()?;

    let mut raw = Vec::new();
    stream.read_to_end(&mut raw)?;
    parse_response(&raw)
}

/// Parses one raw HTTP/1.1 response off the socket.
fn parse_response(raw: &[u8]) -> std::io::Result<HttpResponse> {
    let split = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| Error::new(ErrorKind::InvalidData, "no header terminator"))?;
    let head = std::str::from_utf8(&raw[..split])
        .map_err(|error| Error::new(ErrorKind::InvalidData, error.to_string()))?;
    let mut lines = head.split("\r\n");
    let status_line = lines
        .next()
        .ok_or_else(|| Error::new(ErrorKind::InvalidData, "no status line"))?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| Error::new(ErrorKind::InvalidData, "no status code"))?;
    let mut headers = Vec::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
        }
    }

    let mut response = HttpResponse {
        status,
        headers,
        body: raw[split + 4..].to_vec(),
    };
    if response
        .header("transfer-encoding")
        .is_some_and(|value| value.eq_ignore_ascii_case("chunked"))
    {
        response.body = dechunk(&response.body)?;
    }
    Ok(response)
}

/// Decodes a chunked response body (static axum bodies are length-delimited,
/// but streaming handlers may chunk, and the smoke test must not misread them).
fn dechunk(raw: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut output = Vec::new();
    let mut rest = raw;
    loop {
        let line_end = rest
            .windows(2)
            .position(|window| window == b"\r\n")
            .ok_or_else(|| Error::new(ErrorKind::InvalidData, "chunk size line"))?;
        let size_text = std::str::from_utf8(&rest[..line_end])
            .map_err(|error| Error::new(ErrorKind::InvalidData, error.to_string()))?;
        let size_text = size_text.split(';').next().unwrap_or_default().trim();
        let size = usize::from_str_radix(size_text, 16)
            .map_err(|error| Error::new(ErrorKind::InvalidData, error.to_string()))?;
        rest = &rest[line_end + 2..];
        if size == 0 {
            return Ok(output);
        }
        if rest.len() < size + 2 {
            return Err(Error::new(ErrorKind::InvalidData, "truncated chunk"));
        }
        output.extend_from_slice(&rest[..size]);
        rest = &rest[size + 2..];
    }
}

/// `GET` helper that panics with the path on transport failure.
fn get(port: u16, path: &str) -> HttpResponse {
    request(port, "GET", path, &[], None)
        .unwrap_or_else(|error| panic!("GET {path} failed: {error}"))
}

/// Polls `/health` until the child answers 200 or [`TIMEOUT`] expires.
fn wait_for_health(fixture: &Fixture, timeout: Duration) -> HttpResponse {
    let deadline = Instant::now() + timeout;
    loop {
        match request(fixture.port, "GET", "/health", &[], None) {
            Ok(response) => {
                if response.status != 200 {
                    panic!(
                        "/health answered {} instead of 200\n--- server log ---\n{}",
                        response.status,
                        fixture.log_contents()
                    );
                }
                return response;
            }
            Err(error) => {
                if Instant::now() >= deadline {
                    panic!(
                        "server did not become healthy within {timeout:?}: {error}\n\
                         --- server log ---\n{}",
                        fixture.log_contents()
                    );
                }
            }
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// Delivers `SIGTERM` without pulling in an extra crate.
fn send_sigterm(pid: u32) -> bool {
    Command::new("kill")
        .arg("-TERM")
        .arg(pid.to_string())
        .status()
        .is_ok_and(|status| status.success())
}

/// A spawned server that is killed and reaped if the test fails mid-way.
struct ServerProcess {
    child: Option<Child>,
}

impl ServerProcess {
    fn spawn(fixture: &Fixture) -> Self {
        let log = match fs::File::create(&fixture.log) {
            Ok(log) => log,
            Err(error) => panic!("create the server log: {error}"),
        };
        let mut command = Command::new(env!("CARGO_BIN_EXE_luthesca-server"));
        command
            .arg("--config")
            .arg(&fixture.config)
            .env("RUST_LOG", "info")
            .stdout(Stdio::null())
            .stderr(Stdio::from(log));
        // A developer shell or CI job may export LUTHESCA_* overrides; the
        // fixture must be the only configuration the child sees.
        for (key, _value) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("LUTHESCA_") {
                command.env_remove(key);
            }
        }
        Self {
            child: Some(
                command
                    .spawn()
                    .unwrap_or_else(|error| panic!("spawn luthesca-server: {error}")),
            ),
        }
    }

    fn pid(&self) -> u32 {
        match &self.child {
            Some(child) => child.id(),
            None => panic!("server child is already reaped"),
        }
    }

    fn wait_for_exit(&mut self, timeout: Duration) -> Option<ExitStatus> {
        let deadline = Instant::now() + timeout;
        loop {
            let child = self.child.as_mut()?;
            match child.try_wait() {
                Ok(Some(status)) => {
                    self.child = None;
                    return Some(status);
                }
                Ok(None) => {}
                Err(error) => panic!("try_wait on the server child failed: {error}"),
            }
            if Instant::now() >= deadline {
                return None;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for ServerProcess {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            drop(child.kill());
            drop(child.wait());
        }
    }
}

/// A same-origin browser request: `Origin` + `Sec-Fetch-Site` pass the guard.
fn same_origin<'a>(origin: &'a str, content_type: Option<&'a str>) -> Vec<(&'a str, &'a str)> {
    let mut headers = vec![("Origin", origin), ("Sec-Fetch-Site", "same-origin")];
    if let Some(content_type) = content_type {
        headers.push(("Content-Type", content_type));
    }
    headers
}

#[test]
fn assembled_server_serves_the_spa_and_api_then_truncates_wals_on_sigterm() {
    let fixture = Fixture::new();
    let mut server = ServerProcess::spawn(&fixture);

    // ---------------------------------------------------------------- health
    let health = wait_for_health(&fixture, TIMEOUT);
    assert_eq!(health.status, 200, "GET /health status");
    assert_eq!(health.text().trim(), "ok", "GET /health body");
    println!("health: 200 ok (port {})", fixture.port);

    // ------------------------------------------------------------- web shell
    let index = get(fixture.port, "/");
    assert_eq!(index.status, 200, "GET / status");
    let index_body = index.text();
    assert!(
        index_body.len() > 256 && index_body.to_ascii_lowercase().contains("<!doctype html"),
        "GET / must return the embedded SPA shell, got {} bytes",
        index_body.len()
    );
    assert!(
        index
            .header("content-type")
            .is_some_and(|value| value.starts_with("text/html")),
        "GET / content-type must be text/html, got {:?}",
        index.header("content-type")
    );
    println!("spa: GET / 200 text/html ({} bytes)", index_body.len());

    let css = get(fixture.port, "/css/tokens.css");
    assert_eq!(css.status, 200, "GET /css/tokens.css status");
    assert!(
        css.header("content-type")
            .is_some_and(|value| value.starts_with("text/css")),
        "GET /css/tokens.css content-type"
    );

    // Client-side route falls back to index.html (no extension → SPA shell).
    let client_route = get(fixture.port, "/library");
    assert_eq!(
        client_route.status, 200,
        "GET /library (SPA fallback) status"
    );
    assert!(
        client_route
            .text()
            .to_ascii_lowercase()
            .contains("<!doctype html"),
        "GET /library must serve the SPA shell"
    );
    println!("spa: GET /library 200 (SPA fallback)");

    // ------------------------------------------------------------ WASM assets
    let wasm_js = get(fixture.port, "/wasm/luthesca_wasm.js");
    assert_eq!(wasm_js.status, 200, "GET /wasm/luthesca_wasm.js status");
    assert!(
        !wasm_js.body.is_empty(),
        "wasm-bindgen JS must not be empty"
    );
    assert!(
        wasm_js
            .header("content-type")
            .is_some_and(|value| value.starts_with("text/javascript")),
        "wasm-bindgen JS content-type, got {:?}",
        wasm_js.header("content-type")
    );
    let etag = wasm_js
        .header("etag")
        .unwrap_or_else(|| panic!("embedded asset must carry an ETag"))
        .to_owned();
    println!("wasm: GET /wasm/luthesca_wasm.js 200 ({etag})");

    let conditional = request(
        fixture.port,
        "GET",
        "/wasm/luthesca_wasm.js",
        &[("If-None-Match", etag.as_str())],
        None,
    )
    .unwrap_or_else(|error| panic!("conditional GET failed: {error}"));
    assert_eq!(
        conditional.status, 304,
        "If-None-Match must revalidate to 304 (ETag {etag})"
    );
    assert!(conditional.body.is_empty(), "304 must not carry a body");
    println!("wasm: If-None-Match {etag} -> 304 (0 bytes)");

    let wasm_bg = get(fixture.port, "/wasm/luthesca_wasm_bg.wasm");
    assert_eq!(
        wasm_bg.status, 200,
        "GET /wasm/luthesca_wasm_bg.wasm status"
    );
    assert!(!wasm_bg.body.is_empty(), "WASM binary must not be empty");
    assert_eq!(
        wasm_bg.header("content-type"),
        Some("application/wasm"),
        "WASM content-type"
    );
    println!(
        "wasm: GET /wasm/luthesca_wasm_bg.wasm 200 application/wasm ({} bytes)",
        wasm_bg.body.len()
    );

    // --------------------------------------------------------- auth bootstrap
    let me_anonymous = get(fixture.port, "/api/v1/auth/me");
    assert_eq!(
        me_anonymous.status, 401,
        "GET /api/v1/auth/me without a session must be 401"
    );
    assert_eq!(me_anonymous.error_code(), "unauthorized");
    assert!(
        me_anonymous
            .header("content-type")
            .is_some_and(|value| value.starts_with("application/json")),
        "auth errors must be JSON, got {:?}",
        me_anonymous.header("content-type")
    );
    println!("auth: GET /api/v1/auth/me -> 401 unauthorized (JSON)");

    let setup_status = get(fixture.port, "/api/v1/setup");
    assert_eq!(setup_status.status, 200, "GET /api/v1/setup status");
    assert_eq!(
        setup_status.json()["needs_setup"],
        true,
        "a fresh deployment must need setup"
    );
    println!("auth: GET /api/v1/setup -> 200 needs_setup=true");

    // The same-origin guard must reject a forged cross-site bootstrap.
    let forged = request(
        fixture.port,
        "POST",
        "/api/v1/setup",
        &[
            ("Content-Type", "application/json"),
            ("Origin", "http://attacker.example"),
            ("Sec-Fetch-Site", "cross-site"),
        ],
        Some(&format!(
            r#"{{"username":"admin","password":"{ADMIN_PASSWORD}"}}"#
        )),
    )
    .unwrap_or_else(|error| panic!("cross-origin setup POST failed: {error}"));
    assert_eq!(
        forged.status, 403,
        "cross-origin bootstrap must be blocked by the S6 guard"
    );
    assert_eq!(forged.error_code(), "cross_origin_blocked");
    println!("auth: POST /api/v1/setup cross-origin -> 403 cross_origin_blocked");

    // Real bootstrap with proper same-origin browser headers.
    let origin = fixture.origin();
    let setup_body = format!(
        r#"{{"username":"{ADMIN_USERNAME}","display_name":"Administrator","password":"{ADMIN_PASSWORD}"}}"#
    );
    let created = request(
        fixture.port,
        "POST",
        "/api/v1/setup",
        &same_origin(&origin, Some("application/json")),
        Some(&setup_body),
    )
    .unwrap_or_else(|error| panic!("POST /api/v1/setup failed: {error}"));
    assert_eq!(
        created.status,
        201,
        "POST /api/v1/setup must create the first admin, body: {}",
        created.text()
    );
    let created_json = created.json();
    assert_eq!(created_json["account"]["username"], ADMIN_USERNAME);
    assert_eq!(created_json["account"]["role"], "admin");
    println!("auth: POST /api/v1/setup -> 201 admin created");

    let setup_after = get(fixture.port, "/api/v1/setup");
    assert_eq!(setup_after.json()["needs_setup"], false);
    let locked = request(
        fixture.port,
        "POST",
        "/api/v1/setup",
        &same_origin(&origin, Some("application/json")),
        Some(&setup_body),
    )
    .unwrap_or_else(|error| panic!("second POST /api/v1/setup failed: {error}"));
    assert_eq!(
        locked.status,
        410,
        "a second bootstrap must be permanently locked, body: {}",
        locked.text()
    );
    assert_eq!(locked.error_code(), "setup_locked");
    println!("auth: second POST /api/v1/setup -> 410 setup_locked");

    // --------------------------------------------------------- login and /me
    let login = request(
        fixture.port,
        "POST",
        "/api/v1/auth/login",
        &same_origin(&origin, Some("application/json")),
        Some(&format!(
            r#"{{"username":"{ADMIN_USERNAME}","password":"{ADMIN_PASSWORD}"}}"#
        )),
    )
    .unwrap_or_else(|error| panic!("POST /api/v1/auth/login failed: {error}"));
    assert_eq!(
        login.status,
        200,
        "login must succeed, body: {}",
        login.text()
    );
    let login_json = login.json();
    let csrf_token = login_json["csrf_token"]
        .as_str()
        .unwrap_or_else(|| panic!("login must return a CSRF token: {}", login.text()))
        .to_owned();
    let set_cookie = login
        .header("set-cookie")
        .unwrap_or_else(|| panic!("login must set the session cookie"));
    let cookie = set_cookie
        .split(';')
        .next()
        .unwrap_or_else(|| panic!("malformed Set-Cookie: {set_cookie}"))
        .trim()
        .to_owned();
    let session_prefix = format!("{SESSION_COOKIE}=");
    assert!(
        cookie.starts_with(&session_prefix),
        "session cookie must be named {SESSION_COOKIE}, got {set_cookie}"
    );
    assert!(
        set_cookie.contains("HttpOnly"),
        "session cookie must be HttpOnly: {set_cookie}"
    );
    assert!(
        set_cookie.contains("SameSite=Lax"),
        "session cookie must be SameSite=Lax: {set_cookie}"
    );
    println!("auth: POST /api/v1/auth/login -> 200 session + CSRF token");

    let me = request(
        fixture.port,
        "GET",
        "/api/v1/auth/me",
        &[("Cookie", cookie.as_str())],
        None,
    )
    .unwrap_or_else(|error| panic!("authenticated GET /api/v1/auth/me failed: {error}"));
    assert_eq!(
        me.status,
        200,
        "GET /api/v1/auth/me with the session cookie must be 200, body: {}",
        me.text()
    );
    let me_json = me.json();
    assert_eq!(me_json["account"]["username"], ADMIN_USERNAME);
    assert_eq!(me_json["csrf_token"], csrf_token);
    println!(
        "auth: GET /api/v1/auth/me with session -> 200 {}",
        ADMIN_USERNAME
    );

    // ------------------------------------------------------ T3.6 assembled API
    let libraries = request(
        fixture.port,
        "GET",
        "/api/v1/libraries",
        &[("Cookie", cookie.as_str())],
        None,
    )
    .unwrap_or_else(|error| panic!("GET /api/v1/libraries failed: {error}"));
    assert_eq!(
        libraries.status,
        200,
        "GET /api/v1/libraries with an admin session must be 200, body: {}",
        libraries.text()
    );
    assert!(
        libraries.json()["libraries"].is_array(),
        "libraries response shape: {}",
        libraries.text()
    );
    println!("catalog: GET /api/v1/libraries with session -> 200");

    // `/admin/diagnostics` proves the T1.2 `FsyncBatcherHandle` reached the
    // T3.6 `Services` bundle: `fsync` is `null` unless main.rs wired it.
    let diagnostics = request(
        fixture.port,
        "GET",
        "/api/v1/admin/diagnostics",
        &[("Cookie", cookie.as_str())],
        None,
    )
    .unwrap_or_else(|error| panic!("GET /api/v1/admin/diagnostics failed: {error}"));
    assert_eq!(
        diagnostics.status,
        200,
        "GET /api/v1/admin/diagnostics with an admin session must be 200, body: {}",
        diagnostics.text()
    );
    let diagnostics_json = diagnostics.json();
    assert_eq!(
        diagnostics_json["fsync"]["enabled"],
        true,
        "the T1.2 FsyncBatcherHandle was not wired into Services::set_fsync: {}",
        diagnostics.text()
    );
    assert_eq!(diagnostics_json["version"], env!("CARGO_PKG_VERSION"));
    println!(
        "admin: GET /api/v1/admin/diagnostics -> 200 fsync.enabled=true write_epoch={} formats={}",
        diagnostics_json["write_epoch"],
        diagnostics_json["formats"].as_array().map_or(0, Vec::len)
    );

    // A cookie-bearing mutation without the CSRF header must be rejected.
    let mut no_csrf_headers = same_origin(&origin, None);
    no_csrf_headers.push(("Cookie", cookie.as_str()));
    let csrf_rejected = request(
        fixture.port,
        "POST",
        "/api/v1/auth/logout",
        &no_csrf_headers,
        None,
    )
    .unwrap_or_else(|error| panic!("CSRF rejection probe failed: {error}"));
    assert_eq!(
        csrf_rejected.status, 403,
        "cookie-bearing mutation without X-Luthesca-CSRF must be 403"
    );
    assert_eq!(csrf_rejected.error_code(), "csrf_rejected");

    // The matching session CSRF token passes and revokes the session.
    let mut logout_headers = same_origin(&origin, None);
    logout_headers.push(("Cookie", cookie.as_str()));
    logout_headers.push((CSRF_HEADER, csrf_token.as_str()));
    let logged_out = request(
        fixture.port,
        "POST",
        "/api/v1/auth/logout",
        &logout_headers,
        None,
    )
    .unwrap_or_else(|error| panic!("POST /api/v1/auth/logout failed: {error}"));
    assert_eq!(
        logged_out.status,
        200,
        "logout with the session CSRF token must succeed, body: {}",
        logged_out.text()
    );
    let after_logout = request(
        fixture.port,
        "GET",
        "/api/v1/auth/me",
        &[("Cookie", cookie.as_str())],
        None,
    )
    .unwrap_or_else(|error| panic!("GET /api/v1/auth/me after logout failed: {error}"));
    assert_eq!(
        after_logout.status, 401,
        "the revoked session cookie must no longer authenticate"
    );
    println!("auth: cookie mutation CSRF guard -> 403 csrf_rejected; logout -> 200; me -> 401");

    // ------------------------------------------------ graceful SIGTERM drain
    let library_wal_before = fixture.wal_size("library.db");
    let media_wal_before = fixture.wal_size("media.db");
    assert!(
        send_sigterm(server.pid()),
        "could not deliver SIGTERM to the server"
    );
    let status = server.wait_for_exit(TIMEOUT).unwrap_or_else(|| {
        panic!(
            "server did not exit within {TIMEOUT:?} after SIGTERM\n--- server log ---\n{}",
            fixture.log_contents()
        )
    });
    assert_eq!(
        status.code(),
        Some(0),
        "graceful SIGTERM shutdown must exit 0, got {status:?}\n--- server log ---\n{}",
        fixture.log_contents()
    );
    assert_eq!(
        fixture.wal_size("library.db"),
        0,
        "library.db-wal must be truncated to 0 bytes after SIGTERM"
    );
    assert_eq!(
        fixture.wal_size("media.db"),
        0,
        "media.db-wal must be truncated to 0 bytes after SIGTERM"
    );
    println!(
        "shutdown: SIGTERM -> exit 0; wal bytes library {library_wal_before} -> {}, media {media_wal_before} -> {}",
        fixture.wal_size("library.db"),
        fixture.wal_size("media.db")
    );
}
