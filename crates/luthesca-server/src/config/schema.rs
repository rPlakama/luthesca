//! Typed `env.yaml` schema, built-in defaults and startup invariants.
//!
//! Kept separate from the loader in [`super`] so the configuration contract
//! stays readable. Every section is strict (`deny_unknown_fields`), so a typo
//! such as `flush_intervel_secs: 20` fails at startup instead of silently
//! running with the default.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::str::FromStr;

use serde::Deserialize;
use serde::de::{self, Deserializer};

use super::ConfigError;

/// How the browser session cookie's `Secure` flag is chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CookieSecure {
    /// Secure exactly when the effective origin is HTTPS (directly or proxied).
    Auto,
    /// Always set `Secure`.
    True,
    /// Never set `Secure` (plain-HTTP LAN deployments only).
    False,
}

/// The media family a library root group holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaType {
    Manga,
    Novel,
    Book,
}

/// Search implementation selected at startup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchEngine {
    Hybrid,
    Nucleo,
    Fts,
}

/// UI theme family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    Dark,
    Light,
    Auto,
}

/// Musika color-spec family driving the Material 3 palette engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum ColorSpec {
    #[serde(rename = "dms")]
    Dms,
    #[serde(rename = "2025")]
    Spec2025,
    #[serde(rename = "2021")]
    Spec2021,
}

/// Material 3 color variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum ColorVariant {
    #[serde(rename = "smart")]
    Smart,
    #[serde(rename = "tonal_spot")]
    TonalSpot,
    #[serde(rename = "vibrant")]
    Vibrant,
    #[serde(rename = "expressive")]
    Expressive,
    #[serde(rename = "neutral")]
    Neutral,
}

/// Generates the [`FromStr`] implementation shared by environment parsing so
/// that every spelling accepted by YAML is accepted by `LUTHESCA_*` too.
macro_rules! choice_from_str {
    ($type:ty, $($token:literal => $variant:ident),+ $(,)?) => {
        impl FromStr for $type {
            type Err = String;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                match value.trim().to_ascii_lowercase().as_str() {
                    $($token => Ok(Self::$variant),)+
                    other => Err(format!(
                        "expected one of [{}], got {other:?}",
                        [$($token),+].join(", ")
                    )),
                }
            }
        }
    };
}

choice_from_str!(
    CookieSecure,
    "auto" => Auto,
    "true" => True,
    "false" => False,
);
choice_from_str!(MediaType, "manga" => Manga, "novel" => Novel, "book" => Book);
choice_from_str!(SearchEngine, "hybrid" => Hybrid, "nucleo" => Nucleo, "fts" => Fts);
choice_from_str!(Theme, "dark" => Dark, "light" => Light, "auto" => Auto);
choice_from_str!(ColorSpec, "dms" => Dms, "2025" => Spec2025, "2021" => Spec2021);
choice_from_str!(
    ColorVariant,
    "smart" => Smart,
    "tonal_spot" => TonalSpot,
    "vibrant" => Vibrant,
    "expressive" => Expressive,
    "neutral" => Neutral,
);

impl<'de> Deserialize<'de> for CookieSecure {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Repr {
            Bool(bool),
            Text(String),
        }

        match Repr::deserialize(deserializer) {
            Ok(Repr::Bool(value)) => Ok(if value { Self::True } else { Self::False }),
            Ok(Repr::Text(value)) => Self::from_str(&value).map_err(de::Error::custom),
            Err(error) => Err(error),
        }
    }
}

/// Root configuration mirroring the `env.yaml` schema.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub server: ServerConfig,
    pub storage: StorageConfig,
    pub database: DatabaseConfig,
    pub write_batch: WriteBatchConfig,
    pub scanner: ScannerConfig,
    pub search: SearchConfig,
    pub security: SecurityConfig,
    pub ui: UiConfig,
}

/// HTTP listener and browser-facing origin settings.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ServerConfig {
    pub bind: String,
    pub port: u16,
    pub base_url: String,
    pub trust_proxy: bool,
    pub cookie_secure: CookieSecure,
    pub max_upload_mib: u32,
    pub shutdown_drain_secs: u64,
}

/// Filesystem locations and size budgets for derived media.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StorageConfig {
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub key_file: PathBuf,
    pub covers_dir: PathBuf,
    pub unpacked_archive_cache_mib: u32,
    pub pdf_tile_cache_mib: u32,
    pub thumbnail_max_edge: u32,
    pub cover_max_edge: u32,
}

/// The two physical SQLite databases and their pool/PRAGMA budgets.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DatabaseConfig {
    pub library_db: PathBuf,
    pub media_db: PathBuf,
    pub read_pool_max: u32,
    pub media_pool_max: u32,
    pub cache_size_kib: u32,
    pub mmap_size_mib: u32,
    pub journal_size_limit_mib: u32,
    pub busy_timeout_ms: u64,
}

/// Batched-`fsync` durability mode.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WriteBatchConfig {
    pub enabled: bool,
    pub fsync_interval_secs: u64,
    pub max_wal_mib: u32,
    pub checkpoint_on_shutdown: bool,
    pub idle_skip_checkpoint: bool,
}

/// `fd` scanner settings and the configured library roots.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ScannerConfig {
    pub fd_bin: String,
    pub parallel_workers: u32,
    pub follow_symlinks: bool,
    pub min_scan_interval_secs: u64,
    pub empty_root_abort_guard: bool,
    pub libraries: Vec<LibraryConfig>,
}

/// One configured library root group.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LibraryConfig {
    pub id: String,
    pub name: String,
    pub media_type: MediaType,
    pub paths: Vec<PathBuf>,
}

/// Hybrid search settings.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SearchConfig {
    pub engine: SearchEngine,
    pub nucleo_budget_mib: u32,
}

/// Authentication, KDF and session hardening.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SecurityConfig {
    pub scrypt_log_n: u32,
    pub scrypt_r: u32,
    pub scrypt_p: u32,
    pub max_concurrent_kdf: u32,
    pub session_ttl_days: u32,
    pub login_rate_limit_per_min: u32,
    /// Opt-in self-service sign-up (`POST /api/v1/auth/register`). Secure by
    /// default: off, so only an administrator can create accounts.
    pub allow_registration: bool,
}

/// UI theme defaults and client cache budget.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UiConfig {
    pub default_theme: Theme,
    pub color_spec: ColorSpec,
    pub color_variant: ColorVariant,
    pub color_contrast: f64,
    pub dynamic_cover_color: bool,
    pub client_text_cache_mib: u32,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind: "127.0.0.1".to_string(),
            port: 8088,
            base_url: "http://127.0.0.1:8088".to_string(),
            trust_proxy: false,
            cookie_secure: CookieSecure::Auto,
            max_upload_mib: 64,
            shutdown_drain_secs: 15,
        }
    }
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            data_dir: PathBuf::from("/var/lib/luthesca"),
            cache_dir: PathBuf::from("/var/cache/luthesca"),
            key_file: PathBuf::from("/var/lib/luthesca/key"),
            covers_dir: PathBuf::from("/var/cache/luthesca/covers"),
            unpacked_archive_cache_mib: 512,
            pdf_tile_cache_mib: 256,
            thumbnail_max_edge: 320,
            cover_max_edge: 4096,
        }
    }
}

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self {
            library_db: PathBuf::from("/var/lib/luthesca/library.db"),
            media_db: PathBuf::from("/var/lib/luthesca/media.db"),
            read_pool_max: 4,
            media_pool_max: 2,
            cache_size_kib: 2048,
            mmap_size_mib: 256,
            journal_size_limit_mib: 16,
            busy_timeout_ms: 5000,
        }
    }
}

impl Default for WriteBatchConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            fsync_interval_secs: 20,
            max_wal_mib: 16,
            checkpoint_on_shutdown: true,
            idle_skip_checkpoint: true,
        }
    }
}

impl Default for ScannerConfig {
    fn default() -> Self {
        Self {
            fd_bin: "fd".to_string(),
            parallel_workers: 4,
            follow_symlinks: false,
            min_scan_interval_secs: 60,
            empty_root_abort_guard: true,
            libraries: Vec::new(),
        }
    }
}

impl Default for SearchConfig {
    fn default() -> Self {
        Self {
            engine: SearchEngine::Hybrid,
            nucleo_budget_mib: 64,
        }
    }
}

impl Default for SecurityConfig {
    fn default() -> Self {
        Self {
            scrypt_log_n: 15,
            scrypt_r: 8,
            scrypt_p: 1,
            max_concurrent_kdf: 4,
            session_ttl_days: 30,
            login_rate_limit_per_min: 10,
            allow_registration: false,
        }
    }
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            default_theme: Theme::Dark,
            color_spec: ColorSpec::Dms,
            color_variant: ColorVariant::Smart,
            color_contrast: 0.4,
            dynamic_cover_color: true,
            client_text_cache_mib: 50,
        }
    }
}

impl Config {
    /// Trims cosmetic whitespace/trailing slashes before validation.
    pub(super) fn normalize(&mut self) {
        self.server.bind = self.server.bind.trim().to_string();
        self.scanner.fd_bin = self.scanner.fd_bin.trim().to_string();
        self.server.base_url = self
            .server
            .base_url
            .trim()
            .trim_end_matches('/')
            .to_string();
    }

    /// Rejects values that would be dangerous or nonsensical at runtime.
    pub(super) fn validate(&self) -> Result<(), ConfigError> {
        let server = &self.server;
        require(!server.bind.is_empty(), "server.bind must not be empty")?;
        require(server.port != 0, "server.port must not be 0")?;
        require(
            server.base_url.starts_with("http://") || server.base_url.starts_with("https://"),
            "server.base_url must be an absolute http(s) URL",
        )?;
        require(
            !server.base_url.contains(char::is_whitespace),
            "server.base_url must not contain whitespace",
        )?;
        let base_url_host = server
            .base_url
            .strip_prefix("http://")
            .or_else(|| server.base_url.strip_prefix("https://"));
        require(
            base_url_host.is_some_and(|rest| !rest.is_empty()),
            "server.base_url must include a host",
        )?;
        for (name, path) in [
            ("storage.data_dir", &self.storage.data_dir),
            ("storage.cache_dir", &self.storage.cache_dir),
            ("storage.key_file", &self.storage.key_file),
            ("storage.covers_dir", &self.storage.covers_dir),
            ("database.library_db", &self.database.library_db),
            ("database.media_db", &self.database.media_db),
        ] {
            require(
                path.is_absolute(),
                format!("{name} must be an absolute path"),
            )?;
        }
        require(
            self.database.read_pool_max > 0,
            "database.read_pool_max must be positive",
        )?;
        require(
            self.database.media_pool_max > 0,
            "database.media_pool_max must be positive",
        )?;
        require(
            self.storage.thumbnail_max_edge > 0,
            "storage.thumbnail_max_edge must be positive",
        )?;
        require(
            self.storage.cover_max_edge >= self.storage.thumbnail_max_edge,
            "storage.cover_max_edge must be at least storage.thumbnail_max_edge",
        )?;
        require(
            self.scanner.parallel_workers > 0,
            "scanner.parallel_workers must be positive",
        )?;
        require(
            !self.scanner.fd_bin.is_empty(),
            "scanner.fd_bin must not be empty",
        )?;
        require(
            (10..=20).contains(&self.security.scrypt_log_n),
            "security.scrypt_log_n must be in 10..=20",
        )?;
        require(
            (1..=32).contains(&self.security.scrypt_r),
            "security.scrypt_r must be in 1..=32",
        )?;
        require(
            (1..=16).contains(&self.security.scrypt_p),
            "security.scrypt_p must be in 1..=16",
        )?;
        require(
            self.security.max_concurrent_kdf > 0,
            "security.max_concurrent_kdf must be positive",
        )?;
        require(
            self.security.session_ttl_days > 0,
            "security.session_ttl_days must be positive",
        )?;
        require(
            self.security.login_rate_limit_per_min > 0,
            "security.login_rate_limit_per_min must be positive",
        )?;
        require(
            self.ui.color_contrast.is_finite() && (0.0..=1.0).contains(&self.ui.color_contrast),
            "ui.color_contrast must be a number in 0.0..=1.0",
        )?;
        let mut ids = BTreeSet::new();
        for library in &self.scanner.libraries {
            require(
                !library.id.trim().is_empty(),
                "scanner.libraries[].id must not be empty",
            )?;
            require(
                ids.insert(library.id.as_str()),
                "duplicate scanner.libraries id",
            )?;
            require(
                !library.name.trim().is_empty(),
                "scanner.libraries[].name must not be empty",
            )?;
            require(
                !library.paths.is_empty(),
                "scanner.libraries[].paths must not be empty",
            )?;
            for path in &library.paths {
                require(
                    path.is_absolute(),
                    "scanner.libraries[].paths must be absolute",
                )?;
            }
        }
        Ok(())
    }
}

fn require(condition: bool, reason: impl Into<String>) -> Result<(), ConfigError> {
    if condition {
        Ok(())
    } else {
        Err(ConfigError::Invalid {
            reason: reason.into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allow_registration_defaults_to_false() {
        let config = Config::default();
        config.validate().expect("built-in defaults are valid");
        assert!(
            !config.security.allow_registration,
            "self-service registration must be opt-in"
        );
    }

    #[test]
    fn allow_registration_is_parsed_as_a_strict_boolean() {
        let enabled: Config =
            serde_yaml_ng::from_str("security:\n  allow_registration: true\n").expect("parse");
        assert!(enabled.security.allow_registration);
        enabled.validate().expect("valid configuration");

        let disabled: Config =
            serde_yaml_ng::from_str("security:\n  allow_registration: false\n").expect("parse");
        assert!(!disabled.security.allow_registration);

        let invalid = serde_yaml_ng::from_str::<Config>("security:\n  allow_registration: maybe\n");
        assert!(invalid.is_err(), "a non-boolean must fail at startup");
    }

    #[test]
    fn shipped_example_keeps_registration_disabled() {
        let example: Config = serde_yaml_ng::from_str(include_str!("../../../../env.yaml.example"))
            .expect("env.yaml.example parses");
        example.validate().expect("env.yaml.example is valid");
        assert!(
            !example.security.allow_registration,
            "the shipped example must stay secure-by-default"
        );
    }
}
