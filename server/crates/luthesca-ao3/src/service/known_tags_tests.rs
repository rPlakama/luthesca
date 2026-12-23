use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use crate::config::Ao3Config;
use crate::crypto::PlaintextTestCipher;
use crate::db::Ao3Db;
use crate::parser::lists::{LiveFandom, LiveTagHit};
use crate::parser::search::LiveSearchQuery;
use crate::parser::work::WorkPage;

use super::*;

async fn make_service(base_url: &str, enabled: bool) -> Ao3Service {
    let db = Ao3Db::open_in_memory().await.unwrap();
    let cfg = Ao3Config {
        enabled,
        base_url: base_url.to_string(),
        min_spacing_ms: 0,
        ..Ao3Config::default()
    };
    Ao3Service::from_db(db, cfg, Arc::new(PlaintextTestCipher))
        .await
        .unwrap()
}

fn sample_work(id: &str, restricted: bool, fandom: &str, tag: &str) -> WorkPage {
    WorkPage {
        ao3_id: id.into(),
        title: format!("Work {id}"),
        authors: vec!["AuthorOne".into()],
        summary: None,
        fandoms: vec![fandom.into()],
        relationships: vec!["Alice/Bob".into()],
        characters: vec!["Alice".into()],
        additional_tags: vec![tag.into()],
        warnings: vec![],
        categories: vec![],
        rating: None,
        language: None,
        published_at: None,
        complete: None,
        word_count: None,
        kudos: None,
        comment_count: None,
        hits: None,
        bookmarks: None,
        chapter_count: 1,
        chapters: vec![],
        comment_form_present: false,
        restricted,
    }
}

fn http_ok(content_type: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn http_redirect(location: &str) -> String {
    format!(
        "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )
}

#[tokio::test]
async fn known_tags_upsert_ranking_fts_integrity_and_restricted_isolation() {
    let svc = make_service("http://127.0.0.1:1", false).await;

    // Public work tags are harvested; restricted work tags are NOT.
    svc.save_work_to_db(&sample_work("1", false, "Steampunk", "Slow Burn"))
        .await
        .unwrap();
    svc.save_work_to_db(&sample_work("2", true, "Secret Fandom", "Secret Vault Tag"))
        .await
        .unwrap();

    // Record canonical tag with work_count; verify upsert upgrades canonical & work_count.
    svc.harvest_tag_search_hits(&[
        LiveTagHit {
            kind: "Freeform".into(),
            name: "Slow Burn".into(),
            canonical: true,
            count: 42_000,
        },
        LiveTagHit {
            kind: "Freeform".into(),
            name: "Slow Build".into(),
            canonical: true,
            count: 5_000,
        },
    ])
    .await;

    svc.harvest_fandoms(&[LiveFandom {
        name: "Harry Potter - J. K. Rowling".into(),
        count: Some(500_000),
    }])
    .await;

    // FTS5 integrity check passes after inserts, conflict updates, and deletes.
    sqlx::query("INSERT INTO ao3_known_tags_fts(ao3_known_tags_fts) VALUES('integrity-check')")
        .execute(svc.known_tags_db().pool())
        .await
        .unwrap();

    // Restricted tags never enter `ao3_known_tags`.
    let page = svc
        .list_known_tags(&KnownTagsQuery {
            q: Some("Secret".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(page.tags.is_empty());

    // Multi-word FTS prefix lookup finds "Harry Potter - J. K. Rowling" via "potter".
    let potter = svc
        .list_known_tags(&KnownTagsQuery {
            q: Some("potter".into()),
            kind: Some("fandom".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(potter.total, 1);
    assert_eq!(potter.tags[0].name, "Harry Potter - J. K. Rowling");
    assert_eq!(potter.tags[0].work_count, Some(500_000));
    assert!(potter.tags[0].canonical);

    // Ranking puts higher work_count ("Slow Burn") before "Slow Build".
    let slow = svc
        .list_known_tags(&KnownTagsQuery {
            q: Some("slow".into()),
            kind: Some("freeform".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(slow.tags.len(), 2);
    assert_eq!(slow.tags[0].name, "Slow Burn");
    assert_eq!(slow.tags[0].work_count, Some(42_000));
    assert_eq!(slow.tags[1].name, "Slow Build");

    // Counts by kind are reported accurately.
    assert_eq!(slow.counts.get("fandom").copied(), Some(2));
    assert_eq!(slow.counts.get("freeform").copied(), Some(2));
    assert_eq!(slow.counts.get("relationship").copied(), Some(1));
}

#[tokio::test]
async fn autocomplete_and_tag_search_serve_known_tags_without_refetching_ao3() {
    let ac_hits = Arc::new(AtomicUsize::new(0));
    let tag_search_hits = Arc::new(AtomicUsize::new(0));
    let fandom_hits = Arc::new(AtomicUsize::new(0));
    let redirect_hits = Arc::new(AtomicUsize::new(0));
    let canon_hits = Arc::new(AtomicUsize::new(0));

    let ac_c = Arc::clone(&ac_hits);
    let ts_c = Arc::clone(&tag_search_hits);
    let fan_c = Arc::clone(&fandom_hits);
    let redir_c = Arc::clone(&redirect_hits);
    let canon_c = Arc::clone(&canon_hits);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/");

            let resp = if path.starts_with("/autocomplete/") {
                ac_c.fetch_add(1, Ordering::SeqCst);
                if path.to_lowercase().contains("term=coff") {
                    http_ok(
                        "application/json",
                        r#"[{"id":"Alternate Universe - Coffee Shops & Cafés","name":"Alternate Universe - Coffee Shops & Cafés"},{"id":"Coffee Shop AU","name":"Coffee Shop AU"}]"#,
                    )
                } else {
                    http_ok("application/json", "[]")
                }
            } else if path.starts_with("/tags/search") {
                ts_c.fetch_add(1, Ordering::SeqCst);
                http_ok(
                    "text/html",
                    r#"<html><body><h3 class="heading">Found 1</h3><ol class="tag index group"><li>Freeform: <span class="canonical"><a class="tag" href="/tags/Time%20Loop">Time Loop</a></span> (12,345)</li></ol></body></html>"#,
                )
            } else if path.starts_with("/media/") {
                fan_c.fetch_add(1, Ordering::SeqCst);
                http_ok(
                    "text/html",
                    r#"<html><body><h2 class="heading">Media &gt; Books</h2><ol class="alphabet fandom index group"><li class="letter listbox group" id="letter-D"><h3 class="heading">D</h3><ul class="tags index group"><li><a class="tag" href="/tags/Discworld">Discworld - Terry Pratchett</a> (9,876)</li></ul></li></ol></body></html>"#,
                )
            } else if path.starts_with("/tags/OldAlias/works") {
                redir_c.fetch_add(1, Ordering::SeqCst);
                http_redirect("/tags/CanonicalTag/works")
            } else if path.starts_with("/tags/CanonicalTag/works") {
                canon_c.fetch_add(1, Ordering::SeqCst);
                http_ok(
                    "text/html",
                    r#"<html><body><h2 class="heading">1 Work in CanonicalTag</h2><ol class="work index group"><li class="work blurb group" id="work_555"><h4 class="heading"><a href="/works/555">Tea Time</a> by <a rel="author" href="/users/a">AuthorA</a></h4><h5 class="fandoms"><a class="tag">Discworld - Terry Pratchett</a></h5><ul class="tags commas"><li class="freeforms"><a class="tag">Found Family</a></li></ul></li></ol></body></html>"#,
                )
            } else {
                "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .to_string()
            };
            let _ = stream.write_all(resp.as_bytes()).await;
            let _ = stream.shutdown().await;
        }
    });

    let svc = make_service(&format!("http://{addr}"), true).await;

    // 1. First autocomplete misses local store -> hits AO3 once and stores tags.
    let first = svc
        .autocomplete_with_options(None, "freeform", "coff", false)
        .await
        .unwrap();
    assert_eq!(first.source, TagLookupSource::Ao3);
    assert_eq!(first.items.len(), 2);
    assert_eq!(ac_hits.load(Ordering::SeqCst), 1);

    // 2. Subsequent queries with different prefixes/words ("coffee", "shop")
    //    are served strictly from Known Tags with ZERO additional AO3 fetches!
    let second = svc
        .autocomplete_with_options(None, "freeform", "coffee", false)
        .await
        .unwrap();
    assert_eq!(second.source, TagLookupSource::Known);
    assert_eq!(second.items.len(), 2);
    let third = svc
        .autocomplete_with_options(None, "freeform", "shop", false)
        .await
        .unwrap();
    assert_eq!(third.source, TagLookupSource::Known);
    assert_eq!(third.items.len(), 2);
    assert_eq!(ac_hits.load(Ordering::SeqCst), 1);

    // 3. Explicit `force_live = true` still reaches AO3 when requested.
    let forced = svc
        .autocomplete_with_options(None, "freeform", "coff", true)
        .await
        .unwrap();
    assert_eq!(forced.source, TagLookupSource::Ao3);
    assert_eq!(ac_hits.load(Ordering::SeqCst), 2);

    // 4. Tag search hits AO3 once, stores "Time Loop", then serves subsequent
    //    tag searches locally with zero AO3 requests.
    let ts1 = svc
        .tag_search_with_options(None, "Time Loop", None, 1, false)
        .await
        .unwrap();
    assert_eq!(ts1.source, TagLookupSource::Ao3);
    assert_eq!(ts1.results.hits.len(), 1);
    assert_eq!(tag_search_hits.load(Ordering::SeqCst), 1);

    let ts2 = svc
        .tag_search_with_options(None, "Time", None, 1, false)
        .await
        .unwrap();
    assert_eq!(ts2.source, TagLookupSource::Known);
    assert_eq!(ts2.results.hits[0].name, "Time Loop");
    assert_eq!(ts2.results.hits[0].count, 12_345);
    assert_eq!(tag_search_hits.load(Ordering::SeqCst), 1);

    // 5. Medium fandoms is cached (24h) and populates Known Tags for fandom autocomplete.
    let _ = svc.medium_fandoms(None, "Books").await.unwrap();
    let _ = svc.medium_fandoms(None, "Books").await.unwrap();
    assert_eq!(fandom_hits.load(Ordering::SeqCst), 1);
    let disc = svc
        .autocomplete_with_options(None, "fandom", "Discworld", false)
        .await
        .unwrap();
    assert_eq!(disc.source, TagLookupSource::Known);
    assert_eq!(disc.items[0].name, "Discworld - Terry Pratchett");

    // 6. Synonym redirect is remembered in Known Tags so a different page
    //    on the synonym skips the 302 redirect round-trip!
    let tw1 = svc
        .tag_works(
            None,
            "OldAlias",
            &LiveSearchQuery::default(),
            None,
            None,
            1,
            false,
        )
        .await
        .unwrap();
    assert_eq!(tw1.canonical_tag.as_deref(), Some("CanonicalTag"));
    assert_eq!(redirect_hits.load(Ordering::SeqCst), 1);
    assert_eq!(canon_hits.load(Ordering::SeqCst), 1);

    // Page 2 of OldAlias skips `/tags/OldAlias/works` completely!
    let tw2 = svc
        .tag_works(
            None,
            "OldAlias",
            &LiveSearchQuery::default(),
            None,
            None,
            2,
            false,
        )
        .await
        .unwrap();
    assert_eq!(tw2.canonical_tag.as_deref(), Some("CanonicalTag"));
    assert_eq!(redirect_hits.load(Ordering::SeqCst), 1);
    assert_eq!(canon_hits.load(Ordering::SeqCst), 2);

    // Also harvested "Found Family" from the work returned in tag_works!
    let ff = svc
        .autocomplete_with_options(None, "freeform", "Found Fam", false)
        .await
        .unwrap();
    assert_eq!(ff.source, TagLookupSource::Known);
    assert_eq!(ff.items[0].name, "Found Family");

    server.abort();
}

#[tokio::test]
async fn standalone_known_tags_db_exports_imports_and_excludes_private_tables() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();

    let cfg = Ao3Config {
        enabled: false,
        ..Ao3Config::default()
    };
    let svc_a = Ao3Service::open(
        &dir_a.path().join("ao3.db"),
        cfg.clone(),
        Arc::new(PlaintextTestCipher),
    )
    .await
    .unwrap();

    assert!(dir_a.path().join("ao3.db").exists());
    assert!(dir_a.path().join("ao3_known_tags.db").exists());

    // Server A harvests both public and restricted works, plus canonical tag search hits.
    svc_a
        .save_work_to_db(&sample_work("10", false, "Arcane", "Enemies to Lovers"))
        .await
        .unwrap();
    svc_a
        .save_work_to_db(&sample_work("11", true, "Private Fandom", "Private Tag"))
        .await
        .unwrap();
    svc_a
        .harvest_tag_search_hits(&[LiveTagHit {
            kind: "Freeform".into(),
            name: "Enemies to Lovers".into(),
            canonical: true,
            count: 99_000,
        }])
        .await;

    // Export standalone ao3_known_tags.db snapshot from Server A.
    let snapshot = svc_a.export_known_tags_db().await.unwrap();
    assert!(snapshot.starts_with(b"SQLite format 3\0"));

    // Import into completely separate Server B (which already has its own tag).
    let svc_b = Ao3Service::open(
        &dir_b.path().join("ao3.db"),
        cfg,
        Arc::new(PlaintextTestCipher),
    )
    .await
    .unwrap();
    svc_b
        .harvest_fandoms(&[LiveFandom {
            name: "Existing Server B Fandom".into(),
            count: Some(1_234),
        }])
        .await;

    let report = svc_b.import_known_tags_db(&snapshot).await.unwrap();
    assert!(report.imported >= 4);
    assert!(report.total >= 5);

    // Server B now has Server A's public canonical tags AND kept its own tags.
    let merged = svc_b
        .list_known_tags(&KnownTagsQuery {
            q: Some("Enemies".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(merged.total, 1);
    assert_eq!(merged.tags[0].name, "Enemies to Lovers");
    assert_eq!(merged.tags[0].work_count, Some(99_000));
    assert!(merged.tags[0].canonical);

    let kept = svc_b
        .list_known_tags(&KnownTagsQuery {
            q: Some("Existing Server B".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(kept.total, 1);

    // Restricted tags from Server A never entered the exported .db.
    let leaked = svc_b
        .list_known_tags(&KnownTagsQuery {
            q: Some("Private".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(leaked.tags.is_empty());

    // Invalid file bytes are rejected cleanly.
    let bad = svc_b.import_known_tags_db(b"not a sqlite db").await;
    assert!(bad.is_err());

    // 1. Verify exported snapshot dropped directly onto disk as `ao3_known_tags.db`
    //    preserves FTS5 integrity even after rowid gaps from deleting generic `'tag'` rows!
    svc_a
        .harvest_tag_resolution("Temporary Generic", None)
        .await;
    svc_a
        .harvest_tag_search_hits(&[LiveTagHit {
            kind: "Freeform".into(),
            name: "Temporary Generic".into(),
            canonical: true,
            count: 777,
        }])
        .await;
    let gapped_snapshot = svc_a.export_known_tags_db().await.unwrap();
    let dir_c = tempfile::tempdir().unwrap();
    let dropped_path = dir_c.path().join("ao3_known_tags.db");
    std::fs::write(&dropped_path, &gapped_snapshot).unwrap();
    let svc_c = Ao3Service::open(
        &dir_c.path().join("ao3.db"),
        Ao3Config {
            enabled: false,
            ..Ao3Config::default()
        },
        Arc::new(PlaintextTestCipher),
    )
    .await
    .unwrap();
    sqlx::query("INSERT INTO ao3_known_tags_fts(ao3_known_tags_fts) VALUES('integrity-check')")
        .execute(svc_c.known_tags_db().pool())
        .await
        .unwrap();
    let dropped_hit = svc_c
        .list_known_tags(&KnownTagsQuery {
            q: Some("Temporary".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(dropped_hit.total, 1);
    assert_eq!(dropped_hit.tags[0].name, "Temporary Generic");

    // 2. Verify a WAL-mode `ao3_known_tags.db` copied directly from disk (after
    //    checkpoint) imports cleanly via read-only immutable open.
    svc_a
        .checkpoint_known_tags(crate::db::CheckpointMode::Truncate)
        .await
        .unwrap();
    let raw_wal_db = std::fs::read(dir_a.path().join("ao3_known_tags.db")).unwrap();
    let wal_import = svc_b.import_known_tags_db(&raw_wal_db).await.unwrap();
    assert!(wal_import.imported >= 4);

    // 3. Verify restricted `LiveWork` + synthesized `LiveTagFacets` NEVER leak into
    //    `ao3_known_tags.db`.
    let restricted_live = crate::parser::search::LiveWork {
        ao3_id: "999".into(),
        title: "Restricted Live".into(),
        restricted: true,
        authors: vec!["HiddenAuthor".into()],
        fandoms: vec!["Restricted Live Fandom".into()],
        rating: None,
        warnings: vec![],
        categories: vec![],
        complete: None,
        relationships: vec!["HiddenA/HiddenB".into()],
        characters: vec!["HiddenChar".into()],
        additional_tags: vec!["Restricted Live Freeform".into()],
        datetime: String::new(),
        summary_html: None,
        language: None,
        words: None,
        chapters: None,
        comments: None,
        kudos: None,
        bookmarks: None,
        hits: None,
        collections: None,
        series: vec![],
    };
    let facets =
        crate::parser::search::LiveTagFacets::from_works(std::slice::from_ref(&restricted_live));
    svc_c
        .harvest_live_works_tags(&[restricted_live], Some(&facets), "search")
        .await;
    let leaked_live = svc_c
        .list_known_tags(&KnownTagsQuery {
            q: Some("Restricted Live".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(leaked_live.tags.is_empty());
}
