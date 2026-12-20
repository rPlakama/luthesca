pub mod cache;
pub mod http;
pub mod parser;

use std::sync::Arc;

use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jint, jlong, jstring, JNI_TRUE};
use jni::JNIEnv;
use once_cell::sync::OnceCell;
use serde::Deserialize;
use tokio::runtime::{Builder, Runtime};

use crate::cache::CacheDb;
use crate::http::NativeHttpClient;
use crate::parser::{parse_ao3_chapter, parse_chapter_html, BlockAnchor};

struct BackendState {
    runtime: Runtime,
    db: Arc<CacheDb>,
    http: Arc<NativeHttpClient>,
}

static BACKEND: OnceCell<BackendState> = OnceCell::new();

fn init_backend(db_path: &str, base_url: &str, api_key: &str) -> Result<(), String> {
    if let Some(state) = BACKEND.get() {
        state.http.update_auth(base_url, api_key);
        return Ok(());
    }
    let runtime = Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("luthesca-rust")
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let db = Arc::new(CacheDb::open(db_path).map_err(|e| e.to_string())?);
    let http = Arc::new(NativeHttpClient::new().map_err(|e| e.to_string())?);
    http.update_auth(base_url, api_key);
    let _ = BACKEND.set(BackendState { runtime, db, http });
    Ok(())
}

fn get_str(env: &mut JNIEnv, s: JString) -> String {
    env.get_string(&s)
        .map(|js| js.into())
        .unwrap_or_default()
}

fn to_jstring(env: &mut JNIEnv, s: &str) -> jstring {
    env.new_string(s)
        .map(|js| js.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[derive(Deserialize)]
struct LocalChapterEnvelope {
    chapter: LocalChapterPayload,
    #[serde(default)]
    translation: Option<TranslationPayload>,
}

#[derive(Deserialize)]
struct LocalChapterPayload {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    html: Option<String>,
    #[serde(default)]
    blocks: Vec<BlockAnchor>,
}

#[derive(Deserialize)]
struct TranslationPayload {
    #[serde(default)]
    body_html: Option<String>,
}

#[derive(Deserialize)]
struct Ao3ChapterEnvelope {
    chapter: Ao3ChapterPayload,
    #[serde(default)]
    translation: Option<TranslationPayload>,
}

#[derive(Deserialize)]
struct Ao3ChapterPayload {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    summary_html: Option<String>,
    #[serde(default)]
    notes_before_html: Option<String>,
    #[serde(default)]
    body_html: Option<String>,
    #[serde(default)]
    notes_after_html: Option<String>,
}

#[no_mangle]
pub extern "system" fn Java_dev_luthesca_mobile_core_rust_RustBackendBridge_nativeInit(
    mut env: JNIEnv,
    _class: JClass,
    db_path: JString,
    base_url: JString,
    api_key: JString,
) -> jstring {
    let db_path = get_str(&mut env, db_path);
    let base_url = get_str(&mut env, base_url);
    let api_key = get_str(&mut env, api_key);
    match init_backend(&db_path, &base_url, &api_key) {
        Ok(()) => to_jstring(&mut env, "ok"),
        Err(e) => to_jstring(&mut env, &format!("error:{e}")),
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_luthesca_mobile_core_rust_RustBackendBridge_nativeUpdateAuth(
    mut env: JNIEnv,
    _class: JClass,
    base_url: JString,
    api_key: JString,
) {
    let base_url = get_str(&mut env, base_url);
    let api_key = get_str(&mut env, api_key);
    if let Some(state) = BACKEND.get() {
        state.http.update_auth(&base_url, &api_key);
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_luthesca_mobile_core_rust_RustBackendBridge_nativeFetchJson(
    mut env: JNIEnv,
    _class: JClass,
    path: JString,
    category: JString,
    ttl_secs: jlong,
    force_refresh: jboolean,
) -> jstring {
    let Some(state) = BACKEND.get() else {
        return to_jstring(&mut env, r#"{"__rust_error":"backend not initialized"}"#);
    };
    let path = get_str(&mut env, path);
    let category = get_str(&mut env, category);
    let force = force_refresh == JNI_TRUE;
    let res = state.runtime.block_on(state.http.fetch_cached_json(
        &state.db,
        &path,
        &category,
        ttl_secs,
        force,
    ));
    match res {
        Ok((body, _)) => to_jstring(&mut env, &body),
        Err(e) => {
            let err_json = serde_json::json!({ "__rust_error": e.to_string() }).to_string();
            to_jstring(&mut env, &err_json)
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_luthesca_mobile_core_rust_RustBackendBridge_nativeParseNovelHtml(
    mut env: JNIEnv,
    _class: JClass,
    source: JString,
    work_id: JString,
    chapter_idx: jint,
    title: JString,
    html: JString,
    blocks_json: JString,
    base_url: JString,
    etag: JString,
) -> jstring {
    let source = get_str(&mut env, source);
    let work_id = get_str(&mut env, work_id);
    let title = get_str(&mut env, title);
    let html = get_str(&mut env, html);
    let blocks_json = get_str(&mut env, blocks_json);
    let base_url = get_str(&mut env, base_url);
    let etag = get_str(&mut env, etag);

    let anchors: Vec<BlockAnchor> = serde_json::from_str(&blocks_json).unwrap_or_default();
    let parsed = parse_chapter_html(&title, &html, &anchors, &base_url);
    let out_json = serde_json::to_string(&parsed).unwrap_or_else(|_| "{}".to_string());

    if let Some(state) = BACKEND.get() {
        let etag_opt = if etag.is_empty() { None } else { Some(etag.as_str()) };
        let _ = state
            .db
            .put_chapter(&source, &work_id, chapter_idx, &parsed.title, &out_json, etag_opt);
    }

    to_jstring(&mut env, &out_json)
}

#[no_mangle]
pub extern "system" fn Java_dev_luthesca_mobile_core_rust_RustBackendBridge_nativeFetchAndParseChapter(
    mut env: JNIEnv,
    _class: JClass,
    source: JString,
    work_id: JString,
    chapter_idx: jint,
    force_refresh: jboolean,
) -> jstring {
    let Some(state) = BACKEND.get() else {
        return to_jstring(&mut env, r#"{"__rust_error":"backend not initialized"}"#);
    };
    let source = get_str(&mut env, source);
    let work_id = get_str(&mut env, work_id);
    let force = force_refresh == JNI_TRUE;

    if !force {
        if let Ok(Some(cached)) = state.db.get_chapter(&source, &work_id, chapter_idx) {
            return to_jstring(&mut env, &cached.parsed_json);
        }
    }

    let path = if source == "ao3" {
        format!("/api/v1/ao3/works/{work_id}/chapters/{chapter_idx}")
    } else {
        format!("/api/v1/works/{work_id}/chapters/{chapter_idx}")
    };
    let base_url = state.http.base_url();

    let fetched = state.runtime.block_on(state.http.fetch_cached_json(
        &state.db,
        &path,
        "chapters",
        3600 * 24,
        force,
    ));

    match fetched {
        Ok((body, etag)) => {
            let parsed = if source == "ao3" {
                match serde_json::from_str::<Ao3ChapterEnvelope>(&body) {
                    Ok(env_data) => {
                        let fallback_title = format!("Chapter {chapter_idx}");
                        let title = env_data
                            .chapter
                            .title
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or(&fallback_title);
                        let html = env_data
                            .translation
                            .and_then(|t| t.body_html)
                            .or(env_data.chapter.body_html)
                            .unwrap_or_default();
                        parse_ao3_chapter(
                            title,
                            env_data.chapter.summary_html.as_deref(),
                            env_data.chapter.notes_before_html.as_deref(),
                            &html,
                            env_data.chapter.notes_after_html.as_deref(),
                            &base_url,
                        )
                    }
                    Err(e) => {
                        let err_json =
                            serde_json::json!({ "__rust_error": format!("ao3 parse error: {e}") })
                                .to_string();
                        return to_jstring(&mut env, &err_json);
                    }
                }
            } else {
                match serde_json::from_str::<LocalChapterEnvelope>(&body) {
                    Ok(env_data) => {
                        let fallback_title = format!("Chapter {chapter_idx}");
                        let title = env_data
                            .chapter
                            .title
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or(&fallback_title);
                        let html = env_data
                            .translation
                            .and_then(|t| t.body_html)
                            .or(env_data.chapter.html)
                            .unwrap_or_default();
                        parse_chapter_html(title, &html, &env_data.chapter.blocks, &base_url)
                    }
                    Err(e) => {
                        let err_json = serde_json::json!({ "__rust_error": format!("chapter parse error: {e}") })
                            .to_string();
                        return to_jstring(&mut env, &err_json);
                    }
                }
            };

            let out_json = serde_json::to_string(&parsed).unwrap_or_else(|_| "{}".to_string());
            let _ = state.db.put_chapter(
                &source,
                &work_id,
                chapter_idx,
                &parsed.title,
                &out_json,
                etag.as_deref(),
            );
            to_jstring(&mut env, &out_json)
        }
        Err(e) => {
            let err_json = serde_json::json!({ "__rust_error": e.to_string() }).to_string();
            to_jstring(&mut env, &err_json)
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_luthesca_mobile_core_rust_RustBackendBridge_nativeGetCachedChapter(
    mut env: JNIEnv,
    _class: JClass,
    source: JString,
    work_id: JString,
    chapter_idx: jint,
) -> jstring {
    let Some(state) = BACKEND.get() else {
        return std::ptr::null_mut();
    };
    let source = get_str(&mut env, source);
    let work_id = get_str(&mut env, work_id);
    match state.db.get_chapter(&source, &work_id, chapter_idx) {
        Ok(Some(entry)) => to_jstring(&mut env, &entry.parsed_json),
        _ => std::ptr::null_mut(),
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_luthesca_mobile_core_rust_RustBackendBridge_nativeInvalidatePrefix(
    mut env: JNIEnv,
    _class: JClass,
    prefix: JString,
) -> jlong {
    let Some(state) = BACKEND.get() else {
        return 0;
    };
    let prefix = get_str(&mut env, prefix);
    state.db.invalidate_prefix(&prefix).unwrap_or(0) as jlong
}

#[no_mangle]
pub extern "system" fn Java_dev_luthesca_mobile_core_rust_RustBackendBridge_nativeCacheStats(
    mut env: JNIEnv,
    _class: JClass,
) -> jstring {
    let Some(state) = BACKEND.get() else {
        return to_jstring(
            &mut env,
            r#"{"http_entries":0,"chapter_entries":0,"total_bytes":0,"http_bytes":0,"chapter_bytes":0}"#,
        );
    };
    match state.db.stats() {
        Ok(stats) => to_jstring(
            &mut env,
            &serde_json::to_string(&stats).unwrap_or_else(|_| "{}".to_string()),
        ),
        Err(_) => to_jstring(
            &mut env,
            r#"{"http_entries":0,"chapter_entries":0,"total_bytes":0,"http_bytes":0,"chapter_bytes":0}"#,
        ),
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_luthesca_mobile_core_rust_RustBackendBridge_nativeClearCache(
    mut env: JNIEnv,
    _class: JClass,
    category: JString,
) -> jlong {
    let Some(state) = BACKEND.get() else {
        return 0;
    };
    let category = get_str(&mut env, category);
    state.db.clear(&category).unwrap_or(0) as jlong
}

#[no_mangle]
pub extern "system" fn Java_dev_luthesca_mobile_core_rust_RustBackendBridge_nativePruneCache(
    _env: JNIEnv,
    _class: JClass,
) -> jlong {
    let Some(state) = BACKEND.get() else {
        return 0;
    };
    state.db.prune().unwrap_or(0) as jlong
}

#[cfg(test)]
mod tests {
    use super::cache::CacheDb;
    use super::parser::{parse_ao3_chapter, parse_chapter_html, BlockAnchor};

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
            BlockAnchor { block_idx: 10, char_offset: 0 },
            BlockAnchor { block_idx: 11, char_offset: 12 },
        ];
        let parsed = parse_chapter_html("Ch 1", html, &anchors, "https://books.example/");
        assert_eq!(parsed.blocks.len(), 7);
        assert_eq!(parsed.blocks[0].kind, "heading");
        assert_eq!(parsed.blocks[0].block_idx, 10);
        assert_eq!(parsed.blocks[1].kind, "paragraph");
        assert_eq!(parsed.blocks[1].block_idx, 11);
        assert!(parsed.blocks[1].spans.iter().any(|s| s.bold));
        assert!(parsed.blocks[1].spans.iter().any(|s| s.italic));
        assert_eq!(parsed.blocks[2].kind, "image");
        assert_eq!(parsed.blocks[2].image_url, "https://books.example/api/v1/works/w1/resources/a.jpg");
        assert_eq!(parsed.blocks[3].kind, "blockquote");
        assert_eq!(parsed.blocks[4].kind, "hr");
        assert_eq!(parsed.blocks[5].kind, "list_item");
        assert_eq!(parsed.blocks[5].bullet, "•");
    }

    #[test]
    fn parses_ao3_chapter_with_notes_and_summary() {
        let parsed = parse_ao3_chapter(
            "Opening",
            Some("<p>A short summary.</p>"),
            Some("<p>Author note before.</p>"),
            "<p>Main story <em>begins</em> here.</p>",
            Some("<p>Thanks for reading!</p>"),
            "https://books.example",
        );
        assert!(parsed.blocks.iter().any(|b| b.kind == "blockquote" && b.text.contains("short summary")));
        assert!(parsed.blocks.iter().any(|b| b.kind == "paragraph" && b.text.contains("Main story begins here.")));
        assert!(parsed.blocks.iter().any(|b| b.kind == "blockquote" && b.text.contains("Thanks for reading!")));
    }

    #[test]
    fn sqlite_cache_roundtrip_and_stats() {
        let db = CacheDb::open_in_memory().expect("open memory db");
        db.put_http("k1", "catalog", r#"{"ok":true}"#, Some("\"etag-1\""), 300)
            .expect("put http");
        let got = db.get_http("k1").expect("get").expect("exists");
        assert_eq!(got.body, r#"{"ok":true}"#);
        assert_eq!(got.etag.as_deref(), Some("\"etag-1\""));

        db.put_chapter("local", "w1", 1, "Ch 1", r#"{"blocks":[]}"#, Some("\"c1\""))
            .expect("put chapter");
        let ch = db.get_chapter("local", "w1", 1).expect("get ch").expect("exists");
        assert_eq!(ch.title, "Ch 1");

        let stats = db.stats().expect("stats");
        assert_eq!(stats.http_entries, 1);
        assert_eq!(stats.chapter_entries, 1);
        assert!(stats.total_bytes > 0);

        let cleared = db.clear("all").expect("clear");
        assert_eq!(cleared, 2);
    }
}
