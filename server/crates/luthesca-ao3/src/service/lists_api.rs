//! Authenticated AO3 account lists (bookmarks, subscriptions, history, drafts).

use serde::{Deserialize, Serialize};

use crate::consts::PAGE_CACHE_TTL_SECS;
use crate::error::{Ao3Error, Result};
use crate::parser::lists::{
    LiveBookmarksPage, LiveReadingsPage, LiveSubscriptionsPage, parse_bookmarks, parse_readings,
    parse_subscriptions,
};
use crate::parser::my_works::{MyWorksPage, parse_my_drafts, parse_my_works};
use crate::parser::parse::{SpaceMode, percent_encode};
use crate::parser::search::LiveWork;
use crate::time::now_secs;

use super::{Ao3Service, status_to_error};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveListKind {
    Bookmarks,
    Subscriptions,
    History,
    MarkedForLater,
    MyWorks,
    MyDrafts,
}

impl LiveListKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Bookmarks => "bookmarks",
            Self::Subscriptions => "subscriptions",
            Self::History => "history",
            Self::MarkedForLater => "marked_for_later",
            Self::MyWorks => "my_works",
            Self::MyDrafts => "my_drafts",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LiveListPayload {
    Bookmarks(LiveBookmarksPage),
    Subscriptions(LiveSubscriptionsPage),
    Readings(LiveReadingsPage),
    MyWorks(MyWorksPage),
}

impl Ao3Service {
    /// Fetches an authenticated account list (`bookmarks`, `subscriptions`,
    /// `history`, `marked_for_later`), cached per `(account_id, list_kind, page)`.
    pub async fn live_list(
        &self,
        account_id: i64,
        kind: LiveListKind,
        page: i64,
        force_refresh: bool,
    ) -> Result<LiveListPayload> {
        let page = page.max(1);
        if !force_refresh {
            let row: Option<(String, i64)> = sqlx::query_as(
                "SELECT payload_json, fetched_at FROM ao3_list_cache \
                 WHERE account_id = ? AND list_kind = ? AND page = ?",
            )
            .bind(account_id)
            .bind(kind.as_str())
            .bind(page)
            .fetch_optional(self.db.pool())
            .await
            .map_err(|e| Ao3Error::Db(format!("load ao3_list_cache: {e}")))?;

            if let Some((json, fetched_at)) = row
                && now_secs().saturating_sub(fetched_at) < PAGE_CACHE_TTL_SECS
                && let Ok(parsed) = serde_json::from_str::<LiveListPayload>(&json)
            {
                return Ok(parsed);
            }
        }

        let _cfg = self.ensure_enabled()?;
        let sess_arc = self.get_or_load_session(account_id).await?;
        let login = {
            let sess = sess_arc.lock().await;
            if sess.ao3_username().is_empty()
                || (!sess.client().jar().is_complete() && !sess.can_auto_refresh())
            {
                return Err(Ao3Error::LoggedOut);
            }
            percent_encode(sess.ao3_username(), SpaceMode::Percent20)
        };
        let path = match kind {
            LiveListKind::Bookmarks => format!("/users/{login}/bookmarks?page={page}"),
            LiveListKind::Subscriptions => format!("/users/{login}/subscriptions?page={page}"),
            LiveListKind::History => format!("/users/{login}/readings?page={page}"),
            LiveListKind::MarkedForLater => {
                format!("/users/{login}/readings?show=to-read&page={page}")
            }
            LiveListKind::MyWorks => format!("/users/{login}/works?page={page}"),
            LiveListKind::MyDrafts => format!("/users/{login}/works/drafts?page={page}"),
        };
        let resp = self.fetch_get(Some(account_id), &path).await?;
        if matches!(kind, LiveListKind::History | LiveListKind::MarkedForLater)
            && matches!(resp.status, 302 | 303)
            && resp.location_contains("/preferences")
        {
            return Err(Ao3Error::HistoryDisabled);
        }
        if resp.status != 200 {
            return Err(status_to_error(&resp, "live list"));
        }

        let payload = match kind {
            LiveListKind::Bookmarks => {
                let parsed = parse_bookmarks(&resp.body).ok_or_else(|| {
                    Ao3Error::UpstreamChanged("bookmarks page did not match expected HTML".into())
                })?;
                LiveListPayload::Bookmarks(parsed)
            }
            LiveListKind::Subscriptions => {
                let parsed = parse_subscriptions(&resp.body).ok_or_else(|| {
                    Ao3Error::UpstreamChanged(
                        "subscriptions page did not match expected HTML".into(),
                    )
                })?;
                LiveListPayload::Subscriptions(parsed)
            }
            LiveListKind::History | LiveListKind::MarkedForLater => {
                let parsed = parse_readings(&resp.body).ok_or_else(|| {
                    Ao3Error::UpstreamChanged("readings page did not match expected HTML".into())
                })?;
                LiveListPayload::Readings(parsed)
            }
            LiveListKind::MyWorks => {
                let parsed = parse_my_works(&resp.body).ok_or_else(|| {
                    Ao3Error::UpstreamChanged("my works page did not match expected HTML".into())
                })?;
                LiveListPayload::MyWorks(parsed)
            }
            LiveListKind::MyDrafts => {
                let parsed = parse_my_drafts(&resp.body).ok_or_else(|| {
                    Ao3Error::UpstreamChanged("my drafts page did not match expected HTML".into())
                })?;
                LiveListPayload::MyWorks(parsed)
            }
        };

        // Never harvest private unposted drafts into the shared Known Tags DB.
        if kind != LiveListKind::MyDrafts {
            let public_works = extract_public_list_works(&payload);
            if !public_works.is_empty() {
                self.harvest_live_works_tags(&public_works, None, "list")
                    .await;
            }
        }

        if let Ok(json) = serde_json::to_string(&payload) {
            let _ = sqlx::query(
                "INSERT OR REPLACE INTO ao3_list_cache \
                 (account_id, list_kind, page, payload_json, fetched_at) \
                 VALUES (?, ?, ?, ?, ?)",
            )
            .bind(account_id)
            .bind(kind.as_str())
            .bind(page)
            .bind(&json)
            .bind(now_secs())
            .execute(self.db.pool())
            .await;
        }
        Ok(payload)
    }
}

fn extract_public_list_works(payload: &LiveListPayload) -> Vec<LiveWork> {
    match payload {
        LiveListPayload::Bookmarks(p) => p
            .items
            .iter()
            .filter_map(|bm| bm.work.as_ref().filter(|w| !w.restricted).cloned())
            .collect(),
        LiveListPayload::Readings(p) => p
            .items
            .iter()
            .filter_map(|r| r.work.as_ref().filter(|w| !w.restricted).cloned())
            .collect(),
        LiveListPayload::MyWorks(p) => p
            .items
            .iter()
            .filter(|item| !item.draft && !item.work.restricted)
            .map(|item| item.work.clone())
            .collect(),
        LiveListPayload::Subscriptions(_) => Vec::new(),
    }
}
