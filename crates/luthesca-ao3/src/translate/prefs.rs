//! Per-account translation preferences (`ao3_translation_prefs`) and endpoint
//! SSRF/egress validation.

use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use crate::config::{AdminTranslationDefault, is_loopback_host, split_host_port};
use crate::consts;
use crate::crypto::{SecretCipher, SecretString, translation_key_aad};
use crate::error::{Ao3Error, Result};
use crate::time::now_secs;

use super::languages::{self, Language};
use super::presets::{self, EngineFamily, Protocol, TranslationPreset};

/// Public view of an account's translation preferences (never includes API key).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranslationPrefsView {
    pub target_lang: String,
    pub engine_kind: String,
    pub endpoint_url: String,
    pub model: String,
    pub has_api_key: bool,
    pub use_admin_default: bool,
    pub translate_notes: bool,
    pub glossary: Vec<(String, String)>,
}

/// Update payload accepted from the API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranslationPrefsUpdate {
    pub target_lang: String,
    pub engine_kind: String,
    pub endpoint_url: String,
    pub model: String,
    /// `Some(Some(new_key))` sets a new key; `Some(None)` clears it; `None` keeps existing.
    pub api_key: Option<Option<String>>,
    pub use_admin_default: bool,
    pub translate_notes: bool,
    pub glossary: Vec<(String, String)>,
}

/// Decrypted runtime preferences for executing a translation job.
#[derive(Clone)]
pub struct ResolvedTranslationPrefs {
    pub target: &'static Language,
    pub preset: &'static TranslationPreset,
    pub endpoint: String,
    pub model: String,
    pub api_key: Option<SecretString>,
    pub translate_notes: bool,
    pub glossary: Vec<(String, String)>,
}

impl ResolvedTranslationPrefs {
    pub fn engine_key(&self) -> String {
        if self.preset.protocol == Protocol::LibreTranslate {
            format!("{}:default", self.preset.id)
        } else {
            format!("{}:{}", self.preset.id, self.model.trim())
        }
    }

    pub fn validate(&self, allow_remote: bool) -> Result<()> {
        if self.endpoint.trim().is_empty() {
            return Err(Ao3Error::Config("translation endpoint is empty".into()));
        }
        parse_endpoint(
            &self.endpoint,
            allow_remote,
            self.preset.family == EngineFamily::Local,
        )?;
        if self.preset.protocol != Protocol::LibreTranslate && self.model.trim().is_empty() {
            return Err(Ao3Error::Config(format!(
                "a model id is required for {}",
                self.preset.label
            )));
        }
        if self.preset.key_required && self.api_key.is_none() {
            return Err(Ao3Error::Config(format!(
                "an API key is required for {}",
                self.preset.label
            )));
        }
        if self.preset.protocol == Protocol::LibreTranslate && self.target.libre_code().is_none() {
            return Err(Ao3Error::Config(format!(
                "LibreTranslate does not support target {}",
                self.target.bcp47
            )));
        }
        Ok(())
    }
}

/// Loads public preferences view for `account_id`.
pub async fn load_prefs_view(pool: &SqlitePool, account_id: i64) -> Result<TranslationPrefsView> {
    #[allow(clippy::type_complexity, reason = "SQLite tuple projection for prefs")]
    let row: Option<(String, String, String, String, String, i64, i64, String)> = sqlx::query_as(
        "SELECT target_lang, engine_kind, endpoint_url, model, api_key_enc, \
                use_admin_default, translate_notes, glossary_json \
         FROM ao3_translation_prefs WHERE account_id = ?",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| Ao3Error::Db(format!("load ao3_translation_prefs: {e}")))?;

    let Some((
        target_lang,
        engine_kind,
        endpoint_url,
        model,
        api_key_enc,
        use_admin_default,
        translate_notes,
        glossary_json,
    )) = row
    else {
        return Ok(TranslationPrefsView {
            target_lang: languages::DEFAULT_TARGET.to_string(),
            engine_kind: presets::DEFAULT_PRESET.to_string(),
            endpoint_url: String::new(),
            model: String::new(),
            has_api_key: false,
            use_admin_default: false,
            translate_notes: true,
            glossary: Vec::new(),
        });
    };

    Ok(TranslationPrefsView {
        target_lang,
        engine_kind,
        endpoint_url,
        model,
        has_api_key: !api_key_enc.trim().is_empty(),
        use_admin_default: use_admin_default != 0,
        translate_notes: translate_notes != 0,
        glossary: serde_json::from_str(&glossary_json).unwrap_or_default(),
    })
}

/// Saves per-account translation preferences, encrypting any API key with
/// `translation_key_aad(account_id)`.
pub async fn save_prefs(
    pool: &SqlitePool,
    cipher: &dyn SecretCipher,
    account_id: i64,
    update: &TranslationPrefsUpdate,
    allow_remote: bool,
) -> Result<TranslationPrefsView> {
    let target = languages::by_code(&update.target_lang).ok_or_else(|| {
        Ao3Error::Validation(format!(
            "unsupported target language: {}",
            update.target_lang
        ))
    })?;
    let preset = presets::by_id(&update.engine_kind);

    let effective_ep = if update.endpoint_url.trim().is_empty() {
        preset.endpoint.to_string()
    } else {
        parse_endpoint(
            &update.endpoint_url,
            allow_remote,
            preset.family == EngineFamily::Local,
        )?
    };
    if !update.use_admin_default && !effective_ep.is_empty() {
        parse_endpoint(
            &effective_ep,
            allow_remote,
            preset.family == EngineFamily::Local,
        )?;
    }

    let glossary_json = serde_json::to_string(&update.glossary)
        .map_err(|e| Ao3Error::Validation(format!("invalid glossary: {e}")))?;
    if glossary_json.len() > consts::TRANSLATION_MAX_GLOSSARY_BYTES {
        return Err(Ao3Error::Validation("glossary exceeds size limit".into()));
    }

    let existing_key_enc: Option<String> =
        sqlx::query_scalar("SELECT api_key_enc FROM ao3_translation_prefs WHERE account_id = ?")
            .bind(account_id)
            .fetch_optional(pool)
            .await
            .map_err(|e| Ao3Error::Db(format!("read api_key_enc: {e}")))?;

    let api_key_enc = match &update.api_key {
        Some(Some(new_key)) if !new_key.trim().is_empty() => {
            cipher.encrypt(&translation_key_aad(account_id), new_key.trim())?
        }
        Some(_) => String::new(),
        None => existing_key_enc.unwrap_or_default(),
    };

    sqlx::query(
        "INSERT INTO ao3_translation_prefs \
         (account_id, target_lang, engine_kind, endpoint_url, model, api_key_enc, \
          use_admin_default, translate_notes, glossary_json, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT(account_id) DO UPDATE SET \
           target_lang = excluded.target_lang, \
           engine_kind = excluded.engine_kind, \
           endpoint_url = excluded.endpoint_url, \
           model = excluded.model, \
           api_key_enc = excluded.api_key_enc, \
           use_admin_default = excluded.use_admin_default, \
           translate_notes = excluded.translate_notes, \
           glossary_json = excluded.glossary_json, \
           updated_at = excluded.updated_at",
    )
    .bind(account_id)
    .bind(target.bcp47)
    .bind(preset.id)
    .bind(update.endpoint_url.trim())
    .bind(update.model.trim())
    .bind(&api_key_enc)
    .bind(i64::from(update.use_admin_default))
    .bind(i64::from(update.translate_notes))
    .bind(&glossary_json)
    .bind(now_secs())
    .execute(pool)
    .await
    .map_err(|e| Ao3Error::Db(format!("upsert ao3_translation_prefs: {e}")))?;

    load_prefs_view(pool, account_id).await
}

/// Resolves decrypted translation settings for `account_id` (falling back to
/// `admin_default` if `use_admin_default` is enabled).
pub async fn resolve_prefs(
    pool: &SqlitePool,
    cipher: &dyn SecretCipher,
    account_id: i64,
    admin_default: Option<&AdminTranslationDefault>,
) -> Result<ResolvedTranslationPrefs> {
    let view = load_prefs_view(pool, account_id).await?;
    let target = languages::by_code(&view.target_lang).unwrap_or_else(languages::default_target);

    if view.use_admin_default {
        let admin = admin_default.ok_or_else(|| {
            Ao3Error::Config("admin default translation provider is not configured".into())
        })?;
        let preset = presets::by_id(&admin.engine_kind);
        let endpoint = if admin.endpoint_url.trim().is_empty() {
            preset.endpoint.to_string()
        } else {
            admin.endpoint_url.trim().trim_end_matches('/').to_string()
        };
        return Ok(ResolvedTranslationPrefs {
            target,
            preset,
            endpoint,
            model: admin.model.trim().to_string(),
            api_key: admin.api_key.as_ref().map(SecretString::new),
            translate_notes: view.translate_notes,
            glossary: view.glossary,
        });
    }

    let preset = presets::by_id(&view.engine_kind);
    let endpoint = if view.endpoint_url.trim().is_empty() {
        preset.endpoint.to_string()
    } else {
        view.endpoint_url.trim().trim_end_matches('/').to_string()
    };

    let api_key_enc: Option<String> =
        sqlx::query_scalar("SELECT api_key_enc FROM ao3_translation_prefs WHERE account_id = ?")
            .bind(account_id)
            .fetch_optional(pool)
            .await
            .map_err(|e| Ao3Error::Db(format!("load api_key_enc: {e}")))?;

    let api_key = match api_key_enc {
        Some(ct) if !ct.trim().is_empty() => {
            let pt = cipher.decrypt(&translation_key_aad(account_id), ct.trim())?;
            Some(SecretString::new(pt))
        }
        _ => None,
    };

    Ok(ResolvedTranslationPrefs {
        target,
        preset,
        endpoint,
        model: view.model,
        api_key,
        translate_notes: view.translate_notes,
        glossary: view.glossary,
    })
}

/// Validates SSRF/egress rules for a translation provider endpoint:
/// - Hosted providers must use HTTPS (unless loopback or `allow_remote`).
/// - Local engines must be loopback (unless `allow_remote`).
/// - No credentials, query strings, or fragments.
pub fn parse_endpoint(value: &str, allow_remote: bool, local_engine: bool) -> Result<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(Ao3Error::Config("translation endpoint is empty".into()));
    }
    if trimmed
        .chars()
        .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return Err(Ao3Error::Config(
            "translation endpoint must not contain whitespace or control characters".into(),
        ));
    }
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return Err(Ao3Error::Config(format!(
            "translation endpoint must be an absolute http(s) URL, got {value:?}"
        )));
    };
    let scheme = scheme.to_ascii_lowercase();
    if !matches!(scheme.as_str(), "http" | "https") {
        return Err(Ao3Error::Config(format!(
            "translation endpoint must use http or https, got {scheme:?}"
        )));
    }
    if rest.contains(['?', '#', '@']) {
        return Err(Ao3Error::Config(
            "translation endpoint must not contain credentials, query, or fragment".into(),
        ));
    }
    let (authority, path) = match rest.split_once('/') {
        Some((authority, path)) => (authority, format!("/{path}")),
        None => (rest, String::new()),
    };
    let (host, port) = split_host_port("translation endpoint", authority)?;
    if host.is_empty() || port == Some(0) {
        return Err(Ao3Error::Config(
            "translation endpoint has invalid host or port".into(),
        ));
    }
    let loopback = is_loopback_host(host);
    if local_engine && !loopback && !allow_remote {
        return Err(Ao3Error::SsrfBlocked(format!(
            "local translation engine must be loopback ({host:?} blocked)"
        )));
    }
    if scheme == "http" && !loopback && !allow_remote {
        return Err(Ao3Error::SsrfBlocked(format!(
            "hosted translation provider {host:?} requires https"
        )));
    }
    let path = path.trim_end_matches('/');
    Ok(format!("{scheme}://{authority}{path}"))
}
