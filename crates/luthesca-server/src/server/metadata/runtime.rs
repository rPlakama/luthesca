//! Lazy `MetadataRuntime`: config persistence, encrypted Tier-2 API keys,
//! provider registry, rate-limit governor, and background worker lifecycle.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use luthesca_metadata::{
    DEFAULT_AUTO_MATCH_THRESHOLD, MatchPolicy, MetadataProvider, ProviderContext,
    ProviderGovernorDiag, ProviderId, RateGovernor, build_providers,
};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use tokio::sync::{Notify, OnceCell};

use crate::config::Config;
use crate::crypto::SecretKey;
use crate::db::Databases;
use crate::scanner::covers::CoverStore;
use crate::search::CatalogHandle;
use crate::server::ApiError;
use crate::server::events::EventBus;
use crate::server::services::{decode, decode_opt, now_ms};

const CONNECTOR_ID: &str = "metadata-default";
const CONNECTOR_KIND: &str = "metadata";
const AAD_METADATA_KEYS: &[u8] = b"luthesca/metadata-keys";

/// Cached HTTP client context + Wave-1 provider map.
pub(crate) type ProviderBundle = (
    ProviderContext,
    HashMap<ProviderId, Arc<dyn MetadataProvider>>,
);

/// Persisted JSON configuration stored in `external_connectors.config_json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MetadataConfig {
    /// Global opt-in switch (always `false` by default).
    pub enabled: bool,
    /// Optional contact email/URL appended to the polite `User-Agent`.
    pub contact: String,
    /// Enabled providers (Tier 1 enabled by default once global switch is turned on).
    pub enabled_providers: Vec<ProviderId>,
    /// Minimum confidence (`0.50..=1.0`) for automatic matching.
    pub auto_match_threshold: f64,
    /// Minimum confidence (`0.0..=1.0`) shown in the manual metadata review pop-up.
    pub review_min_threshold: f64,
    /// Days to wait before retrying an unmatched item automatically.
    pub retry_cooldown_days: u32,
    /// Default field fetch/overwrite policy.
    pub default_policy: MatchPolicy,
}

impl Default for MetadataConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            contact: String::new(),
            enabled_providers: vec![
                ProviderId::Anilist,
                ProviderId::Mangadex,
                ProviderId::Mangaupdates,
                ProviderId::Ranobedb,
                ProviderId::Openlibrary,
            ],
            auto_match_threshold: DEFAULT_AUTO_MATCH_THRESHOLD,
            review_min_threshold: 0.40,
            retry_cooldown_days: 14,
            default_policy: MatchPolicy::default(),
        }
    }
}

/// Encrypted Tier-2 API keys stored in `external_connectors.auth_blob_enc`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MetadataSecrets {
    pub hardcover_api_key: Option<String>,
}

/// Secret-redacted admin configuration view.
#[derive(Debug, Clone, Serialize)]
pub struct MetadataConfigView {
    pub enabled: bool,
    pub contact: String,
    pub enabled_providers: Vec<ProviderId>,
    pub auto_match_threshold: f64,
    pub review_min_threshold: f64,
    pub retry_cooldown_days: u32,
    pub default_policy: MatchPolicy,
    pub has_hardcover_api_key: bool,
}

/// Patch payload accepted by `PATCH /api/v1/admin/external/metadata`.
#[derive(Debug, Default, Deserialize)]
pub struct MetadataConfigPatch {
    pub enabled: Option<bool>,
    pub contact: Option<String>,
    pub enabled_providers: Option<Vec<ProviderId>>,
    pub auto_match_threshold: Option<f64>,
    pub review_min_threshold: Option<f64>,
    pub retry_cooldown_days: Option<u32>,
    pub default_policy: Option<MatchPolicy>,
    pub hardcover_api_key: Option<String>,
    pub clear_hardcover_api_key: Option<bool>,
}

/// Queue depth counters exposed in Admin diagnostics.
#[derive(Debug, Clone, Default, Serialize)]
pub struct MatchQueueStats {
    pub pending: i64,
    pub running: i64,
    pub done: i64,
    pub needs_review: i64,
    pub failed: i64,
}

/// Admin diagnostics bundle for Metadata Matching.
#[derive(Debug, Clone, Serialize)]
pub struct MetadataDiagnostics {
    pub providers: Vec<ProviderGovernorDiag>,
    pub queue: MatchQueueStats,
}

/// Process-wide metadata matching runtime held in [`crate::server::Services`].
pub struct MetadataRuntime {
    pub(crate) config: Arc<Config>,
    pub(crate) databases: Databases,
    pub(crate) key: Arc<SecretKey>,
    pub(crate) events: EventBus,
    pub(crate) covers: Option<CoverStore>,
    pub(crate) catalog: Arc<CatalogHandle>,
    pub(crate) governor: Arc<RateGovernor>,
    pub(crate) wake: Arc<Notify>,
    settings: RwLock<MetadataConfig>,
    secrets: RwLock<MetadataSecrets>,
    providers: RwLock<Option<ProviderBundle>>,
    loaded: OnceCell<()>,
    worker_started: OnceCell<()>,
}

impl MetadataRuntime {
    /// Builds the runtime with metadata matching disabled until config is loaded.
    #[must_use]
    pub fn new(
        config: Arc<Config>,
        databases: Databases,
        key: Arc<SecretKey>,
        events: EventBus,
        covers: Option<CoverStore>,
        catalog: Arc<CatalogHandle>,
    ) -> Self {
        Self {
            config,
            databases,
            key,
            events,
            covers,
            catalog,
            governor: Arc::new(RateGovernor::new()),
            wake: Arc::new(Notify::new()),
            settings: RwLock::new(MetadataConfig::default()),
            secrets: RwLock::new(MetadataSecrets::default()),
            providers: RwLock::new(None),
            loaded: OnceCell::new(),
            worker_started: OnceCell::new(),
        }
    }

    /// Loads persisted configuration from `external_connectors` once.
    pub async fn ensure_loaded(&self) {
        let _ = self
            .loaded
            .get_or_init(|| async {
                if let Err(err) = self.load_persisted().await {
                    tracing::warn!(%err, "failed to load persisted metadata config");
                }
            })
            .await;
    }

    async fn load_persisted(&self) -> Result<(), ApiError> {
        let row = sqlx::query(
            "SELECT enabled, config_json, auth_blob_enc \
             FROM external_connectors WHERE kind = ?1 LIMIT 1",
        )
        .bind(CONNECTOR_KIND)
        .fetch_optional(&self.databases.library_read)
        .await
        .map_err(|e| ApiError::database("load metadata connector config", e))?;

        let Some(row) = row else {
            return Ok(());
        };
        let enabled = decode::<i64>(&row, "enabled")? != 0;
        let config_json: String = decode(&row, "config_json")?;
        let auth_blob: Option<String> = decode_opt(&row, "auth_blob_enc")?;

        let mut cfg: MetadataConfig = serde_json::from_str(&config_json).unwrap_or_default();
        cfg.enabled = enabled;
        let secrets = match auth_blob {
            Some(enc) if !enc.is_empty() => match self.key.decrypt(AAD_METADATA_KEYS, &enc) {
                Ok(plain) => serde_json::from_str(plain.expose()).unwrap_or_default(),
                Err(err) => {
                    tracing::warn!(%err, "failed to decrypt metadata provider keys");
                    MetadataSecrets::default()
                }
            },
            _ => MetadataSecrets::default(),
        };
        *self.settings.write() = cfg;
        *self.secrets.write() = secrets;
        *self.providers.write() = None;
        Ok(())
    }

    /// Whether metadata matching is currently enabled by the admin.
    pub async fn is_enabled(&self) -> bool {
        self.ensure_loaded().await;
        self.settings.read().enabled
    }

    /// Snapshot of current settings.
    pub async fn config_snapshot(&self) -> MetadataConfig {
        self.ensure_loaded().await;
        self.settings.read().clone()
    }

    /// Secret-redacted admin view.
    pub async fn config_view(&self) -> MetadataConfigView {
        self.ensure_loaded().await;
        let cfg = self.settings.read().clone();
        let has_hc = self
            .secrets
            .read()
            .hardcover_api_key
            .as_deref()
            .is_some_and(|k| !k.trim().is_empty());
        MetadataConfigView {
            enabled: cfg.enabled,
            contact: cfg.contact,
            enabled_providers: cfg.enabled_providers,
            auto_match_threshold: cfg.auto_match_threshold,
            review_min_threshold: cfg.review_min_threshold,
            retry_cooldown_days: cfg.retry_cooldown_days,
            default_policy: cfg.default_policy,
            has_hardcover_api_key: has_hc,
        }
    }

    /// Updates and persists metadata configuration, rebuilding providers live.
    pub async fn update_config(
        self: &Arc<Self>,
        patch: MetadataConfigPatch,
    ) -> Result<MetadataConfigView, ApiError> {
        self.ensure_loaded().await;
        let (next_cfg, next_secrets) = {
            let mut cfg = self.settings.read().clone();
            let mut secrets = self.secrets.read().clone();

            if let Some(enabled) = patch.enabled {
                cfg.enabled = enabled;
            }
            if let Some(contact) = patch.contact {
                let trimmed = contact.trim();
                if trimmed.len() > 200 || trimmed.chars().any(char::is_control) {
                    return Err(ApiError::BadRequest(
                        "contact must be at most 200 printable characters",
                    ));
                }
                cfg.contact = trimmed.to_owned();
            }
            if let Some(providers) = patch.enabled_providers {
                let mut seen = HashSet::new();
                cfg.enabled_providers = providers.into_iter().filter(|p| seen.insert(*p)).collect();
            }
            if let Some(threshold) = patch.auto_match_threshold {
                if !threshold.is_finite() || !(0.50..=1.0).contains(&threshold) {
                    return Err(ApiError::BadRequest(
                        "auto_match_threshold must be between 0.50 and 1.0",
                    ));
                }
                cfg.auto_match_threshold = threshold;
            }
            if let Some(min_threshold) = patch.review_min_threshold {
                if !min_threshold.is_finite() || !(0.0..=1.0).contains(&min_threshold) {
                    return Err(ApiError::BadRequest(
                        "review_min_threshold must be between 0.0 and 1.0",
                    ));
                }
                if min_threshold > cfg.auto_match_threshold {
                    return Err(ApiError::BadRequest(
                        "review_min_threshold cannot exceed auto_match_threshold",
                    ));
                }
                cfg.review_min_threshold = min_threshold;
            }
            if let Some(days) = patch.retry_cooldown_days {
                cfg.retry_cooldown_days = days.clamp(1, 365);
            }
            if let Some(policy) = patch.default_policy {
                cfg.default_policy = policy;
            }
            if patch.clear_hardcover_api_key.unwrap_or(false) {
                secrets.hardcover_api_key = None;
            } else if let Some(key) = patch.hardcover_api_key {
                let trimmed = key.trim();
                if !trimmed.is_empty() {
                    secrets.hardcover_api_key = Some(trimmed.to_owned());
                }
            }
            (cfg, secrets)
        };

        let config_json = serde_json::to_string(&next_cfg).map_err(|_| ApiError::Internal)?;
        let auth_blob_enc = if next_secrets.hardcover_api_key.is_some() {
            let plain = serde_json::to_string(&next_secrets).map_err(|_| ApiError::Internal)?;
            Some(
                self.key
                    .encrypt(AAD_METADATA_KEYS, &plain)
                    .map_err(|e| ApiError::crypto("encrypt metadata keys", e))?,
            )
        } else {
            None
        };
        let now = now_ms();
        sqlx::query(
            "INSERT INTO external_connectors \
             (id, kind, base_url, auth_blob_enc, enabled, created_at, config_json, updated_at) \
             VALUES (?1, ?2, '', ?3, ?4, ?5, ?6, ?5) \
             ON CONFLICT(id) DO UPDATE SET auth_blob_enc = excluded.auth_blob_enc, \
             enabled = excluded.enabled, config_json = excluded.config_json, \
             updated_at = excluded.updated_at",
        )
        .bind(CONNECTOR_ID)
        .bind(CONNECTOR_KIND)
        .bind(auth_blob_enc)
        .bind(i64::from(next_cfg.enabled))
        .bind(now)
        .bind(&config_json)
        .execute(&self.databases.library_write)
        .await
        .map_err(|e| ApiError::database("save metadata config", e))?;
        self.databases.bump_write_epoch();

        *self.settings.write() = next_cfg.clone();
        *self.secrets.write() = next_secrets;
        *self.providers.write() = None;

        if next_cfg.enabled {
            self.start_worker_if_needed().await;
            self.wake.notify_one();
        }
        Ok(self.config_view().await)
    }

    /// Returns the shared HTTP context + provider map, constructing it lazily.
    pub fn provider_bundle(&self) -> Result<ProviderBundle, ApiError> {
        if let Some(cached) = self.providers.read().clone() {
            return Ok(cached);
        }
        let contact = self.settings.read().contact.clone();
        let hc_key = self.secrets.read().hardcover_api_key.clone();
        let ctx = ProviderContext::new(Some(&contact), Arc::clone(&self.governor))
            .map_err(|_| ApiError::Internal)?;
        let map = build_providers(&ctx, hc_key);
        let bundle = (ctx, map);
        *self.providers.write() = Some(bundle.clone());
        Ok(bundle)
    }

    /// Starts the background match worker if not already running.
    pub async fn start_worker_if_needed(self: &Arc<Self>) {
        let runtime = Arc::clone(self);
        let _ = self
            .worker_started
            .get_or_init(|| async move {
                drop(tokio::spawn(async move {
                    super::worker::run_worker_loop(runtime).await;
                }));
            })
            .await;
    }

    /// Wakes the background worker if metadata matching is enabled.
    pub async fn notify_worker(self: &Arc<Self>) {
        if self.is_enabled().await {
            self.start_worker_if_needed().await;
            self.wake.notify_one();
        }
    }

    /// Live queue & governor diagnostics for Admin UI.
    pub async fn diagnostics(&self) -> MetadataDiagnostics {
        let queue = self.queue_stats().await.unwrap_or_default();
        MetadataDiagnostics {
            providers: self.governor.diagnostics(),
            queue,
        }
    }

    async fn queue_stats(&self) -> Result<MatchQueueStats, sqlx::Error> {
        let rows =
            sqlx::query("SELECT state, COUNT(*) AS cnt FROM metadata_match_jobs GROUP BY state")
                .fetch_all(&self.databases.library_read)
                .await?;
        let mut stats = MatchQueueStats::default();
        for row in rows {
            let state: String = row.try_get("state")?;
            let cnt: i64 = row.try_get("cnt")?;
            match state.as_str() {
                "pending" => stats.pending = cnt,
                "running" => stats.running = cnt,
                "done" => stats.done = cnt,
                "needs_review" => stats.needs_review = cnt,
                "failed" => stats.failed = cnt,
                _ => {}
            }
        }
        Ok(stats)
    }
}
