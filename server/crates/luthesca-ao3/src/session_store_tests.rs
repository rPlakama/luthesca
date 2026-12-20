use std::sync::Arc;

use super::*;
use crate::crypto::sha256_hex;

/// Test cipher that actually obscures the plaintext so at-rest checks are meaningful.
struct HexTestCipher;

impl SecretCipher for HexTestCipher {
    fn encrypt(&self, aad: &[u8], plaintext: &str) -> Result<String> {
        use std::fmt::Write as _;
        let mut out = format!("hex:{}:", sha256_hex(aad));
        for byte in plaintext.bytes() {
            let _ = write!(out, "{:02x}", byte ^ 0x5a);
        }
        Ok(out)
    }

    fn decrypt(&self, aad: &[u8], ciphertext: &str) -> Result<String> {
        let prefix = format!("hex:{}:", sha256_hex(aad));
        let body = ciphertext
            .strip_prefix(&prefix)
            .ok_or_else(|| Ao3Error::Crypto("test cipher AAD mismatch".into()))?;
        let mut bytes = Vec::with_capacity(body.len() / 2);
        for pair in body.as_bytes().as_chunks::<2>().0 {
            let hi = (pair[0] as char).to_digit(16).unwrap_or(0);
            let lo = (pair[1] as char).to_digit(16).unwrap_or(0);
            bytes.push(((hi << 4) | lo) as u8 ^ 0x5a);
        }
        String::from_utf8(bytes)
            .map_err(|err| Ao3Error::Crypto(format!("test cipher decode: {err}")))
    }
}

fn sample_session() -> StoredSession {
    StoredSession::new("Mozilla/5.0 (Linux; Android 15) Mobile Safari/537.36")
        .with_cookies(vec![
            SessionCookie::new("_otwarchive_session", "sess-secret", ".archiveofourown.org")
                .with_http_only(true)
                .with_secure(true)
                .with_expires(Some(now_secs() + 3_600)),
            SessionCookie::new("cf_clearance", "cf-secret", ".archiveofourown.org")
                .with_http_only(true)
                .with_secure(true),
        ])
        .with_csrf_token("csrf-secret")
        .with_authenticated(true)
}

#[test]
fn schema_serialization_matches_contract() {
    let session = sample_session();
    let value = serde_json::to_value(&session).unwrap();
    let object = value.as_object().unwrap();
    assert!(object.contains_key("user_agent"));
    assert!(object.contains_key("cookies"));
    assert!(object.contains_key("csrf_token"));
    assert!(object.contains_key("is_authenticated"));
    assert!(object.contains_key("updated_at"));
    assert_eq!(object["user_agent"], session.user_agent);
    assert!(object["updated_at"].as_str().unwrap().ends_with('Z'));

    let cookie = object["cookies"][0].as_object().unwrap();
    for key in [
        "name",
        "value",
        "domain",
        "path",
        "expires",
        "http_only",
        "secure",
    ] {
        assert!(cookie.contains_key(key), "missing cookie field {key}");
    }
    assert_eq!(cookie["http_only"], true);
    assert_eq!(cookie["secure"], true);

    let decoded: StoredSession = serde_json::from_value(value).unwrap();
    assert_eq!(decoded, session);
}

#[test]
fn cookie_matching_and_debug_redaction() {
    let session = sample_session();
    let header = session
        .cookie_header_for("archiveofourown.org", "/works/1", true)
        .unwrap();
    assert!(header.contains("_otwarchive_session=sess-secret"));
    assert!(header.contains("cf_clearance=cf-secret"));
    assert!(
        session
            .cookie_header_for("archiveofourown.gay", "/", false)
            .is_none()
    );

    let debug_cookie = format!("{:?}", session.cookies[0]);
    assert!(!debug_cookie.contains("sess-secret"));
    let debug_session = format!("{session:?}");
    assert!(!debug_session.contains("csrf-secret"));
    assert!(!debug_session.contains("sess-secret"));
}

#[test]
fn parses_webview_cookie_json_aliases() {
    let raw = r#"[
        {"name":"_otwarchive_session","value":"s1","domain":".archiveofourown.org",
         "path":"/","expires":1893456000.75,"httpOnly":true,"secure":true},
        {"name":"user_credentials","value":"1","host":"archiveofourown.org",
         "expirationDate":"1893456000","isHttpOnly":true,"isSecure":true}
    ]"#;
    let cookies = SessionCookie::parse_json_list(raw).unwrap();
    assert_eq!(cookies.len(), 2);
    assert!(cookies[0].http_only);
    assert_eq!(cookies[0].expires, Some(1_893_456_000));
    assert_eq!(cookies[1].domain, "archiveofourown.org");
    assert_eq!(cookies[1].path, "/");
}

#[test]
fn treats_zero_and_negative_cookie_expiry_as_session_cookies() {
    let raw = r#"[
        {"name":"_otwarchive_session","value":"s1","domain":".archiveofourown.org","expires":-1},
        {"name":"user_credentials","value":"1","domain":".archiveofourown.org","expirationDate":0}
    ]"#;
    let cookies = SessionCookie::parse_json_list(raw).unwrap();
    assert_eq!(cookies[0].expires, None);
    assert_eq!(cookies[1].expires, None);
    let session = StoredSession::new("UA").with_cookies(cookies);
    assert_eq!(session.active_cookies().len(), 2);
}

#[test]
fn jar_round_trip_preserves_http_only_metadata() {
    let mut jar = Jar::new();
    jar.apply("_otwarchive_session=s1; Path=/; Domain=.archiveofourown.org; HttpOnly; Secure");
    let session = StoredSession::from_jar(
        "UA/1",
        &jar,
        "archiveofourown.org",
        true,
        Some("tok".into()),
        true,
    );
    assert_eq!(session.cookies.len(), 1);
    assert!(session.cookies[0].http_only);
    assert!(session.cookies[0].secure);
    assert_eq!(session.to_jar().get("_otwarchive_session"), Some("s1"));
}

#[tokio::test]
async fn persists_encrypted_and_isolated_per_account() {
    let db = Ao3Db::open_in_memory().await.unwrap();
    let cipher = Arc::new(HexTestCipher);
    let store = SessionStore::from_db(&db, cipher);
    let session = sample_session();

    store.save(7, &session).await.unwrap();
    let loaded = store.load(7).await.unwrap().unwrap();
    assert_eq!(loaded, session);
    assert!(loaded.cookies[0].http_only);
    assert_eq!(loaded.user_agent, session.user_agent);

    let (raw,): (String,) =
        sqlx::query_as("SELECT state_enc FROM ao3_session_store WHERE account_id = ?")
            .bind(7)
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert!(!raw.contains("sess-secret"));
    assert!(!raw.contains("cf-secret"));

    assert!(store.load(8).await.unwrap().is_none());
    assert_eq!(store.list_account_ids().await.unwrap(), vec![7]);
    assert!(store.delete(7).await.unwrap());
    assert!(!store.exists(7).await.unwrap());
}

#[tokio::test]
async fn upsert_and_concurrent_writes_are_thread_safe() {
    let db = Ao3Db::open_in_memory().await.unwrap();
    let cipher = Arc::new(HexTestCipher);
    let store = SessionStore::from_db(&db, cipher);

    let updated = store
        .upsert(1, |existing| {
            let mut next = existing.unwrap_or_else(|| StoredSession::new("UA"));
            next.set_cookie(SessionCookie::new("a", "1", "archiveofourown.org"));
            Ok(next)
        })
        .await
        .unwrap();
    assert_eq!(updated.cookie("a").map(|c| c.value.as_str()), Some("1"));

    let mut handles = Vec::new();
    for account in 10..18 {
        let store = store.clone();
        handles.push(tokio::spawn(async move {
            let session = StoredSession::new(format!("UA/{account}"));
            store.save(account, &session).await
        }));
    }
    for handle in handles {
        handle.await.unwrap().unwrap();
    }
    for account in 10..18 {
        let loaded = store.load(account).await.unwrap().unwrap();
        assert_eq!(loaded.user_agent, format!("UA/{account}"));
    }
}
