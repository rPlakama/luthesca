//! API-key request context and browser-session-only guards.
//!
//! Split from `auth.rs` to keep both files under the 800-LOC modularity cap.

use crate::crypto::{AAD_SESSION_CSRF, SecretKey, SecretString};

use super::{Account, ApiError, SessionContext};

/// Non-secret metadata for a request authenticated with an API key.
#[derive(Clone, Debug)]
pub struct ApiKeyAuth {
    pub id: String,
    pub name: String,
    pub prefix: String,
    pub scopes: Vec<String>,
}

impl SessionContext {
    /// Builds a request context authenticated by a Bearer API key. No browser
    /// session row or CSRF secret exists for these requests.
    #[must_use]
    pub(crate) fn for_api_key(account: Account, expires_at: i64, api_key: ApiKeyAuth) -> Self {
        Self {
            account,
            token_hash: String::new(),
            expires_at,
            csrf_secret_enc: String::new(),
            api_key: Some(api_key),
        }
    }

    /// Decrypts the per-session CSRF secret for constant-time comparison with
    /// the `X-Luthesca-CSRF` request header.
    ///
    /// # Errors
    ///
    /// Fails (`403`) for API-key requests, which have no browser CSRF secret,
    /// or (`500`) when the stored ciphertext no longer authenticates.
    pub fn csrf_secret(&self, key: &SecretKey) -> Result<SecretString, ApiError> {
        if self.api_key.is_some() {
            return Err(ApiError::Forbidden);
        }
        key.decrypt(AAD_SESSION_CSRF, &self.csrf_secret_enc)
            .map_err(|error| ApiError::crypto("decrypt session csrf secret", error))
    }

    /// Whether this request was authenticated with a Bearer API key.
    #[must_use]
    pub fn is_api_key(&self) -> bool {
        self.api_key.is_some()
    }

    /// Rejects API-key callers on browser-session-only management routes.
    ///
    /// # Errors
    ///
    /// Returns `403 forbidden` when the caller authenticated with an API key.
    pub fn require_browser_session(&self) -> Result<(), ApiError> {
        if self.api_key.is_some() {
            Err(ApiError::Forbidden)
        } else {
            Ok(())
        }
    }
}
