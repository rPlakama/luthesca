//! Small HTML/URL helpers: percent-(de)encoding, CSRF token extraction,
//! `#greeting` username detection, and flash message extraction.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpaceMode {
    Plus,
    Percent20,
}

pub fn percent_encode(text: &str, space: SpaceMode) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char);
            }
            b' ' if space == SpaceMode::Plus => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

pub fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                return None;
            }
            let hi = hex_nibble(bytes[index + 1])?;
            let lo = hex_nibble(bytes[index + 2])?;
            out.push((hi << 4) | lo);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub fn csrf_token_from_meta(html: &str) -> Option<&str> {
    find_tag_attr(html, "meta", "name", "csrf-token", "content")
}

pub fn csrf_token_from_html(html: &str) -> Option<String> {
    csrf_token_from_meta(html)
        .or_else(|| find_tag_attr(html, "input", "name", "authenticity_token", "value"))
        .map(str::to_string)
}

fn find_tag_attr<'a>(
    html: &'a str,
    tag_name: &str,
    match_attr: &str,
    match_value: &str,
    value_attr: &str,
) -> Option<&'a str> {
    let bytes = html.as_bytes();
    let head_end = 1 + tag_name.len();
    let mut pos = 0;
    while pos < bytes.len() {
        let rel = html[pos..].find('<')?;
        let start = pos + rel;
        let close = html[start..].find('>')?;
        let tag = &html[start..start + close + 1];
        let tag_head = tag.get(1..head_end).unwrap_or_default();
        if tag_head.eq_ignore_ascii_case(tag_name)
            && tag
                .get(head_end..head_end + 1)
                .is_some_and(|ch| ch.bytes().all(|b| b.is_ascii_whitespace()))
            && attr_value(tag, match_attr) == Some(match_value)
            && let Some(token) = attr_value(tag, value_attr)
            && !token.is_empty()
        {
            return Some(token);
        }
        pos = start + close + 1;
    }
    None
}

pub fn logged_in_account_from_html(html: &str) -> Option<String> {
    let greeting_start = html
        .find("id=\"greeting\"")
        .or_else(|| html.find("id='greeting'"))?;
    let snippet = &html[greeting_start..(greeting_start + 2048).min(html.len())];
    let marker = "/users/";
    let mut search = snippet;
    while let Some(idx) = search.find(marker) {
        let rest = &search[idx + marker.len()..];
        let end = rest
            .find(['/', '"', '\'', '?', '#', ' ', '>'])
            .unwrap_or(rest.len());
        let candidate = &rest[..end];
        if !candidate.is_empty() && !matches!(candidate, "login" | "logout" | "password") {
            let decoded = percent_decode(candidate).unwrap_or_else(|| candidate.to_string());
            if !decoded.is_empty() {
                return Some(decoded);
            }
        }
        search = &rest[end..];
    }
    None
}

fn attr_value<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let bytes = tag.as_bytes();
    let name_bytes = name.as_bytes();
    let mut i = 1;
    while i < bytes.len() {
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
            if bytes[i] == b'"' || bytes[i] == b'\'' {
                let quote = bytes[i];
                i += 1;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
            }
            i += 1;
        }
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i + name_bytes.len() >= bytes.len() {
            break;
        }
        if bytes[i..i + name_bytes.len()].eq_ignore_ascii_case(name_bytes) {
            let mut j = i + name_bytes.len();
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'=' {
                j += 1;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
                    let quote = bytes[j];
                    let val_start = j + 1;
                    let mut val_end = val_start;
                    while val_end < bytes.len() && bytes[val_end] != quote {
                        val_end += 1;
                    }
                    if val_end < bytes.len() {
                        return Some(&tag[val_start..val_end]);
                    }
                }
            }
        }
    }
    None
}

pub fn flash_message(html: &str) -> Option<String> {
    let marker = html.find("class=\"flash")?;
    let after = &html[marker..];
    let open = after.find('>')?;
    let body = &after[open + 1..];
    let close = body.find("</div>")?;
    let text = super::html::strip_html_to_text(&body[..close]);
    if text.is_empty() { None } else { Some(text) }
}
