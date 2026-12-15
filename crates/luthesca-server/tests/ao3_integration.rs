//! End-to-end integration and security tests for the AO3 server integration.

mod common;

use axum::http::{Method, StatusCode};
use common::{TestApp, authed_json, bootstrap_admin, call, fixture_user, get};
use serde_json::json;

#[tokio::test]
async fn ao3_disabled_by_default_and_lazy_open_on_enable() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    let user = fixture_user(&app, "reader", "correct horse battery staple", &[]).await;

    let ao3_db = app.services.ao3.db_path().to_path_buf();
    assert!(
        !ao3_db.exists(),
        "ao3.db must not exist on disk while AO3 is disabled"
    );

    // /api/v1/auth/me advertises ao3_enabled == false
    let me = call(&app, get("/api/v1/auth/me", Some(&admin.cookie))).await;
    assert_eq!(me.status, StatusCode::OK);
    assert_eq!(me.json()["features"]["ao3_enabled"], json!(false));
    assert_eq!(me.json()["features"]["ao3_writes_enabled"], json!(false));

    // /api/v1/ao3/session is rejected when disabled and still does not create ao3.db
    let sess = call(&app, get("/api/v1/ao3/session", Some(&admin.cookie))).await;
    assert_eq!(sess.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(sess.error_code(), "ao3_disabled");
    assert!(
        !ao3_db.exists(),
        "disabled AO3 request must not create ao3.db"
    );

    // Non-admin user receives 403 on GET and PATCH /api/v1/admin/external/ao3
    let user_get = call(&app, get("/api/v1/admin/external/ao3", Some(&user.cookie))).await;
    assert_eq!(user_get.status, StatusCode::FORBIDDEN);
    let user_patch = call(
        &app,
        authed_json(
            Method::PATCH,
            "/api/v1/admin/external/ao3",
            &user.cookie,
            &user.csrf,
            &json!({ "enabled": true }),
        ),
    )
    .await;
    assert_eq!(user_patch.status, StatusCode::FORBIDDEN);

    // Admin enables AO3 -> ao3.db is lazily created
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
    assert_eq!(enable.json()["config"]["enabled"], json!(true));
    assert_eq!(enable.json()["config"]["allow_writes"], json!(false));
    assert!(
        ao3_db.exists(),
        "ao3.db should be created once AO3 is enabled"
    );

    // /api/v1/auth/me now advertises ao3_enabled == true, ao3_writes_enabled == false
    let me2 = call(&app, get("/api/v1/auth/me", Some(&admin.cookie))).await;
    assert_eq!(me2.status, StatusCode::OK);
    assert_eq!(me2.json()["features"]["ao3_enabled"], json!(true));
    assert_eq!(me2.json()["features"]["ao3_writes_enabled"], json!(false));

    // /api/v1/ao3/session now succeeds
    let sess2 = call(&app, get("/api/v1/ao3/session", Some(&admin.cookie))).await;
    assert_eq!(sess2.status, StatusCode::OK);
    assert_eq!(sess2.json()["session"]["state"], json!("logged-out"));

    // Flush checkpoints ao3.db as well
    let flush = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/admin/flush",
            &admin.cookie,
            &admin.csrf,
            &json!({}),
        ),
    )
    .await;
    assert_eq!(flush.status, StatusCode::OK);
    let flush_json = flush.json();
    let dbs: Vec<&str> = flush_json["checkpoints"]
        .as_array()
        .expect("checkpoints array")
        .iter()
        .filter_map(|c| c["database"].as_str())
        .collect();
    assert!(dbs.contains(&"ao3.db"), "flush should checkpoint ao3.db");
}

#[tokio::test]
async fn ao3_writes_gated_by_admin_policy() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;

    // Enable AO3 with writes disabled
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

    // Kudos rejected with ao3_writes_disabled
    let kudos_blocked = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/ao3/works/12345/kudos",
            &admin.cookie,
            &admin.csrf,
            &json!({}),
        ),
    )
    .await;
    assert_eq!(kudos_blocked.status, StatusCode::FORBIDDEN);
    assert_eq!(kudos_blocked.error_code(), "ao3_writes_disabled");

    // Admin enables allow_writes
    let enable_writes = call(
        &app,
        authed_json(
            Method::PATCH,
            "/api/v1/admin/external/ao3",
            &admin.cookie,
            &admin.csrf,
            &json!({ "allow_writes": true }),
        ),
    )
    .await;
    assert_eq!(enable_writes.status, StatusCode::OK);
    assert_eq!(enable_writes.json()["config"]["allow_writes"], json!(true));

    // Now the writes gate passes and the logged-out AO3 session guard triggers instead
    let kudos_logged_out = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/ao3/works/12345/kudos",
            &admin.cookie,
            &admin.csrf,
            &json!({}),
        ),
    )
    .await;
    assert_eq!(kudos_logged_out.status, StatusCode::FORBIDDEN);
    assert_eq!(kudos_logged_out.error_code(), "forbidden");
}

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

#[tokio::test]
async fn global_search_respects_series_works_and_ao3_scopes() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;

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

    // Seed local library, series, work, and FTS5 entry
    app.execute(
        "INSERT INTO library_roots (id, name, media_type, paths_json, enabled, created_at) \
         VALUES ('lib-1', 'Novels', 'novel', '[\"/tmp/novels\"]', 1, 0)",
        &[],
    )
    .await;
    app.execute(
        "INSERT INTO series (id, library_id, title, sort_title, author, updated_at) \
         VALUES ('ser-1', 'lib-1', 'Starlight Chronicles', 'starlight chronicles', 'AuthorS', 0)",
        &[],
    )
    .await;
    app.execute(
        "INSERT INTO works \
         (id, library_id, series_id, series_order, media_type, format, render_pipeline, \
          title, sort_title, author, fs_path, fs_inode, fs_size, fs_mtime_ns, \
          page_count, chapter_count, added_at, updated_at) \
         VALUES ('wrk-1', 'lib-1', 'ser-1', 1.0, 'novel', 'epub', 'text', \
                 'Starlight Volume 1', 'starlight volume 1', 'AuthorW', \
                 '/tmp/novels/starlight1.epub', 1, 100, 0, 0, 1, 0, 0)",
        &[],
    )
    .await;
    app.execute(
        "INSERT INTO work_search (work_id, library_id, media_type, title, author, series_title, tags_text) \
         VALUES ('wrk-1', 'lib-1', 'novel', 'Starlight Volume 1', 'AuthorW', 'Starlight Chronicles', '')",
        &[],
    )
    .await;

    // Seed cached AO3 work + FTS5 row
    let svc = app.services.ao3.service().await.expect("ao3 service");
    let pool = svc.db().pool();
    sqlx::query(
        "INSERT INTO ao3_works \
         (work_id, title, authors_json, fandoms_json, rating, language, word_count, \
          chapter_count, restricted, summary_html, fetched_at) \
         VALUES ('77701', 'Starlight Fanfic', '[\"AuthorF\"]', '[\"Original\"]', \
                 'Teen And Up Audiences', 'English', 9000, 2, 0, '<p>Stars</p>', 1700000000)",
    )
    .execute(pool)
    .await
    .expect("seed ao3 work");
    svc.db()
        .sync_work_fts(
            "77701",
            "Starlight Fanfic",
            "AuthorF",
            "Stars",
            "Original",
            "",
            "",
            "",
        )
        .await
        .expect("seed ao3 fts");

    // scope=series -> only series hits
    let s_series = call(
        &app,
        get(
            "/api/v1/search?q=Starlight&scope=series",
            Some(&admin.cookie),
        ),
    )
    .await;
    assert_eq!(s_series.status, StatusCode::OK);
    let hits = s_series.json()["hits"].as_array().expect("hits").clone();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["kind"], json!("series"));
    assert_eq!(hits[0]["series_id"], json!("ser-1"));
    assert_eq!(hits[0]["work_count"], json!(1));

    // scope=works -> only local work hits
    let s_works = call(
        &app,
        get(
            "/api/v1/search?q=Starlight&scope=works",
            Some(&admin.cookie),
        ),
    )
    .await;
    assert_eq!(s_works.status, StatusCode::OK);
    let hits = s_works.json()["hits"].as_array().expect("hits").clone();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["kind"], json!("work"));
    assert_eq!(hits[0]["work_id"], json!("wrk-1"));

    // scope=ao3 -> only cached AO3 hits
    let s_ao3 = call(
        &app,
        get("/api/v1/search?q=Starlight&scope=ao3", Some(&admin.cookie)),
    )
    .await;
    assert_eq!(s_ao3.status, StatusCode::OK);
    let hits = s_ao3.json()["hits"].as_array().expect("hits").clone();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["kind"], json!("ao3"));
    assert_eq!(hits[0]["ao3_work_id"], json!("77701"));
    assert_eq!(hits[0]["title"], json!("Starlight Fanfic"));
}

#[tokio::test]
async fn ao3_cached_multi_facet_filtering_and_facets_isolation() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    let alice = fixture_user(&app, "alice_cache", "correct horse battery staple", &[]).await;
    let bob = fixture_user(&app, "bob_cache", "correct horse battery staple", &[]).await;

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

    let svc = app.services.ao3.service().await.expect("ao3 service");
    let pool = svc.db().pool();

    // Seed 3 cached works: 2 public, 1 restricted (visible only to Alice).
    sqlx::query(
        "INSERT INTO ao3_works \
         (work_id, title, authors_json, fandoms_json, additional_tags_json, rating, language, \
          published_at, complete, word_count, chapter_count, restricted, fetched_at) \
         VALUES \
         ('80001', 'Alpha Dawn', '[\"WriterOne\"]', '[\"Space Opera\"]', '[\"Fluff\",\"Slow Burn\"]', \
          'General Audiences', 'English', '2025-01-10', 1, 5000, 2, 0, 1700000100), \
         ('80002', 'Beta Dusk', '[\"WriterTwo\"]', '[\"Space Opera\"]', '[\"Angst\",\"Fluff\"]', \
          'Teen And Up Audiences', 'Portuguese', '2025-02-20', 0, 15000, 4, 0, 1700000200), \
         ('80003', 'Gamma Vault', '[\"WriterOne\"]', '[\"Noir\"]', '[\"Secret Tag\"]', \
          'Mature', 'English', '2025-03-05', 1, 9000, 1, 1, 1700000300)",
    )
    .execute(pool)
    .await
    .expect("seed ao3_works");

    let alice_aid = app.services.ao3.ao3_account_id(&alice.account_id);
    sqlx::query(
        "INSERT INTO ao3_restricted_access (account_id, work_id, verified_at) VALUES (?, '80003', 1700000301)",
    )
    .bind(alice_aid)
    .execute(pool)
    .await
    .expect("grant alice restricted access");

    // Alice requests include_facets=1 -> sees all 3 works and Noir fandom facet.
    let alice_all = call(
        &app,
        get(
            "/api/v1/ao3/cached?include_facets=1&sort=words",
            Some(&alice.cookie),
        ),
    )
    .await;
    assert_eq!(alice_all.status, StatusCode::OK);
    let alice_json = alice_all.json();
    assert_eq!(alice_json["total"], json!(3));
    assert_eq!(alice_json["page"], json!(1));
    assert_eq!(alice_json["has_next"], json!(false));
    let alice_ids: Vec<&str> = alice_json["works"]
        .as_array()
        .expect("works")
        .iter()
        .filter_map(|w| w["work_id"].as_str())
        .collect();
    assert_eq!(alice_ids, vec!["80002", "80003", "80001"]);
    let alice_fandoms: Vec<&str> = alice_json["facets"]["fandoms"]
        .as_array()
        .expect("fandoms")
        .iter()
        .filter_map(|f| f["name"].as_str())
        .collect();
    assert!(alice_fandoms.contains(&"Space Opera"));
    assert!(alice_fandoms.contains(&"Noir"));

    // Bob requests include_facets=1 -> restricted work 80003 and its Noir facet are hidden.
    let bob_all = call(
        &app,
        get("/api/v1/ao3/cached?include_facets=1", Some(&bob.cookie)),
    )
    .await;
    assert_eq!(bob_all.status, StatusCode::OK);
    let bob_json = bob_all.json();
    assert_eq!(bob_json["total"], json!(2));
    let bob_fandoms: Vec<&str> = bob_json["facets"]["fandoms"]
        .as_array()
        .expect("fandoms")
        .iter()
        .filter_map(|f| f["name"].as_str())
        .collect();
    assert_eq!(bob_fandoms, vec!["Space Opera"]);

    // Multi-facet filter: fandom + tag + complete + pagination.
    let filtered = call(
        &app,
        get(
            "/api/v1/ao3/cached?fandom=Space%20Opera&tag=Fluff&complete=true&limit=1&page=1",
            Some(&alice.cookie),
        ),
    )
    .await;
    assert_eq!(filtered.status, StatusCode::OK);
    let f_json = filtered.json();
    assert_eq!(f_json["total"], json!(1));
    assert_eq!(f_json["has_next"], json!(false));
    assert_eq!(f_json["works"][0]["work_id"], json!("80001"));
    assert!(f_json.get("facets").is_none());
}

#[tokio::test]
async fn ao3_tag_works_route_wiring_and_repeated_query_params() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;

    // When AO3 is disabled, /api/v1/ao3/tags/{tag}/works returns 503 ao3_disabled
    // (and repeated include_tag params do NOT trigger a 400 Query deserialization error).
    let disabled_resp = call(
        &app,
        get(
            "/api/v1/ao3/tags/Slow%20Burn/works?include_tag=Fluff&include_tag=Angst&exclude_tag=MCD&sort=kudos&page=2",
            Some(&admin.cookie),
        ),
    )
    .await;
    assert_eq!(disabled_resp.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(disabled_resp.error_code(), "ao3_disabled");

    // Same for /api/v1/ao3/search with repeated include_tag & exclude_tag params.
    let search_disabled = call(
        &app,
        get(
            "/api/v1/ao3/search?q=coffee&include_tag=Fluff&include_tag=Humor&exclude_tag=Angst&words_from=1000&words_to=5000",
            Some(&admin.cookie),
        ),
    )
    .await;
    assert_eq!(search_disabled.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(search_disabled.error_code(), "ao3_disabled");

    // Enable AO3 and verify whitespace-only tag path returns 400 Bad Request.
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

    let blank_tag = call(
        &app,
        get("/api/v1/ao3/tags/%20%20/works", Some(&admin.cookie)),
    )
    .await;
    assert_eq!(blank_tag.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn ao3_autocomplete_falls_back_to_local_cache_when_upstream_unreachable() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;

    let enable = call(
        &app,
        authed_json(
            Method::PATCH,
            "/api/v1/admin/external/ao3",
            &admin.cookie,
            &admin.csrf,
            &json!({ "enabled": true, "base_url": "http://127.0.0.1:1" }),
        ),
    )
    .await;
    assert_eq!(enable.status, StatusCode::OK);

    let svc = app.services.ao3.service().await.expect("ao3 service");
    sqlx::query(
        "INSERT INTO ao3_works \
         (work_id, title, authors_json, fandoms_json, rating, language, word_count, \
          chapter_count, restricted, fetched_at) \
         VALUES ('91001', 'Brass Ferry', '[\"AuthorC\"]', '[\"Clockwork Chronicles\"]', \
                 'General Audiences', 'English', 2400, 1, 0, 1700000500)",
    )
    .execute(svc.db().pool())
    .await
    .expect("seed ao3_works");

    let ac = call(
        &app,
        get(
            "/api/v1/ao3/autocomplete?kind=fandom&term=Clockwork",
            Some(&admin.cookie),
        ),
    )
    .await;
    assert_eq!(ac.status, StatusCode::OK);
    let items = ac.json()["items"].as_array().expect("items").clone();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["name"], json!("Clockwork Chronicles"));
}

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
