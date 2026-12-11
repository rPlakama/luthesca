//! Live AO3 search, tag/media browsing, autocomplete, and account lists.

use serde::{Deserialize, Serialize};

use crate::consts::PAGE_CACHE_TTL_SECS;
use crate::crypto::sha256_hex;
use crate::error::{Ao3Error, Result};
use crate::parser::lists::{
    LiveBookmarksPage, LiveMedium, LiveMediumFandoms, LiveReadingsPage, LiveSubscriptionsPage,
    LiveTagSearchResults, parse_bookmarks, parse_media_index, parse_medium_fandoms, parse_readings,
    parse_subscriptions, parse_tag_search,
};
use crate::parser::parse::{SpaceMode, percent_encode};
use crate::parser::search::{
    LiveSearchQuery, LiveSearchResults, ao3_tag_param, parse_search_results,
};
use crate::time::now_secs;

use super::{Ao3Service, status_to_error};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutocompleteHit {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveListKind {
    Bookmarks,
    Subscriptions,
    History,
    MarkedForLater,
}

impl LiveListKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Bookmarks => "bookmarks",
            Self::Subscriptions => "subscriptions",
            Self::History => "history",
            Self::MarkedForLater => "marked_for_later",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LiveListPayload {
    Bookmarks(LiveBookmarksPage),
    Subscriptions(LiveSubscriptionsPage),
    Readings(LiveReadingsPage),
}

impl Ao3Service {
    pub async fn live_search(
        &self,
        account_id: Option<i64>,
        query: &LiveSearchQuery,
        page: i64,
        force_refresh: bool,
    ) -> Result<LiveSearchResults> {
        let path = query.path(page);
        self.cached_search_fetch(account_id, &path, force_refresh)
            .await
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "explicit tag-works filter parameters"
    )]
    pub async fn tag_works(
        &self,
        account_id: Option<i64>,
        tag: &str,
        query: &LiveSearchQuery,
        words_from: Option<&str>,
        words_to: Option<&str>,
        page: i64,
        force_refresh: bool,
    ) -> Result<LiveSearchResults> {
        let path = query.tag_works_path(tag, words_from, words_to, page);
        self.cached_search_fetch(account_id, &path, force_refresh)
            .await
    }

    pub async fn tag_search(
        &self,
        account_id: Option<i64>,
        name: &str,
        tag_type: Option<&str>,
        page: i64,
    ) -> Result<LiveTagSearchResults> {
        let _cfg = self.ensure_enabled()?;
        let mut path = format!(
            "/tags/search?tag_search%5Bname%5D={}",
            percent_encode(name.trim(), SpaceMode::Percent20)
        );
        if let Some(tt) = tag_type.map(str::trim).filter(|s| !s.is_empty()) {
            path.push_str(&format!(
                "&tag_search%5Btype%5D={}",
                percent_encode(tt, SpaceMode::Percent20)
            ));
        }
        if page > 1 {
            path.push_str(&format!("&page={page}"));
        }
        let resp = self.fetch_get(account_id, &path).await?;
        if resp.status != 200 {
            return Err(status_to_error(&resp, "tag search"));
        }
        Ok(parse_tag_search(&resp.body))
    }

    pub async fn media_index(&self, account_id: Option<i64>) -> Result<Vec<LiveMedium>> {
        let _cfg = self.ensure_enabled()?;
        let resp = self.fetch_get(account_id, "/media").await?;
        if resp.status != 200 {
            return Err(status_to_error(&resp, "media index"));
        }
        Ok(parse_media_index(&resp.body))
    }

    pub async fn medium_fandoms(
        &self,
        account_id: Option<i64>,
        slug: &str,
    ) -> Result<LiveMediumFandoms> {
        let _cfg = self.ensure_enabled()?;
        let path = format!("/media/{}/fandoms", ao3_tag_param(slug));
        let resp = self.fetch_get(account_id, &path).await?;
        if resp.status != 200 {
            return Err(status_to_error(&resp, "medium fandoms"));
        }
        Ok(parse_medium_fandoms(&resp.body))
    }

    /// Queries AO3's `/autocomplete/<kind>?term=<term>` JSON endpoint.
    pub async fn autocomplete(
        &self,
        account_id: Option<i64>,
        kind: &str,
        term: &str,
    ) -> Result<Vec<AutocompleteHit>> {
        let _cfg = self.ensure_enabled()?;
        let allowed = matches!(
            kind,
            "tag" | "fandom" | "character" | "relationship" | "freeform" | "pseud"
        );
        if !allowed {
            return Err(Ao3Error::Validation(format!(
                "unsupported autocomplete kind: {kind}"
            )));
        }
        let path = format!(
            "/autocomplete/{kind}?term={}",
            percent_encode(term.trim(), SpaceMode::Percent20)
        );
        let resp = self.fetch_get(account_id, &path).await?;
        if resp.status != 200 {
            return Err(status_to_error(&resp, "autocomplete"));
        }
        let hits: Vec<AutocompleteHit> = serde_json::from_str(&resp.body).unwrap_or_default();
        Ok(hits)
    }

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
        let mut sess = sess_arc.lock().await;
        let state = sess.ensure_active().await?;
        if !state.is_usable() {
            return Err(Ao3Error::LoggedOut);
        }
        let login = percent_encode(sess.ao3_username(), SpaceMode::Percent20);
        let path = match kind {
            LiveListKind::Bookmarks => format!("/users/{login}/bookmarks?page={page}"),
            LiveListKind::Subscriptions => format!("/users/{login}/subscriptions?page={page}"),
            LiveListKind::History => format!("/users/{login}/readings?page={page}"),
            LiveListKind::MarkedForLater => {
                format!("/users/{login}/readings?show=to-read&page={page}")
            }
        };
        let resp = sess.client_mut().get(&path).await?;
        sess.sync_csrf_from_response(&resp);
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
        };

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

    async fn cached_search_fetch(
        &self,
        account_id: Option<i64>,
        path: &str,
        force_refresh: bool,
    ) -> Result<LiveSearchResults> {
        let hash = sha256_hex(path.as_bytes());
        if !force_refresh {
            let row: Option<(String, i64)> = sqlx::query_as(
                "SELECT payload_json, fetched_at FROM ao3_search_cache WHERE query_hash = ?",
            )
            .bind(&hash)
            .fetch_optional(self.db.pool())
            .await
            .map_err(|e| Ao3Error::Db(format!("load ao3_search_cache: {e}")))?;

            if let Some((json, fetched_at)) = row
                && now_secs().saturating_sub(fetched_at) < PAGE_CACHE_TTL_SECS
                && let Ok(parsed) = serde_json::from_str::<LiveSearchResults>(&json)
            {
                return Ok(parsed);
            }
        }

        let _cfg = self.ensure_enabled()?;
        let resp = self.fetch_get(account_id, path).await?;
        if resp.status != 200 {
            return Err(status_to_error(&resp, "live search"));
        }
        let parsed = parse_search_results(&resp.body)?;
        if let Ok(json) = serde_json::to_string(&parsed) {
            let _ = sqlx::query(
                "INSERT OR REPLACE INTO ao3_search_cache (query_hash, payload_json, fetched_at) \
                 VALUES (?, ?, ?)",
            )
            .bind(&hash)
            .bind(&json)
            .bind(now_secs())
            .execute(self.db.pool())
            .await;
        }
        Ok(parsed)
    }
}
