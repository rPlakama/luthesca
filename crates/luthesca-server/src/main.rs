//! Luthesca server entry point and graceful-shutdown lifecycle (T1.2).
//!
//! The binary stays a thin shell around the library: it initialises tracing and
//! the Linux kernel primitives, resolves exactly one immutable
//! [`luthesca_server::config::Config`], opens both SQLite databases, starts the
//! [`FsyncBatcher`] durability engine, and then waits for `SIGTERM` / `SIGINT` /
//! `SIGHUP` (InitialIMPL.md §A.1.4). On a signal it performs the ordered
//! shutdown drain:
//!
//! 1. `sd_notify("STOPPING=1")` (best effort; no-op without systemd);
//! 2. [`FsyncBatcherHandle::shutdown`] waits for any in-flight checkpoint,
//!    runs `PRAGMA wal_checkpoint(TRUNCATE)` on `library.db` and `media.db`
//!    (both `-wal` files end at 0 bytes) and caches its metrics;
//! 3. bounded `PRAGMA optimize` on the write pools;
//! 4. all five SQLite pools close in the blueprint order
//!    (`search`, `media`, `scan_write`, `library_read`, `library_write`);
//! 5. glibc trims released heap pages and the process exits `0`.
//!
//! The Axum HTTP router (T2.2) is not wired in yet, so between startup and the
//! signal the process simply parks. Everything else — the config, the dual
//! engine, the write-epoch durability loop and the shutdown sequence — is the
//! real production path the router will later run inside.
//!
//! ## Hidden integration-test hooks (debug builds only)
//!
//! The `fsync_sigterm` integration test drives this exact startup path in a
//! child process. Debug builds (`debug_assertions`) only, accept two arguments
//! that do nothing in a release binary:
//!
//! * `--test-write <N>`: after opening both databases, insert `N` `works` rows
//!   through `library_write` (+ one `covers` row through `media`), bumping the
//!   shared write epoch, then write the marker file
//!   `<storage.data_dir>/luthesca-test-write-ready` and continue into the
//!   normal signal loop;
//! * `--test-count`: print the number of `test-write-*` rows visible after a
//!   restart to `<storage.data_dir>/luthesca-test-count`, then perform the
//!   normal graceful shutdown and exit `0`.
//!
//! Neither hook is reachable through `env.yaml` and neither exists in release
//! builds; they only exist to let the integration test exercise the real
//! binary instead of a reimplementation of its startup sequence.

// Luthesca is Linux-only by design (InitialIMPL.md §0.1). Fail the build with
// a readable diagnostic instead of producing a binary that cannot work.
#[cfg(not(target_os = "linux"))]
compile_error!("luthesca-server only supports target_os = \"linux\"");

use std::sync::Arc;

use anyhow::{Context, Result};
use luthesca_server::config::Config;
use luthesca_server::db::{Databases, DbPaths, Durability};
use luthesca_server::fsync_batcher::{FsyncBatcher, FsyncBatcherConfig, FsyncBatcherHandle};
use luthesca_server::linux;
use tokio::signal::unix::{Signal, SignalKind, signal};

/// Startup entry point: install process-level primitives, initialise logging,
/// then hand over to the async lifecycle.
#[tokio::main]
async fn main() -> std::process::ExitCode {
    linux::tune_allocator();
    init_tracing();

    if let Some(exit) = meta_arguments() {
        return exit;
    }

    match run().await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(error = %format!("{error:#}"), "luthesca-server failed");
            // `notify_status` prefixes `STATUS=` itself.
            linux::notify_status("startup failed");
            std::process::ExitCode::FAILURE
        }
    }
}

/// Full startup + signal lifecycle.
async fn run() -> Result<()> {
    let config = Arc::new(Config::load().context("failed to load env.yaml")?);
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        bind = %config.server.bind,
        port = config.server.port,
        data_dir = %config.storage.data_dir.display(),
        fsync_interval_secs = config.write_batch.fsync_interval_secs,
        max_wal_mib = config.write_batch.max_wal_mib,
        "starting luthesca-server"
    );

    prepare_directories(&config)?;
    let databases = Databases::open_with_durability(db_paths(&config), durability(&config))
        .await
        .context("failed to open the SQLite databases")?;
    databases.warm_startup().await;

    let batcher_config = FsyncBatcherConfig::from_write_batch(&config.write_batch);
    tracing::info!(
        enabled = batcher_config.enabled,
        interval_secs = batcher_config.interval.as_secs(),
        max_wal_bytes = batcher_config.max_wal_bytes,
        checkpoint_on_shutdown = batcher_config.checkpoint_on_shutdown,
        idle_skip_checkpoint = batcher_config.idle_skip_checkpoint,
        "fsync batcher configured"
    );
    let batcher = Arc::new(FsyncBatcher::new(batcher_config, databases.clone()));
    let handle = batcher.start();

    // Installed before any test-hook write, so a signal sent immediately after
    // the readiness marker can never fall through to the default disposition.
    let mut signals = ShutdownSignals::install()?;

    #[cfg(debug_assertions)]
    let mut count_only = false;
    #[cfg(not(debug_assertions))]
    let count_only = false;
    #[cfg(debug_assertions)]
    if let Some(hook) = test_hook::parse_from_args() {
        match hook {
            test_hook::TestHook::Write { count } => {
                test_hook::write_fixture_rows(&databases, &config.storage.data_dir, count).await?;
            }
            test_hook::TestHook::Count => {
                test_hook::write_observed_count(&databases, &config.storage.data_dir).await?;
                count_only = true;
            }
        }
    }

    if !count_only {
        // The Axum router arrives in T2.2; until then the durability engine is
        // the whole service and this select is how the process stays alive.
        let signal = signals.wait().await;
        tracing::info!(signal, "shutdown signal received");
    }

    graceful_shutdown(&databases, handle).await
}

/// Runs `PRAGMA wal_checkpoint(TRUNCATE)`, then `PRAGMA optimize`, then closes
/// every pool in the blueprint order (§A.1.4 step 5).
async fn graceful_shutdown(databases: &Databases, handle: FsyncBatcherHandle) -> Result<()> {
    // systemd: announce the ordered stop before the potentially slow drain.
    linux::notify_stopping();

    let report = handle.shutdown().await;
    tracing::info!(
        mode = ?report.mode,
        library = ?report.library,
        media = ?report.media,
        errors = report.errors,
        elapsed_ms = report.elapsed_ms,
        "final WAL checkpoint complete"
    );

    run_pragma_optimize(databases).await;
    databases.close().await;
    linux::malloc_trim();
    tracing::info!(
        wal_bytes_library = report.metrics.wal_bytes_library,
        wal_bytes_media = report.metrics.wal_bytes_media,
        last_synced_epoch = report.metrics.last_synced_epoch,
        "graceful shutdown complete"
    );
    Ok(())
}

/// Bounded `PRAGMA optimize` on the two write pools before the pools close.
///
/// `sqlx` also runs `optimize_on_close(true, 400)` per connection (db.rs), so a
/// failure here is only logged: the shutdown must still close the pools.
async fn run_pragma_optimize(databases: &Databases) {
    for (database, pool) in [
        ("library.db", &databases.library_write),
        ("media.db", &databases.media),
    ] {
        if let Err(error) = sqlx::query("PRAGMA optimize").execute(pool).await {
            tracing::warn!(database, %error, "PRAGMA optimize failed during shutdown");
        }
    }
}

/// Creates the configured state/cache directories before SQLite touches them.
fn prepare_directories(config: &Config) -> Result<()> {
    for (label, directory) in [
        ("storage.data_dir", &config.storage.data_dir),
        ("storage.cache_dir", &config.storage.cache_dir),
        ("storage.covers_dir", &config.storage.covers_dir),
    ] {
        create_directory(label, directory)?;
    }
    for (label, database) in [
        ("database.library_db", &config.database.library_db),
        ("database.media_db", &config.database.media_db),
    ] {
        // The configured paths are files; SQLite only needs their parents.
        if let Some(parent) = database.parent()
            && !parent.as_os_str().is_empty()
        {
            create_directory(label, parent)?;
        }
    }
    Ok(())
}

/// `create_dir_all` with a labelled, actionable startup error.
fn create_directory(label: &str, directory: &std::path::Path) -> Result<()> {
    std::fs::create_dir_all(directory)
        .with_context(|| format!("failed to create {label} directory {}", directory.display()))
}

/// The two physical SQLite files from the typed configuration.
fn db_paths(config: &Config) -> DbPaths {
    DbPaths {
        library: config.database.library_db.clone(),
        media: config.database.media_db.clone(),
    }
}

/// Batched durability unless `write_batch` explicitly disables it.
fn durability(config: &Config) -> Durability {
    if config.write_batch.enabled && config.write_batch.fsync_interval_secs > 0 {
        Durability::Batched
    } else {
        Durability::PerCommit
    }
}

/// The three termination signals the blueprint treats as graceful shutdown.
struct ShutdownSignals {
    sigterm: Signal,
    sigint: Signal,
    sighup: Signal,
}

impl ShutdownSignals {
    fn install() -> Result<Self> {
        let install = |kind: SignalKind| {
            signal(kind).with_context(|| format!("failed to install the {kind:?} handler"))
        };
        Ok(Self {
            sigterm: install(SignalKind::terminate())?,
            sigint: install(SignalKind::interrupt())?,
            sighup: install(SignalKind::hangup())?,
        })
    }

    /// Resolves with the name of the first termination signal received.
    async fn wait(&mut self) -> &'static str {
        tokio::select! {
            _ = self.sigterm.recv() => "SIGTERM",
            _ = self.sigint.recv() => "SIGINT",
            _ = self.sighup.recv() => "SIGHUP",
        }
    }
}

/// `env-filter` subscriber: `RUST_LOG` when present, `info` otherwise.
fn init_tracing() {
    use tracing_subscriber::EnvFilter;

    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let subscriber = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr);
    if let Err(error) = subscriber.try_init() {
        // Another layer already installed a subscriber (possible when the
        // binary is embedded in a test harness); logging must never abort boot.
        eprintln!("luthesca-server: tracing subscriber already installed: {error}");
    }
}

/// `--help` / `--version` handling, resolved before configuration discovery.
fn meta_arguments() -> Option<std::process::ExitCode> {
    for argument in std::env::args().skip(1) {
        match argument.as_str() {
            "--help" | "-h" => {
                println!(
                    "luthesca-server {}\n\nUSAGE:\n    luthesca-server [--config <env.yaml>]\n\n\
                     OPTIONS:\n    -h, --help       Print this help\n    \
                     -V, --version    Print the version\n    \
                     --config <path>  Load the typed env.yaml configuration",
                    env!("CARGO_PKG_VERSION")
                );
                return Some(std::process::ExitCode::SUCCESS);
            }
            "--version" | "-V" => {
                println!("luthesca-server {}", env!("CARGO_PKG_VERSION"));
                return Some(std::process::ExitCode::SUCCESS);
            }
            _ => {}
        }
    }
    None
}

/// Hidden integration-test hooks; compiled into debug builds only.
#[cfg(debug_assertions)]
mod test_hook {
    use std::path::{Path, PathBuf};

    use anyhow::{Context, Result};
    use luthesca_server::db::Databases;

    /// Marker written once the fixture writes are committed to the WALs.
    pub const WRITE_READY_FILE: &str = "luthesca-test-write-ready";

    /// Marker containing the row count observed by a restarted server.
    pub const COUNT_FILE: &str = "luthesca-test-count";

    /// Library root id seeded by the write hook.
    const TEST_LIBRARY_ID: &str = "luthesca-integration-test";

    /// Parsed hidden hook.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum TestHook {
        /// Insert this many rows, then enter the normal signal loop.
        Write { count: u64 },
        /// Count the previous run's rows, then shut down normally.
        Count,
    }

    /// Scans the process arguments for `--test-write <N>` / `--test-count`.
    pub fn parse_from_args() -> Option<TestHook> {
        let mut hook = None;
        let mut arguments = std::env::args_os().skip(1);
        while let Some(argument) = arguments.next() {
            match argument.to_str() {
                Some("--test-write") => {
                    let count = arguments
                        .next()
                        .and_then(|value| value.to_str().and_then(|text| text.parse().ok()))?;
                    hook = Some(TestHook::Write { count });
                }
                Some("--test-count") => hook = Some(TestHook::Count),
                _ => {}
            }
        }
        hook
    }

    /// Marker path for the write hook's readiness file.
    pub fn write_ready_path(data_dir: &Path) -> PathBuf {
        data_dir.join(WRITE_READY_FILE)
    }

    /// Marker path for the count hook's result file.
    pub fn count_path(data_dir: &Path) -> PathBuf {
        data_dir.join(COUNT_FILE)
    }

    /// Commits `count` library rows and one media row through the same pools
    /// the HTTP handlers will use, bumping the shared write epoch after each
    /// successful commit. The WALs are left un-checkpointed so the SIGTERM
    /// truncation path is what makes them durable.
    pub async fn write_fixture_rows(
        databases: &Databases,
        data_dir: &Path,
        count: u64,
    ) -> Result<()> {
        sqlx::query(
            "INSERT OR IGNORE INTO library_roots (id, name, media_type, paths_json, created_at) \
             VALUES (?1, 'Integration Test', 'manga', '[]', 1)",
        )
        .bind(TEST_LIBRARY_ID)
        .execute(&databases.library_write)
        .await
        .context("test hook: seed library root")?;

        for index in 0..count {
            let id = format!("test-write-{index}");
            let path = format!("/tmp/{id}.cbz");
            sqlx::query(
                "INSERT OR REPLACE INTO works (id, library_id, media_type, format, render_pipeline, \
                 title, sort_title, fs_path, fs_inode, fs_size, fs_mtime_ns, added_at, updated_at) \
                 VALUES (?1, ?2, 'manga', 'cbz', 'pages', ?1, ?1, ?3, 1, 1, 1, 1, 1)",
            )
            .bind(&id)
            .bind(TEST_LIBRARY_ID)
            .bind(&path)
            .execute(&databases.library_write)
            .await
            .with_context(|| format!("test hook: insert {id}"))?;
            databases.bump_write_epoch();
        }

        sqlx::query(
            "INSERT OR REPLACE INTO covers (id, file_thumb, hash, width, height, mime, size_bytes, \
             fetched_at) VALUES ('test-write-cover', 'cover.webp', 'test-hash', 1, 1, 'image/webp', \
             1, 1)",
        )
        .execute(&databases.media)
        .await
        .context("test hook: insert media row")?;
        databases.bump_write_epoch();

        let marker = write_ready_path(data_dir);
        std::fs::write(&marker, format!("{count}\n"))
            .with_context(|| format!("test hook: write {}", marker.display()))?;
        tracing::info!(
            count,
            marker = %marker.display(),
            "test hook wrote fixture rows into both WALs"
        );
        Ok(())
    }

    /// Reads the fixture row count from the restarted databases and writes it
    /// to the count marker, proving no committed write was lost.
    pub async fn write_observed_count(databases: &Databases, data_dir: &Path) -> Result<()> {
        let (count,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM works WHERE id LIKE 'test-write-%'")
                .fetch_one(&databases.library_write)
                .await
                .context("test hook: count fixture rows")?;
        let marker = count_path(data_dir);
        std::fs::write(&marker, format!("{count}\n"))
            .with_context(|| format!("test hook: write {}", marker.display()))?;
        tracing::info!(
            count,
            marker = %marker.display(),
            "test hook observed persisted rows after restart"
        );
        Ok(())
    }
}
