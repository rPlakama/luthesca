//! `GET /api/v1/events` — the live SSE stream (InitialIMPL.md §3.2, §A.1.6).
//!
//! The server publishes three event families on one `tokio::sync::broadcast`
//! channel owned by [`Services`](super::services::Services); this module turns
//! them into Server-Sent Events and filters them per account role:
//!
//! | SSE `event:` | `data:` payload | Audience |
//! | --- | --- | --- |
//! | `hello` | `{"type":"hello","version","write_epoch"}` | every connection |
//! | `scan` | [`ScanProgress`] (internally tagged, e.g. `{"type":"scan_started","roots":2}`) | admins only (scan events carry filesystem paths) |
//! | `checkpoint` | `{"type":"checkpoint","database","mode","busy",…,"unix_ms"}` | every signed-in account |
//! | `shutdown` | `{"type":"shutdown","reason"}` | every signed-in account |
//!
//! A `: keep-alive` comment is emitted every 15 s so reverse proxies never time
//! the stream out; the stream ends when the client disconnects (the broadcast
//! receiver drops, so no server task leaks). A slow client that lags past the
//! channel capacity has its gap skipped and keeps receiving newer events.
//!
//! ## Event schemas for the web shell (T4.3)
//!
//! * `scan` data is exactly [`crate::scanner::ScanProgress`]:
//!   `scan_started {roots}`, `stage_progress {stage, processed, total}`,
//!   `files_discovered {count}`, `stat_skipped {count}`,
//!   `root_empty_aborted {root, existing_works}`, `warning {code, message}`,
//!   `scan_completed {discovered, changed, unchanged, non_media,
//!   aborted_roots, duration_ms}`, `scan_cancelled`, `scan_failed {message}`.
//!   The wavy admin progress maps `stage` (`discover`, `stat`, `classify`,
//!   `extract`, `commit`) to its five segments. Discovery events carry
//!   `total: 0` with a growing `processed` ("N files found") because `fd`
//!   streams matches before the tree walk ends; once `files_discovered` fixes
//!   the total, later stages stream `processed/total` for a determinate bar.
//! * `checkpoint` data repeats the T1.2 checkpoint outcome for the
//!   "Checkpoint (fsync) Now" action.
//! * `shutdown` lets the shell show a "server stopping" snackbar.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{Extension, State};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::routing::get;
use futures_util::{StreamExt, stream};
use serde::Serialize;
use tokio::sync::broadcast;

use super::ao3::FeaturesView;
use super::auth::Authenticated;
use super::metadata::MetadataMatchNotice;
use super::services::{Services, now_ms};
use crate::scanner::ScanProgress;

/// Broadcast ring capacity; enough for a burst of stage events while a slow
/// admin tab catches up. Lagging receivers skip ahead instead of blocking.
const EVENT_CHANNEL_CAPACITY: usize = 256;

/// SSE keep-alive cadence.
const KEEP_ALIVE_SECS: u64 = 15;

/// One server event fanned out to every connected `/events` client.
#[derive(Debug, Clone)]
pub enum BroadcastEvent {
    /// Scanner / background-scan progress (admin-only over SSE).
    Scan(ScanProgress),
    /// A WAL checkpoint completed (`/admin/flush` or the T1.2 batcher).
    Checkpoint(CheckpointNotice),
    /// The process is shutting down.
    Shutdown(ShutdownNotice),
    /// External connector configuration (feature flags) changed.
    ExternalConfigChanged(ExternalConfigNotice),
    /// Live AO3 chapter translation progress (private to `account_id`).
    Ao3Translation {
        account_id: String,
        payload: serde_json::Value,
    },
    /// Background metadata matching progress (admin-only over SSE).
    MetadataMatch(MetadataMatchNotice),
}

impl BroadcastEvent {
    /// The SSE `event:` field name.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::Scan(_) => "scan",
            Self::Checkpoint(_) => "checkpoint",
            Self::Shutdown(_) => "shutdown",
            Self::ExternalConfigChanged(_) => "external_config_changed",
            Self::Ao3Translation { .. } => "ao3_translation",
            Self::MetadataMatch(_) => "metadata_match",
        }
    }

    /// Whether a non-admin account may receive this event.
    ///
    /// Scan events embed library root paths and per-file warnings, so they are
    /// restricted to administrators (threat T5/T7); checkpoints, shutdown, and
    /// external feature-flag notices are operational and carry no catalog content.
    #[must_use]
    pub fn visible_to_users(&self) -> bool {
        !matches!(self, Self::Scan(_) | Self::MetadataMatch(_))
    }

    /// Whether a specific SSE connection (`is_admin`, `account_id`) may receive
    /// this event. `Ao3Translation` events are strictly scoped to their owner.
    #[must_use]
    pub fn visible_to_account(&self, is_admin: bool, account_id: &str) -> bool {
        match self {
            Self::Scan(_) | Self::MetadataMatch(_) => is_admin,
            Self::Ao3Translation {
                account_id: owner, ..
            } => owner == account_id,
            Self::Checkpoint(_) | Self::Shutdown(_) | Self::ExternalConfigChanged(_) => true,
        }
    }

    /// The JSON `data:` payload.
    #[must_use]
    pub fn payload(&self) -> String {
        let value = match self {
            Self::Scan(progress) => serde_json::to_value(progress),
            Self::Checkpoint(notice) => serde_json::to_value(notice),
            Self::Shutdown(notice) => serde_json::to_value(notice),
            Self::ExternalConfigChanged(notice) => serde_json::to_value(notice),
            Self::Ao3Translation { payload, .. } => Ok(payload.clone()),
            Self::MetadataMatch(notice) => serde_json::to_value(notice),
        };
        match value {
            Ok(value) => value.to_string(),
            Err(error) => {
                tracing::error!(%error, "failed to serialize an SSE payload");
                "{\"type\":\"error\"}".to_owned()
            }
        }
    }

    /// Renders one SSE frame.
    fn to_sse(&self) -> Event {
        Event::default().event(self.name()).data(self.payload())
    }
}

/// `{"type":"checkpoint",…}` data for the `checkpoint` SSE event.
#[derive(Debug, Clone, Serialize)]
pub struct CheckpointNotice {
    /// Event discriminant (always `"checkpoint"`).
    #[serde(rename = "type")]
    pub kind: &'static str,
    /// `library.db` or `media.db`.
    pub database: &'static str,
    /// `passive`, `restart` or `truncate`.
    pub mode: &'static str,
    /// 1 when a reader held the checkpoint back.
    pub busy: i64,
    /// Frames in the WAL at checkpoint time (`-1` when unknown).
    pub log_frames: i64,
    /// Frames checkpointed by this pass.
    pub checkpointed_frames: i64,
    /// `-wal` file size after the checkpoint, in bytes.
    pub wal_bytes: u64,
    /// Unix milliseconds of the checkpoint.
    pub unix_ms: i64,
}

impl CheckpointNotice {
    /// Builds a checkpoint notice.
    #[must_use]
    pub fn new(
        database: &'static str,
        mode: &'static str,
        busy: i64,
        log_frames: i64,
        checkpointed_frames: i64,
        wal_bytes: u64,
    ) -> Self {
        Self {
            kind: "checkpoint",
            database,
            mode,
            busy,
            log_frames,
            checkpointed_frames,
            wal_bytes,
            unix_ms: now_ms(),
        }
    }
}

/// `{"type":"shutdown","reason":…}` data for the `shutdown` SSE event.
#[derive(Debug, Clone, Serialize)]
pub struct ShutdownNotice {
    /// Event discriminant (always `"shutdown"`).
    #[serde(rename = "type")]
    pub kind: &'static str,
    /// Why the process is stopping (`"shutdown signal"`, `"restart"`, …).
    pub reason: String,
}

impl ShutdownNotice {
    /// Builds a shutdown notice.
    #[must_use]
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            kind: "shutdown",
            reason: reason.into(),
        }
    }
}

/// `{"type":"external_config_changed","features":{...}}` SSE payload.
#[derive(Debug, Clone, Serialize)]
pub struct ExternalConfigNotice {
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub features: FeaturesView,
}

impl ExternalConfigNotice {
    #[must_use]
    pub fn new(features: FeaturesView) -> Self {
        Self {
            kind: "external_config_changed",
            features,
        }
    }
}

/// Fan-out handle owned by [`Services`].
#[derive(Debug, Clone)]
pub struct EventBus {
    sender: broadcast::Sender<Arc<BroadcastEvent>>,
}

impl Default for EventBus {
    fn default() -> Self {
        let (sender, _receiver) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        Self { sender }
    }
}

impl EventBus {
    /// Subscribes a new SSE client.
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<Arc<BroadcastEvent>> {
        self.sender.subscribe()
    }

    /// Number of currently connected SSE clients (diagnostics).
    #[must_use]
    pub fn subscriber_count(&self) -> usize {
        self.sender.receiver_count()
    }

    /// Publishes one event; no subscribers is a normal state, never an error.
    pub fn publish(&self, event: BroadcastEvent) {
        drop(self.sender.send(Arc::new(event)));
    }

    /// Publishes scanner progress.
    pub fn publish_scan(&self, progress: ScanProgress) {
        self.publish(BroadcastEvent::Scan(progress));
    }

    /// Publishes a checkpoint notice.
    pub fn publish_checkpoint(&self, notice: CheckpointNotice) {
        self.publish(BroadcastEvent::Checkpoint(notice));
    }

    /// Publishes a shutdown notice (called by `main` during graceful stop).
    pub fn publish_shutdown(&self, reason: impl Into<String>) {
        self.publish(BroadcastEvent::Shutdown(ShutdownNotice::new(reason)));
    }

    /// Publishes an external-config feature flag change to all signed-in clients.
    pub fn publish_external_config_changed(&self, notice: ExternalConfigNotice) {
        self.publish(BroadcastEvent::ExternalConfigChanged(notice));
    }

    /// Publishes an AO3 translation progress event scoped to `account_id`.
    pub fn publish_ao3_translation(&self, account_id: String, payload: serde_json::Value) {
        self.publish(BroadcastEvent::Ao3Translation {
            account_id,
            payload,
        });
    }

    /// Publishes background metadata matching progress (admin-only).
    pub fn publish_metadata_match(&self, notice: MetadataMatchNotice) {
        self.publish(BroadcastEvent::MetadataMatch(notice));
    }
}

/// The `/api/v1/events` route.
pub fn router() -> Router<super::AppState> {
    Router::new().route("/api/v1/events", get(events_stream))
}

/// `GET /api/v1/events`: the live SSE stream.
async fn events_stream(
    State(state): State<super::AppState>,
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
) -> Sse<impl futures_util::Stream<Item = Result<Event, Infallible>>> {
    let is_admin = session.account.role.is_admin();
    let account_id = session.account.id.clone();
    let write_epoch = state.databases.write_epoch();
    let hello = serde_json::json!({
        "type": "hello",
        "version": env!("CARGO_PKG_VERSION"),
        "write_epoch": write_epoch,
    })
    .to_string();
    let hello = stream::once(async move { Ok(Event::default().event("hello").data(hello)) });

    let receiver = services.events.subscribe();
    let updates = stream::unfold(
        (receiver, is_admin, account_id),
        |(mut receiver, is_admin, account_id)| async move {
            loop {
                match receiver.recv().await {
                    Ok(event) => {
                        if !event.visible_to_account(is_admin, &account_id) {
                            continue;
                        }
                        return Some((Ok(event.to_sse()), (receiver, is_admin, account_id)));
                    }
                    // A slow client missed a burst: skip the gap, keep the stream.
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        tracing::debug!(skipped, "sse client lagged; skipping stale events");
                    }
                    // The sender lives in `Services`, so this only happens when
                    // the server is being torn down.
                    Err(broadcast::error::RecvError::Closed) => return None,
                }
            }
        },
    );

    Sse::new(hello.chain(updates)).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(KEEP_ALIVE_SECS))
            .text("keep-alive"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scanner::ScanStage;

    #[test]
    fn events_render_with_stable_names_and_payloads() {
        let bus = EventBus::default();
        let mut receiver = bus.subscribe();
        bus.publish_scan(ScanProgress::StageProgress {
            stage: ScanStage::Extract,
            processed: 3,
            total: 10,
        });
        let event = receiver.try_recv().expect("event delivered");
        assert_eq!(event.name(), "scan");
        let payload = event.payload();
        assert!(payload.contains("\"type\":\"stage_progress\""));
        assert!(payload.contains("\"stage\":\"extract\""));
        assert!(!event.visible_to_users());

        bus.publish_checkpoint(CheckpointNotice::new("library.db", "truncate", 0, 4, 4, 0));
        let event = receiver.try_recv().expect("checkpoint delivered");
        assert_eq!(event.name(), "checkpoint");
        assert!(event.visible_to_users());
        let parsed: serde_json::Value =
            serde_json::from_str(&event.payload()).expect("valid checkpoint json");
        assert_eq!(parsed["type"], "checkpoint");
        assert_eq!(parsed["database"], "library.db");

        bus.publish_shutdown("SIGTERM");
        let event = receiver.try_recv().expect("shutdown delivered");
        assert_eq!(event.name(), "shutdown");
        assert!(event.payload().contains("\"reason\":\"SIGTERM\""));
    }

    #[test]
    fn subscriber_count_tracks_receivers() {
        let bus = EventBus::default();
        assert_eq!(bus.subscriber_count(), 0);
        let first = bus.subscribe();
        let second = bus.subscribe();
        assert_eq!(bus.subscriber_count(), 2);
        drop(first);
        assert_eq!(bus.subscriber_count(), 1);
        drop(second);
        assert_eq!(bus.subscriber_count(), 0);
    }
}
