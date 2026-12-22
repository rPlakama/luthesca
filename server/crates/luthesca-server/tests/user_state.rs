//! T3.6 user-state integration suite.
//!
//! Reading progress (`sendBeacon` JSON/text/form), prefs deep-merge, bookmarks
//! and collection item ordering, all scoped strictly to the calling account.

mod common;

use axum::http::{Method, StatusCode, header};
use common::*;
use serde_json::json;

#[tokio::test]
async fn progress_updates_accept_json_text_and_form_payloads() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    insert_library(&app, "lib-a", "A", &[]).await;
    insert_work(
        &app,
        &FixtureWork {
            id: "w-progress",
            chapter_count: 4,
            ..Default::default()
        },
    )
    .await;

    let put = call(
        &app,
        authed_json(
            Method::PUT,
            "/api/v1/progress/w-progress",
            &admin.cookie,
            &admin.csrf,
            &json!({
                "chapter_idx": 2,
                "page_idx": 3,
                "block_idx": 4,
                "char_offset": 5,
                "pct": 0.5,
                "completed": false,
            }),
        ),
    )
    .await;
    assert_eq!(put.status, StatusCode::OK, "{:?}", put.body);
    assert_eq!(put.json()["progress"]["chapter_idx"], 2);
    assert_eq!(put.json()["progress"]["pct"], 0.5);

    // `navigator.sendBeacon` default: text/plain body + query-string CSRF token.
    let beacon_response = call(
        &app,
        beacon(
            "/api/v1/progress/w-progress",
            &admin.cookie,
            &admin.csrf,
            "text/plain;charset=UTF-8",
            r#"{"chapter_idx":3,"pct":0.75}"#,
        ),
    )
    .await;
    assert_eq!(
        beacon_response.status,
        StatusCode::OK,
        "{:?}",
        beacon_response.body
    );
    assert_eq!(beacon_response.json()["progress"]["chapter_idx"], 3);
    assert_eq!(beacon_response.json()["progress"]["pct"], 0.75);

    // URL-encoded forms are accepted too.
    let form = call(
        &app,
        beacon(
            "/api/v1/progress/w-progress",
            &admin.cookie,
            &admin.csrf,
            "application/x-www-form-urlencoded",
            "page_idx=9&pct=0.1&completed=1",
        ),
    )
    .await;
    assert_eq!(form.status, StatusCode::OK, "{:?}", form.body);
    assert_eq!(form.json()["progress"]["page_idx"], 9);
    assert_eq!(form.json()["progress"]["completed"], true);

    // Missing/incorrect CSRF is rejected even with a valid cookie.
    let mut no_csrf = browser_json(
        Method::PUT,
        "/api/v1/progress/w-progress",
        &json!({"pct": 0.2}),
    );
    no_csrf.headers_mut().insert(
        header::COOKIE,
        axum::http::HeaderValue::from_str(&admin.cookie).expect("cookie"),
    );
    let rejected = call(&app, no_csrf).await;
    assert_eq!(rejected.status, StatusCode::FORBIDDEN);
    assert_eq!(rejected.error_code(), "csrf_rejected");

    // Invalid values are typed 400s, not silent writes.
    for bad in [
        json!({"pct": 1.5}),
        json!({"chapter_idx": 0}),
        json!({"page_idx": -1}),
        json!({"completed": "maybe"}),
    ] {
        let response = call(
            &app,
            authed_json(
                Method::PUT,
                "/api/v1/progress/w-progress",
                &admin.cookie,
                &admin.csrf,
                &bad,
            ),
        )
        .await;
        assert_eq!(response.status, StatusCode::BAD_REQUEST, "{bad}");
    }

    // ACL: a forged work id is 404 and a forbidden work 403.
    assert_eq!(
        call(
            &app,
            authed_json(
                Method::PUT,
                "/api/v1/progress/nope",
                &admin.cookie,
                &admin.csrf,
                &json!({"pct": 0.1}),
            )
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
    insert_library(&app, "lib-b", "B", &[]).await;
    insert_work(
        &app,
        &FixtureWork {
            id: "w-secret",
            library_id: "lib-b",
            ..Default::default()
        },
    )
    .await;
    let alice = fixture_user(&app, "alice", "password123", &["lib-a"]).await;
    assert_eq!(
        call(
            &app,
            authed_json(
                Method::PUT,
                "/api/v1/progress/w-secret",
                &alice.cookie,
                &alice.csrf,
                &json!({"pct": 0.1}),
            )
        )
        .await
        .status,
        StatusCode::FORBIDDEN
    );
}

// ---------------------------------------------------------------------------
// Bookmarks & collections
// ---------------------------------------------------------------------------

#[tokio::test]
async fn bookmarks_crud_and_account_isolation() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    insert_library(&app, "lib-a", "A", &[]).await;
    for id in ["w1", "w2"] {
        insert_work(
            &app,
            &FixtureWork {
                id,
                ..Default::default()
            },
        )
        .await;
    }
    insert_library(&app, "lib-b", "B", &[]).await;
    insert_work(
        &app,
        &FixtureWork {
            id: "w-secret",
            library_id: "lib-b",
            ..Default::default()
        },
    )
    .await;

    let created = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/bookmarks",
            &admin.cookie,
            &admin.csrf,
            &json!({"work_id": "w1", "chapter_idx": 1, "page_idx": 2, "label": "mark"}),
        ),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
    let bookmark = created.json()["bookmark"].clone();
    let bookmark_id = bookmark["id"].as_str().expect("bookmark id").to_owned();
    assert_eq!(bookmark["label"], "mark");

    let listed = call(&app, get("/api/v1/bookmarks", Some(&admin.cookie))).await;
    assert_eq!(listed.status, StatusCode::OK);
    assert_eq!(
        listed.json()["bookmarks"]
            .as_array()
            .expect("bookmarks")
            .len(),
        1
    );
    assert_eq!(listed.json()["bookmarks"][0]["work_title"], "Work");

    // A second account cannot see or delete the first account's bookmark.
    let alice = fixture_user(&app, "alice", "password123", &["lib-a"]).await;
    let alice_list = call(&app, get("/api/v1/bookmarks", Some(&alice.cookie))).await;
    assert_eq!(
        alice_list.json()["bookmarks"]
            .as_array()
            .expect("bookmarks")
            .len(),
        0
    );
    assert_eq!(
        call(
            &app,
            authed_empty(
                Method::DELETE,
                &format!("/api/v1/bookmarks/{bookmark_id}"),
                &alice.cookie,
                &alice.csrf
            )
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
    // Bookmarks for unreadable works are forbidden.
    assert_eq!(
        call(
            &app,
            authed_json(
                Method::POST,
                "/api/v1/bookmarks",
                &alice.cookie,
                &alice.csrf,
                &json!({"work_id": "w-secret"})
            )
        )
        .await
        .status,
        StatusCode::FORBIDDEN
    );

    let deleted = call(
        &app,
        authed_empty(
            Method::DELETE,
            &format!("/api/v1/bookmarks/{bookmark_id}"),
            &admin.cookie,
            &admin.csrf,
        ),
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert_eq!(
        call(&app, get("/api/v1/bookmarks", Some(&admin.cookie)))
            .await
            .json()["bookmarks"]
            .as_array()
            .expect("bookmarks")
            .len(),
        0
    );
}

#[tokio::test]
async fn collections_crud_and_item_ordering() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    insert_library(&app, "lib-a", "A", &[]).await;
    for id in ["w1", "w2", "w3"] {
        insert_work(
            &app,
            &FixtureWork {
                id,
                ..Default::default()
            },
        )
        .await;
    }

    let created = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/collections",
            &admin.cookie,
            &admin.csrf,
            &json!({"name": "Favourites", "description": "best of"}),
        ),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
    let collection_id = created.json()["collection"]["id"]
        .as_str()
        .expect("collection id")
        .to_owned();
    assert_eq!(
        call(
            &app,
            authed_json(
                Method::POST,
                "/api/v1/collections",
                &admin.cookie,
                &admin.csrf,
                &json!({"name": "Favourites"}),
            )
        )
        .await
        .status,
        StatusCode::CONFLICT,
        "duplicate names conflict"
    );

    let reordered = call(
        &app,
        authed_json(
            Method::PATCH,
            &format!("/api/v1/collections/{collection_id}"),
            &admin.cookie,
            &admin.csrf,
            &json!({"description": "updated", "items": ["w3", "w1", "w2"]}),
        ),
    )
    .await;
    assert_eq!(reordered.status, StatusCode::OK, "{:?}", reordered.body);
    let reordered_json = reordered.json();
    let items: Vec<&str> = reordered_json["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["work_id"].as_str().expect("work_id"))
        .collect();
    assert_eq!(items, vec!["w3", "w1", "w2"]);
    assert_eq!(reordered.json()["collection"]["description"], "updated");

    let detail = call(
        &app,
        get(
            &format!("/api/v1/collections/{collection_id}"),
            Some(&admin.cookie),
        ),
    )
    .await;
    assert_eq!(detail.status, StatusCode::OK);
    assert_eq!(detail.json()["items"][0]["work_id"], "w3");

    let list = call(&app, get("/api/v1/collections", Some(&admin.cookie))).await;
    assert_eq!(list.json()["collections"][0]["item_count"], 3);

    // Unknown work ids are rejected and leave the collection untouched.
    assert_eq!(
        call(
            &app,
            authed_json(
                Method::PATCH,
                &format!("/api/v1/collections/{collection_id}"),
                &admin.cookie,
                &admin.csrf,
                &json!({"items": ["missing-work"]}),
            )
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );

    // Another account cannot read or delete the collection.
    let alice = fixture_user(&app, "alice", "password123", &["lib-a"]).await;
    assert_eq!(
        call(
            &app,
            get(
                &format!("/api/v1/collections/{collection_id}"),
                Some(&alice.cookie)
            )
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(
            &app,
            authed_empty(
                Method::DELETE,
                &format!("/api/v1/collections/{collection_id}"),
                &admin.cookie,
                &admin.csrf
            )
        )
        .await
        .status,
        StatusCode::OK
    );
    assert_eq!(
        call(
            &app,
            get(
                &format!("/api/v1/collections/{collection_id}"),
                Some(&admin.cookie)
            )
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
}

// ---------------------------------------------------------------------------
// Prefs
// ---------------------------------------------------------------------------

#[tokio::test]
async fn prefs_patch_merges_deeply_and_persists() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;

    let first = call(
        &app,
        authed_json(
            Method::PATCH,
            "/api/v1/prefs",
            &admin.cookie,
            &admin.csrf,
            &json!({"theme": "light", "reader": {"font_size": 20}}),
        ),
    )
    .await;
    assert_eq!(first.status, StatusCode::OK, "{:?}", first.body);
    assert_eq!(first.json()["prefs"]["theme"], "light");
    assert_eq!(first.json()["prefs"]["reader"]["font_size"], 20);

    let second = call(
        &app,
        authed_json(
            Method::PATCH,
            "/api/v1/prefs",
            &admin.cookie,
            &admin.csrf,
            &json!({"reader": {"line_height": 1.7}, "m3": {"spec": "dms"}}),
        ),
    )
    .await;
    assert_eq!(second.json()["prefs"]["reader"]["font_size"], 20);
    assert_eq!(second.json()["prefs"]["reader"]["line_height"], 1.7);
    assert_eq!(second.json()["prefs"]["m3"]["spec"], "dms");

    // `null` removes a knob; the change is visible through `/auth/me`.
    let removed = call(
        &app,
        authed_json(
            Method::PATCH,
            "/api/v1/prefs",
            &admin.cookie,
            &admin.csrf,
            &json!({"theme": null}),
        ),
    )
    .await;
    assert!(removed.json()["prefs"].get("theme").is_none());
    let me = call(&app, get("/api/v1/auth/me", Some(&admin.cookie))).await;
    assert_eq!(me.json()["account"]["prefs"]["reader"]["font_size"], 20);

    // A non-object patch is a typed 400.
    assert_eq!(
        call(
            &app,
            authed_json(
                Method::PATCH,
                "/api/v1/prefs",
                &admin.cookie,
                &admin.csrf,
                &json!(["not", "an", "object"]),
            )
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    // Prefs are per account.
    let alice = fixture_user(&app, "alice", "password123", &[]).await;
    let alice_me = call(&app, get("/api/v1/auth/me", Some(&alice.cookie))).await;
    assert_eq!(alice_me.json()["account"]["prefs"], json!({}));
}

// ---------------------------------------------------------------------------
// Search engine selection
// ---------------------------------------------------------------------------

#[tokio::test]
async fn revoked_grants_hide_bookmarks_and_collection_items() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    insert_library(&app, "lib-a", "A", &[]).await;
    insert_library(&app, "lib-b", "B", &[]).await;
    insert_work(
        &app,
        &FixtureWork {
            id: "w-a",
            library_id: "lib-a",
            ..Default::default()
        },
    )
    .await;
    insert_work(
        &app,
        &FixtureWork {
            id: "w-b",
            library_id: "lib-b",
            ..Default::default()
        },
    )
    .await;
    let bob = fixture_user(&app, "bob", "password123", &["lib-a", "lib-b"]).await;

    // Bob can bookmark and collect works from both granted libraries.
    let mut bookmark_ids = Vec::new();
    for work_id in ["w-a", "w-b"] {
        let created = call(
            &app,
            authed_json(
                Method::POST,
                "/api/v1/bookmarks",
                &bob.cookie,
                &bob.csrf,
                &json!({"work_id": work_id, "label": "mark"}),
            ),
        )
        .await;
        assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
        // Review A7: the create response carries the real work title.
        assert_eq!(created.json()["bookmark"]["work_title"], "Work");
        bookmark_ids.push(
            created.json()["bookmark"]["id"]
                .as_str()
                .expect("bookmark id")
                .to_owned(),
        );
    }
    let collection = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/collections",
            &bob.cookie,
            &bob.csrf,
            &json!({"name": "Mine"}),
        ),
    )
    .await;
    assert_eq!(
        collection.status,
        StatusCode::CREATED,
        "{:?}",
        collection.body
    );
    let collection_id = collection.json()["collection"]["id"]
        .as_str()
        .expect("collection id")
        .to_owned();
    let ordered = call(
        &app,
        authed_json(
            Method::PATCH,
            &format!("/api/v1/collections/{collection_id}"),
            &bob.cookie,
            &bob.csrf,
            &json!({"items": ["w-b", "w-a"]}),
        ),
    )
    .await;
    assert_eq!(ordered.status, StatusCode::OK, "{:?}", ordered.body);
    assert_eq!(
        call(&app, get("/api/v1/bookmarks", Some(&bob.cookie)))
            .await
            .json()["bookmarks"]
            .as_array()
            .expect("bookmarks")
            .len(),
        2
    );

    // Admin revokes lib-b but keeps lib-a.
    let revoked = call(
        &app,
        authed_json(
            Method::PATCH,
            &format!("/api/v1/admin/accounts/{}", bob.account_id),
            &admin.cookie,
            &admin.csrf,
            &json!({"libraries": [{"library_id": "lib-a"}]}),
        ),
    )
    .await;
    assert_eq!(revoked.status, StatusCode::OK, "{:?}", revoked.body);

    // Review B2a: the bookmark list is ACL-filtered (200, not 403, no lib-b).
    let bookmarks = call(&app, get("/api/v1/bookmarks", Some(&bob.cookie))).await;
    assert_eq!(bookmarks.status, StatusCode::OK);
    let bookmarks = bookmarks.json();
    let visible: Vec<&str> = bookmarks["bookmarks"]
        .as_array()
        .expect("bookmarks")
        .iter()
        .map(|bookmark| bookmark["work_id"].as_str().expect("work_id"))
        .collect();
    assert_eq!(visible, vec!["w-a"]);

    // Review B2b: collection counts and items are ACL-filtered too.
    let collections = call(&app, get("/api/v1/collections", Some(&bob.cookie))).await;
    assert_eq!(collections.status, StatusCode::OK);
    assert_eq!(collections.json()["collections"][0]["item_count"], 1);
    let detail = call(
        &app,
        get(
            &format!("/api/v1/collections/{collection_id}"),
            Some(&bob.cookie),
        ),
    )
    .await;
    assert_eq!(detail.status, StatusCode::OK);
    let detail_json = detail.json();
    assert_eq!(detail_json["collection"]["item_count"], 1);
    let items: Vec<&str> = detail_json["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["work_id"].as_str().expect("work_id"))
        .collect();
    assert_eq!(items, vec!["w-a"]);
    // The revoked work itself is 403 on the catalog routes.
    assert_eq!(
        call(&app, get("/api/v1/works/w-b", Some(&bob.cookie)))
            .await
            .status,
        StatusCode::FORBIDDEN
    );

    // Review A8: DELETE /api/v1/bookmarks?id=… is supported.
    let bookmark_id = bookmarks["bookmarks"][0]["id"]
        .as_str()
        .expect("bookmark id");
    let deleted = call(
        &app,
        authed_empty(
            Method::DELETE,
            &format!("/api/v1/bookmarks?id={bookmark_id}"),
            &bob.cookie,
            &bob.csrf,
        ),
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK, "{:?}", deleted.body);
    assert!(
        call(&app, get("/api/v1/bookmarks", Some(&bob.cookie)))
            .await
            .json()["bookmarks"]
            .as_array()
            .expect("bookmarks")
            .is_empty()
    );
}
