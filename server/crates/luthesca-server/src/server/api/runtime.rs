//! Persisted API policy, Bearer key authentication and rate limiting.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use axum::http::{HeaderMap, Method, header};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use super::scopes::{self, Requirement};
use crate::server::auth::{self, ApiKeyAuth, SessionContext};
use crate::server::services::{decode, now_ms};
use crate::server::{ApiError, AppState};

/// Rolling window for API request limits.
const RATE_WINDOW: Duration = Duration::from_secs(60);
/// Upper bound on distinct limiter buckets.
const MAX_RATE_BUCKETS: usize = 20_000;
/// `last_used_at` is refreshed at most this often to avoid a WAL write per read.
const LAST_USED_REFRESH_MS: i64 = 60_000;

/// Instance-wide API-key policy stored in `api_settings` (singleton row).
#[derive(Debug, Clone, Serialize)]
pub struct ApiPolicy {
    pub enabled: bool,
    pub user_keys_enabled: bool,
    pub admin_keys_enabled: bool,
    pub max_keys_per_account: i64,
    pub max_requests_per_minute: i64,
    pub default_expiry_days: i64,
    pub updated_at: i64,
}

impl Default for ApiPolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            user_keys_enabled: true,
            admin_keys_enabled: true,
            max_keys_per_account: 20,
            max_requests_per_minute: 120,
            default_expiry_days: 90,
            updated_at: 0,
        }
    }
}

impl ApiPolicy {
    /// Whether `is_admin` may create a new key under this policy.
    #[must_use]
    pub fn allows_creation(&self, is_admin: bool) -> bool {
        self.enabled
            && if is_admin {
                self.admin_keys_enabled
            } else {
                self.user_keys_enabled
            }
    }

    /// Effective per-key request limit as a `u32` (at least one).
    #[must_use]
    pub fn rate_limit(&self) -> u32 {
        u32::try_from(self.max_requests_per_minute.max(1)).unwrap_or(u32::MAX)
    }
}

/// Loads the singleton policy row.
///
/// # Errors
///
/// Returns `500` when the row cannot be read or decoded.
pub async fn load_policy(state: &AppState) -> Result<ApiPolicy, ApiError> {
    let row = sqlx::query(
        "SELECT enabled, user_keys_enabled, admin_keys_enabled, max_keys_per_account, \
         max_requests_per_minute, default_expiry_days, updated_at FROM api_settings WHERE id = 1",
    )
    .fetch_optional(&state.databases.library_read)
    .await
    .map_err(|error| ApiError::database("load api policy", error))?;
    let Some(row) = row else {
        return Ok(ApiPolicy::default());
    };
    Ok(ApiPolicy {
        enabled: decode::<i64>(&row, "enabled")? != 0,
        user_keys_enabled: decode::<i64>(&row, "user_keys_enabled")? != 0,
        admin_keys_enabled: decode::<i64>(&row, "admin_keys_enabled")? != 0,
        max_keys_per_account: decode(&row, "max_keys_per_account")?,
        max_requests_per_minute: decode(&row, "max_requests_per_minute")?,
        default_expiry_days: decode(&row, "default_expiry_days")?,
        updated_at: decode(&row, "updated_at")?,
    })
}

/// Partial update accepted by `PATCH /api/v1/admin/api/settings`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyPatch {
    pub enabled: Option<bool>,
    pub user_keys_enabled: Option<bool>,
    pub admin_keys_enabled: Option<bool>,
    pub max_keys_per_account: Option<i64>,
    pub max_requests_per_minute: Option<i64>,
    pub default_expiry_days: Option<i64>,
}

/// Applies `patch` to `current`, validating every numeric range.
///
/// # Errors
///
/// Returns `400` when a value is outside the supported bounds.
pub fn apply_policy_patch(current: &ApiPolicy, patch: PolicyPatch) -> Result<ApiPolicy, ApiError> {
    let mut next = current.clone();
    if let Some(value) = patch.enabled {
        next.enabled = value;
    }
    if let Some(value) = patch.user_keys_enabled {
        next.user_keys_enabled = value;
    }
    if let Some(value) = patch.admin_keys_enabled {
        next.admin_keys_enabled = value;
    }
    if let Some(value) = patch.max_keys_per_account {
        if !(1..=1000).contains(&value) {
            return Err(ApiError::BadRequest(
                "max_keys_per_account must be between 1 and 1000",
            ));
        }
        next.max_keys_per_account = value;
    }
    if let Some(value) = patch.max_requests_per_minute {
        if !(1..=100_000).contains(&value) {
            return Err(ApiError::BadRequest(
                "max_requests_per_minute must be between 1 and 100000",
            ));
        }
        next.max_requests_per_minute = value;
    }
    if let Some(value) = patch.default_expiry_days {
        if !(0..=3650).contains(&value) {
            return Err(ApiError::BadRequest(
                "default_expiry_days must be between 0 and 3650",
            ));
        }
        next.default_expiry_days = value;
    }
    Ok(next)
}

/// Persists a fully validated policy.
///
/// # Errors
///
/// Returns `500` on a database failure.
pub async fn save_policy(state: &AppState, policy: &ApiPolicy) -> Result<ApiPolicy, ApiError> {
    let updated_at = now_ms();
    sqlx::query(
        "UPDATE api_settings SET enabled = ?1, user_keys_enabled = ?2, admin_keys_enabled = ?3, \
         max_keys_per_account = ?4, max_requests_per_minute = ?5, default_expiry_days = ?6, \
         updated_at = ?7 WHERE id = 1",
    )
    .bind(i64::from(policy.enabled))
    .bind(i64::from(policy.user_keys_enabled))
    .bind(i64::from(policy.admin_keys_enabled))
    .bind(policy.max_keys_per_account)
    .bind(policy.max_requests_per_minute)
    .bind(policy.default_expiry_days)
    .bind(updated_at)
    .execute(&state.databases.library_write)
    .await
    .map_err(|error| ApiError::database("update api policy", error))?;
    state.databases.bump_write_epoch();
    let mut saved = policy.clone();
    saved.updated_at = updated_at;
    Ok(saved)
}

/// Parses one `Authorization` header and returns the Bearer token.
///
/// # Errors
///
/// Returns `401` for a missing, malformed or non-Bearer header.
pub fn bearer_token(headers: &HeaderMap) -> Result<String, ApiError> {
    let Some(value) = headers.get(header::AUTHORIZATION) else {
        return Err(ApiError::Unauthorized);
    };
    let Ok(text) = value.to_str() else {
        return Err(ApiError::Unauthorized);
    };
    let text = text.trim();
    let Some((scheme, token)) = text.split_once(' ') else {
        return Err(ApiError::Unauthorized);
    };
    if !scheme.eq_ignore_ascii_case("bearer") {
        return Err(ApiError::Unauthorized);
    }
    let token = token.trim();
    if token.is_empty() {
        return Err(ApiError::Unauthorized);
    }
    Ok(token.to_owned())
}

/// Shape check for `ltc_<8 hex>_<64 hex>`.
#[must_use]
pub fn is_api_key_token(token: &str) -> bool {
    let mut parts = token.split('_');
    let (Some("ltc"), Some(prefix), Some(secret), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    prefix.len() == 8
        && prefix.bytes().all(|byte| byte.is_ascii_hexdigit())
        && secret.len() == 64
        && secret.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn parse_scopes_json(raw: &str) -> Result<Vec<String>, ApiError> {
    let scopes: Vec<String> = serde_json::from_str(raw).map_err(|error| {
        tracing::error!(%error, "api key scopes_json is not valid JSON");
        ApiError::Internal
    })?;
    if scopes.iter().any(|scope| !scopes::known(scope)) {
        tracing::error!("api key scopes_json contains an unknown scope");
        return Err(ApiError::Internal);
    }
    Ok(scopes)
}

/// Resolves a Bearer token into a [`SessionContext`] carrying the key metadata.
///
/// The owning account's role, active flag and library ACL are always read fresh,
/// so demotion, deactivation or grant revocation take effect immediately.
///
/// # Errors
///
/// Returns `401` for invalid/revoked/expired keys, `403` for missing scopes or
/// admin-only scopes on a demoted account, `429` when rate limited and `503`
/// when the API is disabled.
pub async fn authenticate_bearer(
    state: &AppState,
    raw_token: &str,
    client_ip: &str,
    method: &Method,
    path: &str,
) -> Result<SessionContext, ApiError> {
    if !is_api_key_token(raw_token) {
        return Err(ApiError::Unauthorized);
    }
    let policy = load_policy(state).await?;
    if !policy.enabled {
        return Err(ApiError::ApiDisabled);
    }
    let ip_limit = u32::try_from(
        policy
            .max_requests_per_minute
            .saturating_mul(4)
            .clamp(300, 400_000),
    )
    .unwrap_or(u32::MAX);
    state
        .api_rate_limiter
        .check_and_record(&[format!("ip:{client_ip}")], ip_limit)
        .map_err(|retry_after_secs| ApiError::TooManyRequests { retry_after_secs })?;

    let token_hash = state
        .api_key_pepper
        .hash_token(raw_token)
        .map_err(|error| ApiError::crypto("hash api key", error))?;
    let row = sqlx::query(
        "SELECT k.id AS key_id, k.name AS key_name, k.prefix, k.scopes_json, k.expires_at, \
         k.revoked_at, k.last_used_at, a.id, a.username, a.display_name, a.role, a.is_active, \
         a.prefs_json \
         FROM api_keys k JOIN accounts a ON a.id = k.account_id WHERE k.token_hash = ?1",
    )
    .bind(&token_hash)
    .fetch_optional(&state.databases.library_read)
    .await
    .map_err(|error| ApiError::database("load api key", error))?
    .ok_or(ApiError::Unauthorized)?;

    let revoked_at: Option<i64> = decode(&row, "revoked_at")?;
    let expires_at: Option<i64> = decode(&row, "expires_at")?;
    let is_active = decode::<i64>(&row, "is_active")? != 0;
    let now = now_ms();
    if revoked_at.is_some() || expires_at.is_some_and(|expiry| expiry <= now) || !is_active {
        return Err(ApiError::Unauthorized);
    }

    let account = auth::account_from_row(&row)?;
    let scopes_json: String = decode(&row, "scopes_json")?;
    let key_scopes = parse_scopes_json(&scopes_json)?;
    let requirement = scopes::classify(method, path);
    match requirement {
        Requirement::Public | Requirement::AnyKey => {}
        Requirement::Scope(required) => {
            if scopes::admin_only(required) {
                if !account.role.is_admin() {
                    return Err(ApiError::Forbidden);
                }
                if !key_scopes.iter().any(|scope| scope == required) {
                    return Err(ApiError::InsufficientScope);
                }
            } else if !key_scopes.iter().any(|scope| scope == required) {
                return Err(ApiError::InsufficientScope);
            }
        }
        Requirement::Deny => return Err(ApiError::Forbidden),
    }

    let key_id: String = decode(&row, "key_id")?;
    state
        .api_rate_limiter
        .check_and_record(&[format!("key:{key_id}")], policy.rate_limit())
        .map_err(|retry_after_secs| ApiError::TooManyRequests { retry_after_secs })?;

    let last_used_at: Option<i64> = decode(&row, "last_used_at")?;
    if last_used_at.is_none_or(|last| now.saturating_sub(last) >= LAST_USED_REFRESH_MS) {
        sqlx::query(
            "UPDATE api_keys SET last_used_at = ?1 WHERE id = ?2 \
             AND (last_used_at IS NULL OR last_used_at < ?3)",
        )
        .bind(now)
        .bind(&key_id)
        .bind(now.saturating_sub(LAST_USED_REFRESH_MS))
        .execute(&state.databases.library_write)
        .await
        .map_err(|error| ApiError::database("touch api key last_used", error))?;
        state.databases.bump_write_epoch();
    }

    Ok(SessionContext::for_api_key(
        account,
        expires_at.unwrap_or(0),
        ApiKeyAuth {
            id: key_id,
            name: decode(&row, "key_name")?,
            prefix: decode(&row, "prefix")?,
            scopes: key_scopes,
        },
    ))
}

/// Sliding-window limiter shared by API keys and the per-IP flood guard.
#[derive(Debug, Default)]
pub struct ApiRateLimiter {
    buckets: Mutex<HashMap<String, VecDeque<Instant>>>,
}

impl ApiRateLimiter {
    /// Atomically checks every key and records one request when all admit it.
    ///
    /// Returns `Err(retry_after_secs)` when any key is at its limit; rejected
    /// requests are not recorded.
    pub fn check_and_record(&self, keys: &[String], per_minute: u32) -> Result<(), u64> {
        let per_minute = per_minute.max(1) as usize;
        let now = Instant::now();
        let mut buckets = self.buckets.lock();
        let mut retry_after_secs = 0_u64;

        for key in keys {
            let bucket = buckets.entry(key.clone()).or_default();
            while bucket
                .front()
                .is_some_and(|attempt| now.duration_since(*attempt) >= RATE_WINDOW)
            {
                bucket.pop_front();
            }
            if bucket.len() >= per_minute
                && let Some(blocking) = bucket.get(bucket.len() - per_minute)
            {
                retry_after_secs = retry_after_secs.max(retry_after(now.duration_since(*blocking)));
            }
        }

        if retry_after_secs > 0 {
            return Err(retry_after_secs);
        }
        for key in keys {
            let bucket = buckets.entry(key.clone()).or_default();
            while bucket
                .front()
                .is_some_and(|attempt| now.duration_since(*attempt) >= RATE_WINDOW)
            {
                bucket.pop_front();
            }
            if bucket.len() < per_minute {
                bucket.push_back(now);
            }
        }

        if buckets.len() > MAX_RATE_BUCKETS {
            buckets.retain(|_, attempts| {
                attempts
                    .back()
                    .is_some_and(|attempt| now.duration_since(*attempt) < RATE_WINDOW)
            });
            while buckets.len() > MAX_RATE_BUCKETS {
                let Some(key) = buckets.keys().next().cloned() else {
                    break;
                };
                buckets.remove(&key);
            }
        }
        Ok(())
    }
}

fn retry_after(age: Duration) -> u64 {
    let remaining = RATE_WINDOW.saturating_sub(age);
    let millis = remaining.as_millis();
    let seconds = u64::try_from(millis.div_ceil(1000)).unwrap_or(u64::MAX);
    seconds.max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_key_shape_is_strict() {
        let prefix = "ltc_".to_owned() + &"a".repeat(8);
        let token = format!("{prefix}_{}", "b".repeat(64));
        assert!(is_api_key_token(&token));
        assert!(!is_api_key_token(&token[..token.len() - 1]));
        assert!(!is_api_key_token("ltc_short_secret"));
        assert!(!is_api_key_token(&token.replace('b', "z")));
    }

    #[test]
    fn policy_patch_validates_bounds() {
        let current = ApiPolicy::default();
        let mut policy = current.clone();
        assert!(policy.allows_creation(true));
        assert!(policy.allows_creation(false));
        policy.admin_keys_enabled = false;
        assert!(!policy.allows_creation(true));
        assert!(policy.allows_creation(false));
        policy.admin_keys_enabled = true;
        policy.enabled = false;
        assert!(!policy.allows_creation(true));
        assert!(!policy.allows_creation(false));
        let patched = apply_policy_patch(
            &current,
            PolicyPatch {
                enabled: Some(false),
                max_requests_per_minute: Some(30),
                ..PolicyPatch::default()
            },
        )
        .expect("valid patch");
        assert!(!patched.enabled);
        assert_eq!(patched.max_requests_per_minute, 30);
        assert!(
            apply_policy_patch(
                &current,
                PolicyPatch {
                    max_keys_per_account: Some(0),
                    ..PolicyPatch::default()
                }
            )
            .is_err()
        );
    }

    #[test]
    fn limiter_rejects_after_limit_and_recovers_per_bucket() {
        let limiter = ApiRateLimiter::default();
        let key = [String::from("key:k1")];
        assert_eq!(limiter.check_and_record(&key, 2), Ok(()));
        assert_eq!(limiter.check_and_record(&key, 2), Ok(()));
        assert!(limiter.check_and_record(&key, 2).is_err());
        assert_eq!(
            limiter.check_and_record(&[String::from("key:k2")], 2),
            Ok(())
        );
    }
}
