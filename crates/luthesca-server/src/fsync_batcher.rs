//! Batched `fsync` durability engine: the 20-second WAL checkpointer (T1.2).
//!
//! Both databases run in `WAL` mode with `synchronous=NORMAL` and
//! `wal_autocheckpoint=0` (InitialIMPL.md §A.1.3), so a commit is a sequential
//! WAL append visible instantly to every connection, and physical durability
//! is owned exclusively here (§A.1.4):
//!
//! * every [`FsyncBatcherConfig::interval`] (default 20 s) the batcher compares
//!   the shared [`Databases::write_epoch`] with `last_synced_epoch`; when
//!   `idle_skip_checkpoint` is set and nothing was committed the tick executes
//!   **zero** checkpoint PRAGMAs (only a metadata `stat` of the `-wal` files);
//! * otherwise it runs `PRAGMA wal_checkpoint(PASSIVE)` on `library.db` and
//!   `media.db`, parses `(busy, log_frames, checkpointed_frames)` and advances
//!   `last_synced_epoch` only when both checkpoints completed without a busy
//!   reader and without an error;
//! * the `-wal` size is tracked on every tick and a
//!   `PRAGMA wal_checkpoint(RESTART)` is escalated immediately once a WAL grows
//!   past `max_wal_mib` (default 16 MiB) so long-lived readers cannot make the
//!   WAL grow without bound;
//! * [`FsyncBatcher::shutdown`] drains the loop, issues the final
//!   `PRAGMA wal_checkpoint(TRUNCATE)` on both databases (both `-wal` files end
//!   at 0 bytes), caches its report and is idempotent.
//!
//! The runtime is a cancellable `tokio` loop: [`FsyncBatcher::start`] spawns it
//! behind a [`FsyncBatcherHandle`] carrying the [`ShutdownToken`]. Database
//! errors are logged, counted in the metrics snapshot and retried on the next
//! tick; a checkpoint failure never panics the daemon.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use crate::config::WriteBatchConfig;
use crate::db::Databases;

/// Default batched-`fsync` cadence (`write_batch.fsync_interval_secs`).
pub const DEFAULT_FSYNC_INTERVAL: Duration = Duration::from_secs(20);
/// Default WAL high-water mark (`write_batch.max_wal_mib`).
pub const DEFAULT_MAX_WAL_BYTES: u64 = 16 * 1024 * 1024;
/// Bytes per MiB, translating the configured `max_wal_mib`.
const MIB: u64 = 1024 * 1024;
/// How long shutdown waits for an externally spawned loop to stop.
const LOOP_STOP_TIMEOUT: Duration = Duration::from_secs(10);

/// Which `PRAGMA wal_checkpoint(...)` variant to execute.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CheckpointMode {
    /// Non-blocking checkpoint; never waits for readers and never truncates.
    #[default]
    Passive,
    /// Wait for readers, checkpoint every frame and reset the WAL for reuse.
    Restart,
    /// Like [`Self::Restart`], then truncate the `-wal` file to 0 bytes.
    Truncate,
}

impl CheckpointMode {
    fn pragma(self) -> &'static str {
        match self {
            Self::Passive => "PRAGMA wal_checkpoint(PASSIVE)",
            Self::Restart => "PRAGMA wal_checkpoint(RESTART)",
            Self::Truncate => "PRAGMA wal_checkpoint(TRUNCATE)",
        }
    }
}

/// Parsed `PRAGMA wal_checkpoint` row: `(busy, log_frames, checkpointed_frames)`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CheckpointOutcome {
    /// 1 when a reader held the checkpoint back, 0 when it completed.
    pub busy: i64,
    /// Frames currently in the WAL (`-1` when SQLite cannot report them).
    pub log_frames: i64,
    /// Frames copied into the database (and therefore `fsync`ed) this pass.
    pub checkpointed_frames: i64,
}

impl CheckpointOutcome {
    fn from_row((busy, log_frames, checkpointed_frames): (i64, i64, i64)) -> Self {
        Self {
            busy,
            log_frames,
            checkpointed_frames,
        }
    }

    /// True when no concurrent reader prevented the checkpoint.
    pub fn completed(self) -> bool {
        self.busy == 0
    }
}

/// Immutable policy for [`FsyncBatcher`], derived from `write_batch` config.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FsyncBatcherConfig {
    /// Whether the periodic background loop is active.
    pub enabled: bool,
    /// Cadence between checkpoint ticks (default 20 s).
    pub interval: Duration,
    /// WAL size that immediately triggers a `RESTART` checkpoint.
    pub max_wal_bytes: u64,
    /// Run `PRAGMA wal_checkpoint(TRUNCATE)` instead of `PASSIVE` on shutdown.
    pub checkpoint_on_shutdown: bool,
    /// Skip the checkpoint PRAGMAs entirely when no write happened.
    pub idle_skip_checkpoint: bool,
}

impl Default for FsyncBatcherConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            interval: DEFAULT_FSYNC_INTERVAL,
            max_wal_bytes: DEFAULT_MAX_WAL_BYTES,
            checkpoint_on_shutdown: true,
            idle_skip_checkpoint: true,
        }
    }
}

impl FsyncBatcherConfig {
    /// Builds the policy from the typed `write_batch` section.
    ///
    /// `fsync_interval_secs == 0` or `enabled: false` disables background
    /// batching: [`crate::db`] then opens the `library.db` pools with
    /// `synchronous=FULL` and only the shutdown checkpoint remains here.
    pub fn from_write_batch(config: &WriteBatchConfig) -> Self {
        Self {
            enabled: config.enabled && config.fsync_interval_secs > 0,
            interval: if config.fsync_interval_secs == 0 {
                DEFAULT_FSYNC_INTERVAL
            } else {
                Duration::from_secs(config.fsync_interval_secs)
            },
            max_wal_bytes: u64::from(config.max_wal_mib).saturating_mul(MIB),
            checkpoint_on_shutdown: config.checkpoint_on_shutdown,
            idle_skip_checkpoint: config.idle_skip_checkpoint,
        }
    }
}

/// Point-in-time diagnostics for `/health`, admin endpoints and SSE clients.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FsyncMetricsSnapshot {
    /// Whether periodic background batching is active.
    pub enabled: bool,
    /// Whether a graceful shutdown was requested.
    pub shutdown_requested: bool,
    /// Whether the final shutdown drain already completed.
    pub shutdown_complete: bool,
    /// Current shared write epoch.
    pub write_epoch: u64,
    /// Epoch whose writes are known to be checkpointed (`fsync`ed).
    pub last_synced_epoch: u64,
    /// Ticks skipped entirely because the write epoch did not move.
    pub idle_skips: u64,
    /// Ticks that executed at least one checkpoint PRAGMA.
    pub checkpoint_ticks: u64,
    /// `PASSIVE` checkpoints executed.
    pub passive_checkpoints: u64,
    /// `RESTART` checkpoints executed (high-water escalation or retry).
    pub restart_checkpoints: u64,
    /// `TRUNCATE` checkpoints executed (shutdown drain).
    pub truncate_checkpoints: u64,
    /// Times the `-wal` high-water mark forced a `RESTART` escalation.
    pub wal_high_water_escalations: u64,
    /// Checkpoint passes that could not sync every frame (busy reader).
    pub deferred_checkpoints: u64,
    /// Individual checkpoint operations that failed (logged, never panicked).
    pub failed_checkpoints: u64,
    /// Last observed `library.db-wal` size in bytes.
    pub wal_bytes_library: u64,
    /// Last observed `media.db-wal` size in bytes.
    pub wal_bytes_media: u64,
    /// Last parsed outcome for `library.db`.
    pub last_library: CheckpointOutcome,
    /// Last parsed outcome for `media.db`.
    pub last_media: CheckpointOutcome,
    /// Unix milliseconds of the last completed checkpoint tick.
    pub last_checkpoint_unix_ms: u64,
}

/// Result of the final, idempotent shutdown drain.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShutdownReport {
    /// Checkpoint mode used for the final drain.
    pub mode: CheckpointMode,
    /// Outcome of the final `library.db` checkpoint (or `None` on error).
    pub library: Option<CheckpointOutcome>,
    /// Outcome of the final `media.db` checkpoint (or `None` on error).
    pub media: Option<CheckpointOutcome>,
    /// Number of checkpoint operations that failed during the drain.
    pub errors: usize,
    /// Total shutdown drain duration in milliseconds.
    pub elapsed_ms: u64,
    /// Metrics snapshot taken when the drain completed.
    pub metrics: FsyncMetricsSnapshot,
}

/// The two physical databases a checkpoint tick must visit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DatabaseSlot {
    Library,
    Media,
}

impl DatabaseSlot {
    fn label(self) -> &'static str {
        match self {
            Self::Library => "library.db",
            Self::Media => "media.db",
        }
    }
}

/// Cloneable handle that asks the batcher loop to stop.
#[derive(Debug, Clone)]
pub struct ShutdownToken {
    requested: Arc<AtomicBool>,
    notify: Arc<Notify>,
}

impl ShutdownToken {
    fn new() -> Self {
        Self {
            requested: Arc::new(AtomicBool::new(false)),
            notify: Arc::new(Notify::new()),
        }
    }

    /// Requests shutdown. Safe to call repeatedly and before the loop starts.
    pub fn trigger(&self) {
        self.requested.store(true, Ordering::SeqCst);
        // `notify_one` stores a permit when no waiter is parked yet, so a
        // trigger racing the loop's `notified()` future is never lost.
        self.notify.notify_one();
    }

    /// Whether shutdown was already requested.
    pub fn is_requested(&self) -> bool {
        self.requested.load(Ordering::SeqCst)
    }

    /// Resolves once [`Self::trigger`] has been called.
    pub async fn notified(&self) {
        self.notify.notified().await;
    }
}

/// Handle returned by [`FsyncBatcher::start`].
#[derive(Debug)]
pub struct FsyncBatcherHandle {
    batcher: Arc<FsyncBatcher>,
    token: ShutdownToken,
}

impl FsyncBatcherHandle {
    /// A cloneable token another task can use to request shutdown.
    pub fn shutdown_token(&self) -> ShutdownToken {
        self.token.clone()
    }

    /// Current diagnostics snapshot.
    pub fn metrics(&self) -> FsyncMetricsSnapshot {
        self.batcher.metrics()
    }

    /// Requests shutdown without waiting for the drain.
    pub fn request_shutdown(&self) {
        self.token.trigger();
    }

    /// Stops the loop, drains both WALs and returns the final report.
    ///
    /// Idempotent: repeated calls return the cached report of the first drain.
    pub async fn shutdown(self) -> ShutdownReport {
        self.batcher.shutdown().await
    }
}

/// Periodic WAL checkpointer owning all physical durability for the engine.
#[derive(Debug)]
pub struct FsyncBatcher {
    config: FsyncBatcherConfig,
    databases: Databases,
    paths: DatabasePaths,
    write_epoch: Arc<AtomicU64>,
    last_synced_epoch: AtomicU64,
    shutdown_token: ShutdownToken,
    shutdown_complete: AtomicBool,
    started: AtomicBool,
    running: AtomicBool,
    loop_stopped: Notify,
    task: Mutex<Option<JoinHandle<()>>>,
    shutdown_lock: tokio::sync::Mutex<()>,
    shutdown_report: Mutex<Option<ShutdownReport>>,
    metrics: MetricsStore,
}

/// The two database file paths, resolved once at construction.
#[derive(Debug, Clone)]
struct DatabasePaths {
    library: PathBuf,
    media: PathBuf,
}

impl DatabaseSlot {
    fn database_path(self, paths: &DatabasePaths) -> &Path {
        match self {
            Self::Library => &paths.library,
            Self::Media => &paths.media,
        }
    }
}

impl FsyncBatcher {
    /// Creates the batcher around an already-open [`Databases`] handle.
    ///
    /// The handle is cheap to clone: the pools and the epoch counter are
    /// reference counted, so the HTTP layer keeps serving from its own clone.
    pub fn new(config: FsyncBatcherConfig, databases: Databases) -> Self {
        let paths = DatabasePaths {
            library: databases.paths().library.clone(),
            media: databases.paths().media.clone(),
        };
        Self {
            config,
            write_epoch: databases.write_epoch_handle(),
            databases,
            paths,
            last_synced_epoch: AtomicU64::new(0),
            shutdown_token: ShutdownToken::new(),
            shutdown_complete: AtomicBool::new(false),
            started: AtomicBool::new(false),
            running: AtomicBool::new(false),
            loop_stopped: Notify::new(),
            task: Mutex::new(None),
            shutdown_lock: tokio::sync::Mutex::new(()),
            shutdown_report: Mutex::new(None),
            metrics: MetricsStore::default(),
        }
    }

    /// Spawns the background checkpoint loop and returns its handle.
    ///
    /// Calling this twice reuses the first loop and only hands out another
    /// handle; the batcher is designed to run exactly one loop.
    pub fn start(self: &Arc<Self>) -> FsyncBatcherHandle {
        if self.started.swap(true, Ordering::SeqCst) {
            tracing::warn!("FsyncBatcher::start called more than once; reusing the running loop");
        } else {
            *self.task.lock() = Some(tokio::spawn(Arc::clone(self).run()));
        }
        FsyncBatcherHandle {
            batcher: Arc::clone(self),
            token: self.shutdown_token.clone(),
        }
    }

    /// The background checkpoint loop; normally driven by [`Self::start`].
    ///
    /// Exposed so a caller can own the `JoinHandle` itself and still cancel
    /// through [`Self::shutdown`] (which waits for this loop to stop).
    pub async fn run(self: Arc<Self>) {
        self.running.store(true, Ordering::SeqCst);
        self.run_loop().await;
        self.running.store(false, Ordering::SeqCst);
        self.loop_stopped.notify_one();
    }

    async fn run_loop(&self) {
        if !self.config.enabled {
            // Batching disabled: `synchronous=FULL` already fsyncs each
            // commit; the loop only waits to be woken by shutdown.
            if !self.shutdown_token.is_requested() {
                self.shutdown_token.notified().await;
            }
            return;
        }
        let mut ticker = tokio::time::interval(self.config.interval);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // `interval` yields one immediate tick; discard it so the first real
        // checkpoint happens one full cadence after startup.
        ticker.tick().await;
        loop {
            if self.shutdown_token.is_requested() {
                return;
            }
            tokio::select! {
                biased;
                () = self.shutdown_token.notified() => return,
                _ = ticker.tick() => self.tick().await,
            }
        }
    }

    /// Executes one checkpoint pass (loop cadence; driven directly by tests).
    async fn tick(&self) {
        let observed_epoch = self.write_epoch.load(Ordering::SeqCst);
        let library_wal = wal_size(&self.paths.library);
        let media_wal = wal_size(&self.paths.media);
        self.metrics.record_wal_sizes(library_wal, media_wal);

        let idle = self.config.idle_skip_checkpoint
            && observed_epoch == self.last_synced_epoch.load(Ordering::SeqCst);
        if idle
            && library_wal <= self.config.max_wal_bytes
            && media_wal <= self.config.max_wal_bytes
        {
            // Provably zero PRAGMAs: only a metadata `stat` happened, so this
            // tick can never wake a spun-down disk.
            self.metrics.idle_skips.fetch_add(1, Ordering::Relaxed);
            tracing::trace!(
                observed_epoch,
                library_wal_bytes = library_wal,
                media_wal_bytes = media_wal,
                "fsync batcher idle; skipping checkpoint"
            );
            return;
        }

        self.metrics
            .checkpoint_ticks
            .fetch_add(1, Ordering::Relaxed);
        if idle {
            // High-water guard while idle: no writes happened, so the only
            // reason to touch a database is a WAL that a reader pinned above
            // the cap after an earlier checkpoint.
            for (slot, wal_before) in [
                (DatabaseSlot::Library, library_wal),
                (DatabaseSlot::Media, media_wal),
            ] {
                if wal_before > self.config.max_wal_bytes {
                    drop(self.sync_slot(slot, wal_before).await);
                }
            }
        } else {
            let library = self.sync_slot(DatabaseSlot::Library, library_wal).await;
            let media = self.sync_slot(DatabaseSlot::Media, media_wal).await;
            let completed = library.as_ref().is_ok_and(|outcome| outcome.completed())
                && media.as_ref().is_ok_and(|outcome| outcome.completed());
            if completed {
                // Captured *before* the checkpoints: a write committed while
                // syncing stays visible to the next tick instead of being
                // silently folded into this one.
                self.last_synced_epoch
                    .store(observed_epoch, Ordering::SeqCst);
            } else {
                self.metrics
                    .deferred_checkpoints
                    .fetch_add(1, Ordering::Relaxed);
                tracing::debug!(observed_epoch, "checkpoint deferred; retrying next tick");
            }
        }
        self.metrics.record_tick_finished();
    }

    /// Runs one checkpoint on `slot`, preferring `RESTART` when the WAL is
    /// already above the high-water mark and escalating after a `PASSIVE`
    /// checkpoint that could not bring it back under the cap.
    async fn sync_slot(
        &self,
        slot: DatabaseSlot,
        wal_before: u64,
    ) -> Result<CheckpointOutcome, sqlx::Error> {
        let over_water = wal_before > self.config.max_wal_bytes;
        if over_water {
            self.metrics
                .wal_high_water_escalations
                .fetch_add(1, Ordering::Relaxed);
        }
        let mut mode = if over_water {
            CheckpointMode::Restart
        } else {
            CheckpointMode::Passive
        };
        let mut outcome = match self.execute(slot, mode).await {
            Ok(outcome) => outcome,
            Err(error) => {
                self.record_failure(slot, mode, &error);
                return Err(error);
            }
        };
        self.record_outcome(slot, outcome);

        if mode == CheckpointMode::Passive
            && wal_size(slot.database_path(&self.paths)) > self.config.max_wal_bytes
        {
            // A reader pinned the WAL above the cap; reclaim it now instead of
            // letting it grow until the next tick.
            self.metrics
                .wal_high_water_escalations
                .fetch_add(1, Ordering::Relaxed);
            tracing::info!(
                database = slot.label(),
                wal_bytes = wal_size(slot.database_path(&self.paths)),
                max_wal_bytes = self.config.max_wal_bytes,
                "wal above high-water mark; escalating to a RESTART checkpoint"
            );
            mode = CheckpointMode::Restart;
            outcome = match self.execute(slot, mode).await {
                Ok(outcome) => outcome,
                Err(error) => {
                    self.record_failure(slot, mode, &error);
                    return Err(error);
                }
            };
            self.record_outcome(slot, outcome);
        }
        self.record_wal_sizes_after(slot);
        Ok(outcome)
    }

    /// Executes one checkpoint PRAGMA on the slot's single-writer pool.
    async fn execute(
        &self,
        slot: DatabaseSlot,
        mode: CheckpointMode,
    ) -> Result<CheckpointOutcome, sqlx::Error> {
        let pool = match slot {
            DatabaseSlot::Library => &self.databases.library_write,
            DatabaseSlot::Media => &self.databases.media,
        };
        let row: Option<(i64, i64, i64)> =
            sqlx::query_as(mode.pragma()).fetch_optional(pool).await?;
        let outcome = row
            .map(CheckpointOutcome::from_row)
            .ok_or(sqlx::Error::RowNotFound)?;
        let counter = match mode {
            CheckpointMode::Passive => &self.metrics.passive_checkpoints,
            CheckpointMode::Restart => &self.metrics.restart_checkpoints,
            CheckpointMode::Truncate => &self.metrics.truncate_checkpoints,
        };
        counter.fetch_add(1, Ordering::Relaxed);
        tracing::debug!(
            database = slot.label(),
            mode = ?mode,
            busy = outcome.busy,
            log_frames = outcome.log_frames,
            checkpointed_frames = outcome.checkpointed_frames,
            "wal checkpoint"
        );
        Ok(outcome)
    }

    fn record_failure(&self, slot: DatabaseSlot, mode: CheckpointMode, error: &sqlx::Error) {
        self.metrics
            .failed_checkpoints
            .fetch_add(1, Ordering::Relaxed);
        tracing::warn!(database = slot.label(), mode = ?mode, %error, "wal checkpoint failed");
    }

    fn record_outcome(&self, slot: DatabaseSlot, outcome: CheckpointOutcome) {
        let target = match slot {
            DatabaseSlot::Library => &self.metrics.last_library,
            DatabaseSlot::Media => &self.metrics.last_media,
        };
        target.busy.store(outcome.busy, Ordering::Relaxed);
        target
            .log_frames
            .store(outcome.log_frames, Ordering::Relaxed);
        target
            .checkpointed_frames
            .store(outcome.checkpointed_frames, Ordering::Relaxed);
    }

    fn record_wal_sizes_after(&self, slot: DatabaseSlot) {
        let size = wal_size(slot.database_path(&self.paths));
        let target = match slot {
            DatabaseSlot::Library => &self.metrics.wal_bytes_library,
            DatabaseSlot::Media => &self.metrics.wal_bytes_media,
        };
        target.store(size, Ordering::Relaxed);
    }

    /// Current diagnostics snapshot (safe to call from any task).
    pub fn metrics(&self) -> FsyncMetricsSnapshot {
        self.metrics.snapshot(
            self.config,
            self.write_epoch.load(Ordering::SeqCst),
            self.last_synced_epoch.load(Ordering::SeqCst),
            self.shutdown_token.is_requested(),
            self.shutdown_complete.load(Ordering::SeqCst),
        )
    }

    /// Epoch whose writes are known to have been checkpointed to disk.
    pub fn last_synced_epoch(&self) -> u64 {
        self.last_synced_epoch.load(Ordering::SeqCst)
    }

    /// Stops the loop and performs the final, idempotent shutdown drain.
    ///
    /// The drain waits for an in-flight checkpoint to finish, runs the final
    /// `PRAGMA wal_checkpoint(TRUNCATE)` on both databases (or `PASSIVE` when
    /// `checkpoint_on_shutdown` is disabled), records the metrics and caches
    /// the report. Later callers receive the same cached report without
    /// touching SQLite again.
    pub async fn shutdown(&self) -> ShutdownReport {
        if self.shutdown_complete.load(Ordering::SeqCst) {
            return self.cached_report();
        }
        self.shutdown_token.trigger();
        self.await_loop_stopped().await;

        // Serialize concurrent drainers: the first call drains, the rest read
        // the cached report.
        let _guard = self.shutdown_lock.lock().await;
        if self.shutdown_complete.load(Ordering::SeqCst) {
            return self.cached_report();
        }
        let started = Instant::now();
        let mode = if self.config.checkpoint_on_shutdown {
            CheckpointMode::Truncate
        } else {
            CheckpointMode::Passive
        };
        let mut errors = 0_usize;
        let library = self
            .final_checkpoint(DatabaseSlot::Library, mode, &mut errors)
            .await;
        let media = self
            .final_checkpoint(DatabaseSlot::Media, mode, &mut errors)
            .await;
        let report = ShutdownReport {
            mode,
            library,
            media,
            errors,
            elapsed_ms: elapsed_ms(started.elapsed()),
            metrics: self.metrics(),
        };
        tracing::info!(
            mode = ?report.mode,
            library = ?report.library,
            media = ?report.media,
            errors = report.errors,
            elapsed_ms = report.elapsed_ms,
            "fsync batcher shutdown drain complete"
        );
        *self.shutdown_report.lock() = Some(report.clone());
        self.shutdown_complete.store(true, Ordering::SeqCst);
        report
    }

    async fn final_checkpoint(
        &self,
        slot: DatabaseSlot,
        mode: CheckpointMode,
        errors: &mut usize,
    ) -> Option<CheckpointOutcome> {
        let outcome = match self.execute(slot, mode).await {
            Ok(outcome) => outcome,
            Err(error) => {
                *errors += 1;
                self.record_failure(slot, mode, &error);
                self.record_wal_sizes_after(slot);
                return None;
            }
        };
        self.record_outcome(slot, outcome);
        self.record_wal_sizes_after(slot);
        Some(outcome)
    }

    /// Waits for the background loop (whether started here or externally) to
    /// observe the shutdown token.
    async fn await_loop_stopped(&self) {
        let task = self.task.lock().take();
        if let Some(task) = task {
            if let Err(error) = task.await {
                tracing::warn!(%error, "fsync batcher loop ended abnormally");
            }
            return;
        }
        if self.running.load(Ordering::SeqCst)
            && tokio::time::timeout(LOOP_STOP_TIMEOUT, self.loop_stopped.notified())
                .await
                .is_err()
        {
            tracing::warn!("timed out waiting for the fsync batcher loop to stop");
        }
    }

    fn cached_report(&self) -> ShutdownReport {
        self.shutdown_report.lock().clone().unwrap_or_default()
    }
}

/// Path of the `-wal` sibling for a database file.
fn wal_path(database: &Path) -> PathBuf {
    let mut raw = database.as_os_str().to_os_string();
    raw.push("-wal");
    PathBuf::from(raw)
}

/// Size of a database's `-wal` sibling in bytes; an absent WAL is 0 bytes.
fn wal_size(database: &Path) -> u64 {
    std::fs::metadata(wal_path(database)).map_or(0, |metadata| metadata.len())
}

fn elapsed_ms(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, elapsed_ms)
}

/// Lock-free counters backing [`FsyncMetricsSnapshot`].
#[derive(Debug, Default)]
struct MetricsStore {
    idle_skips: AtomicU64,
    checkpoint_ticks: AtomicU64,
    passive_checkpoints: AtomicU64,
    restart_checkpoints: AtomicU64,
    truncate_checkpoints: AtomicU64,
    wal_high_water_escalations: AtomicU64,
    deferred_checkpoints: AtomicU64,
    failed_checkpoints: AtomicU64,
    wal_bytes_library: AtomicU64,
    wal_bytes_media: AtomicU64,
    last_library: OutcomeCounters,
    last_media: OutcomeCounters,
    last_checkpoint_unix_ms: AtomicU64,
}

impl MetricsStore {
    fn record_wal_sizes(&self, library: u64, media: u64) {
        self.wal_bytes_library.store(library, Ordering::Relaxed);
        self.wal_bytes_media.store(media, Ordering::Relaxed);
    }

    fn record_tick_finished(&self) {
        self.last_checkpoint_unix_ms
            .store(unix_now_ms(), Ordering::Relaxed);
    }

    fn snapshot(
        &self,
        config: FsyncBatcherConfig,
        write_epoch: u64,
        last_synced_epoch: u64,
        shutdown_requested: bool,
        shutdown_complete: bool,
    ) -> FsyncMetricsSnapshot {
        FsyncMetricsSnapshot {
            enabled: config.enabled,
            shutdown_requested,
            shutdown_complete,
            write_epoch,
            last_synced_epoch,
            idle_skips: self.idle_skips.load(Ordering::Relaxed),
            checkpoint_ticks: self.checkpoint_ticks.load(Ordering::Relaxed),
            passive_checkpoints: self.passive_checkpoints.load(Ordering::Relaxed),
            restart_checkpoints: self.restart_checkpoints.load(Ordering::Relaxed),
            truncate_checkpoints: self.truncate_checkpoints.load(Ordering::Relaxed),
            wal_high_water_escalations: self.wal_high_water_escalations.load(Ordering::Relaxed),
            deferred_checkpoints: self.deferred_checkpoints.load(Ordering::Relaxed),
            failed_checkpoints: self.failed_checkpoints.load(Ordering::Relaxed),
            wal_bytes_library: self.wal_bytes_library.load(Ordering::Relaxed),
            wal_bytes_media: self.wal_bytes_media.load(Ordering::Relaxed),
            last_library: self.last_library.snapshot(),
            last_media: self.last_media.snapshot(),
            last_checkpoint_unix_ms: self.last_checkpoint_unix_ms.load(Ordering::Relaxed),
        }
    }
}

/// Atomic storage for the last parsed checkpoint row.
#[derive(Debug, Default)]
struct OutcomeCounters {
    busy: AtomicI64,
    log_frames: AtomicI64,
    checkpointed_frames: AtomicI64,
}

impl OutcomeCounters {
    fn snapshot(&self) -> CheckpointOutcome {
        CheckpointOutcome {
            busy: self.busy.load(Ordering::Relaxed),
            log_frames: self.log_frames.load(Ordering::Relaxed),
            checkpointed_frames: self.checkpointed_frames.load(Ordering::Relaxed),
        }
    }
}

#[cfg(test)]
mod tests;
