//! Unit tests for the batched-`fsync` engine (T1.2, InitialIMPL.md §A.1.4).
//!
//! These are in-module tests (they reach the private `tick`/`sync_slot`
//! internals) split into a sibling file so `fsync_batcher.rs` stays under the
//! workspace 800-LOC guideline. The process-level SIGTERM test lives in
//! `tests/fsync_sigterm.rs`.

use std::sync::Arc;
use std::time::Duration;

use tempfile::TempDir;

use super::*;
use crate::config::WriteBatchConfig;
use crate::db::{Databases, DbPaths};

/// Long cadence so loop tests never race a periodic tick.
fn batcher_config() -> FsyncBatcherConfig {
    FsyncBatcherConfig {
        interval: Duration::from_secs(3600),
        ..FsyncBatcherConfig::default()
    }
}

async fn temp_engine() -> (TempDir, Databases) {
    let dir = tempfile::tempdir().expect("create temp data dir");
    let databases = Databases::open(DbPaths::under(dir.path()))
        .await
        .expect("open the dual SQLite engine");
    (dir, databases)
}

/// Commits `rows` FTS rows through the single writer and bumps the epoch.
async fn commit_rows(databases: &Databases, rows: usize) {
    for index in 0..rows {
        sqlx::query(
            "INSERT INTO work_search (work_id, library_id, media_type, title, author, \
             series_title, tags_text) VALUES (?1, 'lib-test', 'manga', ?2, '', '', '')",
        )
        .bind(format!("work-{index}"))
        .bind(format!("Title {index} with enough padding to grow the WAL"))
        .execute(&databases.library_write)
        .await
        .expect("insert FTS row");
    }
    databases.bump_write_epoch();
}

#[test]
fn blueprint_defaults_and_config_translation() {
    let defaults = FsyncBatcherConfig::default();
    assert_eq!(defaults.interval, Duration::from_secs(20));
    assert_eq!(defaults.max_wal_bytes, 16 * MIB);
    assert!(defaults.enabled);
    assert!(defaults.checkpoint_on_shutdown);
    assert!(defaults.idle_skip_checkpoint);

    let write_batch = WriteBatchConfig {
        enabled: false,
        fsync_interval_secs: 0,
        max_wal_mib: 4,
        checkpoint_on_shutdown: false,
        idle_skip_checkpoint: false,
    };
    let translated = FsyncBatcherConfig::from_write_batch(&write_batch);
    assert!(
        !translated.enabled,
        "batching disabled via write_batch.enabled"
    );
    assert_eq!(translated.interval, DEFAULT_FSYNC_INTERVAL);
    assert_eq!(translated.max_wal_bytes, 4 * MIB);
    assert!(!translated.checkpoint_on_shutdown);
    assert!(!translated.idle_skip_checkpoint);
}

#[tokio::test]
async fn idle_tick_skips_all_checkpoint_pragmas() {
    let (_dir, databases) = temp_engine().await;
    let batcher = FsyncBatcher::new(batcher_config(), databases.clone());
    let before = wal_size(&databases.paths().library);

    batcher.tick().await;

    let metrics = batcher.metrics();
    assert_eq!(metrics.idle_skips, 1);
    assert_eq!(
        metrics.checkpoint_ticks, 0,
        "idle tick ran a checkpoint pass"
    );
    assert_eq!(
        metrics.passive_checkpoints + metrics.restart_checkpoints,
        0,
        "idle tick executed a checkpoint PRAGMA"
    );
    assert_eq!(metrics.wal_bytes_library, before);
    assert_eq!(batcher.last_synced_epoch(), 0);
    assert_eq!(wal_size(&databases.paths().library), before);
}

/// Resets both WALs so a test measures only the frames it creates itself.
async fn truncate_wals(databases: &Databases) {
    for pool in [&databases.library_write, &databases.media] {
        sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
            .execute(pool)
            .await
            .expect("truncate a test WAL");
    }
    assert_eq!(wal_size(&databases.paths().library), 0);
    assert_eq!(wal_size(&databases.paths().media), 0);
}

#[tokio::test]
async fn wal_high_water_escalates_to_restart() {
    let (_dir, databases) = temp_engine().await;
    // Migrations leave WAL frames behind; start from a clean high-water slate.
    truncate_wals(&databases).await;
    commit_rows(&databases, 256).await;
    let mut config = batcher_config();
    config.max_wal_bytes = 4096;
    let batcher = FsyncBatcher::new(config, databases.clone());
    let before = wal_size(&databases.paths().library);
    assert!(
        before > config.max_wal_bytes,
        "fixture must grow the WAL past the cap, got {before} bytes"
    );

    batcher.tick().await;

    let metrics = batcher.metrics();
    assert_eq!(metrics.wal_high_water_escalations, 1);
    assert_eq!(metrics.restart_checkpoints, 1);
    assert_eq!(
        metrics.passive_checkpoints, 1,
        "media.db still receives its regular PASSIVE checkpoint"
    );
    assert_eq!(batcher.last_synced_epoch(), 1);
    let after = wal_size(&databases.paths().library);
    assert!(
        after <= before,
        "RESTART escalation must not grow the WAL ({before} -> {after})"
    );
}

#[tokio::test]
async fn epoch_advances_only_after_successful_checkpoints() {
    // Failure path: the pools are closed underneath the batcher, so every
    // checkpoint is an error. It must be logged/counted, never panic, and the
    // epoch must not advance (the next tick has to retry).
    let (_dir, databases) = temp_engine().await;
    commit_rows(&databases, 8).await;
    let failing = FsyncBatcher::new(batcher_config(), databases.clone());
    databases.close().await;
    failing.tick().await;
    assert!(failing.metrics().failed_checkpoints >= 1);
    assert_eq!(failing.last_synced_epoch(), 0);
    assert_eq!(failing.metrics().deferred_checkpoints, 1);

    // Success path: a real checkpoint advances the observed epoch.
    let (_dir, databases) = temp_engine().await;
    commit_rows(&databases, 8).await;
    let batcher = FsyncBatcher::new(batcher_config(), databases.clone());
    batcher.tick().await;
    assert_eq!(batcher.metrics().failed_checkpoints, 0);
    assert_eq!(batcher.last_synced_epoch(), 1);
    assert!(batcher.metrics().last_library.completed());
}

#[tokio::test]
async fn shutdown_truncates_both_wals_and_is_idempotent() {
    let (_dir, databases) = temp_engine().await;
    commit_rows(&databases, 16).await;
    let batcher = FsyncBatcher::new(batcher_config(), databases.clone());

    let first = batcher.shutdown().await;
    assert_eq!(first.mode, CheckpointMode::Truncate);
    assert!(first.library.is_some_and(CheckpointOutcome::completed));
    assert!(first.media.is_some_and(CheckpointOutcome::completed));
    assert_eq!(first.errors, 0);
    assert_eq!(wal_size(&databases.paths().library), 0);
    assert_eq!(wal_size(&databases.paths().media), 0);
    assert_eq!(batcher.metrics().truncate_checkpoints, 2);

    // Second call is a cached no-op: same report, no extra PRAGMAs.
    let second = batcher.shutdown().await;
    assert_eq!(first, second);
    assert_eq!(batcher.metrics().truncate_checkpoints, 2);
}

#[tokio::test]
async fn shutdown_survives_closed_pools_without_panicking() {
    let (_dir, databases) = temp_engine().await;
    let batcher = FsyncBatcher::new(batcher_config(), databases.clone());
    databases.close().await;

    let report = batcher.shutdown().await;

    assert_eq!(
        report.errors, 2,
        "both closed databases must report an error"
    );
    assert!(report.library.is_none());
    assert!(report.media.is_none());
    assert!(batcher.metrics().failed_checkpoints >= 2);
}

#[tokio::test]
async fn started_loop_stops_promptly_and_drains() {
    let (_dir, databases) = temp_engine().await;
    commit_rows(&databases, 8).await;
    let batcher = Arc::new(FsyncBatcher::new(batcher_config(), databases.clone()));
    let handle = batcher.start();
    assert!(handle.metrics().enabled);

    let report = tokio::time::timeout(Duration::from_secs(10), handle.shutdown())
        .await
        .expect("handle.shutdown() must not hang");
    assert!(report.library.is_some());
    assert_eq!(wal_size(&databases.paths().library), 0);
    assert!(batcher.metrics().shutdown_complete);
    assert!(batcher.metrics().shutdown_requested);
}

#[tokio::test]
async fn disabled_batcher_parks_until_shutdown() {
    let (_dir, databases) = temp_engine().await;
    let mut config = batcher_config();
    config.enabled = false;
    config.checkpoint_on_shutdown = false;
    let batcher = Arc::new(FsyncBatcher::new(config, databases.clone()));
    let handle = batcher.start();
    tokio::time::sleep(Duration::from_millis(50)).await;

    assert_eq!(handle.metrics().idle_skips, 0);
    assert_eq!(handle.metrics().checkpoint_ticks, 0);
    let report = tokio::time::timeout(Duration::from_secs(10), handle.shutdown())
        .await
        .expect("disabled batcher must still shut down");
    assert_eq!(report.mode, CheckpointMode::Passive);
}
