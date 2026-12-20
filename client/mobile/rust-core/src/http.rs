use std::sync::RwLock;
use std::time::Duration;

use reqwest::header::{AUTHORIZATION, ETAG, IF_NONE_MATCH};
use reqwest::{Client, StatusCode};
use thiserror::Error;

use crate::cache::{now_unix_secs, CacheDb, CacheError};

#[derive(Debug, Error)]
pub enum HttpError {
    #[error("not configured: missing server URL")]
    NotConfigured,
    #[error("network error: {0}")]
    Network(#[from] reqwest::Error),
    #[error("http status {status}: {body}")]
    Status { status: u16, body: String },
    #[error("cache error: {0}")]
    Cache(#[from] CacheError),
}

#[derive(Default, Clone)]
struct AuthConfig {
    base_url: String,
    api_key: String,
}

pub struct NativeHttpClient {
    client: Client,
    auth: RwLock<AuthConfig>,
}

impl NativeHttpClient {
    pub fn new() -> Result<Self, HttpError> {
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(12))
            .timeout(Duration::from_secs(30))
            .pool_max_idle_per_host(8)
            .gzip(true)
            .brotli(true)
            .user_agent("LuthescaMobile/0.2 (Android; Rust)")
            .build()?;
        Ok(Self {
            client,
            auth: RwLock::new(AuthConfig::default()),
        })
    }

    pub fn update_auth(&self, base_url: &str, api_key: &str) {
        if let Ok(mut cfg) = self.auth.write() {
            cfg.base_url = base_url.trim().trim_end_matches('/').to_string();
            cfg.api_key = api_key.trim().to_string();
        }
    }

    pub fn base_url(&self) -> String {
        self.auth
            .read()
            .map(|g| g.base_url.clone())
            .unwrap_or_default()
    }

    /// Fetches JSON from `path` using the systematic SQLite cache with TTL + ETag `If-None-Match`
    /// revalidation (`304 Not Modified`) and offline fallback to stale cache when unreachable.
    pub async fn fetch_cached_json(
        &self,
        db: &CacheDb,
        path: &str,
        category: &str,
        ttl_secs: i64,
        force_refresh: bool,
    ) -> Result<(String, Option<String>), HttpError> {
        let cfg = self
            .auth
            .read()
            .map(|g| g.clone())
            .unwrap_or_default();
        if cfg.base_url.is_empty() {
            return Err(HttpError::NotConfigured);
        }

        let normalized_path = if path.starts_with('/') {
            path.to_string()
        } else {
            format!("/{path}")
        };
        let cache_key = format!("{}|{}", cfg.base_url, normalized_path);
        let cached = db.get_http(&cache_key)?;
        let now = now_unix_secs();

        if !force_refresh {
            if let Some(ref entry) = cached {
                if entry.is_fresh(now) {
                    return Ok((entry.body.clone(), entry.etag.clone()));
                }
            }
        }

        let url = format!("{}{}", cfg.base_url, normalized_path);
        let mut req = self.client.get(&url);
        if !cfg.api_key.is_empty() {
            req = req.header(AUTHORIZATION, format!("Bearer {}", cfg.api_key));
        }
        if let Some(ref etag) = cached.as_ref().and_then(|e| e.etag.clone()) {
            req = req.header(IF_NONE_MATCH, etag);
        }

        match req.send().await {
            Ok(resp) => {
                let status = resp.status();
                if status == StatusCode::NOT_MODIFIED {
                    if let Some(entry) = cached {
                        let _ = db.touch_http(&cache_key, ttl_secs);
                        return Ok((entry.body, entry.etag));
                    }
                }
                let etag = resp
                    .headers()
                    .get(ETAG)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string);
                let body = resp.text().await?;
                if !status.is_success() {
                    return Err(HttpError::Status {
                        status: status.as_u16(),
                        body,
                    });
                }
                let _ = db.put_http(&cache_key, category, &body, etag.as_deref(), ttl_secs);
                Ok((body, etag))
            }
            Err(net_err) => {
                // Offline graceful fallback: serve stale cache if available
                if let Some(entry) = cached {
                    Ok((entry.body, entry.etag))
                } else {
                    Err(HttpError::Network(net_err))
                }
            }
        }
    }
}
