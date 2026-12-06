//! Minimal blocking HTTP/1.1 client for the real-binary E2E suite.
//!
//! Mirrors the client used by `tests/integration_smoke.rs`: plain `std`
//! sockets, `Connection: close` on every request so no keep-alive stream can
//! delay the graceful drain, plus just enough response parsing for the JSON,
//! ETag and binary bodies this suite asserts on. No third-party HTTP client.

#![allow(dead_code, reason = "shared E2E harness helpers")]

use std::io::{Error, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use serde_json::Value;

/// One parsed HTTP/1.1 response.
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(header, _)| header.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|error| panic!("response is not JSON ({error}): {}", self.text()))
    }

    pub fn error_code(&self) -> String {
        self.json()["error"]["code"]
            .as_str()
            .unwrap_or_else(|| panic!("typed error code missing: {}", self.text()))
            .to_owned()
    }
}

/// Sends one HTTP/1.1 request on a fresh `Connection: close` socket.
pub fn request(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> std::io::Result<HttpResponse> {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(5))?;
    stream.set_read_timeout(Some(Duration::from_secs(60)))?;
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

/// Decodes a chunked response body (SSE/proxy variants may stream).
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
pub fn get(port: u16, path: &str, headers: &[(&str, &str)]) -> HttpResponse {
    request(port, "GET", path, headers, None)
        .unwrap_or_else(|error| panic!("GET {path} failed: {error}"))
}

/// A same-origin browser request: `Origin` + `Sec-Fetch-Site` pass the guard.
pub fn same_origin<'a>(origin: &'a str, content_type: Option<&'a str>) -> Vec<(&'a str, &'a str)> {
    let mut headers = vec![("Origin", origin), ("Sec-Fetch-Site", "same-origin")];
    if let Some(content_type) = content_type {
        headers.push(("Content-Type", content_type));
    }
    headers
}

/// Parses the `key=value` pair (without attributes) out of a `Set-Cookie`.
pub fn session_cookie(set_cookie: &str, name: &str) -> String {
    let prefix = format!("{name}=");
    let cookie = set_cookie
        .split(';')
        .next()
        .unwrap_or_else(|| panic!("malformed Set-Cookie: {set_cookie}"))
        .trim();
    assert!(
        cookie.starts_with(&prefix),
        "expected a {name} cookie, got: {set_cookie}"
    );
    cookie.to_owned()
}
