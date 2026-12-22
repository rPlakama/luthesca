//! Unit tests for the native Android Rust core (moved out of `lib.rs` to keep the
//! JNI entry-point file under the 800-LOC modularity gate).

use crate::cache::{CacheDb, CacheScope};
use crate::http::{parse_retry_after, FetchOutcome};
use crate::{
    chapter_path, parse_ao3_chapter_envelope, parse_local_chapter_envelope, source_flags,
    JniEnvelope,
};

fn scope(origin: &str, account: &str) -> CacheScope {
    CacheScope {
        server_origin: origin.to_string(),
        account_fingerprint: account.to_string(),
    }
}

#[test]
fn parses_rich_novel_html_with_utf16_spans_and_images() {
    let html = r#"
        <h1>Chapter One</h1>
        <p>Hello <strong>bold</strong> and <em>italic</em> world! <img src="/api/v1/works/w1/resources/a.jpg" alt="Illus" /></p>
        <blockquote>A quiet quote</blockquote>
        <hr/>
        <ul><li>First item</li><li>Second item</li></ul>
    "#;
    let anchors = vec![
        crate::parser::BlockAnchor {
            block_idx: 10,
            char_offset: 0,
        },
        crate::parser::BlockAnchor {
            block_idx: 11,
            char_offset: 12,
        },
    ];
    let parsed =
        crate::parser::parse_chapter_html("Ch 1", html, &anchors, "https://books.example/");
    assert_eq!(parsed.blocks.len(), 7);
    assert_eq!(parsed.blocks[0].kind, "heading");
    assert_eq!(parsed.blocks[0].block_idx, 10);
    assert_eq!(parsed.blocks[1].kind, "paragraph");
    assert_eq!(parsed.blocks[1].block_idx, 11);
    assert!(parsed.blocks[1].spans.iter().any(|s| s.bold));
    assert!(parsed.blocks[1].spans.iter().any(|s| s.italic));
    assert_eq!(parsed.blocks[2].kind, "image");
    assert_eq!(
        parsed.blocks[2].image_url,
        "https://books.example/api/v1/works/w1/resources/a.jpg"
    );
    assert_eq!(parsed.blocks[3].kind, "blockquote");
    assert_eq!(parsed.blocks[4].kind, "hr");
    assert_eq!(parsed.blocks[5].kind, "list_item");
    assert_eq!(parsed.blocks[5].bullet, "•");
}

#[test]
fn parses_ao3_chapter_with_notes_and_summary() {
    let parsed = crate::parser::parse_ao3_chapter(
        "Opening",
        Some("<p>A short summary.</p>"),
        Some("<p>Author note before.</p>"),
        "<p>Main story <em>begins</em> here.</p>",
        Some("<p>Thanks for reading!</p>"),
        "https://books.example",
    );
    assert!(parsed
        .blocks
        .iter()
        .any(|b| b.kind == "blockquote" && b.text.contains("short summary")));
    assert!(parsed
        .blocks
        .iter()
        .any(|b| b.kind == "paragraph" && b.text.contains("Main story begins here.")));
    assert!(parsed
        .blocks
        .iter()
        .any(|b| b.kind == "blockquote" && b.text.contains("Thanks for reading!")));
}

#[test]
fn source_tags_select_origin_and_original_variant() {
    assert_eq!(source_flags("local"), (false, false));
    assert_eq!(source_flags("local_orig"), (false, true));
    assert_eq!(source_flags("ao3"), (true, false));
    assert_eq!(source_flags("ao3_orig"), (true, true));
    assert_eq!(chapter_path(false, "w1", 2), "/api/v1/works/w1/chapters/2");
    assert_eq!(
        chapter_path(true, "w1", 2),
        "/api/v1/ao3/works/w1/chapters/2"
    );
}

#[test]
fn local_orig_returns_original_html_not_translation() {
    let body = r#"{"chapter":{"title":"Ch 1","html":"<p>Original prose.</p>","blocks":[]},"translation":{"body_html":"<p>Translated prose.</p>"}}"#;
    let translated = parse_local_chapter_envelope(body, false, "https://books.example", 1)
        .expect("parse translated");
    assert!(translated
        .blocks
        .iter()
        .any(|b| b.text.contains("Translated prose")));
    let original = parse_local_chapter_envelope(body, true, "https://books.example", 1)
        .expect("parse original");
    assert!(original
        .blocks
        .iter()
        .any(|b| b.text.contains("Original prose")));
    assert!(!original
        .blocks
        .iter()
        .any(|b| b.text.contains("Translated prose")));
}

#[test]
fn ao3_orig_returns_original_body_and_falls_back_when_no_translation() {
    let body = r#"{"chapter":{"title":"Ch 1","summary_html":"<p>Summary.</p>","body_html":"<p>Original prose.</p>"},"translation":{"body_html":"<p>Translated prose.</p>"}}"#;
    let translated = parse_ao3_chapter_envelope(body, false, "https://books.example", 1)
        .expect("parse translated");
    assert!(translated
        .blocks
        .iter()
        .any(|b| b.text.contains("Translated prose")));
    let original =
        parse_ao3_chapter_envelope(body, true, "https://books.example", 1).expect("parse original");
    assert!(original
        .blocks
        .iter()
        .any(|b| b.text.contains("Original prose")));
    assert!(!original
        .blocks
        .iter()
        .any(|b| b.text.contains("Translated prose")));

    let untranslated = r#"{"chapter":{"title":"Ch 2","body_html":"<p>Only original.</p>"}}"#;
    let parsed = parse_ao3_chapter_envelope(untranslated, false, "https://books.example", 2)
        .expect("parse untranslated");
    assert!(parsed
        .blocks
        .iter()
        .any(|b| b.text.contains("Only original")));
}

#[test]
fn jni_envelope_serializes_structured_status() {
    let ok = JniEnvelope::ok(
        r#"{"a":1}"#.to_string(),
        200,
        false,
        Some("\"etag\"".to_string()),
    );
    let json: serde_json::Value = serde_json::from_str(&ok.to_json()).expect("parse envelope");
    assert_eq!(json["http_status"], 200);
    assert_eq!(json["is_stale"], false);
    assert_eq!(json["body"], r#"{"a":1}"#);

    let stale = JniEnvelope::ok(r#"{"a":2}"#.to_string(), 503, true, None);
    let json: serde_json::Value = serde_json::from_str(&stale.to_json()).expect("parse stale");
    assert_eq!(json["http_status"], 503);
    assert_eq!(json["is_stale"], true);
    assert_eq!(json["body"], r#"{"a":2}"#);

    let err = JniEnvelope::from_http_error(&crate::http::HttpError::Status {
        status: 401,
        body: r#"{"error":{"code":"unauthorized","message":"bad key"}}"#.to_string(),
        retry_after_secs: None,
    });
    let json: serde_json::Value = serde_json::from_str(&err.to_json()).expect("parse error");
    assert_eq!(json["http_status"], 401);
    assert_eq!(json["is_stale"], false);
    assert!(json["body"]
        .as_str()
        .expect("error body")
        .contains("unauthorized"));

    let rate = JniEnvelope::from_http_error(&crate::http::HttpError::Status {
        status: 429,
        body: String::new(),
        retry_after_secs: Some(7),
    });
    let json: serde_json::Value = serde_json::from_str(&rate.to_json()).expect("parse 429");
    assert_eq!(json["http_status"], 429);
    assert_eq!(json["retry_after_secs"], 7);
    assert!(json.get("body").is_none());
}

#[test]
fn stale_fetch_outcome_carries_status_and_flag() {
    let outcome = FetchOutcome {
        body: "{}".to_string(),
        etag: None,
        http_status: 0,
        is_stale: true,
    };
    assert!(outcome.is_stale);
    assert_eq!(outcome.http_status, 0);
    assert_eq!(parse_retry_after("2", 0), Some(2));
}

#[test]
fn sqlite_cache_roundtrip_and_stats() {
    let db = CacheDb::open_in_memory().expect("open memory db");
    let alice = scope("https://books.example", "fp-alice");
    db.put_http(
        "https://books.example|fp-alice|/api/v1/works",
        "catalog",
        r#"{"ok":true}"#,
        Some("\"etag-1\""),
        300,
    )
    .expect("put http");
    let got = db
        .get_http("https://books.example|fp-alice|/api/v1/works")
        .expect("get")
        .expect("exists");
    assert_eq!(got.body, r#"{"ok":true}"#);
    assert_eq!(got.etag.as_deref(), Some("\"etag-1\""));

    db.put_chapter(
        &alice,
        "local",
        "w1",
        1,
        "Ch 1",
        r#"{"blocks":[]}"#,
        Some("\"c1\""),
    )
    .expect("put chapter");
    let ch = db
        .get_chapter(&alice, "local", "w1", 1)
        .expect("get ch")
        .expect("exists");
    assert_eq!(ch.title, "Ch 1");

    let stats = db.stats().expect("stats");
    assert_eq!(stats.http_entries, 1);
    assert_eq!(stats.chapter_entries, 1);
    assert!(stats.total_bytes > 0);

    let cleared = db.clear("all").expect("clear");
    assert_eq!(cleared, 2);
}
