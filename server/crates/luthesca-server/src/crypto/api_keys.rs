//! API-key generation and HMAC-SHA256 hashing.
//!
//! Split from `crypto.rs` to keep both files under the 800-LOC modularity cap.
//! Tokens are `ltc_<8 hex prefix>_<64 hex secret>`; only the prefix and hash
//! are ever persisted.

use openssl::rand::rand_bytes;

use super::{
    CryptoError, KEY_LEN, SecretKey, SecretString, TOKEN_LEN, hex_encode, hmac::hmac_sha256,
    wipe_bytes, wipe_string,
};

pub(super) const API_KEY_PEPPER_LABEL: &[u8] = b"luthesca/api-key-pepper";
/// Public prefix length in bytes for `ltc_<8 hex>_<64 hex>` API keys.
const API_KEY_PREFIX_BYTES: usize = 4;

impl SecretKey {
    /// Derives the API-key pepper `HMAC-SHA256(key, "luthesca/api-key-pepper")`.
    pub fn derive_api_key_pepper(&self) -> Result<ApiKeyPepper, CryptoError> {
        Ok(ApiKeyPepper(hmac_sha256(&self.0, API_KEY_PEPPER_LABEL)?))
    }
}

/// Dedicated HMAC pepper for API keys, derived from the master key.
pub struct ApiKeyPepper(pub(super) [u8; KEY_LEN]);

impl Drop for ApiKeyPepper {
    fn drop(&mut self) {
        wipe_bytes(&mut self.0);
    }
}

impl ApiKeyPepper {
    pub fn hash_token(&self, token: &str) -> Result<String, CryptoError> {
        let mut mac = hmac_sha256(&self.0, token.as_bytes())?;
        let encoded = hex_encode(&mac);
        wipe_bytes(&mut mac);
        Ok(encoded)
    }
}

/// One freshly generated API key. Only `token` is shown once; `prefix` is the
/// non-secret identifier stored alongside the hash for UI lists.
pub struct GeneratedApiKey {
    pub prefix: String,
    pub token: SecretString,
}

/// Generates `ltc_<8 hex prefix>_<64 hex secret>` (256-bit secret).
pub fn generate_api_key() -> Result<GeneratedApiKey, CryptoError> {
    let mut secret = [0u8; TOKEN_LEN];
    rand_bytes(&mut secret)?;
    let mut prefix_bytes = [0u8; API_KEY_PREFIX_BYTES];
    rand_bytes(&mut prefix_bytes)?;
    let prefix = format!("ltc_{}", hex_encode(&prefix_bytes));
    let mut secret_hex = hex_encode(&secret);
    wipe_bytes(&mut secret);
    let token = format!("{prefix}_{secret_hex}");
    wipe_string(&mut secret_hex);
    Ok(GeneratedApiKey {
        prefix,
        token: SecretString::new(token),
    })
}
