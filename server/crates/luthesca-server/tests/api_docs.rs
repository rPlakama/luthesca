//! Integration tests for `GET /api/v1/api-docs`.

mod common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use common::*;
use serde_json::json;

#[tokio::test]
async fn api_docs_serves_rendered_markdown_for_sessions_and_api_keys() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;

    // Unauthenticated requests are rejected.
    let unauth = call(&app, get("/api/v1/api-docs", None)).await;
    assert_eq!(unauth.status, StatusCode::UNAUTHORIZED);

    // Authenticated browser session gets rendered docs, TOC, raw markdown, live policy and scopes.
    let session_res = call(&app, get("/api/v1/api-docs", Some(&admin.cookie))).await;
    assert_eq!(session_res.status, StatusCode::OK);
    let body = session_res.json();
    assert_eq!(body["title"], "API access and capabilities");
    assert!(
        body["html"]
            .as_str()
            .unwrap_or("")
            .contains("id=\"endpoint-reference\"")
    );
    assert!(
        body["markdown"]
            .as_str()
            .unwrap_or("")
            .contains("/api/v1/client/me")
    );
    assert!(body["toc"].as_array().is_some_and(|toc| !toc.is_empty()));
    assert!(body["policy"]["enabled"].is_boolean());
    assert!(
        body["scopes"]
            .as_array()
            .is_some_and(|scopes| !scopes.is_empty())
    );

    // Any valid API key (even with a single unrelated scope) can also read `/api/v1/api-docs`.
    let created = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/api-keys",
            &admin.cookie,
            &admin.csrf,
            &json!({ "name": "Docs reader", "scopes": ["likes:read"] }),
        ),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED);
    let token = created.json()["token"].as_str().expect("token").to_owned();

    let bearer_req = Request::builder()
        .method(Method::GET)
        .uri("/api/v1/api-docs")
        .header(header::HOST, HOST)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .expect("bearer request");
    let key_res = call(&app, bearer_req).await;
    assert_eq!(key_res.status, StatusCode::OK);
    assert_eq!(key_res.json()["title"], "API access and capabilities");
}
