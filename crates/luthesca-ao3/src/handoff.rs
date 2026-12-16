//! Parsing and validation for WebView / extension / `Copy as cURL` session handoffs.
//!
//! Track A (native WebView), a Manifest V3 extension, and the WASM fallback all
//! POST a payload to the same handoff endpoint. This module normalizes those
//! shapes into one validated [`StoredSession`] plus an optional username hint.

use serde_json::Value;

use crate::consts;
use crate::error::{Ao3Error, Result};
use crate::session_store::{SessionCookie, StoredSession};
use crate::time::{format_rfc3339, now_secs};

/// Where a handoff payload originated (for diagnostics / response metadata).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandoffSource {
    WebView,
    Extension,
    Curl,
    CookieImport,
    Unknown,
}

impl HandoffSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::WebView => "webview",
            Self::Extension => "extension",
            Self::Curl => "curl",
            Self::CookieImport => "cookie-import",
            Self::Unknown => "unknown",
        }
    }

    fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "webview" | "web_view" | "ao3-auth-webview" | "track-a" => Some(Self::WebView),
            "extension" | "browser-extension" | "manifest-v3" | "mv3" => Some(Self::Extension),
            "curl" | "copy-as-curl" | "copy_as_curl" => Some(Self::Curl),
            "cookie-import" | "cookies" | "cookie" => Some(Self::CookieImport),
            _ => None,
        }
    }
}

/// Normalized handoff request ready for `Ao3Service::handoff_session`.
#[derive(Debug, Clone)]
pub struct HandoffRequest {
    pub session: StoredSession,
    pub username_hint: Option<String>,
    pub source: HandoffSource,
}

/// Parses any supported handoff payload into a validated [`HandoffRequest`].
pub fn parse_handoff_payload(body: &Value) -> Result<HandoffRequest> {
    if let Some(raw) = body.as_str() {
        return parse_handoff_text(raw, None, None);
    }
    let object = body.as_object().ok_or_else(|| {
        Ao3Error::Validation(
            "handoff payload must be a JSON object, a cURL command, or a session string".into(),
        )
    })?;

    let source = object
        .get("source")
        .and_then(Value::as_str)
        .and_then(HandoffSource::parse);
    let username_hint = extract_username_hint(object);

    if let Some(raw) = object
        .get("curl")
        .or_else(|| object.get("curl_command"))
        .or_else(|| object.get("curlCommand"))
        .or_else(|| object.get("raw"))
        .and_then(Value::as_str)
    {
        return parse_handoff_text(raw, username_hint, source);
    }

    if let Some(session_value) = object.get("session") {
        match session_value {
            Value::String(raw) => return parse_handoff_text(raw, username_hint, source),
            Value::Object(_) => {
                return parse_session_object(session_value, username_hint, source);
            }
            _ => {
                return Err(Ao3Error::Validation(
                    "\"session\" must be a session object or a cURL/cookie string".into(),
                ));
            }
        }
    }

    if let Some(cookies_value) = object.get("cookies")
        && cookies_value.is_string()
    {
        let raw = cookies_value.as_str().unwrap_or_default();
        return parse_handoff_text(raw, username_hint, source);
    }

    parse_session_object(body, username_hint, source)
}

/// Parses a raw cURL command, Cookie header, Netscape cookie export, or cookie JSON.
pub fn parse_handoff_text(
    raw: &str,
    username_hint: Option<String>,
    source: Option<HandoffSource>,
) -> Result<HandoffRequest> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Ao3Error::Validation("handoff payload is empty".into()));
    }

    let (session, inferred_source) = if looks_like_curl(trimmed) {
        (
            parse_curl(trimmed, username_hint.as_deref())?,
            HandoffSource::Curl,
        )
    } else if trimmed.starts_with('[') || trimmed.starts_with('{') {
        (parse_cookie_json_text(trimmed)?, HandoffSource::Extension)
    } else if looks_like_netscape(trimmed) {
        (parse_netscape(trimmed)?, HandoffSource::CookieImport)
    } else {
        (
            parse_cookie_header_text(trimmed)?,
            HandoffSource::CookieImport,
        )
    };

    validate_and_normalize(session, username_hint, source.or(Some(inferred_source)))
}

fn extract_username_hint(object: &serde_json::Map<String, Value>) -> Option<String> {
    ["username_hint", "ao3_username", "ao3Username", "username"]
        .iter()
        .find_map(|key| object.get(*key).and_then(Value::as_str))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn parse_session_object(
    value: &Value,
    username_hint: Option<String>,
    source: Option<HandoffSource>,
) -> Result<HandoffRequest> {
    let session: StoredSession = serde_json::from_value(value.clone())
        .map_err(|err| Ao3Error::Validation(format!("invalid session handoff payload: {err}")))?;
    let session = override_session_metadata(session, value);
    // A wrapped payload may carry the username hint inside `session` too.
    let username_hint = username_hint.or_else(|| value.as_object().and_then(extract_username_hint));
    validate_and_normalize(session, username_hint, source)
}

fn override_session_metadata(mut session: StoredSession, value: &Value) -> StoredSession {
    let Some(object) = value.as_object() else {
        return session;
    };
    for key in ["user_agent", "userAgent"] {
        if session.user_agent.trim().is_empty()
            && let Some(ua) = object.get(key).and_then(Value::as_str)
        {
            session.user_agent = ua.trim().to_string();
        }
    }
    for key in ["csrf_token", "csrfToken"] {
        if session.csrf_token.is_none()
            && let Some(token) = object.get(key).and_then(Value::as_str)
        {
            session.csrf_token = Some(token.to_string());
        }
    }
    if !session.is_authenticated
        && let Some(auth) = object
            .get("is_authenticated")
            .or_else(|| object.get("isAuthenticated"))
            .and_then(Value::as_bool)
    {
        session.is_authenticated = auth;
    }
    session
}

fn validate_and_normalize(
    mut session: StoredSession,
    username_hint: Option<String>,
    source: Option<HandoffSource>,
) -> Result<HandoffRequest> {
    let default_domain = ".archiveofourown.org";
    session.cookies.retain_mut(|cookie| {
        cookie.name = cookie.name.trim().to_string();
        cookie.value = cookie.value.trim().to_string();
        if cookie.name.is_empty() || cookie.value.is_empty() {
            return false;
        }
        if cookie.domain.trim().is_empty() {
            cookie.domain = default_domain.to_string();
        } else if !is_ao3_domain(&cookie.domain) {
            return false;
        }
        if cookie.path.trim().is_empty() {
            cookie.path = "/".to_string();
        }
        // Strip CR/LF to prevent header injection through a handoff payload.
        !cookie
            .value
            .chars()
            .any(|ch| ch.is_control() || ch == '\r' || ch == '\n' || ch == ';')
            && !cookie
                .name
                .chars()
                .any(|ch| ch.is_control() || ch.is_whitespace() || ch == ';' || ch == '=')
    });

    if session.cookies.is_empty() {
        return Err(Ao3Error::Validation(
            "no archiveofourown.org cookies found in handoff payload".into(),
        ));
    }

    let jar = session.to_jar();
    if !jar.is_complete() {
        return Err(Ao3Error::Validation(
            "handoff session is missing _otwarchive_session or user_credentials for archiveofourown.org"
                .into(),
        ));
    }

    session.user_agent = session.user_agent.trim().to_string();
    if session.user_agent.is_empty() {
        session.user_agent = consts::USER_AGENT.to_string();
    }
    if session.updated_at.trim().is_empty() {
        session.updated_at = format_rfc3339(now_secs());
    }
    session.csrf_token = session
        .csrf_token
        .as_deref()
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .map(str::to_string);

    Ok(HandoffRequest {
        session,
        username_hint,
        source: source.unwrap_or(HandoffSource::Unknown),
    })
}

fn parse_cookie_json_text(raw: &str) -> Result<StoredSession> {
    if let Ok(mut session) = serde_json::from_str::<StoredSession>(raw) {
        session = override_session_metadata(
            session,
            &serde_json::from_str::<Value>(raw).unwrap_or(Value::Null),
        );
        return Ok(session);
    }
    let cookies = SessionCookie::parse_json_list(raw)?;
    let mut session = StoredSession::new(consts::USER_AGENT).with_cookies(cookies);
    session.is_authenticated = true;
    Ok(session)
}

fn looks_like_curl(text: &str) -> bool {
    let first = text
        .lines()
        .next()
        .unwrap_or_default()
        .trim()
        .trim_start_matches('$')
        .split_whitespace()
        .next()
        .unwrap_or_default();
    first.eq_ignore_ascii_case("curl") || first.eq_ignore_ascii_case("curl.exe")
}

fn looks_like_netscape(text: &str) -> bool {
    text.lines().any(|line| {
        let trimmed = line.trim();
        trimmed.starts_with("# Netscape")
            || trimmed.starts_with("# HTTP Cookie File")
            || trimmed.split('\t').count() >= 7
    })
}

fn parse_curl(raw: &str, username_hint: Option<&str>) -> Result<StoredSession> {
    let words = split_shell_words(raw)?;
    let mut header_cookie: Option<String> = None;
    let mut cookie_arg: Option<String> = None;
    let mut user_agent: Option<String> = None;
    let mut url: Option<String> = None;

    let mut index = 0usize;
    while index < words.len() {
        let word = &words[index];
        let next_value = |index: &mut usize| -> Option<String> {
            *index += 1;
            words.get(*index).cloned()
        };
        if word.eq_ignore_ascii_case("curl") || word.eq_ignore_ascii_case("curl.exe") {
            index += 1;
            continue;
        }
        if let Some(value) = option_inline(word, "-H", "--header") {
            apply_header_value(value, &mut header_cookie, &mut user_agent);
        } else if matches!(word.as_str(), "-H" | "--header") {
            if let Some(value) = next_value(&mut index) {
                apply_header_value(&value, &mut header_cookie, &mut user_agent);
            }
        } else if let Some(value) = option_inline(word, "-b", "--cookie") {
            cookie_arg = Some(value.to_string());
        } else if matches!(word.as_str(), "-b" | "--cookie") {
            cookie_arg = next_value(&mut index);
        } else if let Some(value) = option_inline(word, "-A", "--user-agent") {
            user_agent = Some(value.to_string());
        } else if matches!(word.as_str(), "-A" | "--user-agent") {
            user_agent = next_value(&mut index);
        } else if let Some(value) = option_inline(word, "", "--url") {
            url = Some(value.to_string());
        } else if word == "--url" {
            url = next_value(&mut index);
        } else if word.starts_with("http://") || word.starts_with("https://") {
            if url.is_none() {
                url = Some(word.clone());
            }
        } else if option_takes_value(word) {
            // Skip the option's value without misreading it as the URL.
            if !word.contains('=') {
                let _ = next_value(&mut index);
            }
        }
        index += 1;
    }

    let url = url
        .ok_or_else(|| Ao3Error::Validation("cURL command did not include a request URL".into()))?;
    let parsed = reqwest::Url::parse(&url)
        .map_err(|_| Ao3Error::Validation("cURL command contains an invalid request URL".into()))?;
    let host = parsed.host_str().unwrap_or_default();
    if !is_ao3_domain(host) {
        return Err(Ao3Error::Validation(
            "cURL command must target archiveofourown.org (or an official AO3 host)".into(),
        ));
    }

    let cookie_text = header_cookie.or(cookie_arg).ok_or_else(|| {
        Ao3Error::Validation(
            "cURL command did not include a Cookie header or -b/--cookie value".into(),
        )
    })?;
    let domain = cookie_domain_for_host(host);
    let secure = url.starts_with("https://");
    let cookies = cookies_from_header(&cookie_text, &domain, secure)?;
    if cookies.is_empty() {
        return Err(Ao3Error::Validation(
            "cURL Cookie header contained no usable cookies".into(),
        ));
    }
    let mut session =
        StoredSession::new(user_agent.unwrap_or_else(|| consts::USER_AGENT.to_string()))
            .with_cookies(cookies)
            .with_authenticated(true);
    if let Some(hint) = username_hint {
        // Username is not part of the session schema; callers pass it separately.
        let _ = hint;
    }
    session.updated_at = format_rfc3339(now_secs());
    Ok(session)
}

fn option_inline<'a>(word: &'a str, short: &str, long: &str) -> Option<&'a str> {
    if let Some(rest) = word.strip_prefix(long).and_then(|r| r.strip_prefix('=')) {
        return Some(rest);
    }
    if !short.is_empty()
        && let Some(rest) = word.strip_prefix(short)
        && !rest.is_empty()
        && !rest.starts_with('=')
    {
        return Some(rest);
    }
    None
}

fn option_takes_value(word: &str) -> bool {
    matches!(
        word,
        "-X" | "--request"
            | "-e"
            | "--referer"
            | "-d"
            | "--data"
            | "--data-raw"
            | "--data-binary"
            | "-o"
            | "--output"
            | "--connect-timeout"
            | "-m"
            | "--max-time"
            | "--resolve"
            | "--retry"
            | "-x"
            | "--proxy"
            | "--cacert"
            | "--cert"
            | "--key"
            | "--interface"
            | "--limit-rate"
            | "--cookie-jar"
            | "-c"
    ) || word.starts_with("--data=")
        || word.starts_with("--request=")
}

fn apply_header_value(
    header: &str,
    header_cookie: &mut Option<String>,
    user_agent: &mut Option<String>,
) {
    let Some((name, value)) = header.split_once(':') else {
        return;
    };
    let name = name.trim();
    if name.eq_ignore_ascii_case("cookie") {
        *header_cookie = Some(value.trim().to_string());
    } else if name.eq_ignore_ascii_case("user-agent") {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            *user_agent = Some(trimmed.to_string());
        }
    }
}

fn cookies_from_header(header: &str, domain: &str, secure: bool) -> Result<Vec<SessionCookie>> {
    let mut cookies: Vec<SessionCookie> = Vec::new();
    for part in header.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let Some((name, value)) = part.split_once('=') else {
            continue;
        };
        let name = name.trim();
        let value = value.trim().trim_matches('"');
        if name.is_empty() || value.is_empty() {
            continue;
        }
        if name
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace() || ch == '=')
        {
            return Err(Ao3Error::Validation(
                "Cookie header contains an invalid cookie name".into(),
            ));
        }
        if value.chars().any(|ch| ch.is_control()) {
            return Err(Ao3Error::Validation(
                "Cookie header contains control characters".into(),
            ));
        }
        let http_only = matches!(
            name,
            consts::SESSION_COOKIE | consts::CREDENTIALS_COOKIE | consts::REMEMBER_COOKIE
        );
        let cookie = SessionCookie::new(name, value, domain)
            .with_path("/")
            .with_http_only(http_only)
            .with_secure(secure);
        if let Some(existing) = cookies.iter_mut().find(|c| c.name == name) {
            *existing = cookie;
        } else {
            cookies.push(cookie);
        }
    }
    Ok(cookies)
}

fn strip_cookie_header_prefix(line: &str) -> Option<&str> {
    let (name, rest) = line.split_once(':')?;
    name.trim()
        .eq_ignore_ascii_case("cookie")
        .then(|| rest.trim())
}

fn parse_cookie_header_text(raw: &str) -> Result<StoredSession> {
    let mut cookies = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let body = strip_cookie_header_prefix(trimmed).unwrap_or(trimmed);
        let parsed = cookies_from_header(body, ".archiveofourown.org", true)?;
        for cookie in parsed {
            if let Some(existing) = cookies
                .iter_mut()
                .find(|c: &&mut SessionCookie| c.name == cookie.name)
            {
                *existing = cookie;
            } else {
                cookies.push(cookie);
            }
        }
    }
    if cookies.is_empty() {
        return Err(Ao3Error::Validation(
            "no archiveofourown.org cookies found in handoff payload".into(),
        ));
    }
    Ok(StoredSession::new(consts::USER_AGENT)
        .with_cookies(cookies)
        .with_authenticated(true))
}

fn parse_netscape(raw: &str) -> Result<StoredSession> {
    let mut cookies = Vec::new();
    for raw_line in raw.lines() {
        let mut line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let http_only = if let Some(rest) = line.strip_prefix("#HttpOnly_") {
            line = rest;
            true
        } else if line.starts_with('#') {
            continue;
        } else {
            false
        };
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 7 {
            continue;
        }
        let domain = cols[0].trim();
        if !is_ao3_domain(domain) {
            continue;
        }
        let name = cols[5].trim();
        let value = cols[6].trim();
        if name.is_empty() || value.is_empty() {
            continue;
        }
        let expires = cols[4].trim().parse::<i64>().ok().filter(|ts| *ts > 0);
        let cookie = SessionCookie::new(name, value, domain)
            .with_path(if cols[2].trim().is_empty() {
                "/"
            } else {
                cols[2].trim()
            })
            .with_expires(expires)
            .with_http_only(http_only)
            .with_secure(cols[3].trim().eq_ignore_ascii_case("true"));
        cookies.push(cookie);
    }
    if cookies.is_empty() {
        return Err(Ao3Error::Validation(
            "no archiveofourown.org cookies found in Netscape cookie export".into(),
        ));
    }
    Ok(StoredSession::new(consts::USER_AGENT)
        .with_cookies(cookies)
        .with_authenticated(true))
}

fn is_ao3_domain(domain: &str) -> bool {
    let clean = domain.trim().trim_start_matches('.').to_ascii_lowercase();
    clean == "localhost"
        || clean == "127.0.0.1"
        || consts::is_official_ao3_host(&clean)
        || clean.ends_with(".archiveofourown.org")
        || clean.ends_with(".archiveofourown.gay")
}

fn cookie_domain_for_host(host: &str) -> String {
    let clean = host.trim().trim_start_matches('.').to_ascii_lowercase();
    if clean == "localhost" || clean == "127.0.0.1" {
        return clean;
    }
    if let Some(base) = clean.strip_prefix("www.")
        && consts::is_official_ao3_host(base)
    {
        return format!(".{base}");
    }
    format!(".{clean}")
}

fn split_shell_words(input: &str) -> Result<Vec<String>> {
    let chars: Vec<char> = input.chars().collect();
    let mut words = Vec::new();
    let mut current = String::new();
    let mut in_word = false;
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        match ch {
            '\\' if i + 1 < chars.len() && chars[i + 1] == '\n' => {
                i += 2;
                continue;
            }
            '\\' if i + 1 < chars.len()
                && chars[i + 1] == '\r'
                && i + 2 < chars.len()
                && chars[i + 2] == '\n' =>
            {
                i += 3;
                continue;
            }
            c if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut current));
                    in_word = false;
                }
                i += 1;
            }
            '\'' => {
                in_word = true;
                i += 1;
                while i < chars.len() && chars[i] != '\'' {
                    current.push(chars[i]);
                    i += 1;
                }
                if i >= chars.len() {
                    return Err(Ao3Error::Validation(
                        "cURL command has an unterminated single quote".into(),
                    ));
                }
                i += 1;
            }
            '"' => {
                in_word = true;
                i += 1;
                while i < chars.len() && chars[i] != '"' {
                    if chars[i] == '\\' && i + 1 < chars.len() {
                        i += 1;
                        current.push(chars[i]);
                    } else {
                        current.push(chars[i]);
                    }
                    i += 1;
                }
                if i >= chars.len() {
                    return Err(Ao3Error::Validation(
                        "cURL command has an unterminated double quote".into(),
                    ));
                }
                i += 1;
            }
            '$' if i + 1 < chars.len() && chars[i + 1] == '\'' => {
                in_word = true;
                i += 2;
                while i < chars.len() && chars[i] != '\'' {
                    if chars[i] == '\\' && i + 1 < chars.len() {
                        i += 1;
                        match chars[i] {
                            'n' => current.push('\n'),
                            'r' => current.push('\r'),
                            't' => current.push('\t'),
                            '\\' => current.push('\\'),
                            '\'' => current.push('\''),
                            '"' => current.push('"'),
                            'x' if i + 2 < chars.len() => {
                                let hi = chars[i + 1].to_digit(16);
                                let lo = chars[i + 2].to_digit(16);
                                if let (Some(hi), Some(lo)) = (hi, lo) {
                                    if let Some(ch) = char::from_u32((hi << 4) | lo) {
                                        current.push(ch);
                                    }
                                    i += 2;
                                } else {
                                    current.push('x');
                                }
                            }
                            other => current.push(other),
                        }
                    } else {
                        current.push(chars[i]);
                    }
                    i += 1;
                }
                if i >= chars.len() {
                    return Err(Ao3Error::Validation(
                        "cURL command has an unterminated $'...' quote".into(),
                    ));
                }
                i += 1;
            }
            '\\' if i + 1 < chars.len() => {
                in_word = true;
                i += 1;
                current.push(chars[i]);
                i += 1;
            }
            other => {
                in_word = true;
                current.push(other);
                i += 1;
            }
        }
    }
    if in_word {
        words.push(current);
    }
    Ok(words)
}

#[cfg(test)]
#[path = "handoff_tests.rs"]
mod tests;
