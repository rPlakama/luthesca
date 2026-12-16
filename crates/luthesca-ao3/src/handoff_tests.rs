use super::*;
use serde_json::json;

#[test]
fn parses_direct_stored_session_payload() {
    let payload = json!({
        "user_agent": "Mozilla/5.0 Test Browser",
        "cookies": [
            {"name":"_otwarchive_session","value":"sess-1","domain":".archiveofourown.org","path":"/","expires":1893456000,"http_only":true,"secure":true},
            {"name":"user_credentials","value":"1","domain":".archiveofourown.org","path":"/","expires":null,"http_only":true,"secure":true},
            {"name":"cf_clearance","value":"cf-1","domain":".archiveofourown.org","path":"/","expires":null,"http_only":false,"secure":true}
        ],
        "csrf_token": "csrf-1",
        "is_authenticated": true,
        "updated_at": "2026-12-16T00:00:00Z",
        "username_hint": "alice",
        "source": "extension"
    });
    let req = parse_handoff_payload(&payload).unwrap();
    assert_eq!(req.session.user_agent, "Mozilla/5.0 Test Browser");
    assert_eq!(req.session.cookies.len(), 3);
    assert_eq!(req.session.csrf_token.as_deref(), Some("csrf-1"));
    assert!(req.session.is_authenticated);
    assert_eq!(req.username_hint.as_deref(), Some("alice"));
    assert_eq!(req.source, HandoffSource::Extension);
}

#[test]
fn parses_copy_as_curl_command_with_http_only_cookies() {
    let raw = r#"curl 'https://archiveofourown.org/works/123?view_adult=true' \
      -H 'accept: text/html,application/xhtml+xml' \
      -H 'cookie: _otwarchive_session=sess-curl; user_credentials=1; cf_clearance=cf-curl; _ga=ignored' \
      -H 'user-agent: Mozilla/5.0 (X11; Linux x86_64) Firefox/140.0' \
      --compressed"#;
    let req = parse_handoff_text(raw, Some("bob".into()), None).unwrap();
    assert_eq!(req.source, HandoffSource::Curl);
    assert_eq!(
        req.session.user_agent,
        "Mozilla/5.0 (X11; Linux x86_64) Firefox/140.0"
    );
    assert_eq!(req.username_hint.as_deref(), Some("bob"));
    let session = req.session.cookie("_otwarchive_session").unwrap();
    assert_eq!(session.value, "sess-curl");
    assert_eq!(session.domain, ".archiveofourown.org");
    assert!(session.http_only);
    assert!(session.secure);
    assert!(req.session.cookie("cf_clearance").is_some());
    assert!(req.session.to_jar().is_complete());
}

#[test]
fn parses_firefox_curl_with_ansi_and_cookie_flag() {
    let raw = "curl.exe \"https://archiveofourown.org/\" -H 'User-Agent: Firefox/141' -b $'_otwarchive_session=a\\x2db; user_credentials=1'";
    let req = parse_handoff_payload(&json!({"curl_command": raw})).unwrap();
    assert_eq!(req.session.user_agent, "Firefox/141");
    assert_eq!(
        req.session
            .cookie("_otwarchive_session")
            .map(|c| c.value.as_str()),
        Some("a-b")
    );
}

#[test]
fn rejects_non_ao3_curl_and_incomplete_sessions() {
    assert!(parse_handoff_text("curl https://evil.example/ -H 'cookie: a=b'", None, None).is_err());
    assert!(parse_handoff_text("Cookie: _otwarchive_session=only-session", None, None).is_err());
    assert!(parse_handoff_payload(&json!({"user_agent":"UA","cookies":[]})).is_err());
}

#[test]
fn parses_netscape_export_with_metadata() {
    let raw = "# Netscape HTTP Cookie File\n#HttpOnly_.archiveofourown.org\tTRUE\t/\tTRUE\t1893456000\t_otwarchive_session\tsess-n\n.archiveofourown.org\tTRUE\t/\tTRUE\t0\tuser_credentials\t1\n.evil.example\tTRUE\t/\tTRUE\t0\tbad\tx\n";
    let req = parse_handoff_text(raw, None, None).unwrap();
    assert_eq!(req.session.cookies.len(), 2);
    assert!(req.session.cookies[0].http_only);
    assert_eq!(req.session.cookies[0].expires, Some(1_893_456_000));
}

#[test]
fn shell_word_split_handles_quotes_and_continuations() {
    let words = split_shell_words("curl \\\n 'https://a' \"x y\" $'a\\'b'").unwrap();
    assert_eq!(words, vec!["curl", "https://a", "x y", "a'b"]);
}

#[test]
fn parses_wrapped_extension_camel_case_payload() {
    let payload = json!({
        "source": "extension",
        "username_hint": "carol",
        "session": {
            "userAgent": "Mozilla/5.0 Extension",
            "csrfToken": "csrf-ext",
            "isAuthenticated": true,
            "cookies": [
                {"name": "_otwarchive_session", "value": "sess-ext", "domain": ".archiveofourown.org", "httpOnly": true, "secure": true},
                {"name": "user_credentials", "value": "1", "domain": ".archiveofourown.org", "httpOnly": true, "secure": true}
            ]
        }
    });
    let req = parse_handoff_payload(&payload).unwrap();
    assert_eq!(req.session.user_agent, "Mozilla/5.0 Extension");
    assert_eq!(req.session.csrf_token.as_deref(), Some("csrf-ext"));
    assert!(req.session.is_authenticated);
    assert_eq!(req.username_hint.as_deref(), Some("carol"));
    assert_eq!(req.source, HandoffSource::Extension);
    assert!(req.session.to_jar().is_complete());
}

#[test]
fn parses_compressed_before_url_and_case_insensitive_cookie_header() {
    let raw = "curl --compressed 'https://archiveofourown.org/' -H 'COOKIE: _otwarchive_session=abc; user_credentials=1' -A 'Test/1'";
    let req = parse_handoff_text(raw, None, None).unwrap();
    assert_eq!(req.session.user_agent, "Test/1");
    assert_eq!(
        req.session
            .cookie("_otwarchive_session")
            .map(|c| c.value.as_str()),
        Some("abc")
    );
    let header = parse_handoff_text(
        "cookie: _otwarchive_session=abc; user_credentials=1",
        None,
        None,
    )
    .unwrap();
    assert!(header.session.to_jar().is_complete());
}

#[test]
fn rejects_curl_without_ao3_url() {
    assert!(
        parse_handoff_text(
            "curl -H 'cookie: _otwarchive_session=x; user_credentials=1'",
            None,
            None
        )
        .is_err()
    );
}
