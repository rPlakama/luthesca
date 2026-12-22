pub mod cache;
pub mod fingerprint;
pub mod http;
pub mod parser;

use std::sync::Arc;

use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jint, jlong, jstring, JNI_TRUE};
use jni::JNIEnv;
use once_cell::sync::OnceCell;
use serde::{Deserialize, Serialize};
use tokio::runtime::{Builder, Runtime};

use crate::cache::CacheDb;
use crate::http::{FetchOutcome, HttpError, NativeHttpClient};
use crate::parser::{parse_ao3_chapter, parse_chapter_html, BlockAnchor, ParsedChapter};

struct BackendState {
    runtime: Runtime,
    db: Arc<CacheDb>,
    http: Arc<NativeHttpClient>,
}

static BACKEND: OnceCell<BackendState> = OnceCell::new();

fn init_backend(db_path: &str, base_url: &str, api_key: &str) -> Result<(), String> {
    if let Some(state) = BACKEND.get() {
        state.http.update_auth(base_url, api_key);
        let scope = state.http.cache_scope();
        let _ = state.db.set_active_scope(&scope);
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
    // Clear both SQLite caches when the persisted scope differs from the credentials
    // this process is starting with (e.g. the account changed between app launches).
    let scope = http.cache_scope();
    let _ = db.set_active_scope(&scope);
    let _ = BACKEND.set(BackendState { runtime, db, http });
    Ok(())
}

fn get_str(env: &mut JNIEnv, s: JString) -> String {
    env.get_string(&s).map(|js| js.into()).unwrap_or_default()
}

fn to_jstring(env: &mut JNIEnv, s: &str) -> jstring {
    env.new_string(s)
        .map(|js| js.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

/// Structured JNI result envelope shared by the JSON-fetch and chapter-fetch entry
/// points: `{"body": "...", "http_status": 200, "is_stale": false, ...}`.
///
/// * `body` is the usable payload: raw JSON for `nativeFetchJson`, serialized
///   [`ParsedChapter`] for `nativeFetchAndParseChapter`. On hard HTTP errors it carries the
///   server's error body so Kotlin can surface `HttpException` with the server message.
/// * `is_stale` is `true` when `body` came from a stale cache (offline fallback or a
///   transient 5xx/429 response) and must still be treated as usable content.
#[derive(Debug, Serialize)]
struct JniEnvelope {
    #[serde(skip_serializing_if = "Option::is_none")]
    body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    etag: Option<String>,
    http_status: u16,
    is_stale: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error_kind: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    retry_after_secs: Option<u64>,
}

impl JniEnvelope {
    fn ok(body: String, http_status: u16, is_stale: bool, etag: Option<String>) -> Self {
        Self {
            body: Some(body),
            etag,
            http_status,
            is_stale,
            error: None,
            error_kind: None,
            retry_after_secs: None,
        }
    }

    fn error(
        http_status: u16,
        kind: &'static str,
        message: impl Into<String>,
        retry_after_secs: Option<u64>,
    ) -> Self {
        Self {
            body: None,
            etag: None,
            http_status,
            is_stale: false,
            error: Some(message.into()),
            error_kind: Some(kind),
            retry_after_secs,
        }
    }

    fn not_initialized() -> Self {
        Self::error(0, "not_initialized", "backend not initialized", None)
    }

    fn from_http_error(err: &HttpError) -> Self {
        match err {
            HttpError::NotConfigured => {
                Self::error(0, "not_configured", "server not configured", None)
            }
            HttpError::Network(net_err) => {
                Self::error(0, "network", format!("network error: {net_err}"), None)
            }
            HttpError::Cache(cache_err) => {
                Self::error(0, "cache", format!("cache error: {cache_err}"), None)
            }
            HttpError::Status {
                status,
                body,
                retry_after_secs,
            } => {
                // Keep the server's error body so Kotlin can build a Retrofit
                // `HttpException` and reuse the existing error-envelope formatting.
                let mut envelope = Self::error(
                    *status,
                    "http_status",
                    format!("http status {status}"),
                    *retry_after_secs,
                );
                if !body.is_empty() {
                    envelope.body = Some(body.clone());
                }
                envelope
            }
        }
    }

    fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| {
            r#"{"http_status":0,"is_stale":false,"error":"serialize error","error_kind":"internal"}"#
                .to_string()
        })
    }
}

/// Returns `(is_ao3, prefer_original)` for a cache source tag.
///
/// `local` / `ao3` request the translated chapter when available; the `_orig` variants
/// (`local_orig` / `ao3_orig`) request the original-language chapter and are cached under
/// their own source key so both variants can coexist in the chapter cache.
fn source_flags(source: &str) -> (bool, bool) {
    let prefer_original = matches!(source, "local_orig" | "ao3_orig");
    let is_ao3 = matches!(source, "ao3" | "ao3_orig");
    (is_ao3, prefer_original)
}

fn chapter_path(is_ao3: bool, work_id: &str, chapter_idx: i32) -> String {
    if is_ao3 {
        format!("/api/v1/ao3/works/{work_id}/chapters/{chapter_idx}")
    } else {
        format!("/api/v1/works/{work_id}/chapters/{chapter_idx}")
    }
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

fn non_blank(value: Option<String>) -> Option<String> {
    value.filter(|text| !text.trim().is_empty())
}

/// Parses a `/api/v1/works/{id}/chapters/{idx}` envelope into blocks, selecting the
/// translated body when available unless `prefer_original` is set.
fn parse_local_chapter_envelope(
    body: &str,
    prefer_original: bool,
    base_url: &str,
    chapter_idx: i32,
) -> Result<ParsedChapter, String> {
    let env_data: LocalChapterEnvelope =
        serde_json::from_str(body).map_err(|e| format!("chapter parse error: {e}"))?;
    let fallback_title = format!("Chapter {chapter_idx}");
    let title = env_data
        .chapter
        .title
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&fallback_title);
    let original = env_data.chapter.html.unwrap_or_default();
    let html = if prefer_original {
        original
    } else {
        non_blank(env_data.translation.and_then(|t| t.body_html)).unwrap_or(original)
    };
    Ok(parse_chapter_html(
        title,
        &html,
        &env_data.chapter.blocks,
        base_url,
    ))
}

/// Parses a `/api/v1/ao3/works/{id}/chapters/{idx}` envelope into blocks, selecting the
/// translated body when available unless `prefer_original` is set.
fn parse_ao3_chapter_envelope(
    body: &str,
    prefer_original: bool,
    base_url: &str,
    chapter_idx: i32,
) -> Result<ParsedChapter, String> {
    let env_data: Ao3ChapterEnvelope =
        serde_json::from_str(body).map_err(|e| format!("ao3 parse error: {e}"))?;
    let fallback_title = format!("Chapter {chapter_idx}");
    let title = env_data
        .chapter
        .title
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&fallback_title);
    let original = env_data.chapter.body_html.unwrap_or_default();
    let html = if prefer_original {
        original
    } else {
        non_blank(env_data.translation.and_then(|t| t.body_html)).unwrap_or(original)
    };
    Ok(parse_ao3_chapter(
        title,
        env_data.chapter.summary_html.as_deref(),
        env_data.chapter.notes_before_html.as_deref(),
        &html,
        env_data.chapter.notes_after_html.as_deref(),
        base_url,
    ))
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
        // Credentials can change transiently while the UI probes a candidate server/key
        // (ConnectScreen). Only `syncAuth` on a confirmed account change (or a fresh
        // `nativeInit` with a different persisted scope) clears cached data, so a failed
        // probe never evicts the signed-in account's cache. Cache keys are scoped by
        // (server_origin, account_fingerprint) either way, so rows never cross accounts.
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
        return to_jstring(&mut env, &JniEnvelope::not_initialized().to_json());
    };
    let path = get_str(&mut env, path);
    let category = get_str(&mut env, category);
    let force = force_refresh == JNI_TRUE;
    let res = state.runtime.block_on(
        state
            .http
            .fetch_cached_json(&state.db, &path, &category, ttl_secs, force),
    );
    let envelope = match res {
        Ok(FetchOutcome {
            body,
            etag,
            http_status,
            is_stale,
        }) => JniEnvelope::ok(body, http_status, is_stale, etag),
        Err(err) => JniEnvelope::from_http_error(&err),
    };
    to_jstring(&mut env, &envelope.to_json())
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
        let scope = state.http.cache_scope();
        let etag_opt = if etag.is_empty() {
            None
        } else {
            Some(etag.as_str())
        };
        let _ = state.db.put_chapter(
            &scope,
            &source,
            &work_id,
            chapter_idx,
            &parsed.title,
            &out_json,
            etag_opt,
        );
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
        return to_jstring(&mut env, &JniEnvelope::not_initialized().to_json());
    };
    let source = get_str(&mut env, source);
    let work_id = get_str(&mut env, work_id);
    let force = force_refresh == JNI_TRUE;
    let (is_ao3, prefer_original) = source_flags(&source);
    let scope = state.http.cache_scope();

    if !force {
        if let Ok(Some(cached)) = state.db.get_chapter(&scope, &source, &work_id, chapter_idx) {
            let envelope = JniEnvelope::ok(cached.parsed_json, 200, false, cached.etag);
            return to_jstring(&mut env, &envelope.to_json());
        }
    }

    let path = chapter_path(is_ao3, &work_id, chapter_idx);
    let base_url = state.http.base_url();

    let fetched = state.runtime.block_on(state.http.fetch_cached_json(
        &state.db,
        &path,
        "chapters",
        3600 * 24,
        force,
    ));

    match fetched {
        Ok(outcome) => {
            let parsed = if is_ao3 {
                parse_ao3_chapter_envelope(&outcome.body, prefer_original, &base_url, chapter_idx)
            } else {
                parse_local_chapter_envelope(&outcome.body, prefer_original, &base_url, chapter_idx)
            };
            let parsed = match parsed {
                Ok(parsed) => parsed,
                Err(message) => {
                    let mut envelope =
                        JniEnvelope::error(outcome.http_status, "parse", message, None);
                    envelope.is_stale = outcome.is_stale;
                    return to_jstring(&mut env, &envelope.to_json());
                }
            };
            let out_json = serde_json::to_string(&parsed).unwrap_or_else(|_| "{}".to_string());
            if !outcome.is_stale {
                let _ = state.db.put_chapter(
                    &scope,
                    &source,
                    &work_id,
                    chapter_idx,
                    &parsed.title,
                    &out_json,
                    outcome.etag.as_deref(),
                );
            }
            let envelope = JniEnvelope::ok(
                out_json,
                outcome.http_status,
                outcome.is_stale,
                outcome.etag,
            );
            to_jstring(&mut env, &envelope.to_json())
        }
        Err(err) => {
            // A failed refresh may still be served from the previously parsed chapter
            // cache, except for auth/permission/not-found responses where stale data
            // would mask revoked access or a deleted work.
            let status = match &err {
                HttpError::Status { status, .. } => *status,
                _ => 0,
            };
            let stale_allowed = !matches!(status, 401 | 403 | 404);
            if stale_allowed {
                if let Ok(Some(cached)) =
                    state.db.get_chapter(&scope, &source, &work_id, chapter_idx)
                {
                    let mut envelope =
                        JniEnvelope::ok(cached.parsed_json, status, true, cached.etag);
                    envelope.error_kind = Some("stale_fallback");
                    return to_jstring(&mut env, &envelope.to_json());
                }
            }
            to_jstring(&mut env, &JniEnvelope::from_http_error(&err).to_json())
        }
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
mod tests;
