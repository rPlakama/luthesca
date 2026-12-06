//! `LUTHESCA_*` environment overrides for [`Config`].
//!
//! Sectioned names (`LUTHESCA_<SECTION>_<FIELD>`, e.g. `LUTHESCA_SERVER_PORT`)
//! are canonical. Flat `LUTHESCA_<FIELD>` aliases (`LUTHESCA_PORT`,
//! `LUTHESCA_KEY_FILE`, ...) are accepted for container deployments, and the
//! sectioned spelling wins when both are set. Unknown `LUTHESCA_*` variables
//! are ignored for forward compatibility, like the reference projects.

use std::fmt;
use std::str::FromStr;

use super::{Config, ConfigError, EnvMap};

/// Applies `LUTHESCA_<SECTION>_<FIELD>` (and flat `LUTHESCA_<FIELD>`) overrides.
pub(super) fn apply_env_overrides(config: &mut Config, env: &EnvMap) -> Result<(), ConfigError> {
    macro_rules! o {
        ($env:expr, bool $section:ident, $field:ident, $target:expr) => {
            if let Some((name, raw)) = lookup_env($env, stringify!($section), stringify!($field)) {
                $target = parse_bool(&name, raw)?;
            }
        };
        ($env:expr, $section:ident, $field:ident, $target:expr) => {
            if let Some((name, raw)) = lookup_env($env, stringify!($section), stringify!($field)) {
                $target = parse_env_value(&name, raw)?;
            }
        };
    }
    o!(env, SERVER, BIND, config.server.bind);
    o!(env, SERVER, PORT, config.server.port);
    o!(env, SERVER, BASE_URL, config.server.base_url);
    o!(env, bool SERVER, TRUST_PROXY, config.server.trust_proxy);
    o!(env, SERVER, COOKIE_SECURE, config.server.cookie_secure);
    o!(env, SERVER, MAX_UPLOAD_MIB, config.server.max_upload_mib);
    o!(
        env,
        SERVER,
        SHUTDOWN_DRAIN_SECS,
        config.server.shutdown_drain_secs
    );
    o!(env, STORAGE, DATA_DIR, config.storage.data_dir);
    o!(env, STORAGE, CACHE_DIR, config.storage.cache_dir);
    o!(env, STORAGE, KEY_FILE, config.storage.key_file);
    o!(env, STORAGE, COVERS_DIR, config.storage.covers_dir);
    o!(
        env,
        STORAGE,
        UNPACKED_ARCHIVE_CACHE_MIB,
        config.storage.unpacked_archive_cache_mib
    );
    o!(
        env,
        STORAGE,
        PDF_TILE_CACHE_MIB,
        config.storage.pdf_tile_cache_mib
    );
    o!(
        env,
        STORAGE,
        THUMBNAIL_MAX_EDGE,
        config.storage.thumbnail_max_edge
    );
    o!(env, STORAGE, COVER_MAX_EDGE, config.storage.cover_max_edge);
    o!(env, DATABASE, LIBRARY_DB, config.database.library_db);
    o!(env, DATABASE, MEDIA_DB, config.database.media_db);
    o!(env, DATABASE, READ_POOL_MAX, config.database.read_pool_max);
    o!(
        env,
        DATABASE,
        MEDIA_POOL_MAX,
        config.database.media_pool_max
    );
    o!(
        env,
        DATABASE,
        CACHE_SIZE_KIB,
        config.database.cache_size_kib
    );
    o!(env, DATABASE, MMAP_SIZE_MIB, config.database.mmap_size_mib);
    o!(
        env,
        DATABASE,
        JOURNAL_SIZE_LIMIT_MIB,
        config.database.journal_size_limit_mib
    );
    o!(
        env,
        DATABASE,
        BUSY_TIMEOUT_MS,
        config.database.busy_timeout_ms
    );
    o!(env, bool WRITE_BATCH, ENABLED, config.write_batch.enabled);
    o!(
        env,
        WRITE_BATCH,
        FSYNC_INTERVAL_SECS,
        config.write_batch.fsync_interval_secs
    );
    o!(
        env,
        WRITE_BATCH,
        MAX_WAL_MIB,
        config.write_batch.max_wal_mib
    );
    o!(env, bool WRITE_BATCH, CHECKPOINT_ON_SHUTDOWN, config.write_batch.checkpoint_on_shutdown);
    o!(env, bool WRITE_BATCH, IDLE_SKIP_CHECKPOINT, config.write_batch.idle_skip_checkpoint);
    o!(env, SCANNER, FD_BIN, config.scanner.fd_bin);
    o!(
        env,
        SCANNER,
        PARALLEL_WORKERS,
        config.scanner.parallel_workers
    );
    o!(env, bool SCANNER, FOLLOW_SYMLINKS, config.scanner.follow_symlinks);
    o!(
        env,
        SCANNER,
        MIN_SCAN_INTERVAL_SECS,
        config.scanner.min_scan_interval_secs
    );
    o!(env, bool SCANNER, EMPTY_ROOT_ABORT_GUARD, config.scanner.empty_root_abort_guard);
    if let Some((name, raw)) = lookup_env(env, "SCANNER", "LIBRARIES") {
        config.scanner.libraries =
            serde_yaml_ng::from_str(raw).map_err(|error| ConfigError::Env {
                name,
                reason: error.to_string(),
            })?;
    }
    o!(env, SEARCH, ENGINE, config.search.engine);
    o!(
        env,
        SEARCH,
        NUCLEO_BUDGET_MIB,
        config.search.nucleo_budget_mib
    );
    o!(env, SECURITY, SCRYPT_LOG_N, config.security.scrypt_log_n);
    o!(env, SECURITY, SCRYPT_R, config.security.scrypt_r);
    o!(env, SECURITY, SCRYPT_P, config.security.scrypt_p);
    o!(
        env,
        SECURITY,
        MAX_CONCURRENT_KDF,
        config.security.max_concurrent_kdf
    );
    o!(
        env,
        SECURITY,
        SESSION_TTL_DAYS,
        config.security.session_ttl_days
    );
    o!(
        env,
        SECURITY,
        LOGIN_RATE_LIMIT_PER_MIN,
        config.security.login_rate_limit_per_min
    );
    o!(
        env,
        bool SECURITY,
        ALLOW_REGISTRATION,
        config.security.allow_registration
    );
    o!(env, UI, DEFAULT_THEME, config.ui.default_theme);
    o!(env, UI, COLOR_SPEC, config.ui.color_spec);
    o!(env, UI, COLOR_VARIANT, config.ui.color_variant);
    o!(env, UI, COLOR_CONTRAST, config.ui.color_contrast);
    o!(env, bool UI, DYNAMIC_COVER_COLOR, config.ui.dynamic_cover_color);
    o!(
        env,
        UI,
        CLIENT_TEXT_CACHE_MIB,
        config.ui.client_text_cache_mib
    );
    Ok(())
}

/// Resolves a sectioned override, falling back to the flat alias spelling.
fn lookup_env<'a>(env: &'a EnvMap, section: &str, field: &str) -> Option<(String, &'a str)> {
    let sectioned = format!("LUTHESCA_{section}_{field}");
    if let Some(raw) = env.get(&sectioned) {
        return Some((sectioned, raw));
    }
    let flat = format!("LUTHESCA_{field}");
    env.get(&flat).map(|raw| (flat, raw.as_str()))
}

fn parse_env_value<T>(name: &str, raw: &str) -> Result<T, ConfigError>
where
    T: FromStr,
    T::Err: fmt::Display,
{
    raw.trim()
        .parse()
        .map_err(|error: T::Err| ConfigError::Env {
            name: name.to_string(),
            reason: error.to_string(),
        })
}

fn parse_bool(name: &str, raw: &str) -> Result<bool, ConfigError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        other => Err(ConfigError::Env {
            name: name.to_string(),
            reason: format!("expected a boolean (true/false/1/0/on/off), got {other:?}"),
        }),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::config::DiscoveryPaths;

    fn env(pairs: &[(&str, &str)]) -> EnvMap {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect()
    }

    fn no_config_file() -> DiscoveryPaths {
        DiscoveryPaths {
            xdg_config_home: None,
            home: None,
            system_config: PathBuf::from("/nonexistent/luthesca/env.yaml"),
            dotenv_candidates: Vec::new(),
        }
    }

    #[test]
    fn allow_registration_can_be_enabled_from_the_environment() {
        for value in ["true", "1", "yes", "on", "TRUE"] {
            let mut config = Config::default();
            apply_env_overrides(
                &mut config,
                &env(&[("LUTHESCA_SECURITY_ALLOW_REGISTRATION", value)]),
            )
            .expect("boolean override");
            assert!(
                config.security.allow_registration,
                "value {value:?} must enable registration"
            );
        }

        // The flat alias is accepted, and the sectioned spelling wins when both
        // are set.
        let mut config = Config::default();
        apply_env_overrides(
            &mut config,
            &env(&[("LUTHESCA_ALLOW_REGISTRATION", "true")]),
        )
        .expect("flat alias");
        assert!(config.security.allow_registration);
        let mut config = Config::default();
        apply_env_overrides(
            &mut config,
            &env(&[
                ("LUTHESCA_ALLOW_REGISTRATION", "true"),
                ("LUTHESCA_SECURITY_ALLOW_REGISTRATION", "false"),
            ]),
        )
        .expect("sectioned override wins");
        assert!(!config.security.allow_registration);
    }

    #[test]
    fn invalid_allow_registration_override_is_rejected_with_the_variable_name() {
        let mut config = Config::default();
        let error = apply_env_overrides(
            &mut config,
            &env(&[("LUTHESCA_SECURITY_ALLOW_REGISTRATION", "maybe")]),
        )
        .expect_err("a non-boolean must be rejected");
        assert!(matches!(error, ConfigError::Env { .. }), "{error}");
        assert!(
            error
                .to_string()
                .contains("LUTHESCA_SECURITY_ALLOW_REGISTRATION"),
            "{error}"
        );
    }

    #[test]
    fn allow_registration_env_override_flows_through_the_public_loader() {
        let config = Config::from_sources(
            &[],
            &env(&[("LUTHESCA_SECURITY_ALLOW_REGISTRATION", "on")]),
            &no_config_file(),
        )
        .expect("loader accepts the override");
        assert!(config.security.allow_registration);

        let defaults = Config::from_sources(&[], &EnvMap::new(), &no_config_file())
            .expect("built-in defaults");
        assert!(!defaults.security.allow_registration);
    }
}
