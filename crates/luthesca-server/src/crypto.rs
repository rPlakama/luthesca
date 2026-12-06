//! OpenSSL-backed secret handling (InitialIMPL.md §A.1.5, S1–S4/S9–S10):
//! AES-256-GCM [`SecretKey`] with purpose AAD, `[redacted]` [`SecretString`],
//! bounded OpenSSL `scrypt` [`PasswordHasher`] and the HMAC-SHA256 [`SessionPepper`].
//! Secrets are zeroized with volatile writes and a `SeqCst` compiler fence on drop.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

use openssl::hash::MessageDigest;
use openssl::memcmp;
use openssl::pkcs5;
use openssl::pkey::PKey;
use openssl::rand::rand_bytes;
use openssl::sign::Signer;
use openssl::symm::{Cipher, decrypt_aead, encrypt_aead};
use tokio::sync::Semaphore;

pub const KEY_LEN: usize = 32;
pub const NONCE_LEN: usize = 12;
pub const TAG_LEN: usize = 16;
pub const SALT_LEN: usize = 16;
pub const DK_LEN: usize = 32;
pub const TOKEN_LEN: usize = 32;

pub const SCRYPT_LOG_N: u8 = 15;
pub const SCRYPT_R: u32 = 8;
pub const SCRYPT_P: u32 = 1;
const SCRYPT_MAX_MEM: u64 = 64 * 1024 * 1024;

/// Purpose AAD for the encrypted per-session CSRF secret.
pub const AAD_SESSION_CSRF: &[u8] = b"luthesca/session-csrf";
/// Purpose AAD for encrypted upstream credentials (C.1 `ao3instance` tokens).
pub const AAD_EXT_CRED: &[u8] = b"luthesca/ext-cred";
const SESSION_PEPPER_LABEL: &[u8] = b"luthesca/session-pepper";

/// `$osl-scrypt$ln=15,r=8,p=1$<salt_hex>$<dk_hex>`: the only accepted v1 format.
const HASH_PREFIX: &str = "$osl-scrypt$";
const HASH_PARAMS: &str = "ln=15,r=8,p=1";

const MAX_CONCURRENT_KDF: usize = 8;

const LOAD_RETRIES: u32 = 20;
const LOAD_RETRY_DELAY: Duration = Duration::from_millis(25);

/// Error type for this module. No variant carries secret material.
#[derive(Debug, thiserror::Error)]
pub enum CryptoError {
    #[error("key-file I/O error: {0}")]
    Io(String),
    #[error("cryptographic operation failed: {0}")]
    Crypto(String),
    #[error("invalid password-hash encoding: {0}")]
    HashFormat(String),
}

impl From<openssl::error::ErrorStack> for CryptoError {
    fn from(err: openssl::error::ErrorStack) -> Self {
        Self::Crypto(err.to_string())
    }
}

fn io_error(action: &str, path: &Path, err: &std::io::Error) -> CryptoError {
    CryptoError::Io(format!("{action} {}: {err}", path.display()))
}

fn hash_format(reason: &str) -> CryptoError {
    CryptoError::HashFormat(reason.into())
}

/// A 256-bit AES-256-GCM key from a `0600` key file, zeroized on drop.
pub struct SecretKey([u8; KEY_LEN]);

impl Drop for SecretKey {
    fn drop(&mut self) {
        wipe_bytes(&mut self.0);
    }
}

impl SecretKey {
    /// Loads the key, creating it and its parent directory if needed; existing
    /// paths are validated, never chmodded.
    pub fn load_or_create(path: &Path) -> Result<Self, CryptoError> {
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .ok_or_else(|| {
                CryptoError::Io(format!("key file path {} must be absolute", path.display()))
            })?;
        if path.exists() {
            verify_private_dir(parent)?;
            verify_private_key(path)?;
            return Self::load_with_retry(path);
        }
        ensure_private_parent(parent)?;
        let mut secret = Self([0u8; KEY_LEN]);
        rand_bytes(&mut secret.0)?;
        let mut encoded = hex_encode(&secret.0);
        let created = write_private(path, encoded.as_bytes());
        wipe_string(&mut encoded);
        match created? {
            true => Ok(secret),
            // Another process won the create race; use its key instead.
            false => Self::load_with_retry(path),
        }
    }

    #[cfg(test)]
    pub(crate) fn from_bytes(key: [u8; KEY_LEN]) -> Self {
        Self(key)
    }

    /// Encrypts `plaintext` bound to `aad`; returns `hex(nonce ‖ tag ‖ ct)`.
    pub fn encrypt(&self, aad: &[u8], plaintext: &str) -> Result<String, CryptoError> {
        let mut nonce = [0u8; NONCE_LEN];
        rand_bytes(&mut nonce)?;
        let mut tag = [0u8; TAG_LEN];
        let ciphertext = encrypt_aead(
            Cipher::aes_256_gcm(),
            &self.0,
            Some(&nonce),
            aad,
            plaintext.as_bytes(),
            &mut tag,
        )?;
        let mut blob = Vec::with_capacity(NONCE_LEN + TAG_LEN + ciphertext.len());
        blob.extend_from_slice(&nonce);
        blob.extend_from_slice(&tag);
        blob.extend_from_slice(&ciphertext);
        Ok(hex_encode(&blob))
    }

    /// Decrypts a blob produced by [`SecretKey::encrypt`] with the same `aad`;
    /// AAD mismatch/tampering fails authentication.
    pub fn decrypt(&self, aad: &[u8], encoded: &str) -> Result<SecretString, CryptoError> {
        let mut blob = hex_decode(encoded)?;
        let decrypted = (|| -> Result<SecretString, CryptoError> {
            if blob.len() < NONCE_LEN + TAG_LEN {
                return Err(CryptoError::Crypto("stored secret is truncated".into()));
            }
            let (nonce, rest) = blob.split_at(NONCE_LEN);
            let (tag, ciphertext) = rest.split_at(TAG_LEN);
            let plaintext = decrypt_aead(
                Cipher::aes_256_gcm(),
                &self.0,
                Some(nonce),
                aad,
                ciphertext,
                tag,
            )
            .map_err(|_| CryptoError::Crypto("stored secret failed authentication".into()))?;
            match String::from_utf8(plaintext) {
                Ok(text) => Ok(SecretString::new(text)),
                Err(err) => {
                    let mut bytes = err.into_bytes();
                    wipe_bytes(&mut bytes);
                    Err(CryptoError::Crypto(
                        "decrypted secret is not valid UTF-8".into(),
                    ))
                }
            }
        })();
        wipe_bytes(&mut blob);
        decrypted
    }

    /// Derives the session-token pepper `HMAC-SHA256(key, "luthesca/session-pepper")`.
    pub fn derive_session_pepper(&self) -> Result<SessionPepper, CryptoError> {
        Ok(SessionPepper(hmac_sha256(&self.0, SESSION_PEPPER_LABEL)?))
    }

    fn load_with_retry(path: &Path) -> Result<Self, CryptoError> {
        for _ in 0..LOAD_RETRIES {
            if let Ok(key) = Self::load_existing(path) {
                return Ok(key);
            }
            sleep(LOAD_RETRY_DELAY);
        }
        // Report the real error rather than a generic timeout.
        Self::load_existing(path)
    }

    fn load_existing(path: &Path) -> Result<Self, CryptoError> {
        let mut raw = fs::read(path).map_err(|err| io_error("read key file", path, &err))?;
        let decoded = std::str::from_utf8(&raw)
            .map_err(|_| {
                CryptoError::Crypto(format!("key file {} is not valid UTF-8", path.display()))
            })
            .and_then(|text| hex_decode(text.trim()));
        wipe_bytes(&mut raw);
        let mut bytes = decoded?;
        let key = <[u8; KEY_LEN]>::try_from(bytes.as_slice())
            .map(Self)
            .map_err(|_| {
                CryptoError::Crypto(format!(
                    "key file {} must contain exactly {KEY_LEN} bytes",
                    path.display()
                ))
            });
        wipe_bytes(&mut bytes);
        key
    }
}

pub struct SessionPepper([u8; KEY_LEN]);

impl Drop for SessionPepper {
    fn drop(&mut self) {
        wipe_bytes(&mut self.0);
    }
}

impl SessionPepper {
    pub fn hash_token(&self, token: &str) -> Result<String, CryptoError> {
        let mut mac = hmac_sha256(&self.0, token.as_bytes())?;
        let encoded = hex_encode(&mac);
        wipe_bytes(&mut mac);
        Ok(encoded)
    }
}

fn hmac_sha256(key: &[u8], message: &[u8]) -> Result<[u8; KEY_LEN], CryptoError> {
    let pkey = PKey::hmac(key)?;
    let mut signer = Signer::new(MessageDigest::sha256(), &pkey)?;
    signer.update(message)?;
    let mut mac = [0u8; KEY_LEN];
    if signer.sign(&mut mac)? == KEY_LEN {
        Ok(mac)
    } else {
        Err(CryptoError::Crypto("unexpected HMAC length".into()))
    }
}

/// A string whose contents must never reach a log line, error, or JSON body:
/// `Debug`/`Display` print `[redacted]` and the value is zeroized on drop.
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
}

impl Drop for SecretString {
    fn drop(&mut self) {
        wipe_string(&mut self.inner);
    }
}

impl std::fmt::Debug for SecretString {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted]")
    }
}

impl std::fmt::Display for SecretString {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted]")
    }
}

/// Best-effort wipe of a heap string. NUL bytes are valid UTF-8, so the `String`
/// invariant holds while the bytes are overwritten and the value is then dropped.
pub(crate) fn wipe_string(text: &mut String) {
    // SAFETY: `as_mut_vec` is the documented way to mutate a String's bytes. We
    // only overwrite them with NUL bytes (valid UTF-8) and never read them back.
    let bytes = unsafe { text.as_mut_vec() };
    wipe_bytes(bytes);
}

/// Best-effort wipe of a byte buffer via volatile writes plus a compiler fence.
fn wipe_bytes(bytes: &mut [u8]) {
    for byte in bytes.iter_mut() {
        // SAFETY: `byte` is a valid, aligned `&mut u8` derived from `bytes`; the
        // volatile write cannot be elided by the optimizer like a plain store.
        unsafe {
            std::ptr::write_volatile(byte, 0);
        }
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

/// OpenSSL `scrypt` hashing with at most `max_concurrent_kdf` concurrent hashes
/// (default `4`; the hard clamp of `8` caps a burst at 256 MiB).
#[derive(Clone)]
pub struct PasswordHasher {
    permits: Arc<Semaphore>,
    max_concurrent: usize,
}

impl PasswordHasher {
    /// Creates a hasher with `max_concurrent_kdf` permits (clamped to `1..=8`).
    pub fn new(max_concurrent_kdf: usize) -> Self {
        let max_concurrent = max_concurrent_kdf.clamp(1, MAX_CONCURRENT_KDF);
        Self {
            permits: Arc::new(Semaphore::new(max_concurrent)),
            max_concurrent,
        }
    }

    pub fn max_concurrent_kdf(&self) -> usize {
        self.max_concurrent
    }

    pub async fn hash_password(&self, password: &str) -> Result<String, CryptoError> {
        let password = SecretString::new(password);
        self.run_kdf(move || hash_password_blocking(password.expose()))
            .await?
    }

    /// Verifies `password` against `encoded`: `Ok(false)` for a wrong password,
    /// `Err(_)` only for a malformed hash/backend failure; compares in constant time.
    pub async fn verify_password(
        &self,
        password: &str,
        encoded: &str,
    ) -> Result<bool, CryptoError> {
        // Parse before taking a permit so malformed rows never consume KDF capacity.
        let parts = ScryptHash::parse(encoded)?;
        let password = SecretString::new(password);
        self.run_kdf(move || verify_hash_blocking(parts, password))
            .await?
    }

    async fn run_kdf<F, T>(&self, work: F) -> Result<T, CryptoError>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        let permit = Arc::clone(&self.permits)
            .acquire_owned()
            .await
            .map_err(|err| CryptoError::Crypto(format!("KDF semaphore unavailable: {err}")))?;
        let joined = tokio::task::spawn_blocking(move || {
            let output = work();
            drop(permit);
            output
        })
        .await;
        joined.map_err(|err| CryptoError::Crypto(format!("KDF worker task failed: {err}")))
    }
}

/// A parsed `$osl-scrypt$...` hash. Zeroizes both fields on drop.
struct ScryptHash {
    salt: Vec<u8>,
    dk: Vec<u8>,
}

impl Drop for ScryptHash {
    fn drop(&mut self) {
        wipe_bytes(&mut self.salt);
        wipe_bytes(&mut self.dk);
    }
}

impl ScryptHash {
    fn parse(encoded: &str) -> Result<Self, CryptoError> {
        let mut fields = encoded
            .strip_prefix(HASH_PREFIX)
            .ok_or_else(|| hash_format("missing $osl-scrypt$ prefix"))?
            .split('$');
        let params = fields
            .next()
            .ok_or_else(|| hash_format("missing scrypt parameters"))?;
        let salt = fields
            .next()
            .ok_or_else(|| hash_format("missing scrypt salt"))?;
        let dk = fields
            .next()
            .ok_or_else(|| hash_format("missing scrypt derived key"))?;
        if fields.next().is_some() || params != HASH_PARAMS {
            return Err(hash_format("unsupported scrypt hash format"));
        }
        Ok(Self {
            salt: parse_hex_field(salt, SALT_LEN)?,
            dk: parse_hex_field(dk, DK_LEN)?,
        })
    }
}

fn parse_hex_field(text: &str, len: usize) -> Result<Vec<u8>, CryptoError> {
    let bytes = hex_decode(text).map_err(|_| hash_format("hex field is not valid hex"))?;
    if bytes.len() == len {
        Ok(bytes)
    } else {
        Err(hash_format("hex field has the wrong length"))
    }
}

fn hash_password_blocking(password: &str) -> Result<String, CryptoError> {
    let mut salt = [0u8; SALT_LEN];
    rand_bytes(&mut salt)?;
    let mut dk = [0u8; DK_LEN];
    let (n, r, p) = (
        1u64 << SCRYPT_LOG_N,
        u64::from(SCRYPT_R),
        u64::from(SCRYPT_P),
    );
    let scrypt = pkcs5::scrypt(password.as_bytes(), &salt, n, r, p, SCRYPT_MAX_MEM, &mut dk);
    if let Err(err) = scrypt {
        wipe_bytes(&mut dk);
        return Err(err.into());
    }
    let encoded = format!(
        "{HASH_PREFIX}{HASH_PARAMS}${}${}",
        hex_encode(&salt),
        hex_encode(&dk)
    );
    wipe_bytes(&mut dk);
    Ok(encoded)
}

fn verify_hash_blocking(parts: ScryptHash, password: SecretString) -> Result<bool, CryptoError> {
    let mut computed = [0u8; DK_LEN];
    let (n, r, p) = (
        1u64 << SCRYPT_LOG_N,
        u64::from(SCRYPT_R),
        u64::from(SCRYPT_P),
    );
    let scrypt = pkcs5::scrypt(
        password.expose().as_bytes(),
        &parts.salt,
        n,
        r,
        p,
        SCRYPT_MAX_MEM,
        &mut computed,
    );
    let verified = scrypt.map(|()| constant_time_eq(&computed, &parts.dk));
    wipe_bytes(&mut computed);
    Ok(verified?)
}

/// Constant-time comparison of two byte slices (`openssl::memcmp::eq`).
pub fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len() && memcmp::eq(left, right)
}

/// Generates a 256-bit CSPRNG session token, hex-encoded for the browser.
pub fn generate_session_token() -> Result<SecretString, CryptoError> {
    let mut bytes = [0u8; TOKEN_LEN];
    rand_bytes(&mut bytes)?;
    let encoded = hex_encode(&bytes);
    wipe_bytes(&mut bytes);
    Ok(SecretString::new(encoded))
}

fn effective_uid() -> u32 {
    // SAFETY: `geteuid(2)` takes no pointers, has no preconditions, and cannot
    // fail; it simply returns the caller's effective user ID.
    unsafe { libc::geteuid() }
}

/// Rejects symlinked dirs/key files and group/world write (dirs) or access (keys).
fn verify_private_path(path: &Path, is_key: bool) -> Result<(), CryptoError> {
    use std::os::unix::fs::MetadataExt;

    let meta = fs::symlink_metadata(path).map_err(|err| io_error("stat", path, &err))?;
    let kind_ok = if is_key {
        meta.file_type().is_file()
    } else {
        meta.file_type().is_dir()
    };
    let forbidden = if is_key { 0o077 } else { 0o022 };
    if kind_ok && meta.uid() == effective_uid() && meta.mode() & forbidden == 0 {
        return Ok(());
    }
    Err(CryptoError::Io(format!(
        "{} {} has unsafe type, ownership, or permissions",
        if is_key { "key file" } else { "data directory" },
        path.display()
    )))
}

fn verify_private_dir(dir: &Path) -> Result<(), CryptoError> {
    verify_private_path(dir, false)
}

fn verify_private_key(path: &Path) -> Result<(), CryptoError> {
    verify_private_path(path, true)
}

fn ensure_private_parent(dir: &Path) -> Result<(), CryptoError> {
    use std::os::unix::fs::PermissionsExt;

    if dir.exists() {
        return verify_private_dir(dir);
    }
    fs::create_dir_all(dir).map_err(|err| io_error("create data directory", dir, &err))?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
        .map_err(|err| io_error("chmod data directory", dir, &err))
}

fn write_private(path: &Path, data: &[u8]) -> Result<bool, CryptoError> {
    use std::os::unix::fs::OpenOptionsExt;

    let mut options = OpenOptions::new();
    options.write(true).create_new(true).mode(0o600);
    match options.open(path) {
        Ok(mut file) => {
            file.write_all(data)
                .map_err(|err| io_error("write key file", path, &err))?;
            file.sync_all()
                .map_err(|err| io_error("sync key file", path, &err))?;
            Ok(true)
        }
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(err) => Err(io_error("create key file", path, &err)),
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[usize::from(byte >> 4)] as char);
        out.push(DIGITS[usize::from(byte & 0x0f)] as char);
    }
    out
}

fn hex_decode(text: &str) -> Result<Vec<u8>, CryptoError> {
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return Err(CryptoError::Crypto("hex input has an odd length".into()));
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        out.push((hex_nibble(pair[0])? << 4) | hex_nibble(pair[1])?);
    }
    Ok(out)
}

fn hex_nibble(byte: u8) -> Result<u8, CryptoError> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(CryptoError::Crypto(
            "hex input has a non-hex character".into(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn private_tempdir() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        dir
    }

    fn test_key(seed: u8) -> SecretKey {
        SecretKey::from_bytes([seed; KEY_LEN])
    }

    fn assert_load_refused(path: &Path, expected_io: bool) {
        match SecretKey::load_or_create(path) {
            Err(CryptoError::Io(_)) if expected_io => {}
            Err(CryptoError::Crypto(_)) if !expected_io => {}
            Err(err) => panic!("unexpected refusal for {}: {err:?}", path.display()),
            Ok(_) => panic!("key load for {} must be refused", path.display()),
        }
    }

    #[test]
    fn aes_gcm_round_trip_and_unique_nonces() {
        let key = test_key(0x11);
        let first = key.encrypt(AAD_SESSION_CSRF, "csrf-token").unwrap();
        let second = key.encrypt(AAD_SESSION_CSRF, "csrf-token").unwrap();
        assert_ne!(first, second, "every encryption needs a fresh nonce");
        assert_eq!(first.len(), (NONCE_LEN + TAG_LEN + 10) * 2);
        assert_eq!(
            key.decrypt(AAD_SESSION_CSRF, &first).unwrap().expose(),
            "csrf-token"
        );
    }

    #[test]
    fn tampered_ciphertext_and_tag_are_rejected() {
        let key = test_key(0x12);
        let mut blob = hex_decode(&key.encrypt(AAD_SESSION_CSRF, "csrf-token").unwrap()).unwrap();
        let last = blob.len() - 1;
        blob[last] ^= 0x01;
        assert!(key.decrypt(AAD_SESSION_CSRF, &hex_encode(&blob)).is_err());
        blob[last] ^= 0x01;
        blob[NONCE_LEN] ^= 0x01;
        assert!(key.decrypt(AAD_SESSION_CSRF, &hex_encode(&blob)).is_err());
        assert!(key.decrypt(AAD_SESSION_CSRF, "0011").is_err());
        assert!(key.decrypt(AAD_SESSION_CSRF, "zz").is_err());
    }

    #[test]
    fn aad_cross_use_and_wrong_aad_are_rejected() {
        let key = test_key(0x13);
        let csrf = key.encrypt(AAD_SESSION_CSRF, "csrf").unwrap();
        let credential = key.encrypt(AAD_EXT_CRED, "credential").unwrap();
        assert!(key.decrypt(AAD_EXT_CRED, &csrf).is_err());
        assert!(key.decrypt(AAD_SESSION_CSRF, &credential).is_err());
        let custom = key.encrypt(b"luthesca/custom-purpose", "value").unwrap();
        assert!(
            key.decrypt(b"luthesca/custom-purpose/other", &custom)
                .is_err()
        );
        assert!(key.decrypt(b"", &custom).is_err());
    }

    #[test]
    fn keys_cannot_decrypt_each_other() {
        let cipher = test_key(0x15).encrypt(AAD_EXT_CRED, "alice-only").unwrap();
        assert!(test_key(0x16).decrypt(AAD_EXT_CRED, &cipher).is_err());
    }

    #[test]
    fn key_file_is_created_private_and_reloadable() {
        let dir = private_tempdir();
        let path = dir.path().join("key");
        let key = SecretKey::load_or_create(&path).unwrap();
        let encoded = key.encrypt(AAD_SESSION_CSRF, "persisted").unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "the key file must be created 0600");
        drop(key);
        let reloaded = SecretKey::load_or_create(&path).unwrap();
        let decrypted = reloaded.decrypt(AAD_SESSION_CSRF, &encoded).unwrap();
        assert_eq!(decrypted.expose(), "persisted");
    }

    #[test]
    fn invalid_key_files_are_refused() {
        assert!(matches!(
            SecretKey::load_or_create(Path::new("key")),
            Err(CryptoError::Io(_))
        ));
        let dir = private_tempdir();
        for (name, contents) in [("bad-hex", "zzzz"), ("short", "0011")] {
            let path = dir.path().join(name);
            fs::write(&path, contents).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
            assert_load_refused(&path, false);
        }
        let real = dir.path().join("real-key");
        drop(SecretKey::load_or_create(&real).unwrap());
        let link = dir.path().join("key");
        symlink(&real, &link).unwrap();
        assert_load_refused(&link, true);
    }

    #[test]
    fn permission_drift_is_refused() {
        let dir = private_tempdir();
        let path = dir.path().join("key");
        drop(SecretKey::load_or_create(&path).unwrap());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert_load_refused(&path, true);
        let loose = private_tempdir();
        fs::set_permissions(loose.path(), fs::Permissions::from_mode(0o777)).unwrap();
        assert_load_refused(&loose.path().join("key"), true);
        let mode = fs::metadata(loose.path()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o777, "an existing directory must not be chmodded");
    }

    #[test]
    fn secret_string_is_redacted() {
        let secret = SecretString::new("hunter2");
        assert_eq!(format!("{secret:?}"), "[redacted]");
        assert_eq!(format!("{secret}"), "[redacted]");
        assert_eq!(secret.expose(), "hunter2");
    }

    #[test]
    fn session_pepper_hashes_tokens_deterministically() {
        let key = test_key(0x21);
        let pepper = key.derive_session_pepper().unwrap();
        let other_pepper = test_key(0x22).derive_session_pepper().unwrap();
        let token = generate_session_token().unwrap();
        let other_token = generate_session_token().unwrap();
        assert_ne!(token.expose(), other_token.expose());
        assert_eq!(token.expose().len(), TOKEN_LEN * 2);
        let hash = pepper.hash_token(token.expose()).unwrap();
        assert_eq!(hash.len(), KEY_LEN * 2);
        assert!(
            !hash.contains(token.expose()),
            "the raw token must not be stored"
        );
        assert_ne!(other_pepper.hash_token(token.expose()).unwrap(), hash);
        assert_ne!(pepper.hash_token(other_token.expose()).unwrap(), hash);
        let rederived = key.derive_session_pepper().unwrap();
        assert_eq!(rederived.hash_token(token.expose()).unwrap(), hash);
    }

    #[tokio::test]
    async fn scrypt_verify_accepts_and_rejects() {
        assert_eq!(
            HASH_PARAMS,
            format!("ln={SCRYPT_LOG_N},r={SCRYPT_R},p={SCRYPT_P}")
        );
        let hasher = PasswordHasher::new(4);
        let encoded = hasher
            .hash_password("correct horse battery staple")
            .await
            .unwrap();
        assert!(encoded.starts_with("$osl-scrypt$ln=15,r=8,p=1$"));
        assert_eq!(encoded.split('$').count(), 5);
        assert!(
            hasher
                .verify_password("correct horse battery staple", &encoded)
                .await
                .unwrap()
        );
        assert!(
            !hasher
                .verify_password("wrong password", &encoded)
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn scrypt_salt_is_unique_per_hash() {
        let hasher = PasswordHasher::new(2);
        let first = hasher.hash_password("same-password").await.unwrap();
        let second = hasher.hash_password("same-password").await.unwrap();
        assert_ne!(first, second);
        let first_salt = first.split('$').nth(3).unwrap();
        assert_ne!(first_salt, second.split('$').nth(3).unwrap());
        assert_eq!(first_salt.len(), SALT_LEN * 2);
    }

    #[tokio::test]
    async fn malformed_password_hashes_are_rejected() {
        let hasher = PasswordHasher::new(1);
        let salt_hex = "00".repeat(SALT_LEN);
        let dk_hex = "00".repeat(DK_LEN);
        for encoded in [
            "not-a-hash".to_string(),
            "$osl-scrypt$ln=15,r=8,p=1$zz$00".to_string(),
            format!("$osl-scrypt$ln=16,r=8,p=1${salt_hex}${dk_hex}"),
            format!("$osl-scrypt$ln=15,r=8,p=1${salt_hex}"),
        ] {
            let refused = hasher.verify_password("whatever", &encoded).await;
            assert!(
                matches!(refused, Err(CryptoError::HashFormat(_))),
                "{encoded} must be rejected before any KDF work"
            );
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn kdf_semaphore_bounds_concurrent_work() {
        let hasher = PasswordHasher::new(2);
        assert_eq!(hasher.max_concurrent_kdf(), 2);
        assert_eq!(PasswordHasher::new(0).max_concurrent_kdf(), 1);
        assert_eq!(
            PasswordHasher::new(usize::MAX).max_concurrent_kdf(),
            MAX_CONCURRENT_KDF
        );
        let in_flight = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let mut tasks = Vec::new();
        for task_id in 0..8usize {
            let hasher = hasher.clone();
            let in_flight = Arc::clone(&in_flight);
            let peak = Arc::clone(&peak);
            tasks.push(tokio::spawn(async move {
                hasher
                    .run_kdf(move || {
                        let active = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                        peak.fetch_max(active, Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(50));
                        in_flight.fetch_sub(1, Ordering::SeqCst);
                        task_id
                    })
                    .await
                    .unwrap()
            }));
        }
        for (expected_id, task) in tasks.into_iter().enumerate() {
            assert_eq!(task.await.unwrap(), expected_id);
        }
        assert_eq!(peak.load(Ordering::SeqCst), 2);
        assert_eq!(hasher.permits.available_permits(), 2);
    }
}
