//! Luthesca server entry point and graceful-shutdown lifecycle.
//!
//! The binary stays a thin shell around the library: it initialises tracing and
//! the Linux kernel primitives, resolves exactly one immutable
//! [`luthesca_server::config::Config`], opens both SQLite databases, starts the
//! [`FsyncBatcher`] durability engine, builds the shared Axum state, binds the
//! configured listener and serves the assembled application until `SIGTERM` /
//! `SIGINT` / `SIGHUP` (InitialIMPL.md §A.1.4, §A.1.5). On a signal it performs
//! the ordered shutdown drain:
//!
//! 1. stop accepting connections (`axum::serve` graceful shutdown, bounded by
//!    `server.shutdown_drain_secs`) and publish the SSE `shutdown` event;
//! 2. `sd_notify("STOPPING=1")` (best effort; no-op without systemd);
//! 3. [`FsyncBatcher::shutdown`] waits for any in-flight checkpoint, runs
//!    `PRAGMA wal_checkpoint(TRUNCATE)` on `library.db` and `media.db` (both
//!    `-wal` files end at 0 bytes) and caches its metrics;
//! 4. bounded `PRAGMA optimize` on the write pools;
//! 5. all five SQLite pools close in the blueprint order
//!    (`search`, `media`, `scan_write`, `library_read`, `library_write`);
//! 6. glibc trims released heap pages, `sd_notify("STOPPED=1")` is sent and the
//!    process exits `0`.
//!
//! # HTTP assembly
//!
//! [`build_router_with_services`] owns the state-bearing API tree and the T2.2
//! mutating-request guard; this binary merges the stateless T4.1 asset routes
//! and the SPA fallback on top, then serves the result with
//! `into_make_service_with_connect_info::<SocketAddr>()` so the login rate
//! limiter can see the peer address. The T3.6 [`services::Services`] bundle is
//! constructed here (picture the process exactly once) and shares the T1.2
//! [`FsyncBatcherHandle`] for `/admin/diagnostics`.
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
//!   normal HTTP + signal loop;
//! * `--test-count`: print the number of `test-write-*` rows visible after a
//!   restart to `<storage.data_dir>/luthesca-test-count`, then perform the
//!   normal graceful shutdown and exit `0`. It does not bind the HTTP listener,
//!   so the count phase can never collide with the first phase's port.
//!
//! Neither hook is reachable through `env.yaml` and neither exists in release
//! builds; they only exist to let the integration test exercise the real
//! binary instead of a reimplementation of its startup sequence.

// Luthesca is Linux-only by design (InitialIMPL.md §0.1). Fail the build with
// a readable diagnostic instead of producing a binary that cannot work.
#[cfg(not(target_os = "linux"))]
compile_error!("luthesca-server only supports target_os = \"linux\"");

use std::future::IntoFuture;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use axum::Router;
use luthesca_server::config::Config;
use luthesca_server::crypto::SecretKey;
use luthesca_server::db::{Databases, DbPaths, Durability};
use luthesca_server::fsync_batcher::{FsyncBatcher, FsyncBatcherConfig, FsyncBatcherHandle};
use luthesca_server::linux;
use luthesca_server::server::services::{self, Services};
use luthesca_server::server::{AppState, assets, build_router_with_services};
use tokio::net::TcpListener;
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

/// Full startup, HTTP serving and signal lifecycle.
async fn run() -> Result<()> {
    let config = Arc::new(Config::load().context("failed to load env.yaml")?);
    if let Some(username) = recover_admin_arg() {
        return recover_admin(&config, &username).await;
    }
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        rev = env!("LUTHESCA_GIT_REV"),
        bind = %config.server.bind,
        port = config.server.port,
        base_url = %config.server.base_url,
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

    let (batcher, handle) = start_fsync_batcher(&config, &databases);

    // Installed before any test-hook write, so a signal sent immediately after
    // the readiness marker can never fall through to the default disposition.
    let signals = ShutdownSignals::install()?;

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

    if count_only {
        // The count hook only proves WAL durability through the real shutdown
        // path; binding the listener here would race the previous phase's port.
        return graceful_shutdown(&databases, &batcher).await;
    }

    let state = build_state(&config, &databases)?;
    services::sync_configured_libraries(&state)
        .await
        .context("failed to synchronise the configured libraries")?;

    // The T3.6 integration services are process-wide (format registry, cover
    // cache, SSE broadcast bus, single-flight scan slot); the T1.2 checkpointer
    // handle is attached so `/admin/diagnostics` can report WAL metrics.
    let services = Services::new(&state);
    services.set_fsync(Arc::new(handle));

    if let Err(missing) = assets::validate() {
        tracing::warn!(
            missing = %missing,
            "embedded web client is incomplete; SPA routes answer 503 until it is built"
        );
    } else {
        tracing::info!(
            assets = assets::assets().len(),
            "embedded web client and WASM package staged"
        );
    }

    let listener = bind_listener(&config).await?;
    let address = listener
        .local_addr()
        .context("failed to read the bound listener address")?;
    let app = application_router(state, Arc::clone(&services));

    linux::notify_ready();
    tracing::info!(%address, base_url = %config.server.base_url, "HTTP server listening");

    let signal = serve_until_shutdown(
        listener,
        app,
        signals,
        Arc::clone(&services),
        config.server.shutdown_drain_secs,
    )
    .await;

    // A failed accept loop still gets the ordered durability drain; the error
    // is propagated after the WAL/pool cleanup so no committed write is lost.
    let reason = match &signal {
        Ok(signal) => *signal,
        Err(_) => "HTTP server error",
    };
    let shutdown = graceful_shutdown_with_reason(&databases, &batcher, reason).await;
    signal?;
    shutdown
}

/// Builds the shared T2.2 application state (AES key, session pepper, limiter).
fn build_state(config: &Arc<Config>, databases: &Databases) -> Result<AppState> {
    let secret_key = SecretKey::load_or_create(&config.storage.key_file).with_context(|| {
        format!(
            "failed to load or create the secret key {}",
            config.storage.key_file.display()
        )
    })?;
    AppState::new(Arc::clone(config), databases.clone(), secret_key)
        .context("failed to build the application state")
}

/// Starts the T1.2 durability loop and returns its owning handle.
fn start_fsync_batcher(
    config: &Config,
    databases: &Databases,
) -> (Arc<FsyncBatcher>, FsyncBatcherHandle) {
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
    (batcher, handle)
}

/// Binds the configured `server.bind`/`server.port` listener.
async fn bind_listener(config: &Config) -> Result<TcpListener> {
    let bind = config.server.bind.as_str();
    let port = config.server.port;
    TcpListener::bind((bind, port))
        .await
        .with_context(|| format!("failed to bind the HTTP listener on {bind}:{port}"))
}

/// Merges the state-bearing API router with the stateless T4.1 assets + SPA.
fn application_router(state: AppState, services: Arc<Services>) -> Router {
    build_router_with_services(state, services)
        .merge(api_not_found_router())
        .merge(assets::router())
        .fallback(assets::serve_spa)
}

/// Typed JSON `404` for unknown `/api/...` paths.
///
/// The SPA fallback serves `index.html` for extension-less client routes, but
/// an API path must never fall through to it: clients expect a structured
/// JSON `404` for unknown `/api/...` paths rather than `200 text/html`.
fn api_not_found_router() -> Router {
    Router::new().route("/api/{*rest}", axum::routing::any(api_not_found))
}

/// Handler for unknown API routes (see [`api_not_found_router`]).
async fn api_not_found() -> (axum::http::StatusCode, axum::Json<serde_json::Value>) {
    (
        axum::http::StatusCode::NOT_FOUND,
        axum::Json(serde_json::json!({
            "error": {
                "code": "not_found",
                "message": "unknown API route",
            }
        })),
    )
}

/// Serves the assembled application until a termination signal arrives, then
/// lets in-flight requests drain for at most `drain_secs`.
///
/// The SSE `shutdown` event is published as soon as the signal is observed, so
/// already-connected browser tabs show the "server stopping" state while the
/// drain runs. Connections that outlive the drain bound (for example a
/// long-lived SSE stream) are closed by dropping the server future.
///
/// The drain bound starts when the termination signal is observed, **not** at
/// boot: wrapping the whole serve future in `tokio::time::timeout` would turn
/// `server.shutdown_drain_secs` into a process lifetime cap and silently stop
/// a healthy deployment after a few seconds (caught by the real-browser E2E).
async fn serve_until_shutdown(
    listener: TcpListener,
    app: Router,
    mut signals: ShutdownSignals,
    services: Arc<Services>,
    drain_secs: u64,
) -> Result<&'static str> {
    // `watch` carries the signal name out of the shutdown future: the server
    // future owns one receiver, the serving task observes a second one purely
    // to start the drain clock at the right moment.
    let (signal_tx, signal_rx) = tokio::sync::watch::channel::<Option<&'static str>>(None);
    let mut drain_rx = signal_rx;
    let mut observer = signal_tx.subscribe();
    let publisher = signal_tx.clone();
    let events = services.events.clone();
    drop(tokio::spawn(async move {
        let signal = signals.wait().await;
        tracing::info!(signal, "shutdown signal received");
        events.publish_shutdown(signal);
        if let Err(error) = publisher.send(Some(signal)) {
            tracing::debug!(%error, "shutdown watcher dropped before the signal was delivered");
        }
    }));

    let shutdown = async move {
        if let Err(error) = drain_rx.wait_for(Option::is_some).await {
            tracing::debug!(%error, "shutdown watcher sender dropped before the signal");
        }
    };
    let server = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown)
    .into_future();
    tokio::pin!(server);
    let drain_timeout = Duration::from_secs(drain_secs.max(1));

    // Serve normally until the termination signal is observed.
    tokio::select! {
        result = &mut server => {
            return match result {
                Ok(()) => {
                    tracing::info!("HTTP server stopped before a termination signal");
                    Ok("server stopped")
                }
                Err(error) => Err(error).context("the HTTP server failed"),
            };
        }
        _ = observer.wait_for(Option::is_some) => {}
    }

    // Signal observed: bound only the connection drain.
    match tokio::time::timeout(drain_timeout, &mut server).await {
        Ok(Ok(())) => tracing::info!(drain_secs, "HTTP connections drained"),
        Ok(Err(error)) => return Err(error).context("the HTTP server failed"),
        Err(_) => tracing::warn!(
            drain_secs,
            "HTTP drain timed out; closing the remaining connections"
        ),
    }

    Ok((*signal_tx.borrow()).unwrap_or("shutdown signal"))
}

/// Runs `PRAGMA wal_checkpoint(TRUNCATE)`, then `PRAGMA optimize`, then closes
/// every pool in the blueprint order (§A.1.4 step 5).
async fn graceful_shutdown(databases: &Databases, batcher: &FsyncBatcher) -> Result<()> {
    graceful_shutdown_with_reason(databases, batcher, "test-count").await
}

/// Graceful drain with the signal name in the logs.
async fn graceful_shutdown_with_reason(
    databases: &Databases,
    batcher: &FsyncBatcher,
    reason: &'static str,
) -> Result<()> {
    tracing::info!(reason, "beginning graceful shutdown");

    // systemd: announce the ordered stop before the potentially slow drain.
    linux::notify_stopping();

    let report = batcher.shutdown().await;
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

    // `notify_stopping` already reported STOPPING; STOPPED closes the sd_notify
    // lifecycle the way systemd expects for `Type=notify` services.
    if let Err(error) = linux::sd_notify("STOPPED=1") {
        tracing::debug!(%error, "sd_notify STOPPED=1 failed");
    }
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
                     --config <path>  Load the typed env.yaml configuration\n    \
                     --recover-admin <username>\n                     \
                     Re-enable and re-promote an administrator account, revoke its\n                     \
                     sessions, then exit (lockout recovery; uses --config/env discovery)",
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

/// Extracts `--recover-admin <username>` / `--recover-admin=<username>`.
fn recover_admin_arg() -> Option<String> {
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        if argument == "--recover-admin" {
            return Some(arguments.next().unwrap_or_default());
        }
        if let Some(username) = argument.strip_prefix("--recover-admin=") {
            return Some(username.to_owned());
        }
    }
    None
}

/// Re-enables an administrator account and exits without serving HTTP.
///
/// This is the escape hatch for the only-admin lockout case: the normal admin
/// API refuses to demote or deactivate the last active administrator, so a
/// locked database (direct edit, restored backup, old binary) needs an offline
/// recovery path. It does not reset the password; the recovered operator signs
/// in with the existing credentials after their sessions are revoked.
async fn recover_admin(config: &Arc<Config>, username: &str) -> Result<()> {
    let username = username.trim();
    if username.is_empty() {
        bail!("--recover-admin requires an account username");
    }
    prepare_directories(config)?;
    let databases = Databases::open_with_durability(db_paths(config), durability(config))
        .await
        .context("failed to open the SQLite databases")?;
    let recovered = luthesca_server::server::admin::recover_admin_account(&databases, username)
        .await
        .context("failed to recover the administrator account")?;
    if !recovered {
        bail!("no account named `{username}` exists in the library database");
    }
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(&databases.library_write)
        .await
        .context("failed to checkpoint library.db after recovery")?;
    println!(
        "Recovered administrator account `{username}`: role=admin, active=1, sessions revoked."
    );
    Ok(())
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
