//! Multi-account AO3 isolation (prefs, progress, history, audit, collections).

use super::*;

#[tokio::test]
async fn ao3_multi_account_isolation_history_and_collections() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    let alice = fixture_user(&app, "alice", "correct horse battery staple", &[]).await;
    let bob = fixture_user(&app, "bob", "correct horse battery staple", &[]).await;

    // Enable AO3
    let enable = call(
        &app,
        authed_json(
            Method::PATCH,
            "/api/v1/admin/external/ao3",
            &admin.cookie,
            &admin.csrf,
            &json!({ "enabled": true }),
        ),
    )
    .await;
    assert_eq!(enable.status, StatusCode::OK);

    // Seed a cached AO3 work directly into ao3.db so progress/history/collections join it
    let svc = app.services.ao3.service().await.expect("ao3 service");
    let pool = svc.db().pool();
    sqlx::query(
        "INSERT INTO ao3_works \
         (work_id, title, authors_json, fandoms_json, rating, language, word_count, \
          chapter_count, restricted, summary_html, fetched_at) \
         VALUES ('99901', 'Midnight Tea', '[\"AuthorA\"]', '[\"Original Work\"]', \
                 'General Audiences', 'English', 4200, 3, 0, '<p>Tea</p>', 1700000000)",
    )
    .execute(pool)
    .await
    .expect("seed ao3_works");

    // Seed an audit entry for Alice
    let alice_aid = app.services.ao3.ao3_account_id(&alice.account_id);
    sqlx::query(
        "INSERT INTO ao3_audit_log (account_id, action, target_id, status, detail, created_at) \
         VALUES (?, 'kudos', '99901', 'ok', '', 1700000001)",
    )
    .bind(alice_aid)
    .execute(pool)
    .await
    .expect("seed ao3_audit_log");

    // Alice saves translation prefs
    let patch_prefs = call(
        &app,
        authed_json(
            Method::PATCH,
            "/api/v1/ao3/translation/prefs",
            &alice.cookie,
            &alice.csrf,
            &json!({
                "target_lang": "ja",
                "use_admin_default": false,
                "engine": "openai_compat",
                "endpoint": "https://api.openai.com/v1",
                "model": "gpt-4o-mini",
                "api_key": "sk-test-secret-key",
                "translate_notes": true
            }),
        ),
    )
    .await;
    assert_eq!(patch_prefs.status, StatusCode::OK);
    assert_eq!(patch_prefs.json()["prefs"]["target_lang"], json!("ja"));
    assert_eq!(patch_prefs.json()["prefs"]["has_api_key"], json!(true));

    // Bob does NOT see Alice's translation prefs or API key
    let bob_prefs = call(
        &app,
        get("/api/v1/ao3/translation/prefs", Some(&bob.cookie)),
    )
    .await;
    assert_eq!(bob_prefs.status, StatusCode::OK);
    assert_ne!(bob_prefs.json()["prefs"]["target_lang"], json!("ja"));
    assert_eq!(bob_prefs.json()["prefs"]["has_api_key"], json!(false));

    // Alice saves AO3 reading progress
    let save_prog = call(
        &app,
        authed_json(
            Method::PUT,
            "/api/v1/ao3/works/99901/progress",
            &alice.cookie,
            &alice.csrf,
            &json!({ "chapter_idx": 2, "block_idx": 5, "char_offset": 12, "pct": 45.0 }),
        ),
    )
    .await;
    assert_eq!(save_prog.status, StatusCode::OK);

    // Alice sees it in /api/v1/ao3/continue and /api/v1/history; Bob sees neither
    let alice_cont = call(&app, get("/api/v1/ao3/continue", Some(&alice.cookie))).await;
    assert_eq!(alice_cont.status, StatusCode::OK);
    assert_eq!(
        alice_cont.json()["items"].as_array().expect("items").len(),
        1
    );

    let bob_cont = call(&app, get("/api/v1/ao3/continue", Some(&bob.cookie))).await;
    assert_eq!(bob_cont.status, StatusCode::OK);
    assert!(
        bob_cont.json()["items"]
            .as_array()
            .expect("items")
            .is_empty()
    );

    let alice_hist = call(&app, get("/api/v1/history", Some(&alice.cookie))).await;
    assert_eq!(alice_hist.status, StatusCode::OK);
    let hist_items = alice_hist.json()["history"]
        .as_array()
        .expect("history")
        .clone();
    assert_eq!(hist_items.len(), 1);
    assert_eq!(hist_items[0]["source_kind"], json!("ao3instance"));
    assert_eq!(hist_items[0]["ao3_work_id"], json!("99901"));
    assert_eq!(hist_items[0]["title"], json!("Midnight Tea"));

    let bob_hist = call(&app, get("/api/v1/history", Some(&bob.cookie))).await;
    assert_eq!(bob_hist.status, StatusCode::OK);
    assert!(
        bob_hist.json()["history"]
            .as_array()
            .expect("history")
            .is_empty()
    );

    // Audit log isolation
    let alice_audit = call(&app, get("/api/v1/ao3/audit", Some(&alice.cookie))).await;
    assert_eq!(alice_audit.status, StatusCode::OK);
    assert_eq!(
        alice_audit.json()["entries"]
            .as_array()
            .expect("entries")
            .len(),
        1
    );
    let bob_audit = call(&app, get("/api/v1/ao3/audit", Some(&bob.cookie))).await;
    assert_eq!(bob_audit.status, StatusCode::OK);
    assert!(
        bob_audit.json()["entries"]
            .as_array()
            .expect("entries")
            .is_empty()
    );

    // Alice creates a Luthesca Collection and adds "ao3:99901"
    let col_create = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/collections",
            &alice.cookie,
            &alice.csrf,
            &json!({ "name": "AO3 Favorites" }),
        ),
    )
    .await;
    assert_eq!(col_create.status, StatusCode::CREATED);
    let col_id = col_create.json()["collection"]["id"]
        .as_str()
        .expect("col id")
        .to_owned();

    let col_patch = call(
        &app,
        authed_json(
            Method::PATCH,
            &format!("/api/v1/collections/{col_id}"),
            &alice.cookie,
            &alice.csrf,
            &json!({ "items": ["ao3:99901"] }),
        ),
    )
    .await;
    assert_eq!(col_patch.status, StatusCode::OK);
    assert_eq!(col_patch.json()["collection"]["item_count"], json!(1));
    let col_items = col_patch.json()["items"].as_array().expect("items").clone();
    assert_eq!(col_items.len(), 1);
    assert_eq!(col_items[0]["source_kind"], json!("ao3instance"));
    assert_eq!(col_items[0]["ao3_work_id"], json!("99901"));
    assert_eq!(col_items[0]["title"], json!("Midnight Tea"));
}
