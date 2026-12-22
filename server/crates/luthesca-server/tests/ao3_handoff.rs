//! End-to-end tests for WebView / extension / `Copy as cURL` AO3 session handoff.

mod common;

use axum::body::Body;
use axum::http::{HeaderValue, Method, Request, StatusCode, header};
use common::{TestApp, authed_json, bootstrap_admin, call, get};
use serde_json::json;

async fn enable_ao3(app: &TestApp, admin: &common::Session) {
    let response = call(
        app,
        authed_json(
            Method::PATCH,
            "/api/v1/admin/external/ao3",
            &admin.cookie,
            &admin.csrf,
            &json!({ "enabled": true }),
        ),
    )
    .await;
    assert_eq!(response.status, StatusCode::OK);
}

#[tokio::test]
async fn session_handoff_accepts_curl_persists_store_and_clears_on_logout() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    enable_ao3(&app, &admin).await;

    let curl = r#"curl --compressed 'https://archiveofourown.org/works/123?view_adult=true' \
        -H 'accept: text/html' \
        -H 'cookie: _otwarchive_session=sess-handoff; user_credentials=1; cf_clearance=cf-handoff' \
        -H 'user-agent: Mozilla/5.0 (X11; Linux x86_64) TestWebView/1.0'"#;
    let response = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/ao3/session/handoff",
            &admin.cookie,
            &admin.csrf,
            &json!({ "curl_command": curl, "username_hint": "handoff-user" }),
        ),
    )
    .await;
    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    assert!(
        response
            .header(axum::http::header::HeaderName::from_static("deprecation"))
            .is_none(),
        "canonical /api/v1 handoff route must not be marked deprecated"
    );
    let body = response.json();
    assert_eq!(body["handoff"]["accepted"], json!(true));
    assert_eq!(body["handoff"]["source"], json!("curl"));
    assert_eq!(body["session"]["state"], json!("active"));
    assert_eq!(body["session"]["ao3_username"], json!("handoff-user"));

    let stored = call(&app, get("/api/v1/ao3/session", Some(&admin.cookie))).await;
    assert_eq!(stored.status, StatusCode::OK);
    assert_eq!(
        stored.json()["session"]["ao3_username"],
        json!("handoff-user")
    );
    assert_eq!(stored.json()["session"]["state"], json!("active"));

    let service = app.services.ao3.service().await.expect("ao3 service");
    let ao3_account_id = app.services.ao3.ao3_account_id(&admin.account_id);
    let persisted = service
        .session_store()
        .load(ao3_account_id)
        .await
        .expect("load handoff store")
        .expect("stored handoff session");
    assert_eq!(
        persisted.user_agent,
        "Mozilla/5.0 (X11; Linux x86_64) TestWebView/1.0"
    );
    assert!(
        persisted
            .cookies
            .iter()
            .any(|cookie| cookie.name == "cf_clearance")
    );
    assert!(persisted.cookies.iter().any(|cookie| cookie.http_only));

    let logout = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/ao3/session/logout",
            &admin.cookie,
            &admin.csrf,
            &json!({}),
        ),
    )
    .await;
    assert_eq!(logout.status, StatusCode::OK);
    assert_eq!(logout.json()["session"]["state"], json!("logged-out"));
    assert!(
        service
            .session_store()
            .load(ao3_account_id)
            .await
            .expect("load handoff store after logout")
            .is_none(),
        "logout must remove the persisted handoff session"
    );
}

#[tokio::test]
async fn session_handoff_accepts_extension_payload_and_alias_route() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    enable_ao3(&app, &admin).await;

    let payload = json!({
        "source": "extension",
        "username_hint": "ext-user",
        "session": {
            "userAgent": "Mozilla/5.0 ExtensionCapture",
            "csrfToken": "csrf-ext",
            "isAuthenticated": true,
            "cookies": [
                {"name": "_otwarchive_session", "value": "sess-ext", "domain": ".archiveofourown.org", "path": "/", "httpOnly": true, "secure": true},
                {"name": "user_credentials", "value": "1", "domain": ".archiveofourown.org", "path": "/", "httpOnly": true, "secure": true}
            ]
        }
    });
    let response = call(
        &app,
        authed_json(
            Method::POST,
            "/api/ao3/session/handoff",
            &admin.cookie,
            &admin.csrf,
            &payload,
        ),
    )
    .await;
    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    assert_eq!(
        response.header(axum::http::header::HeaderName::from_static("deprecation")),
        Some("true"),
        "deprecated /api handoff alias must advertise its deprecation"
    );
    assert_eq!(
        response.header(axum::http::header::LINK),
        Some("</api/v1/ao3/session/handoff>; rel=\"successor-version\""),
        "deprecated /api handoff alias must link to the canonical /api/v1 route"
    );
    assert_eq!(response.json()["handoff"]["source"], json!("extension"));
    assert_eq!(
        response.json()["session"]["ao3_username"],
        json!("ext-user")
    );

    let service = app.services.ao3.service().await.expect("ao3 service");
    let ao3_account_id = app.services.ao3.ao3_account_id(&admin.account_id);
    let persisted = service
        .session_store()
        .load(ao3_account_id)
        .await
        .expect("load handoff store")
        .expect("stored handoff session");
    assert_eq!(persisted.user_agent, "Mozilla/5.0 ExtensionCapture");
    assert_eq!(persisted.csrf_token.as_deref(), Some("csrf-ext"));
}

#[tokio::test]
async fn session_handoff_requires_auth_csrf_and_valid_ao3_payload() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    enable_ao3(&app, &admin).await;

    let unauthenticated = call(
        &app,
        common::browser_json(
            Method::POST,
            "/api/v1/ao3/session/handoff",
            &json!({"curl_command": "curl https://archiveofourown.org/ -H 'cookie: _otwarchive_session=x; user_credentials=1'"}),
        ),
    )
    .await;
    assert_eq!(unauthenticated.status, StatusCode::UNAUTHORIZED);

    let missing_csrf_request = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/ao3/session/handoff")
        .header(header::HOST, common::HOST)
        .header(header::ORIGIN, common::ORIGIN)
        .header("sec-fetch-site", "same-origin")
        .header(header::CONTENT_TYPE, "application/json")
        .header(
            header::COOKIE,
            HeaderValue::from_str(&admin.cookie).expect("cookie header"),
        )
        .body(Body::from(
            json!({"curl_command": "curl https://archiveofourown.org/ -H 'cookie: _otwarchive_session=x; user_credentials=1'"})
                .to_string(),
        ))
        .expect("request");
    let missing_csrf = call(&app, missing_csrf_request).await;
    assert_eq!(missing_csrf.status, StatusCode::FORBIDDEN);
    assert_eq!(missing_csrf.error_code(), "csrf_rejected");

    let bad_host = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/ao3/session/handoff",
            &admin.cookie,
            &admin.csrf,
            &json!({"curl_command": "curl https://evil.example/ -H 'cookie: _otwarchive_session=x; user_credentials=1'"}),
        ),
    )
    .await;
    assert_eq!(bad_host.status, StatusCode::BAD_REQUEST);
    assert_eq!(bad_host.error_code(), "invalid_request");

    let incomplete = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/ao3/session/handoff",
            &admin.cookie,
            &admin.csrf,
            &json!({"cookies": "Cookie: _otwarchive_session=only-session"}),
        ),
    )
    .await;
    assert_eq!(incomplete.status, StatusCode::BAD_REQUEST);
    let message = incomplete.json()["error"]["message"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(message.contains("_otwarchive_session"));
}
