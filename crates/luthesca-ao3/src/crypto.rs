//! Cryptographic abstraction, secret-string redaction, and secure wiping.
//!
//! `luthesca-ao3` does not own an encryption key directly; `luthesca-server`
//! supplies an implementation of [`SecretCipher`] backed by its OpenSSL master
//! key. All secrets (cookie jars, translation API keys) are encrypted with
//! purpose-bound AAD before touching SQLite.

use std::fmt;

use sha2::{Digest, Sha256};

use crate::error::Ao3Error;

/// Authenticated encryption provider supplied by the host server.
pub trait SecretCipher: Send + Sync {
    fn encrypt(&self, aad: &[u8], plaintext: &str) -> Result<String, Ao3Error>;
    fn decrypt(&self, aad: &[u8], ciphertext: &str) -> Result<String, Ao3Error>;
}

/// Heap string holding secret material (passwords, CSRF tokens, API keys).
///
/// `Debug` and `Display` always emit `[redacted]`, and `Drop` overwrites the
/// buffer with volatile zeroes before deallocation.
#[derive(Clone)]
pub struct SecretString {
    inner: String,
}

impl SecretString {
    pub fn new(value: impl Into<String>) -> Self {
        Self {
            inner: value.into(),
        }
    }

    pub fn expose(&self) -> &str {
        &self.inner
    }

    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }
}

impl Drop for SecretString {
    fn drop(&mut self) {
        wipe_string(&mut self.inner);
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

impl fmt::Display for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

/// Overwrites every byte of `bytes` using volatile writes so the compiler
/// cannot elide the zeroization on drop.
pub fn wipe_bytes(bytes: &mut [u8]) {
    for slot in bytes {
        let ptr: *mut u8 = slot;
        // SAFETY: `ptr` comes from an exclusive `&mut u8` reference into a live slice.
        unsafe { std::ptr::write_volatile(ptr, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

/// Overwrites the backing buffer of a `String` with zeroes and clears it.
pub fn wipe_string(text: &mut String) {
    // SAFETY: We only overwrite bytes with `0u8` (valid UTF-8 NUL) and then
    // immediately clear the string so no invalid UTF-8 is ever observable.
    let bytes = unsafe { text.as_bytes_mut() };
    wipe_bytes(bytes);
    text.clear();
}

/// Lowercase hex-encoded SHA-256 digest.
pub fn sha256_hex(input: &[u8]) -> String {
    let digest = Sha256::digest(input);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// AAD for an account's encrypted AO3 cookie jar.
pub fn session_aad(account_id: i64) -> Vec<u8> {
    format!("luthesca/ao3-session/{account_id}").into_bytes()
}

/// AAD for an account's encrypted AO3 login credentials.
pub fn credentials_aad(account_id: i64) -> Vec<u8> {
    format!("luthesca/ao3-credentials/{account_id}").into_bytes()
}

/// AAD for an account's encrypted WebView AO3 session-store payload.
pub fn session_store_aad(account_id: i64) -> Vec<u8> {
    format!("luthesca/ao3-session-store/{account_id}").into_bytes()
}

/// AAD for an account's encrypted translation API key.
pub fn translation_key_aad(account_id: i64) -> Vec<u8> {
    format!("luthesca/ao3-translation-key/{account_id}").into_bytes()
}

/// Test-only cipher that tags plaintext with its AAD (verifies AAD isolation
/// without needing OpenSSL keys in unit tests).
#[cfg(test)]
pub struct PlaintextTestCipher;

#[cfg(test)]
impl SecretCipher for PlaintextTestCipher {
    fn encrypt(&self, aad: &[u8], plaintext: &str) -> Result<String, Ao3Error> {
        let aad_hex = sha256_hex(aad);
        Ok(format!("testv1:{aad_hex}:{plaintext}"))
    }

    fn decrypt(&self, aad: &[u8], ciphertext: &str) -> Result<String, Ao3Error> {
        let expected_prefix = format!("testv1:{}:", sha256_hex(aad));
        ciphertext
            .strip_prefix(&expected_prefix)
            .map(str::to_string)
            .ok_or_else(|| Ao3Error::Crypto("test cipher AAD mismatch or corrupt payload".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_string_redacts_in_debug_and_display() {
        let s = SecretString::new("super-secret-value");
        assert_eq!(format!("{s}"), "[redacted]");
        assert_eq!(format!("{s:?}"), "[redacted]");
        assert_eq!(s.expose(), "super-secret-value");
    }

    #[test]
    fn plaintext_test_cipher_enforces_aad() {
        let cipher = PlaintextTestCipher;
        let enc = cipher.encrypt(&session_aad(1), "cookie=abc").unwrap();
        assert_eq!(cipher.decrypt(&session_aad(1), &enc).unwrap(), "cookie=abc");
        assert!(cipher.decrypt(&session_aad(2), &enc).is_err());
    }

    #[test]
    fn wipe_string_clears_buffer() {
        let mut s = String::from("sensitive");
        wipe_string(&mut s);
        assert!(s.is_empty());
    }
}
