//! AO3 write gating and admin external-config validation tests.

use super::*;

#[tokio::test]
async fn ao3_author_writes_rejected_when_writes_disabled() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;

    let enable = call(
        &app,
        authed_json(
            Method::PATCH,
            "/api/v1/admin/external/ao3",
            &admin.cookie,
            &admin.csrf,
            &json!({ "enabled": true, "allow_writes": false }),
        ),
    )
    .await;
    assert_eq!(enable.status, StatusCode::OK);

    let post_work = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/ao3/works",
            &admin.cookie,
            &admin.csrf,
            &json!({ "title": "Draft", "mode": "draft" }),
        ),
    )
    .await;
    assert_eq!(post_work.status, StatusCode::FORBIDDEN);
    assert_eq!(post_work.error_code(), "ao3_writes_disabled");

    let del_work = call(
        &app,
        authed_json(
            Method::DELETE,
            "/api/v1/ao3/works/123",
            &admin.cookie,
            &admin.csrf,
            &json!({}),
        ),
    )
    .await;
    assert_eq!(del_work.status, StatusCode::FORBIDDEN);
    assert_eq!(del_work.error_code(), "ao3_writes_disabled");
}

#[tokio::test]
async fn ao3_admin_flaresolverr_loopback_guard_and_diagnostics() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;

    let rejected = call(
        &app,
        authed_json(
            Method::PATCH,
            "/api/v1/admin/external/ao3",
            &admin.cookie,
            &admin.csrf,
            &json!({
                "enabled": true,
                "flaresolverr_mode": "auto",
                "flaresolverr_url": "http://10.0.0.5:8191",
                "flaresolverr_allow_remote": false
            }),
        ),
    )
    .await;
    assert_eq!(rejected.status, StatusCode::BAD_REQUEST);

    let loopback_ok = call(
        &app,
        authed_json(
            Method::PATCH,
            "/api/v1/admin/external/ao3",
            &admin.cookie,
            &admin.csrf,
            &json!({
                "enabled": true,
                "flaresolverr_mode": "auto",
                "flaresolverr_url": "http://127.0.0.1:8191/",
                "flaresolverr_allow_remote": false
            }),
        ),
    )
    .await;
    assert_eq!(loopback_ok.status, StatusCode::OK);
    let body = loopback_ok.json();
    assert_eq!(body["config"]["flaresolverr_mode"], json!("auto"));
    assert_eq!(
        body["config"]["flaresolverr_url"],
        json!("http://127.0.0.1:8191")
    );
    assert_eq!(body["diagnostics"]["solver"]["mode"], json!("auto"));
}

#[tokio::test]
async fn ao3_admin_base_url_normalizes_to_origin_and_rejects_invalid() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;

    let stripped = call(
        &app,
        authed_json(
            Method::PATCH,
            "/api/v1/admin/external/ao3",
            &admin.cookie,
            &admin.csrf,
            &json!({
                "enabled": true,
                "base_url": "https://archiveofourown.org/users/login?foo=1"
            }),
        ),
    )
    .await;
    assert_eq!(stripped.status, StatusCode::OK);
    assert_eq!(
        stripped.json()["config"]["base_url"],
        json!("https://archiveofourown.org")
    );

    let mirror = call(
        &app,
        authed_json(
            Method::PATCH,
            "/api/v1/admin/external/ao3",
            &admin.cookie,
            &admin.csrf,
            &json!({
                "base_url": "HTTPS://ArchiveOfOurOwn.GAY:443/works/123"
            }),
        ),
    )
    .await;
    assert_eq!(mirror.status, StatusCode::OK);
    assert_eq!(
        mirror.json()["config"]["base_url"],
        json!("https://archiveofourown.gay")
    );

    for bad in [
        "archiveofourown.org",
        "ftp://archiveofourown.org",
        "https://user:pass@archiveofourown.org",
    ] {
        let rejected = call(
            &app,
            authed_json(
                Method::PATCH,
                "/api/v1/admin/external/ao3",
                &admin.cookie,
                &admin.csrf,
                &json!({ "base_url": bad }),
            ),
        )
        .await;
        assert_eq!(
            rejected.status,
            StatusCode::BAD_REQUEST,
            "expected bad_request for base_url={bad}"
        );
    }
}
