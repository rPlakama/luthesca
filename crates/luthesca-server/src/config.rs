//! Typed `env.yaml` configuration loader (T0.2).
//!
//! Exactly one immutable [`Config`] is resolved once at startup. Sources, in
//! descending precedence:
//!
//! 1. `--config /path/to/env.yaml`
//! 2. `LUTHESCA_CONFIG`
//! 3. `$XDG_CONFIG_HOME/luthesca/env.yaml` (fallback `~/.config/luthesca/env.yaml`)
//! 4. `/etc/luthesca/env.yaml`
//! 5. the built-in safe defaults: [`Config::default`]
//!
//! and finally overlaid with `LUTHESCA_*` environment variables for
//! container/NixOS deployments (see the `env` submodule for the exact naming).
//!
//! Every file that is actually parsed is first validated against security
//! standard S5: it must be a regular file (symlinks are refused), owned by the
//! effective uid (root is allowed for the system file), and not group- or
//! world-writable (`mode & 0o022 == 0`). `.env` files are held to the same
//! standard, are allowlisted to the `LUTHESCA_` prefix, and may not set
//! security-sensitive keys such as `LUTHESCA_KEY_FILE`; an insecure `.env` is
//! ignored with a warning instead of being trusted.
//!
//! This module is the only place that reads `std::env`. Everything else is
//! pure: [`Config::from_sources`] takes the arguments, environment and
//! discovery locations explicitly, so unit tests never mutate global state.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use thiserror::Error;

mod env;
mod schema;

pub use schema::{
    ColorSpec, ColorVariant, Config, CookieSecure, DatabaseConfig, LibraryConfig, MediaType,
    ScannerConfig, SearchConfig, SearchEngine, SecurityConfig, ServerConfig, StorageConfig, Theme,
    UiConfig, WriteBatchConfig,
};

use env::apply_env_overrides;

/// A configuration failure carrying an actionable startup message.
#[derive(Debug, Error)]
pub enum ConfigError {
    /// The selected configuration file could not be stat'ed or read.
    #[error("cannot read configuration file {path:?}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    /// S5 refused the selected configuration file.
    #[error("refusing insecure configuration file {path:?}: {reason}")]
    Insecure { path: PathBuf, reason: String },
    /// The YAML was well formed but invalid for the typed schema.
    #[error("invalid configuration file {path:?}: {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: serde_yaml_ng::Error,
    },
    /// A `LUTHESCA_*` environment override could not be parsed.
    #[error("invalid environment override {name}: {reason}")]
    Env { name: String, reason: String },
    /// The merged configuration failed semantic validation.
    #[error("invalid configuration: {reason}")]
    Invalid { reason: String },
    /// `--config` was passed without a path.
    #[error("--config requires a file path")]
    MissingConfigArg,
}

/// Environment variables, keeping only the UTF-8 pairs configuration can use.
pub type EnvMap = BTreeMap<String, String>;

/// Filesystem locations consulted while discovering `env.yaml` and `.env`.
///
/// Production code uses [`DiscoveryPaths::from_environment`]; tests construct
/// the struct directly with temporary paths.
#[derive(Debug, Clone)]
pub struct DiscoveryPaths {
    /// `$XDG_CONFIG_HOME`, when set and non-empty.
    pub xdg_config_home: Option<PathBuf>,
    /// `$HOME`, used for the `~/.config` fallback.
    pub home: Option<PathBuf>,
    /// The system-wide configuration file (fourth precedence rung).
    pub system_config: PathBuf,
    /// `.env` candidates. Process environment variables still win over them.
    pub dotenv_candidates: Vec<PathBuf>,
}

impl DiscoveryPaths {
    /// Derives the standard Linux locations from the process environment.
    pub fn from_environment(env: &EnvMap) -> Self {
        let xdg_config_home = env
            .get("XDG_CONFIG_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        let home = env
            .get("HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        let mut dotenv_candidates = Vec::new();
        // S5: a CWD `.env` is only ever read from a development build.
        if cfg!(debug_assertions) {
            dotenv_candidates.push(PathBuf::from(".env"));
        }
        if let Some(config_dir) = config_dir(xdg_config_home.as_deref(), home.as_deref()) {
            dotenv_candidates.push(config_dir.join(".env"));
        }
        Self {
            xdg_config_home,
            home,
            system_config: PathBuf::from("/etc/luthesca/env.yaml"),
            dotenv_candidates,
        }
    }

    /// `$XDG_CONFIG_HOME/luthesca`, else `$HOME/.config/luthesca`.
    fn user_config_dir(&self) -> Option<PathBuf> {
        config_dir(self.xdg_config_home.as_deref(), self.home.as_deref())
    }

    /// Discovery rungs 3 and 4, in precedence order, with the flag that allows
    /// a root-owned file (system service) for the `/etc` rung.
    fn candidates(&self) -> Vec<(PathBuf, bool)> {
        let mut candidates = Vec::with_capacity(2);
        if let Some(config_dir) = self.user_config_dir() {
            candidates.push((config_dir.join("env.yaml"), false));
        }
        candidates.push((self.system_config.clone(), true));
        candidates
    }
}

fn config_dir(xdg_config_home: Option<&Path>, home: Option<&Path>) -> Option<PathBuf> {
    match xdg_config_home {
        Some(xdg) => Some(xdg.join("luthesca")),
        None => home.map(|home| home.join(".config").join("luthesca")),
    }
}

impl Config {
    /// Resolves the configuration for this process. The only function in the
    /// crate that reads `std::env`; call it once at startup and share the
    /// result as an immutable `Arc<Config>`.
    pub fn load() -> Result<Self, ConfigError> {
        let args: Vec<String> = std::env::args_os()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect();
        let env = process_environment();
        let discovery = DiscoveryPaths::from_environment(&env);
        Self::from_sources(&args, &env, &discovery)
    }

    /// Pure counterpart of [`Config::load`]: arguments, environment and
    /// discovery locations are supplied explicitly. Owner-private `.env`
    /// candidates are merged in here, without overriding real process
    /// variables.
    pub fn from_sources(
        args: &[String],
        env: &EnvMap,
        discovery: &DiscoveryPaths,
    ) -> Result<Self, ConfigError> {
        let env = merge_dotenv(env.clone(), discovery);
        let mut config = match select_config_file(args, &env, discovery)? {
            Some((path, allow_root_owner)) => read_config(&path, allow_root_owner)?,
            None => Self::default(),
        };
        apply_env_overrides(&mut config, &env)?;
        config.normalize();
        config.validate()?;
        Ok(config)
    }
}

/// Convenience alias for [`Config::load`]; the startup entry point.
pub fn load() -> Result<Config, ConfigError> {
    Config::load()
}

fn process_environment() -> EnvMap {
    std::env::vars_os()
        .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)))
        .collect()
}

/// Picks the configuration file for this boot.
///
/// Returns `None` when no file exists and the built-in defaults should be used.
/// An explicitly selected file must exist: silently falling back to defaults
/// would mask a broken deployment.
fn select_config_file(
    args: &[String],
    env: &EnvMap,
    discovery: &DiscoveryPaths,
) -> Result<Option<(PathBuf, bool)>, ConfigError> {
    if let Some(path) = config_arg(args)? {
        let allow_root_owner = path == discovery.system_config;
        return Ok(Some((path, allow_root_owner)));
    }
    if let Some(value) = env.get("LUTHESCA_CONFIG") {
        if value.is_empty() {
            return Err(ConfigError::Invalid {
                reason: "LUTHESCA_CONFIG is set but empty".to_string(),
            });
        }
        let path = PathBuf::from(value);
        let allow_root_owner = path == discovery.system_config;
        return Ok(Some((path, allow_root_owner)));
    }
    for (candidate, allow_root_owner) in discovery.candidates() {
        match std::fs::symlink_metadata(&candidate) {
            Ok(_metadata) => return Ok(Some((candidate, allow_root_owner))),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) => {}
            Err(source) => {
                return Err(ConfigError::Io {
                    path: candidate,
                    source,
                });
            }
        }
    }
    Ok(None)
}

/// Extracts the last `--config <path>` / `--config=<path>` argument.
fn config_arg(args: &[String]) -> Result<Option<PathBuf>, ConfigError> {
    let mut selected = None;
    let mut arguments = args.iter();
    while let Some(argument) = arguments.next() {
        if argument == "--config" {
            let path = arguments.next().ok_or(ConfigError::MissingConfigArg)?;
            selected = Some(PathBuf::from(path));
        } else if let Some(path) = argument.strip_prefix("--config=") {
            if path.is_empty() {
                return Err(ConfigError::MissingConfigArg);
            }
            selected = Some(PathBuf::from(path));
        }
    }
    Ok(selected)
}

fn read_config(path: &Path, allow_root_owner: bool) -> Result<Config, ConfigError> {
    verify_secure_file(path, allow_root_owner)?;
    let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    if text.trim().is_empty() {
        return Ok(Config::default());
    }
    serde_yaml_ng::from_str(&text).map_err(|source| ConfigError::Parse {
        path: path.to_path_buf(),
        source,
    })
}

/// S5 file-security gate applied before any configuration file is parsed.
fn verify_secure_file(path: &Path, allow_root_owner: bool) -> Result<(), ConfigError> {
    let metadata = std::fs::symlink_metadata(path).map_err(|source| ConfigError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let insecure = |reason: String| ConfigError::Insecure {
        path: path.to_path_buf(),
        reason,
    };
    if metadata.file_type().is_symlink() {
        return Err(insecure(
            "symlinks are refused; point the loader at the real file".to_string(),
        ));
    }
    if !metadata.file_type().is_file() {
        return Err(insecure("not a regular file".to_string()));
    }
    use std::os::unix::fs::MetadataExt;
    let effective_uid = effective_uid();
    if !owner_is_trusted(metadata.uid(), effective_uid, allow_root_owner) {
        return Err(insecure(format!(
            "owned by uid {}, expected uid {} (or root for the system file)",
            metadata.uid(),
            effective_uid
        )));
    }
    let mode = metadata.mode() & 0o7777;
    if mode & 0o022 != 0 {
        return Err(insecure(format!(
            "mode {mode:04o} is group/world-writable; chmod 0640 {}",
            path.display()
        )));
    }
    if mode & 0o007 != 0 {
        tracing::warn!(
            path = %path.display(),
            mode = %format!("{mode:04o}"),
            "configuration file is world-accessible; chmod 0640 once it holds credentials"
        );
    }
    Ok(())
}

/// True when the file owner is the effective user, or root for the system file.
fn owner_is_trusted(file_uid: u32, effective_uid: u32, allow_root_owner: bool) -> bool {
    file_uid == effective_uid || (allow_root_owner && file_uid == 0)
}

fn effective_uid() -> u32 {
    // SAFETY: `geteuid(2)` takes no arguments, cannot fail, and returns the
    // caller's effective user ID; it has no memory or thread preconditions.
    unsafe { libc::geteuid() }
}

/// Loads all readable `.env` candidates into `env` without overriding real
/// process variables. Insecure `.env` files are warned about and ignored.
fn merge_dotenv(mut env: EnvMap, discovery: &DiscoveryPaths) -> EnvMap {
    for path in &discovery.dotenv_candidates {
        match read_dotenv(path) {
            Ok(entries) => {
                for (key, value) in entries {
                    env.entry(key).or_insert(value);
                }
            }
            Err(reason) => {
                tracing::warn!(path = %path.display(), %reason, "ignoring .env file");
            }
        }
    }
    env
}

fn read_dotenv(path: &Path) -> Result<Vec<(String, String)>, String> {
    match std::fs::symlink_metadata(path) {
        Ok(_metadata) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("cannot stat: {error}")),
    }
    verify_secure_file(path, false).map_err(|error| error.to_string())?;
    let text = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
    Ok(parse_dotenv(&text))
}

/// Parses the `LUTHESCA_*` entries of a `.env` file, dropping denylisted keys.
fn parse_dotenv(text: &str) -> Vec<(String, String)> {
    let mut entries = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if !key.starts_with("LUTHESCA_") {
            continue;
        }
        if is_denied_dotenv_key(key) {
            tracing::warn!(%key, "ignoring security-sensitive variable from .env");
            continue;
        }
        let value = value.trim().trim_matches(['"', '\'']);
        entries.push((key.to_string(), value.to_string()));
    }
    entries
}

/// Keys a `.env` file may never set: they redirect the config or crypto roots.
fn is_denied_dotenv_key(key: &str) -> bool {
    key == "LUTHESCA_CONFIG" || key.ends_with("_KEY_FILE")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::fs::symlink;
    use tempfile::TempDir;

    fn discovery(root: &TempDir) -> DiscoveryPaths {
        DiscoveryPaths {
            xdg_config_home: Some(root.path().join("xdg")),
            home: Some(root.path().join("home")),
            system_config: root.path().join("etc/luthesca/env.yaml"),
            dotenv_candidates: Vec::new(),
        }
    }

    fn write(path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, text).unwrap();
    }

    fn load(
        args: &[&str],
        env: &[(&str, &str)],
        discovery: &DiscoveryPaths,
    ) -> Result<Config, ConfigError> {
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_string()).collect();
        let env: EnvMap = env
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect();
        Config::from_sources(&args, &env, discovery)
    }

    fn load_cli(
        path: &Path,
        env: &[(&str, &str)],
        discovery: &DiscoveryPaths,
    ) -> Result<Config, ConfigError> {
        load(&["--config", path.to_str().unwrap()], env, discovery)
    }

    #[test]
    fn built_in_defaults_are_safe_and_valid() {
        let config = Config::default();
        config.validate().unwrap();
        assert_eq!(config.server.bind, "127.0.0.1");
        assert_eq!(config.server.port, 8088);
        assert!(!config.server.trust_proxy);
        assert_eq!(config.server.cookie_secure, CookieSecure::Auto);
        assert_eq!(config.write_batch.fsync_interval_secs, 20);
        assert_eq!(config.scanner.parallel_workers, 4);
        assert!(config.scanner.libraries.is_empty());
        assert_eq!(config.search.engine, SearchEngine::Hybrid);
        assert_eq!(config.ui.default_theme, Theme::Dark);
    }

    #[test]
    fn example_env_yaml_is_loader_parseable() {
        let example: Config =
            serde_yaml_ng::from_str(include_str!("../../../env.yaml.example")).unwrap();
        example.validate().unwrap();
        assert_eq!(example.server.port, 8088);
        assert_eq!(example.scanner.libraries.len(), 3);
    }

    #[test]
    fn unknown_fields_are_rejected_with_the_key_name() {
        let root = TempDir::new().unwrap();
        let paths = discovery(&root);
        for (yaml, needle) in [
            (
                "write_batch:\n  flush_intervel_secs: 20\n",
                "flush_intervel_secs",
            ),
            ("serve:\n  port: 1\n", "serve"),
            (
                "scanner:\n  libraries:\n    - id: a\n      name: A\n      media_type: manga\n      paths: [/srv/a]\n      colour: red\n",
                "colour",
            ),
        ] {
            let file = root.path().join("unknown.yaml");
            write(&file, yaml);
            let error = load_cli(&file, &[], &paths).unwrap_err();
            assert!(matches!(error, ConfigError::Parse { .. }), "{error}");
            let message = error.to_string();
            assert!(message.contains(needle), "{message} lacks {needle}");
        }
    }

    #[test]
    fn bad_yaml_types_are_rejected() {
        let root = TempDir::new().unwrap();
        let paths = discovery(&root);
        let file = root.path().join("types.yaml");
        write(&file, "server:\n  port: not-a-port\n");
        let error = load_cli(&file, &[], &paths).unwrap_err();
        assert!(matches!(error, ConfigError::Parse { .. }), "{error}");
        write(&file, "ui:\n  color_contrast: bright\n");
        let error = load_cli(&file, &[], &paths).unwrap_err();
        assert!(matches!(error, ConfigError::Parse { .. }), "{error}");
    }

    #[test]
    fn symlinked_config_is_refused() {
        let root = TempDir::new().unwrap();
        let paths = discovery(&root);
        let target = root.path().join("target.yaml");
        write(&target, "server:\n  port: 1234\n");
        let link = root.path().join("link.yaml");
        symlink(&target, &link).unwrap();
        let error = load_cli(&link, &[], &paths).unwrap_err();
        assert!(matches!(error, ConfigError::Insecure { .. }), "{error}");
        assert!(error.to_string().contains("symlink"), "{error}");
    }

    #[test]
    fn non_regular_config_is_refused() {
        let root = TempDir::new().unwrap();
        let paths = discovery(&root);
        let directory = root.path().join("config-dir");
        std::fs::create_dir_all(&directory).unwrap();
        let error = load_cli(&directory, &[], &paths).unwrap_err();
        assert!(matches!(error, ConfigError::Insecure { .. }), "{error}");
        assert!(error.to_string().contains("regular file"), "{error}");
    }

    #[test]
    fn group_or_world_writable_config_is_refused() {
        let root = TempDir::new().unwrap();
        let paths = discovery(&root);
        for mode in [0o666, 0o664, 0o622, 0o607] {
            let file = root.path().join(format!("writable-{mode:o}.yaml"));
            write(&file, "server:\n  port: 1234\n");
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
            let error = load_cli(&file, &[], &paths).unwrap_err();
            assert!(
                matches!(error, ConfigError::Insecure { .. }),
                "mode {mode:o}: {error}"
            );
            assert!(
                error.to_string().contains("writable"),
                "mode {mode:o}: {error}"
            );
        }
        for mode in [0o600, 0o640] {
            let file = root.path().join(format!("private-{mode:o}.yaml"));
            write(&file, "server:\n  port: 4321\n");
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
            assert_eq!(load_cli(&file, &[], &paths).unwrap().server.port, 4321);
        }
    }

    #[test]
    fn discovery_precedence_rungs() {
        let root = TempDir::new().unwrap();
        let paths = discovery(&root);
        let cli = root.path().join("cli.yaml");
        let env_file = root.path().join("env-file.yaml");
        let xdg_file = paths
            .xdg_config_home
            .as_ref()
            .unwrap()
            .join("luthesca/env.yaml");
        let system_file = paths.system_config.clone();
        write(&cli, "server:\n  port: 1111\n");
        write(&env_file, "server:\n  port: 2222\n");
        write(&xdg_file, "server:\n  port: 3333\n");
        write(&system_file, "server:\n  port: 4444\n");

        let cli_arg = cli.to_str().unwrap();
        let env_arg = env_file.to_str().unwrap();
        assert_eq!(
            load(
                &["--config", cli_arg],
                &[("LUTHESCA_CONFIG", env_arg)],
                &paths
            )
            .unwrap()
            .server
            .port,
            1111
        );
        assert_eq!(
            load(&[], &[("LUTHESCA_CONFIG", env_arg)], &paths)
                .unwrap()
                .server
                .port,
            2222
        );
        assert_eq!(load(&[], &[], &paths).unwrap().server.port, 3333);
        std::fs::remove_file(&xdg_file).unwrap();
        assert_eq!(load(&[], &[], &paths).unwrap().server.port, 4444);
        std::fs::remove_file(&system_file).unwrap();
        assert_eq!(load(&[], &[], &paths).unwrap().server.port, 8088);
    }

    #[test]
    fn home_fallback_is_used_when_xdg_is_unset() {
        let root = TempDir::new().unwrap();
        let mut paths = discovery(&root);
        paths.xdg_config_home = None;
        let home = root.path().join("home");
        write(
            &home.join(".config/luthesca/env.yaml"),
            "server:\n  port: 5555\n",
        );
        paths.home = Some(home);
        assert_eq!(load(&[], &[], &paths).unwrap().server.port, 5555);
    }

    #[test]
    fn explicit_config_must_exist() {
        let root = TempDir::new().unwrap();
        let paths = discovery(&root);
        let missing = root.path().join("missing.yaml");
        let error = load_cli(&missing, &[], &paths).unwrap_err();
        assert!(matches!(error, ConfigError::Io { .. }), "{error}");
        let error = load(&[], &[("LUTHESCA_CONFIG", "/nonexistent/x.yaml")], &paths).unwrap_err();
        assert!(matches!(error, ConfigError::Io { .. }), "{error}");
        let error = load(&[], &[("LUTHESCA_CONFIG", "")], &paths).unwrap_err();
        assert!(matches!(error, ConfigError::Invalid { .. }), "{error}");
    }

    #[test]
    fn env_overrides_beat_the_file() {
        let root = TempDir::new().unwrap();
        let paths = discovery(&root);
        let file = root.path().join("env.yaml");
        write(
            &file,
            "server:\n  port: 8080\n  bind: \"0.0.0.0\"\nwrite_batch:\n  enabled: false\n",
        );
        let config = load_cli(
            &file,
            &[
                ("LUTHESCA_SERVER_PORT", "9090"),
                ("LUTHESCA_SERVER_TRUST_PROXY", "on"),
                ("LUTHESCA_WRITE_BATCH_ENABLED", "true"),
                ("LUTHESCA_STORAGE_KEY_FILE", "/tmp/luthesca.key"),
                ("LUTHESCA_UI_DEFAULT_THEME", "light"),
                ("LUTHESCA_SEARCH_ENGINE", "fts"),
            ],
            &paths,
        )
        .unwrap();
        assert_eq!(config.server.port, 9090);
        assert!(config.server.trust_proxy);
        assert!(config.write_batch.enabled);
        assert_eq!(config.storage.key_file, PathBuf::from("/tmp/luthesca.key"));
        assert_eq!(config.ui.default_theme, Theme::Light);
        assert_eq!(config.search.engine, SearchEngine::Fts);
        assert_eq!(config.server.bind, "0.0.0.0");

        let flat = load_cli(&file, &[("LUTHESCA_PORT", "7777")], &paths).unwrap();
        assert_eq!(flat.server.port, 7777);
        let both = load_cli(
            &file,
            &[("LUTHESCA_PORT", "7777"), ("LUTHESCA_SERVER_PORT", "9090")],
            &paths,
        )
        .unwrap();
        assert_eq!(both.server.port, 9090);

        // Unknown LUTHESCA_* variables stay ignored for forward compatibility.
        let future = load(&[], &[("LUTHESCA_FUTURE_KNOB", "x")], &paths).unwrap();
        assert_eq!(future.server.port, 8088);
    }

    #[test]
    fn libraries_can_be_overridden_from_the_environment() {
        let root = TempDir::new().unwrap();
        let paths = discovery(&root);
        let value = "[{id: manga, name: Manga, media_type: manga, paths: [/srv/manga]}]";
        let config = load(&[], &[("LUTHESCA_SCANNER_LIBRARIES", value)], &paths).unwrap();
        assert_eq!(config.scanner.libraries.len(), 1);
        assert_eq!(config.scanner.libraries[0].id, "manga");
        assert_eq!(config.scanner.libraries[0].media_type, MediaType::Manga);
    }

    #[test]
    fn bad_env_overrides_are_rejected_with_the_variable_name() {
        let root = TempDir::new().unwrap();
        let paths = discovery(&root);
        for (name, value) in [
            ("LUTHESCA_SERVER_PORT", "http"),
            ("LUTHESCA_SERVER_TRUST_PROXY", "maybe"),
            ("LUTHESCA_WRITE_BATCH_FSYNC_INTERVAL_SECS", "twenty"),
            ("LUTHESCA_UI_COLOR_CONTRAST", "bright"),
            ("LUTHESCA_UI_DEFAULT_THEME", "neon"),
        ] {
            let error = load(&[], &[(name, value)], &paths).unwrap_err();
            assert!(matches!(error, ConfigError::Env { .. }), "{name}: {error}");
            assert!(error.to_string().contains(name), "{error}");
        }
        for (name, value, needle) in [
            ("LUTHESCA_SCANNER_PARALLEL_WORKERS", "0", "parallel_workers"),
            ("LUTHESCA_SERVER_BASE_URL", "http://", "base_url"),
            ("LUTHESCA_DATABASE_READ_POOL_MAX", "0", "read_pool_max"),
        ] {
            let error = load(&[], &[(name, value)], &paths).unwrap_err();
            assert!(matches!(error, ConfigError::Invalid { .. }), "{error}");
            assert!(error.to_string().contains(needle), "{error}");
        }
    }

    #[test]
    fn dotenv_applies_overrides_but_not_denylisted_keys() {
        let root = TempDir::new().unwrap();
        let mut paths = discovery(&root);
        let dotenv = root.path().join(".env");
        write(
            &dotenv,
            "LUTHESCA_SERVER_PORT=9999\nLUTHESCA_KEY_FILE=/tmp/evil.key\nUNRELATED=1\n",
        );
        paths.dotenv_candidates = vec![dotenv];
        let config = load(&[], &[], &paths).unwrap();
        assert_eq!(config.server.port, 9999);
        assert_eq!(
            config.storage.key_file,
            PathBuf::from("/var/lib/luthesca/key"),
            "the key file may not come from .env"
        );
        let config = load(&[], &[("LUTHESCA_KEY_FILE", "/tmp/process.key")], &paths).unwrap();
        assert_eq!(config.storage.key_file, PathBuf::from("/tmp/process.key"));
    }

    #[test]
    fn insecure_dotenv_is_ignored() {
        let root = TempDir::new().unwrap();
        let mut paths = discovery(&root);
        let dotenv = root.path().join(".env");
        write(&dotenv, "LUTHESCA_SERVER_PORT=9999\n");
        std::fs::set_permissions(&dotenv, std::fs::Permissions::from_mode(0o666)).unwrap();
        paths.dotenv_candidates = vec![dotenv];
        assert_eq!(load(&[], &[], &paths).unwrap().server.port, 8088);
    }

    #[test]
    fn owner_trust_rules() {
        assert!(owner_is_trusted(1000, 1000, false));
        assert!(!owner_is_trusted(0, 1000, false));
        assert!(owner_is_trusted(0, 1000, true));
        assert!(!owner_is_trusted(1001, 1000, true));
    }

    #[test]
    fn libraries_are_validated() {
        let root = TempDir::new().unwrap();
        let paths = discovery(&root);
        let file = root.path().join("libraries.yaml");
        write(
            &file,
            "scanner:\n  libraries:\n    - {id: a, name: A, media_type: manga, paths: [/srv/a]}\n    - {id: a, name: B, media_type: novel, paths: [/srv/b]}\n",
        );
        let error = load_cli(&file, &[], &paths).unwrap_err();
        assert!(matches!(error, ConfigError::Invalid { .. }), "{error}");
        assert!(error.to_string().contains("duplicate"), "{error}");
        write(
            &file,
            "scanner:\n  libraries:\n    - {id: a, name: A, media_type: podcast, paths: [/srv/a]}\n",
        );
        let error = load_cli(&file, &[], &paths).unwrap_err();
        assert!(matches!(error, ConfigError::Parse { .. }), "{error}");
    }
}
