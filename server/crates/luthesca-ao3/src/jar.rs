//! Cookie jar for AO3 sessions, with AAD-bound encryption and secure drop wiping.
//!
//! `Debug` prints cookie names only — never values.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::consts::{CREDENTIALS_COOKIE, REMEMBER_COOKIE, SESSION_COOKIE};
use crate::crypto::{SecretCipher, session_aad, wipe_string};
use crate::error::{Ao3Error, Result};
use crate::time::now_secs;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Cookie {
    pub(crate) value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) expires_unix: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) domain: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) path: Option<String>,
    #[serde(default)]
    pub(crate) http_only: bool,
    #[serde(default)]
    pub(crate) secure: bool,
}

impl Cookie {
    pub(crate) fn is_expired(&self, now_unix: i64) -> bool {
        self.expires_unix.is_some_and(|expiry| expiry <= now_unix)
    }
}

#[derive(Serialize)]
struct JarRef<'a> {
    cookies: &'a BTreeMap<String, Cookie>,
}

#[derive(Deserialize)]
struct JarData {
    cookies: BTreeMap<String, Cookie>,
}

#[derive(Default, Clone)]
pub struct Jar {
    cookies: BTreeMap<String, Cookie>,
}

impl Jar {
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn parse_set_cookie(header: &str) -> Option<(String, Cookie)> {
        let mut parts = header.split(';');
        let first = parts.next()?.trim();
        let (name, value) = first.split_once('=')?;
        let name = name.trim();
        if name.is_empty() {
            return None;
        }
        let value = unquote(value.trim());
        if value.is_empty() {
            return Some((
                name.to_string(),
                Cookie {
                    value: String::new(),
                    expires_unix: Some(0),
                    domain: None,
                    path: None,
                    http_only: false,
                    secure: false,
                },
            ));
        }

        let mut expires_unix = None;
        let mut delete = false;
        let mut domain = None;
        let mut path = None;
        let mut http_only = false;
        let mut secure = false;
        for attr in parts {
            let attr = attr.trim();
            if attr.is_empty() {
                continue;
            }
            let (attr_name, attr_value) = match attr.split_once('=') {
                Some((name, value)) => (name.trim().to_ascii_lowercase(), Some(value.trim())),
                None => (attr.to_ascii_lowercase(), None),
            };
            match attr_name.as_str() {
                "max-age" => {
                    if let Some(raw) = attr_value
                        && let Ok(secs) = raw.parse::<i64>()
                    {
                        if secs <= 0 {
                            delete = true;
                        }
                        expires_unix = Some(now_secs().saturating_add(secs));
                    }
                }
                "expires" => {
                    if let Some(raw) = attr_value
                        && let Some(ts) = parse_http_date(raw)
                    {
                        expires_unix = Some(ts);
                    }
                }
                "domain" => {
                    if let Some(raw) = attr_value.filter(|raw| !raw.is_empty()) {
                        domain = Some(raw.to_string());
                    }
                }
                "path" => {
                    if let Some(raw) = attr_value.filter(|raw| raw.starts_with('/')) {
                        path = Some(raw.to_string());
                    }
                }
                "httponly" => http_only = true,
                "secure" => secure = true,
                _ => {}
            }
        }
        if delete {
            expires_unix = Some(0);
        }
        Some((
            name.to_string(),
            Cookie {
                value,
                expires_unix,
                domain,
                path,
                http_only,
                secure,
            },
        ))
    }

    pub fn apply(&mut self, header: &str) -> bool {
        let Some((name, cookie)) = Self::parse_set_cookie(header) else {
            return false;
        };
        if cookie.is_expired(now_secs()) || cookie.value.is_empty() {
            let mut cookie = cookie;
            wipe_string(&mut cookie.value);
            return self.remove(&name);
        }
        let changed = self.cookies.get(&name) != Some(&cookie);
        if let Some(mut replaced) = self.cookies.insert(name, cookie) {
            wipe_string(&mut replaced.value);
        }
        changed
    }

    pub fn apply_all<'a, I>(&mut self, headers: I)
    where
        I: IntoIterator<Item = &'a str>,
    {
        for header in headers {
            self.apply(header);
        }
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.cookies
            .get(name)
            .filter(|c| !c.is_expired(now_secs()))
            .map(|c| c.value.as_str())
    }

    pub fn contains(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    pub fn cookie_header(&self) -> Option<String> {
        let pairs: Vec<String> = self
            .active_pairs()
            .into_iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        if pairs.is_empty() {
            None
        } else {
            Some(pairs.join("; "))
        }
    }

    /// Returns all non-expired `(name, value)` pairs currently in the jar.
    pub fn active_pairs(&self) -> Vec<(String, String)> {
        let now = now_secs();
        self.cookies
            .iter()
            .filter(|(_, cookie)| !cookie.is_expired(now) && !cookie.value.is_empty())
            .map(|(name, cookie)| (name.clone(), cookie.value.clone()))
            .collect()
    }

    /// Iterates over all stored cookies with their full metadata.
    pub(crate) fn entries(&self) -> impl Iterator<Item = (&str, &Cookie)> {
        self.cookies
            .iter()
            .map(|(name, cookie)| (name.as_str(), cookie))
    }

    /// Both `_otwarchive_session` and `user_credentials` are required by AO3.
    pub fn is_complete(&self) -> bool {
        self.contains(SESSION_COOKIE) && self.contains(CREDENTIALS_COOKIE)
    }

    /// True when AO3's 3-month Devise `remember_user_token` cookie is active.
    pub fn has_remember_token(&self) -> bool {
        self.contains(REMEMBER_COOKIE)
    }

    pub fn is_empty(&self) -> bool {
        self.cookies.is_empty()
    }

    pub fn clear(&mut self) {
        self.wipe();
    }

    /// Serializes and encrypts the jar bound to `account_id`'s AAD.
    pub fn encrypt_for(&self, cipher: &dyn SecretCipher, account_id: i64) -> Result<String> {
        let mut json = serde_json::to_string(&JarRef {
            cookies: &self.cookies,
        })
        .map_err(|e| Ao3Error::Crypto(format!("serialize jar: {e}")))?;
        let aad = session_aad(account_id);
        let ciphertext = cipher.encrypt(&aad, &json);
        wipe_string(&mut json);
        ciphertext
    }

    /// Decrypts a jar previously encrypted for `account_id`.
    pub fn decrypt_for(
        cipher: &dyn SecretCipher,
        account_id: i64,
        ciphertext: &str,
    ) -> Result<Self> {
        let aad = session_aad(account_id);
        let mut json = cipher.decrypt(&aad, ciphertext)?;
        let parsed = serde_json::from_str::<JarData>(&json);
        wipe_string(&mut json);
        parsed
            .map(|data| Self {
                cookies: data.cookies,
            })
            .map_err(|e| Ao3Error::Crypto(format!("deserialize jar: {e}")))
    }

    fn remove(&mut self, name: &str) -> bool {
        let Some(mut removed) = self.cookies.remove(name) else {
            return false;
        };
        wipe_string(&mut removed.value);
        true
    }

    fn wipe(&mut self) {
        let cookies = std::mem::take(&mut self.cookies);
        for (mut name, mut cookie) in cookies {
            wipe_string(&mut cookie.value);
            wipe_string(&mut name);
        }
    }
}

impl Drop for Jar {
    fn drop(&mut self) {
        self.wipe();
    }
}

impl fmt::Debug for Jar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Jar")
            .field("cookies", &self.cookies.keys().collect::<Vec<_>>())
            .finish()
    }
}

fn unquote(value: &str) -> String {
    if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
        value[1..value.len() - 1].to_string()
    } else {
        value.to_string()
    }
}

pub fn parse_http_date(text: &str) -> Option<i64> {
    let text = text.trim();
    let comma = text.find(',')?;
    let rest = text[comma + 1..].trim();
    let mut fields = rest.split_whitespace();
    let day: i64 = fields.next()?.parse().ok()?;
    let month = month_number(fields.next()?)?;
    let year: i64 = fields.next()?.parse().ok()?;
    if !(1970..=9999).contains(&year) {
        return None;
    }
    let time = fields.next()?;
    let mut clock = time.split(':');
    let hour: i64 = clock.next()?.parse().ok()?;
    let minute: i64 = clock.next()?.parse().ok()?;
    let second: i64 = clock.next()?.parse().ok()?;
    if !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let days = days_from_civil(year, month, day)?;
    days.checked_mul(86_400)?
        .checked_add(hour * 3_600 + minute * 60 + second)
}

fn month_number(name: &str) -> Option<i64> {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    MONTHS
        .iter()
        .position(|m| m.eq_ignore_ascii_case(name))
        .map(|i| i as i64 + 1)
}

fn days_from_civil(year: i64, month: i64, day: i64) -> Option<i64> {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_prime = (month + 9) % 12;
    let day_of_year = (153 * month_prime + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era.checked_mul(146_097)?
        .checked_add(day_of_era)?
        .checked_sub(719_468)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::PlaintextTestCipher;

    #[test]
    fn multi_account_encryption_enforces_aad_isolation() {
        let mut jar = Jar::new();
        jar.apply("_otwarchive_session=secret-a; Path=/");
        jar.apply("user_credentials=1; Path=/");
        assert!(jar.is_complete());

        let cipher = PlaintextTestCipher;
        let enc = jar.encrypt_for(&cipher, 10).unwrap();
        let dec = Jar::decrypt_for(&cipher, 10, &enc).unwrap();
        assert_eq!(dec.cookie_header(), jar.cookie_header());

        // Different account_id must fail decryption.
        assert!(Jar::decrypt_for(&cipher, 11, &enc).is_err());

        // Debug must never leak cookie values.
        let dbg = format!("{jar:?}");
        assert!(!dbg.contains("secret-a"));
        assert!(dbg.contains("_otwarchive_session"));
    }
}
