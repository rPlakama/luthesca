//! HMAC-SHA256 helper shared by session and API-key token hashing.

use openssl::hash::MessageDigest;
use openssl::pkey::PKey;
use openssl::sign::Signer;

use super::{CryptoError, KEY_LEN};

pub(super) fn hmac_sha256(key: &[u8], message: &[u8]) -> Result<[u8; KEY_LEN], CryptoError> {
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
