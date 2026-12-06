//! Shared helpers for the LIBUI admin-library integration suites.
//!
//! Split out of `tests/admin_libraries.rs` so each test binary stays under the
//! 800-LOC modularity budget while sharing the same request/response fixtures.
//! Every `tests/` directory is test code, so the zero-`unwrap` gate does not
//! apply here (the helpers still use `expect` for readable failures).

#![allow(
    dead_code,
    reason = "shared integration-test support module: not every test binary uses every helper"
)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{HeaderName, HeaderValue, Method, Request, StatusCode, header};
use serde_json::{Value, json};

use crate::common::*;

/// Admin library collection endpoint.
pub const LIBRARIES_PATH: &str = "/api/v1/admin/libraries";
/// Non-admin catalog library endpoint.
pub const CATALOG_LIBRARIES_PATH: &str = "/api/v1/libraries";

pub fn path_string(path: &Path) -> String {
    path.display().to_string()
}

pub fn root_dir(app: &TestApp, name: &str) -> PathBuf {
    let root = app.path().join(name);
    std::fs::create_dir_all(&root).expect("library root directory");
    root
}

pub fn library_body(name: &str, media_type: &str, paths: &[&Path]) -> Value {
    json!({
        "name": name,
        "media_type": media_type,
        "paths": paths.iter().map(|path| path_string(path)).collect::<Vec<_>>(),
    })
}

pub async fn post_library(app: &TestApp, session: &Session, body: &Value) -> TestResponse {
    call(
        app,
        authed_json(
            Method::POST,
            LIBRARIES_PATH,
            &session.cookie,
            &session.csrf,
            body,
        ),
    )
    .await
}

/// Authenticated JSON write with an exact raw body (malformed-JSON cases).
pub fn authed_raw(
    method: Method,
    path: &str,
    cookie: &str,
    csrf: &str,
    body: &str,
) -> Request<Body> {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, HOST)
        .header(header::ORIGIN, ORIGIN)
        .header("sec-fetch-site", "same-origin")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_owned()))
        .expect("request");
    request.headers_mut().insert(
        header::COOKIE,
        HeaderValue::from_str(cookie).expect("cookie"),
    );
    request.headers_mut().insert(
        HeaderName::from_static("x-luthesca-csrf"),
        HeaderValue::from_str(csrf).expect("csrf"),
    );
    request
}

pub async fn patch_library(
    app: &TestApp,
    session: &Session,
    library_id: &str,
    body: &Value,
) -> TestResponse {
    call(
        app,
        authed_json(
            Method::PATCH,
            &format!("{LIBRARIES_PATH}/{library_id}"),
            &session.cookie,
            &session.csrf,
            body,
        ),
    )
    .await
}

pub async fn delete_library(app: &TestApp, session: &Session, library_id: &str) -> TestResponse {
    call(
        app,
        authed_empty(
            Method::DELETE,
            &format!("{LIBRARIES_PATH}/{library_id}"),
            &session.cookie,
            &session.csrf,
        ),
    )
    .await
}

pub async fn list_admin_libraries(app: &TestApp, session: &Session) -> Value {
    let response = call(app, get(LIBRARIES_PATH, Some(&session.cookie))).await;
    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    response.json()
}

pub fn find_library<'a>(body: &'a Value, library_id: &str) -> &'a Value {
    body["libraries"]
        .as_array()
        .expect("library list")
        .iter()
        .find(|library| library["id"] == library_id)
        .unwrap_or_else(|| panic!("library {library_id} missing from {body}"))
}

pub fn assert_error(response: &TestResponse, status: StatusCode, code: &str) {
    assert_eq!(
        response.status,
        status,
        "expected {status} {code}, body: {}",
        String::from_utf8_lossy(&response.body)
    );
    assert_eq!(
        response.error_code(),
        code,
        "body: {}",
        String::from_utf8_lossy(&response.body)
    );
}

pub async fn scalar_i64(app: &TestApp, sql: &'static str, binds: &[&str]) -> i64 {
    let mut query = sqlx::query_scalar::<_, i64>(sql);
    for bind in binds {
        query = query.bind(*bind);
    }
    query
        .fetch_one(&app.state.databases.library_read)
        .await
        .expect("scalar query")
}

pub async fn scalar_string(app: &TestApp, sql: &'static str, binds: &[&str]) -> String {
    let mut query = sqlx::query_scalar::<_, String>(sql);
    for bind in binds {
        query = query.bind(*bind);
    }
    query
        .fetch_one(&app.state.databases.library_read)
        .await
        .expect("scalar string query")
}

/// `GET /api/v1/libraries` ids for the admin (catalog view, no paths).
pub async fn catalog_library_ids(app: &TestApp, session: &Session) -> Vec<String> {
    let response = call(app, get(CATALOG_LIBRARIES_PATH, Some(&session.cookie))).await;
    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    response.json()["libraries"]
        .as_array()
        .expect("catalog libraries")
        .iter()
        .map(|library| {
            library["id"]
                .as_str()
                .expect("catalog library id")
                .to_owned()
        })
        .collect()
}

pub async fn wait_for_scan(app: &TestApp, cookie: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        let diagnostics = call(app, get("/api/v1/admin/diagnostics", Some(cookie))).await;
        assert_eq!(diagnostics.status, StatusCode::OK);
        let body = diagnostics.json();
        let running = body["scan"]["running"].as_bool().unwrap_or(true);
        let finished = body["scan"]["last"]["finished_at"].as_i64().unwrap_or(0) > 0;
        if !running && finished {
            return body["scan"]["last"].clone();
        }
        assert!(Instant::now() < deadline, "scan did not finish in time");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}
