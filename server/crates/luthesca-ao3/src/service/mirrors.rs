//! Role-based AO3 mirror pool, per-mirror cooldown tracking, and failover ordering.
//!
//! Splits anonymous read traffic across independent AO3 mirrors so Search/Browse
//! (`archiveofourown.gay`) and Work/Fanfic loads (`archive.transformativeworks.org`)
//! do not compete for rate limits with authenticated Actions (`archiveofourown.org`).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex as SyncMutex;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex as AsyncMutex;

use crate::client::{Ao3Client, ErrorSink};
use crate::config::Ao3Config;
use crate::consts;
use crate::error::Result;

/// Traffic lane used to select the preferred AO3 mirror origin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestLane {
    /// Search, tag browse, autocomplete, public home/media/fandom lists.
    Search,
    /// Work page loads, chapter fetches, and work comment reads.
    Work,
    /// Authenticated actions, writes, personal lists, and restricted works.
    Actions,
}

impl RequestLane {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Search => "search",
            Self::Work => "work",
            Self::Actions => "actions",
        }
    }
}

/// Observable health/cooldown snapshot for one configured AO3 lane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MirrorHealthStatus {
    pub lane: String,
    pub origin: String,
    pub healthy: bool,
    pub cooldown_remaining_secs: u64,
    pub last_status: Option<u16>,
    pub last_error: Option<String>,
}

#[derive(Debug, Default)]
struct MirrorHealth {
    cooldown_until: Option<Instant>,
    last_status: Option<u16>,
    last_error: Option<String>,
}

/// Manages per-mirror `Ao3Client` instances (each with its own independent spacing
/// timer and clearance) plus health/cooldown tracking for ordered failover.
pub(super) struct MirrorPool {
    clients: SyncMutex<HashMap<String, Arc<AsyncMutex<Ao3Client>>>>,
    health: SyncMutex<HashMap<String, MirrorHealth>>,
}

impl MirrorPool {
    pub(super) fn new() -> Self {
        Self {
            clients: SyncMutex::new(HashMap::new()),
            health: SyncMutex::new(HashMap::new()),
        }
    }

    /// Returns the deduplicated ordered list of mirror origins to attempt for `lane`,
    /// placing currently healthy mirrors ahead of any mirrors in cooldown.
    pub(super) fn ordered_candidates(&self, cfg: &Ao3Config, lane: RequestLane) -> Vec<String> {
        let raw = lane_origins(cfg, lane);
        let now = Instant::now();
        let health = self.health.lock();

        let mut healthy = Vec::with_capacity(raw.len());
        let mut cooling = Vec::new();
        for origin in raw {
            let in_cooldown = health
                .get(&origin)
                .and_then(|h| h.cooldown_until)
                .is_some_and(|until| until > now);
            if in_cooldown {
                cooling.push(origin);
            } else {
                healthy.push(origin);
            }
        }
        healthy.extend(cooling);
        healthy
    }

    /// Returns or lazily initializes an anonymous [`Ao3Client`] bound to `origin`.
    pub(super) fn client_for_origin(
        &self,
        origin: &str,
        spacing: Duration,
        error_sink: &ErrorSink,
        solver_ua: Option<&str>,
    ) -> Result<Arc<AsyncMutex<Ao3Client>>> {
        let mut guard = self.clients.lock();
        if let Some(existing) = guard.get(origin) {
            return Ok(Arc::clone(existing));
        }
        let mut client = Ao3Client::new(origin, consts::USER_AGENT, spacing)?;
        client.set_error_sink(Arc::clone(error_sink));
        if let Some(ua) = solver_ua {
            client.set_solver_user_agent(ua);
        }
        let arc = Arc::new(AsyncMutex::new(client));
        guard.insert(origin.to_string(), Arc::clone(&arc));
        Ok(arc)
    }

    /// Updates spacing across all currently instantiated mirror clients.
    pub(super) async fn update_spacing(&self, spacing: Duration) {
        let clients: Vec<_> = {
            let guard = self.clients.lock();
            guard.values().cloned().collect()
        };
        for client_arc in clients {
            client_arc.lock().await.set_spacing(spacing);
        }
    }

    pub(super) fn record_success(&self, origin: &str, status: u16) {
        let mut guard = self.health.lock();
        let entry = guard.entry(origin.to_string()).or_default();
        entry.cooldown_until = None;
        entry.last_status = Some(status);
        entry.last_error = None;
    }

    pub(super) fn record_failure(
        &self,
        origin: &str,
        status: Option<u16>,
        retry_after: Option<u64>,
        err_msg: Option<&str>,
    ) {
        let cooldown_secs = match status {
            Some(429) => retry_after
                .unwrap_or(consts::MIRROR_ERROR_COOLDOWN_SECS)
                .clamp(5, consts::MAX_RETRY_AFTER_COOLDOWN_SECS),
            _ => consts::MIRROR_ERROR_COOLDOWN_SECS,
        };
        let mut guard = self.health.lock();
        let entry = guard.entry(origin.to_string()).or_default();
        entry.cooldown_until = Some(Instant::now() + Duration::from_secs(cooldown_secs));
        entry.last_status = status;
        entry.last_error = err_msg.map(str::to_string);
    }

    /// Builds a diagnostic snapshot for all three configured lanes.
    pub(super) fn snapshot(&self, cfg: &Ao3Config) -> Vec<MirrorHealthStatus> {
        let now = Instant::now();
        let guard = self.health.lock();
        let lanes = [
            (RequestLane::Search, cfg.normalized_search_base_url()),
            (RequestLane::Work, cfg.normalized_work_base_url()),
            (RequestLane::Actions, cfg.normalized_base_url()),
        ];
        lanes
            .into_iter()
            .map(|(lane, origin)| {
                let h = guard.get(&origin);
                let remaining = h
                    .and_then(|st| st.cooldown_until)
                    .and_then(|until| until.checked_duration_since(now))
                    .map_or(0, |d| d.as_secs().max(1));
                MirrorHealthStatus {
                    lane: lane.as_str().to_string(),
                    origin,
                    healthy: remaining == 0,
                    cooldown_remaining_secs: remaining,
                    last_status: h.and_then(|st| st.last_status),
                    last_error: h.and_then(|st| st.last_error.clone()),
                }
            })
            .collect()
    }
}

/// Returns the deduplicated preference list of origins for `lane`.
pub(super) fn lane_origins(cfg: &Ao3Config, lane: RequestLane) -> Vec<String> {
    let search = cfg.normalized_search_base_url();
    let work = cfg.normalized_work_base_url();
    let actions = cfg.normalized_base_url();

    let raw: Vec<String> = match lane {
        RequestLane::Search => vec![search, work, actions],
        RequestLane::Work => vec![work, search, actions],
        RequestLane::Actions => vec![actions],
    };

    let mut deduped = Vec::with_capacity(raw.len());
    for origin in raw {
        if !deduped
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(&origin))
        {
            deduped.push(origin);
        }
    }
    deduped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_official_config_splits_across_three_mirrors() {
        let cfg = Ao3Config::default();
        assert_eq!(
            lane_origins(&cfg, RequestLane::Search),
            vec![
                "https://archiveofourown.gay",
                "https://archive.transformativeworks.org",
                "https://archiveofourown.org",
            ]
        );
        assert_eq!(
            lane_origins(&cfg, RequestLane::Work),
            vec![
                "https://archive.transformativeworks.org",
                "https://archiveofourown.gay",
                "https://archiveofourown.org",
            ]
        );
        assert_eq!(
            lane_origins(&cfg, RequestLane::Actions),
            vec!["https://archiveofourown.org"]
        );
    }

    #[test]
    fn local_test_base_url_stays_unified_unless_overridden() {
        let cfg = Ao3Config {
            base_url: "http://127.0.0.1:18080".to_string(),
            ..Ao3Config::default()
        };
        assert_eq!(
            lane_origins(&cfg, RequestLane::Search),
            vec!["http://127.0.0.1:18080"]
        );
        assert_eq!(
            lane_origins(&cfg, RequestLane::Work),
            vec!["http://127.0.0.1:18080"]
        );
    }

    #[test]
    fn cooled_down_mirror_is_deprioritized_in_candidate_order() {
        let cfg = Ao3Config::default();
        let pool = MirrorPool::new();
        pool.record_failure(
            "https://archive.transformativeworks.org",
            Some(429),
            Some(30),
            Some("rate limited"),
        );
        let ordered = pool.ordered_candidates(&cfg, RequestLane::Work);
        assert_eq!(
            ordered,
            vec![
                "https://archiveofourown.gay",
                "https://archiveofourown.org",
                "https://archive.transformativeworks.org",
            ]
        );

        let snap = pool.snapshot(&cfg);
        let work_status = snap.iter().find(|s| s.lane == "work");
        assert!(work_status.is_some_and(|s| !s.healthy && s.cooldown_remaining_secs > 0));
    }
}
