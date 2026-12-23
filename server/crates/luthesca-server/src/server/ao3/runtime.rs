//! Lazy `Ao3Runtime` lifecycle, `SecretCipher` bridge, and config persistence.
//!
//! When AO3 is disabled (the default), `ao3.db` is **never** opened or created.
//! Enabling AO3 via Admin External settings persists the config into
//! `library.db`'s `external_connectors` table, lazily opens `ao3.db` next to
//! `library.db`, and spawns a background task forwarding translation progress
//! to the per-account SSE stream.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use dashmap::DashMap;
use luthesca_ao3::{
    AdminTranslationDefault, Ao3Config, Ao3Error, Ao3Service, CheckpointMode, SecretCipher,
    SolverMode, TranslationJobState, TranslationProgress, default_known_tags_db_path,
    validate_solver_url,
};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::{OnceCell, RwLock as AsyncRwLock};

use crate::crypto::SecretKey;
use crate::db::Databases;
use crate::server::ApiError;
use crate::server::events::{EventBus, ExternalConfigNotice};
use crate::server::services::{decode, decode_opt, now_ms};

/// Purpose AAD for encrypting the Admin default translation API key.
pub const AAD_AO3_TRANSLATE_DEFAULT: &[u8] = b"luthesca/ao3-translate-default";

const CONNECTOR_ID: &str = "ao3-default";
const CONNECTOR_KIND: &str = "ao3instance";

impl SecretCipher for SecretKey {
    fn encrypt(&self, aad: &[u8], plaintext: &str) -> luthesca_ao3::Result<String> {
        SecretKey::encrypt(self, aad, plaintext).map_err(|err| Ao3Error::Crypto(err.to_string()))
    }

    fn decrypt(&self, aad: &[u8], encoded: &str) -> luthesca_ao3::Result<String> {
        SecretKey::decrypt(self, aad, encoded)
            .map(|secret| secret.expose().to_owned())
            .map_err(|err| Ao3Error::Crypto(err.to_string()))
    }
}

/// Public feature flags advertised in `/api/v1/auth/me`, `/api/v1/auth/login`,
/// and `external_config_changed` SSE events.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeaturesView {
    pub ao3_enabled: bool,
    pub ao3_writes_enabled: bool,
    pub ao3_translation_enabled: bool,
}

/// Public, secret-redacted AO3 configuration returned by Admin External routes.
#[derive(Debug, Clone, Serialize)]
pub struct Ao3ConfigView {
    pub enabled: bool,
    pub allow_writes: bool,
    pub base_url: String,
    pub search_base_url: Option<String>,
    pub work_base_url: Option<String>,
    pub min_spacing_ms: u64,
    pub cache_images: bool,
    pub user_agent: String,
    pub translation_enabled: bool,
    pub allow_remote_local_models: bool,
    pub default_translation_engine: String,
    pub default_translation_endpoint: String,
    pub default_translation_model: String,
    pub has_default_api_key: bool,
    pub flaresolverr_mode: String,
    pub flaresolverr_url: String,
    pub flaresolverr_allow_remote: bool,
}

/// Patch body accepted by `PATCH /api/v1/admin/external/ao3`.
#[derive(Debug, Default, Deserialize)]
pub struct Ao3ConfigPatch {
    pub enabled: Option<bool>,
    pub allow_writes: Option<bool>,
    pub base_url: Option<String>,
    pub search_base_url: Option<String>,
    pub work_base_url: Option<String>,
    pub min_spacing_ms: Option<u64>,
    pub cache_images: Option<bool>,
    pub user_agent: Option<String>,
    pub translation_enabled: Option<bool>,
    pub allow_remote_local_models: Option<bool>,
    pub default_translation_engine: Option<String>,
    pub default_translation_endpoint: Option<String>,
    pub default_translation_model: Option<String>,
    pub default_translation_api_key: Option<String>,
    pub clear_default_translation_api_key: Option<bool>,
    pub flaresolverr_mode: Option<String>,
    pub flaresolverr_url: Option<String>,
    pub flaresolverr_allow_remote: Option<bool>,
}

/// JSON blob stored in `external_connectors.config_json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedAo3Config {
    #[serde(default)]
    allow_writes: bool,
    #[serde(default)]
    search_base_url: Option<String>,
    #[serde(default)]
    work_base_url: Option<String>,
    #[serde(default = "default_spacing_ms")]
    min_spacing_ms: u64,
    #[serde(default = "default_true")]
    cache_images: bool,
    #[serde(default = "default_user_agent")]
    user_agent: String,
    #[serde(default = "default_true")]
    translation_enabled: bool,
    #[serde(default)]
    allow_remote_local_models: bool,
    #[serde(default = "default_engine")]
    default_translation_engine: String,
    #[serde(default)]
    default_translation_endpoint: String,
    #[serde(default)]
    default_translation_model: String,
    #[serde(default = "default_flaresolverr_mode")]
    flaresolverr_mode: String,
    #[serde(default = "default_flaresolverr_url")]
    flaresolverr_url: String,
    #[serde(default)]
    flaresolverr_allow_remote: bool,
}

fn default_flaresolverr_mode() -> String {
    "off".to_owned()
}

fn default_flaresolverr_url() -> String {
    luthesca_ao3::consts::FLARESOLVERR_DEFAULT_URL.to_owned()
}

fn default_spacing_ms() -> u64 {
    luthesca_ao3::consts::DEFAULT_MIN_SPACING_MS
}

fn default_true() -> bool {
    true
}

fn default_user_agent() -> String {
    luthesca_ao3::consts::USER_AGENT.to_owned()
}

fn default_engine() -> String {
    "none".to_owned()
}

impl Default for PersistedAo3Config {
    fn default() -> Self {
        Self {
            allow_writes: false,
            search_base_url: None,
            work_base_url: None,
            min_spacing_ms: default_spacing_ms(),
            cache_images: true,
            user_agent: default_user_agent(),
            translation_enabled: true,
            allow_remote_local_models: false,
            default_translation_engine: default_engine(),
            default_translation_endpoint: String::new(),
            default_translation_model: String::new(),
            flaresolverr_mode: default_flaresolverr_mode(),
            flaresolverr_url: default_flaresolverr_url(),
            flaresolverr_allow_remote: false,
        }
    }
}

/// Lazy runtime manager for `Ao3Service` held inside `Services`.
pub struct Ao3Runtime {
    db_path: PathBuf,
    known_tags_db_path: PathBuf,
    databases: Databases,
    key: Arc<SecretKey>,
    events: EventBus,
    config: RwLock<Ao3Config>,
    config_loaded: OnceCell<()>,
    service: AsyncRwLock<Option<Arc<Ao3Service>>>,
    account_map: Arc<DashMap<i64, String>>,
}

impl Ao3Runtime {
    /// Constructs the runtime with AO3 disabled by default (never touches disk).
    #[must_use]
    pub fn new(databases: Databases, key: Arc<SecretKey>, events: EventBus) -> Self {
        let db_path = databases
            .paths()
            .library
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("ao3.db");
        let known_tags_db_path = default_known_tags_db_path(&db_path);
        let default_cfg = Ao3Config {
            enabled: false,
            ..Ao3Config::default()
        };
        Self {
            db_path,
            known_tags_db_path,
            databases,
            key,
            events,
            config: RwLock::new(default_cfg),
            config_loaded: OnceCell::new(),
            service: AsyncRwLock::new(None),
            account_map: Arc::new(DashMap::new()),
        }
    }

    /// Path where `ao3.db` is created once AO3 is enabled.
    #[must_use]
    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    /// Path where the shareable `ao3_known_tags.db` is created once AO3 is enabled.
    #[must_use]
    pub fn known_tags_db_path(&self) -> &Path {
        &self.known_tags_db_path
    }

    /// Deterministic positive `i64` account key for `luthesca-ao3`, recording
    /// the reverse mapping so translation SSE events route back to the account.
    pub fn ao3_account_id(&self, account_id: &str) -> i64 {
        let digest = Sha256::digest(account_id.as_bytes());
        let mut raw = [0u8; 8];
        raw.copy_from_slice(&digest[..8]);
        let masked = u64::from_be_bytes(raw) & (i64::MAX as u64);
        let id = i64::try_from(masked).unwrap_or(1).max(1);
        self.account_map.insert(id, account_id.to_owned());
        id
    }

    /// Loads persisted config from `external_connectors` once (never opens `ao3.db`).
    pub async fn ensure_config_loaded(&self) {
        let _ = self
            .config_loaded
            .get_or_init(|| async {
                if let Err(err) = self.load_persisted_config().await {
                    tracing::warn!(error = %err, "failed to load persisted AO3 connector config");
                }
            })
            .await;
    }

    async fn load_persisted_config(&self) -> Result<(), ApiError> {
        let row = sqlx::query(
            "SELECT base_url, auth_blob_enc, enabled, config_json \
             FROM external_connectors WHERE kind = ?1 LIMIT 1",
        )
        .bind(CONNECTOR_KIND)
        .fetch_optional(&self.databases.library_read)
        .await
        .map_err(|err| ApiError::database("load external_connectors ao3", err))?;

        let Some(row) = row else {
            return Ok(());
        };

        let base_url: String = decode(&row, "base_url")?;
        let auth_blob_enc: Option<String> = decode_opt(&row, "auth_blob_enc")?;
        let enabled: i64 = decode(&row, "enabled")?;
        let config_json: String = decode(&row, "config_json")?;
        let persisted: PersistedAo3Config = serde_json::from_str(&config_json).unwrap_or_default();

        let api_key = match auth_blob_enc.as_deref().filter(|s| !s.is_empty()) {
            Some(blob) => match self.key.decrypt(AAD_AO3_TRANSLATE_DEFAULT, blob) {
                Ok(secret) => Some(secret.expose().to_owned()),
                Err(err) => {
                    tracing::error!(error = %err, "failed to decrypt AO3 default translation key");
                    None
                }
            },
            None => None,
        };

        let default_translation = build_default_translation(
            &persisted.default_translation_engine,
            &persisted.default_translation_endpoint,
            &persisted.default_translation_model,
            api_key,
        );

        let flaresolverr_mode = SolverMode::parse_str(&persisted.flaresolverr_mode)
            .as_str()
            .to_owned();
        let flaresolverr_url = if persisted.flaresolverr_url.trim().is_empty() {
            default_flaresolverr_url()
        } else {
            persisted.flaresolverr_url
        };

        let next = Ao3Config {
            enabled: enabled != 0,
            writes_enabled: persisted.allow_writes,
            base_url: luthesca_ao3::normalize_base_url(&base_url)
                .unwrap_or_else(|_| luthesca_ao3::consts::BASE_URL.to_owned()),
            search_base_url: luthesca_ao3::normalize_optional_mirror_url(
                persisted.search_base_url.as_deref(),
            )
            .ok()
            .flatten(),
            work_base_url: luthesca_ao3::normalize_optional_mirror_url(
                persisted.work_base_url.as_deref(),
            )
            .ok()
            .flatten(),
            min_spacing_ms: persisted.min_spacing_ms.clamp(500, 60_000),
            image_cache_enabled: persisted.cache_images,
            user_agent: luthesca_ao3::consts::USER_AGENT.to_owned(),
            translation_enabled: persisted.translation_enabled,
            translation_allow_remote: persisted.allow_remote_local_models,
            default_translation,
            flaresolverr_mode,
            flaresolverr_url,
            flaresolverr_allow_remote: persisted.flaresolverr_allow_remote,
        };
        *self.config.write() = next;
        Ok(())
    }

    /// Returns the live feature flags advertised to authenticated clients.
    pub async fn features(&self) -> FeaturesView {
        self.ensure_config_loaded().await;
        features_from_config(&self.config.read())
    }

    /// Returns the current secret-redacted configuration view.
    pub async fn config_view(&self) -> Ao3ConfigView {
        self.ensure_config_loaded().await;
        config_view_from(&self.config.read())
    }

    /// Returns the raw runtime `Ao3Config` snapshot.
    pub async fn config_snapshot(&self) -> Ao3Config {
        self.ensure_config_loaded().await;
        self.config.read().clone()
    }

    /// Returns the open `Ao3Service` if currently active, without opening `ao3.db`.
    pub async fn service_if_open(&self) -> Option<Arc<Ao3Service>> {
        self.service.read().await.clone()
    }

    /// Returns the active `Ao3Service`, lazily opening `ao3.db` on first use.
    /// Returns `ApiError::Ao3Disabled` when AO3 is disabled (never creating `ao3.db`).
    pub async fn service(&self) -> Result<Arc<Ao3Service>, ApiError> {
        self.ensure_config_loaded().await;
        if !self.config.read().enabled {
            return Err(ApiError::Ao3Disabled);
        }
        if let Some(existing) = self.service.read().await.as_ref() {
            return Ok(Arc::clone(existing));
        }

        let mut guard = self.service.write().await;
        let cfg = self.config.read().clone();
        if !cfg.enabled {
            return Err(ApiError::Ao3Disabled);
        }
        if let Some(existing) = guard.as_ref() {
            return Ok(Arc::clone(existing));
        }

        let cipher: Arc<dyn SecretCipher> = Arc::clone(&self.key) as Arc<dyn SecretCipher>;
        let svc = Ao3Service::open_with_known_tags_db(
            &self.db_path,
            &self.known_tags_db_path,
            cfg,
            cipher,
        )
        .await
        .map_err(|err| {
            tracing::error!(error = %err, "failed to open ao3.db / ao3_known_tags.db");
            ApiError::Internal
        })?;
        let arc = Arc::new(svc);
        spawn_translation_forwarder(
            Arc::clone(&arc),
            self.events.clone(),
            Arc::clone(&self.account_map),
        );
        *guard = Some(Arc::clone(&arc));
        Ok(arc)
    }

    /// Validates, persists, and applies an Admin External AO3 config patch.
    pub async fn update_config(&self, patch: Ao3ConfigPatch) -> Result<Ao3ConfigView, ApiError> {
        self.ensure_config_loaded().await;
        let current = self.config.read().clone();

        let enabled = patch.enabled.unwrap_or(current.enabled);
        let writes_enabled = patch.allow_writes.unwrap_or(current.writes_enabled);
        let base_url = match patch.base_url {
            Some(raw) => luthesca_ao3::normalize_base_url(&raw).map_err(|_| {
                ApiError::BadRequest("base_url must be a valid http:// or https:// origin")
            })?,
            None => current.base_url.clone(),
        };
        let search_base_url = match patch.search_base_url {
            Some(raw) => luthesca_ao3::normalize_optional_mirror_url(Some(&raw)).map_err(|_| {
                ApiError::BadRequest("search_base_url must be a valid http:// or https:// origin")
            })?,
            None => current.search_base_url.clone(),
        };
        let work_base_url = match patch.work_base_url {
            Some(raw) => luthesca_ao3::normalize_optional_mirror_url(Some(&raw)).map_err(|_| {
                ApiError::BadRequest("work_base_url must be a valid http:// or https:// origin")
            })?,
            None => current.work_base_url.clone(),
        };
        let min_spacing_ms = match patch.min_spacing_ms {
            Some(ms) if ms < 500 => {
                return Err(ApiError::BadRequest(
                    "min_spacing_ms must be at least 500 ms",
                ));
            }
            Some(ms) => ms.min(60_000),
            None => current.min_spacing_ms,
        };
        let image_cache_enabled = patch.cache_images.unwrap_or(current.image_cache_enabled);
        let _ = patch.user_agent;
        let user_agent = luthesca_ao3::consts::USER_AGENT.to_owned();
        let translation_enabled = patch
            .translation_enabled
            .unwrap_or(current.translation_enabled);
        let translation_allow_remote = patch
            .allow_remote_local_models
            .unwrap_or(current.translation_allow_remote);

        let cur_tr = current.default_translation.as_ref();
        let engine = patch
            .default_translation_engine
            .map(|s| s.trim().to_owned())
            .unwrap_or_else(|| {
                cur_tr
                    .map(|t| t.engine_kind.clone())
                    .unwrap_or_else(default_engine)
            });
        let endpoint = patch
            .default_translation_endpoint
            .map(|s| s.trim().to_owned())
            .unwrap_or_else(|| cur_tr.map(|t| t.endpoint_url.clone()).unwrap_or_default());
        let model = patch
            .default_translation_model
            .map(|s| s.trim().to_owned())
            .unwrap_or_else(|| cur_tr.map(|t| t.model.clone()).unwrap_or_default());

        let api_key = if patch.clear_default_translation_api_key.unwrap_or(false) {
            None
        } else if let Some(new_key) = patch
            .default_translation_api_key
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
        {
            Some(new_key)
        } else {
            cur_tr.and_then(|t| t.api_key.clone())
        };

        let auth_blob_enc = match api_key.as_deref() {
            Some(plain) => Some(
                self.key
                    .encrypt(AAD_AO3_TRANSLATE_DEFAULT, plain)
                    .map_err(|err| ApiError::crypto("encrypt AO3 default translation key", err))?,
            ),
            None => None,
        };

        let flaresolverr_mode = match patch.flaresolverr_mode {
            Some(raw) => match raw.trim().to_ascii_lowercase().as_str() {
                "" | "off" => "off".to_owned(),
                "auto" => "auto".to_owned(),
                "on" => "on".to_owned(),
                _ => {
                    return Err(ApiError::BadRequest(
                        "flaresolverr_mode must be off, auto, or on",
                    ));
                }
            },
            None => current.flaresolverr_mode.clone(),
        };
        let flaresolverr_allow_remote = patch
            .flaresolverr_allow_remote
            .unwrap_or(current.flaresolverr_allow_remote);
        let flaresolverr_url_touched = patch.flaresolverr_url.is_some();
        let raw_solver_url = match patch.flaresolverr_url {
            Some(raw) => {
                let trimmed = raw.trim().to_owned();
                if trimmed.is_empty() {
                    default_flaresolverr_url()
                } else {
                    trimmed
                }
            }
            None => current.flaresolverr_url.clone(),
        };
        let flaresolverr_url = if flaresolverr_mode != "off" || flaresolverr_url_touched {
            validate_solver_url(&raw_solver_url, flaresolverr_allow_remote)
                .map_err(|err| super::map_ao3_error("ao3 flaresolverr url", err))?
        } else {
            raw_solver_url
        };

        let default_translation = build_default_translation(&engine, &endpoint, &model, api_key);
        let next = Ao3Config {
            enabled,
            writes_enabled,
            base_url: base_url.clone(),
            search_base_url: search_base_url.clone(),
            work_base_url: work_base_url.clone(),
            min_spacing_ms,
            image_cache_enabled,
            user_agent: user_agent.clone(),
            translation_enabled,
            translation_allow_remote,
            default_translation,
            flaresolverr_mode: flaresolverr_mode.clone(),
            flaresolverr_url: flaresolverr_url.clone(),
            flaresolverr_allow_remote,
        };

        let persisted = PersistedAo3Config {
            allow_writes: writes_enabled,
            search_base_url,
            work_base_url,
            min_spacing_ms,
            cache_images: image_cache_enabled,
            user_agent,
            translation_enabled,
            allow_remote_local_models: translation_allow_remote,
            default_translation_engine: engine,
            default_translation_endpoint: endpoint,
            default_translation_model: model,
            flaresolverr_mode,
            flaresolverr_url,
            flaresolverr_allow_remote,
        };
        let config_json = serde_json::to_string(&persisted).map_err(|_| ApiError::Internal)?;
        let now = now_ms();

        sqlx::query(
            "INSERT INTO external_connectors \
             (id, kind, base_url, auth_blob_enc, enabled, config_json, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) \
             ON CONFLICT(id) DO UPDATE SET \
                base_url = excluded.base_url, \
                auth_blob_enc = excluded.auth_blob_enc, \
                enabled = excluded.enabled, \
                config_json = excluded.config_json, \
                updated_at = excluded.updated_at",
        )
        .bind(CONNECTOR_ID)
        .bind(CONNECTOR_KIND)
        .bind(&base_url)
        .bind(&auth_blob_enc)
        .bind(i64::from(enabled))
        .bind(&config_json)
        .bind(now)
        .bind(now)
        .execute(&self.databases.library_write)
        .await
        .map_err(|err| ApiError::database("save external_connectors ao3", err))?;
        self.databases.bump_write_epoch();

        *self.config.write() = next.clone();

        if enabled {
            let existing = self.service.read().await.clone();
            if let Some(svc) = existing {
                svc.update_config(next.clone()).await;
            } else {
                let _ = self.service().await?;
            }
        } else {
            let mut guard = self.service.write().await;
            *guard = None;
        }

        let features = features_from_config(&next);
        self.events
            .publish_external_config_changed(ExternalConfigNotice::new(features));

        Ok(config_view_from(&next))
    }

    /// Checkpoints `ao3.db` if it is currently open (no-op when disabled).
    pub async fn checkpoint(&self, mode: CheckpointMode) -> Option<(i64, i64, i64)> {
        let svc = self.service_if_open().await?;
        match svc.checkpoint(mode).await {
            Ok(tuple) => Some(tuple),
            Err(err) => {
                tracing::warn!(error = %err, "ao3.db WAL checkpoint failed");
                None
            }
        }
    }

    /// Checkpoints `ao3_known_tags.db` if AO3 is currently open (no-op when disabled).
    pub async fn checkpoint_known_tags(&self, mode: CheckpointMode) -> Option<(i64, i64, i64)> {
        let svc = self.service_if_open().await?;
        match svc.checkpoint_known_tags(mode).await {
            Ok(tuple) => Some(tuple),
            Err(err) => {
                tracing::warn!(error = %err, "ao3_known_tags.db WAL checkpoint failed");
                None
            }
        }
    }
}

pub(crate) fn normalize_engine_kind(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "openai_compat" | "openai-compat" | "openai" => "custom-openai".to_owned(),
        "anthropic" => "claude".to_owned(),
        "nanogpt" => "nano-gpt".to_owned(),
        other => other.to_owned(),
    }
}

fn build_default_translation(
    engine: &str,
    endpoint: &str,
    model: &str,
    api_key: Option<String>,
) -> Option<AdminTranslationDefault> {
    let engine = normalize_engine_kind(engine);
    if engine.is_empty() || engine == "none" {
        return None;
    }
    Some(AdminTranslationDefault {
        engine_kind: engine,
        endpoint_url: endpoint.trim().to_owned(),
        model: model.trim().to_owned(),
        api_key,
    })
}

fn features_from_config(cfg: &Ao3Config) -> FeaturesView {
    FeaturesView {
        ao3_enabled: cfg.enabled,
        ao3_writes_enabled: cfg.enabled && cfg.writes_enabled,
        ao3_translation_enabled: cfg.enabled && cfg.translation_enabled,
    }
}

fn config_view_from(cfg: &Ao3Config) -> Ao3ConfigView {
    let tr = cfg.default_translation.as_ref();
    Ao3ConfigView {
        enabled: cfg.enabled,
        allow_writes: cfg.writes_enabled,
        base_url: cfg.base_url.clone(),
        search_base_url: cfg.search_base_url.clone(),
        work_base_url: cfg.work_base_url.clone(),
        min_spacing_ms: cfg.min_spacing_ms,
        cache_images: cfg.image_cache_enabled,
        user_agent: cfg.user_agent.clone(),
        translation_enabled: cfg.translation_enabled,
        allow_remote_local_models: cfg.translation_allow_remote,
        default_translation_engine: tr
            .map(|t| t.engine_kind.clone())
            .unwrap_or_else(default_engine),
        default_translation_endpoint: tr.map(|t| t.endpoint_url.clone()).unwrap_or_default(),
        default_translation_model: tr.map(|t| t.model.clone()).unwrap_or_default(),
        has_default_api_key: tr.and_then(|t| t.api_key.as_ref()).is_some(),
        flaresolverr_mode: cfg.flaresolverr_mode.clone(),
        flaresolverr_url: cfg.flaresolverr_url.clone(),
        flaresolverr_allow_remote: cfg.flaresolverr_allow_remote,
    }
}

fn spawn_translation_forwarder(
    service: Arc<Ao3Service>,
    events: EventBus,
    account_map: Arc<DashMap<i64, String>>,
) {
    let mut rx = service.subscribe_translation_progress();
    tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(progress) => {
                    let Some(account_id) = account_map.get(&progress.account_id).map(|v| v.clone())
                    else {
                        continue;
                    };
                    let payload = translation_progress_payload(&progress);
                    events.publish_ao3_translation(account_id, payload);
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
}

pub fn translation_progress_payload(progress: &TranslationProgress) -> serde_json::Value {
    let status = match progress.state {
        TranslationJobState::Running => "running",
        TranslationJobState::Done => "completed",
        TranslationJobState::Cancelled => "cancelled",
        TranslationJobState::Failed => "failed",
    };
    let pct = if progress.total_blocks > 0 {
        ((progress.done_blocks as f64 / progress.total_blocks as f64) * 100.0)
            .round()
            .clamp(0.0, 100.0) as u64
    } else if matches!(progress.state, TranslationJobState::Done) {
        100
    } else {
        0
    };
    serde_json::json!({
        "type": "ao3_translation",
        "work_id": progress.work_id,
        "chapter_idx": progress.chapter_idx,
        "target_lang": progress.target_lang,
        "status": status,
        "state": progress.state,
        "done_blocks": progress.done_blocks,
        "total_blocks": progress.total_blocks,
        "completed_chunks": progress.done_blocks,
        "total_chunks": progress.total_blocks,
        "pct": pct,
        "error": progress.error,
        "updated_at": progress.updated_at,
    })
}
