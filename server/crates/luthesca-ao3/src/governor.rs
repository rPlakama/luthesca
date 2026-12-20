//! Write governor: 1 write in flight, minimum spacing floor, per-action rolling
//! budgets, and `429 Retry-After` parking.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use tokio::sync::Mutex;

use crate::error::{Ao3Error, Result};

/// Typed write actions governed by [`WriteGovernor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WriteAction {
    Kudos,
    Subscribe,
    Unsubscribe,
    Reading,
    Bookmark,
    BookmarkEdit,
    BookmarkDelete,
    Comment,
    CommentEdit,
    CommentDelete,
    PostWork,
    EditWork,
    DeleteWork,
    SaveChapter,
}

impl WriteAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Kudos => "kudos",
            Self::Subscribe => "subscribe",
            Self::Unsubscribe => "unsubscribe",
            Self::Reading => "reading",
            Self::Bookmark => "bookmark",
            Self::BookmarkEdit => "bookmark_edit",
            Self::BookmarkDelete => "bookmark_delete",
            Self::Comment => "comment",
            Self::CommentEdit => "comment_edit",
            Self::CommentDelete => "comment_delete",
            Self::PostWork => "post_work",
            Self::EditWork => "edit_work",
            Self::DeleteWork => "delete_work",
            Self::SaveChapter => "save_chapter",
        }
    }
}

/// Action budgets as `(max actions, window)`.
fn budget(action: &str) -> (usize, Duration) {
    match action {
        "comment" => (3, Duration::from_secs(900)),
        "comment_edit" | "comment_delete" | "bookmark_edit" | "bookmark_delete" => {
            (10, Duration::from_secs(3_600))
        }
        "post_work" | "publish_draft" | "delete_work" => (5, Duration::from_secs(3_600)),
        "edit_work" | "save_chapter" | "update_chapter" => (15, Duration::from_secs(3_600)),
        "kudos" => (10, Duration::from_secs(60)),
        "subscribe" | "unsubscribe" | "reading" | "bookmark" => (20, Duration::from_secs(60)),
        _ => (10, Duration::from_secs(60)),
    }
}

struct State {
    last: Option<Instant>,
    times: HashMap<&'static str, VecDeque<Instant>>,
    parked: HashMap<&'static str, Instant>,
}

/// Single-writer gate shared by every AO3 write action.
pub struct WriteGovernor {
    gate: Mutex<State>,
    min_interval: Duration,
}

impl WriteGovernor {
    pub fn new(min_interval: Duration) -> Self {
        Self {
            gate: Mutex::new(State {
                last: None,
                times: HashMap::new(),
                parked: HashMap::new(),
            }),
            min_interval,
        }
    }

    /// Acquires the right to execute `action`. Enforces 1 write in flight,
    /// `Retry-After` parking, per-action rolling budget, and spacing floor.
    pub async fn begin(&self, action: &'static str) -> Result<()> {
        let mut state = self.gate.lock().await;
        let now = Instant::now();

        if let Some(until) = state.parked.get(action).copied()
            && now < until
        {
            return Err(Ao3Error::RateLimited {
                retry_after: Some(until.duration_since(now).as_secs().saturating_add(1)),
            });
        }

        let (limit, window) = budget(action);
        {
            let times = state.times.entry(action).or_default();
            while let Some(front) = times.front().copied() {
                if now.duration_since(front) > window {
                    times.pop_front();
                } else {
                    break;
                }
            }
            if times.len() >= limit {
                let oldest = times.front().copied().unwrap_or(now);
                let wait = window
                    .as_secs()
                    .saturating_sub(now.duration_since(oldest).as_secs())
                    .max(1);
                return Err(Ao3Error::RateLimited {
                    retry_after: Some(wait),
                });
            }
        }

        let wait = state
            .last
            .map(|last| self.min_interval.saturating_sub(now.duration_since(last)))
            .unwrap_or_default();
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
        let at = Instant::now();
        state.last = Some(at);
        if let Some(times) = state.times.get_mut(action) {
            times.push_back(at);
        }
        Ok(())
    }

    /// Acquires the right to execute a typed [`WriteAction`].
    pub async fn begin_action(&self, action: WriteAction) -> Result<()> {
        self.begin(action.as_str()).await
    }

    /// Records upstream `Retry-After` for a typed [`WriteAction`].
    pub async fn record_retry_after_action(&self, action: WriteAction, retry_after: Option<u64>) {
        self.record_retry_after(action.as_str(), retry_after).await;
    }

    /// Records upstream `Retry-After` so subsequent attempts for `action` park.
    pub async fn record_retry_after(&self, action: &'static str, retry_after: Option<u64>) {
        if let Some(seconds) = retry_after {
            let mut state = self.gate.lock().await;
            state
                .parked
                .insert(action, Instant::now() + Duration::from_secs(seconds));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn enforces_per_action_budgets_and_parking() {
        let gov = WriteGovernor::new(Duration::ZERO);
        for _ in 0..3 {
            gov.begin("comment").await.unwrap();
        }
        let err = gov.begin("comment").await.unwrap_err();
        assert!(matches!(
            err,
            Ao3Error::RateLimited {
                retry_after: Some(_)
            }
        ));

        // Other actions still have their own budget.
        gov.begin("kudos").await.unwrap();

        // Retry-After parking.
        gov.record_retry_after("bookmark", Some(30)).await;
        let err = gov.begin("bookmark").await.unwrap_err();
        assert!(matches!(err, Ao3Error::RateLimited { retry_after: Some(s) } if s > 0));
    }

    #[tokio::test]
    async fn enforces_spacing_floor() {
        let gov = WriteGovernor::new(Duration::from_millis(15));
        let started = Instant::now();
        gov.begin("subscribe").await.unwrap();
        gov.begin("subscribe").await.unwrap();
        assert!(started.elapsed() >= Duration::from_millis(15));
    }
}
