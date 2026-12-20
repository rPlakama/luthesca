//! Live AO3 search, tag/media browsing, autocomplete, and account lists.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::consts::PAGE_CACHE_TTL_SECS;
use crate::crypto::sha256_hex;
use crate::error::{Ao3Error, Result};
use crate::parser::lists::{
    LiveBookmarksPage, LiveMedium, LiveMediumFandoms, LiveReadingsPage, LiveSubscriptionsPage,
    LiveTagSearchResults, parse_bookmarks, parse_media_index, parse_medium_fandoms, parse_readings,
    parse_subscriptions, parse_tag_search,
};
use crate::parser::my_works::{MyWorksPage, parse_my_drafts, parse_my_works};
use crate::parser::parse::{SpaceMode, percent_decode, percent_encode};
use crate::parser::search::{
    LiveSearchQuery, LiveSearchResults, LiveTagFacets, ao3_tag_param, parse_search_results,
};
use crate::solver::extract_json_body;
use crate::time::now_secs;

use super::{Ao3Service, RequestLane, status_to_error};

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

/// Result of browsing `/tags/<tag>/works`, including any canonical redirect tag.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagWorksResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canonical_tag: Option<String>,
    pub results: LiveSearchResults,
}

/// Reverses AO3's `Tag#to_param` encoding (percent-decoding and unescaping
/// `*s*`, `*a*`, `*d*`, `*q*`, `*h*` back to `/`, `&`, `.`, `?`, `#`).
pub fn unescape_ao3_tag_param(param: &str) -> String {
    let decoded = percent_decode(param).unwrap_or_else(|| param.to_string());
    decoded
        .replace("*s*", "/")
        .replace("*a*", "&")
        .replace("*d*", ".")
        .replace("*q*", "?")
        .replace("*h*", "#")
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
    ) -> Result<TagWorksResult> {
        let path = query.tag_works_path(tag, words_from, words_to, page);
        let cache_key = format!("tag_works:{path}");
        let hash = sha256_hex(cache_key.as_bytes());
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
                && let Ok(mut parsed) = serde_json::from_str::<TagWorksResult>(&json)
            {
                ensure_facets(&mut parsed.results);
                return Ok(parsed);
            }
        }

        let _cfg = self.ensure_enabled()?;
        let resp = self
            .fetch_get_lane(RequestLane::Search, account_id, &path)
            .await?;
        let outcome = if resp.status == 200 {
            let mut results = parse_search_results(&resp.body)?;
            ensure_facets(&mut results);
            TagWorksResult {
                canonical_tag: None,
                results,
            }
        } else if matches!(resp.status, 301 | 302 | 303 | 307 | 308)
            && let Some(loc) = resp.location.as_deref()
            && let Some(next_path) = extract_tag_redirect_path(loc)
        {
            let canonical_tag = extract_canonical_tag_from_path(&next_path);
            let resp2 = self
                .fetch_get_lane(RequestLane::Search, account_id, &next_path)
                .await?;
            if resp2.status == 404 {
                let mut results = self
                    .tag_works_search_fallback(
                        account_id,
                        tag,
                        query,
                        words_from,
                        words_to,
                        page,
                        force_refresh,
                    )
                    .await?;
                ensure_facets(&mut results);
                TagWorksResult {
                    canonical_tag,
                    results,
                }
            } else if resp2.status != 200 {
                return Err(status_to_error(&resp2, "tag works redirect"));
            } else {
                let mut results = parse_search_results(&resp2.body)?;
                ensure_facets(&mut results);
                TagWorksResult {
                    canonical_tag,
                    results,
                }
            }
        } else if resp.status == 404 {
            let mut results = self
                .tag_works_search_fallback(
                    account_id,
                    tag,
                    query,
                    words_from,
                    words_to,
                    page,
                    force_refresh,
                )
                .await?;
            ensure_facets(&mut results);
            TagWorksResult {
                canonical_tag: None,
                results,
            }
        } else {
            return Err(status_to_error(&resp, "tag works"));
        };

        if let Ok(json) = serde_json::to_string(&outcome) {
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
        Ok(outcome)
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "fallback shares tag_works filter parameters"
    )]
    async fn tag_works_search_fallback(
        &self,
        account_id: Option<i64>,
        tag: &str,
        query: &LiveSearchQuery,
        words_from: Option<&str>,
        words_to: Option<&str>,
        page: i64,
        force_refresh: bool,
    ) -> Result<LiveSearchResults> {
        let mut fallback = query.clone();
        if !fallback
            .include_tags
            .iter()
            .any(|item| item.eq_ignore_ascii_case(tag))
        {
            fallback.include_tags.push(tag.to_string());
        }
        if fallback.word_count.is_none() {
            fallback.word_count = match (
                words_from.and_then(|s| s.trim().parse::<u64>().ok()),
                words_to.and_then(|s| s.trim().parse::<u64>().ok()),
            ) {
                (Some(from), Some(to)) => Some(format!("{from}-{to}")),
                (Some(from), None) => Some(format!(">{from}")),
                (None, Some(to)) => Some(format!("<{to}")),
                (None, None) => None,
            };
        }
        self.live_search(account_id, &fallback, page, force_refresh)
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
        let resp = self
            .fetch_get_lane(RequestLane::Search, account_id, &path)
            .await?;
        if resp.status != 200 {
            return Err(status_to_error(&resp, "tag search"));
        }
        Ok(parse_tag_search(&resp.body))
    }

    pub async fn media_index(&self, account_id: Option<i64>) -> Result<Vec<LiveMedium>> {
        let _cfg = self.ensure_enabled()?;
        let resp = self
            .fetch_get_lane(RequestLane::Search, account_id, "/media")
            .await?;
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
        let resp = self
            .fetch_get_lane(RequestLane::Search, account_id, &path)
            .await?;
        if resp.status != 200 {
            return Err(status_to_error(&resp, "medium fandoms"));
        }
        Ok(parse_medium_fandoms(&resp.body))
    }

    /// Queries AO3's `/autocomplete/<kind>.json?term=<term>` endpoint, caching
    /// successful responses for 30 minutes and falling back to locally cached
    /// tags in `ao3_works` (respecting restricted-work isolation) when offline
    /// or when upstream fails.
    pub async fn autocomplete(
        &self,
        account_id: Option<i64>,
        kind: &str,
        term: &str,
    ) -> Result<Vec<AutocompleteHit>> {
        let allowed = matches!(
            kind,
            "tag" | "fandom" | "character" | "relationship" | "freeform" | "pseud"
        );
        if !allowed {
            return Err(Ao3Error::Validation(format!(
                "unsupported autocomplete kind: {kind}"
            )));
        }
        let trimmed = term.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }

        let cache_key = format!("ac:{kind}:{}", trimmed.to_lowercase());
        let hash = sha256_hex(cache_key.as_bytes());
        let cached: Option<(String, i64)> = sqlx::query_as(
            "SELECT payload_json, fetched_at FROM ao3_search_cache WHERE query_hash = ?",
        )
        .bind(&hash)
        .fetch_optional(self.db.pool())
        .await
        .map_err(|e| Ao3Error::Db(format!("load autocomplete cache: {e}")))?;

        if let Some((json, fetched_at)) = cached
            && now_secs().saturating_sub(fetched_at) < PAGE_CACHE_TTL_SECS
            && let Ok(mut hits) = serde_json::from_str::<Vec<AutocompleteHit>>(&json)
        {
            hits.truncate(25);
            return Ok(hits);
        }

        if self.ensure_enabled().is_ok() {
            let path = format!(
                "/autocomplete/{kind}.json?term={}",
                percent_encode(trimmed, SpaceMode::Percent20)
            );
            if let Ok(resp) = self
                .fetch_get_lane(RequestLane::Search, account_id, &path)
                .await
                && resp.status == 200
            {
                let json_body = extract_json_body(&resp.body);
                if let Ok(mut hits) = serde_json::from_str::<Vec<AutocompleteHit>>(&json_body) {
                    hits.truncate(25);
                    if let Ok(encoded) = serde_json::to_string(&hits) {
                        let _ = sqlx::query(
                            "INSERT OR REPLACE INTO ao3_search_cache (query_hash, payload_json, fetched_at) \
                             VALUES (?, ?, ?)",
                        )
                        .bind(&hash)
                        .bind(&encoded)
                        .bind(now_secs())
                        .execute(self.db.pool())
                        .await;
                    }
                    return Ok(hits);
                }
            }
        }

        self.local_autocomplete(account_id, kind, trimmed).await
    }

    async fn local_autocomplete(
        &self,
        account_id: Option<i64>,
        kind: &str,
        term: &str,
    ) -> Result<Vec<AutocompleteHit>> {
        let needle = term.to_lowercase();
        let visible = self.load_visible_cached_meta(account_id).await?;
        let mut counts: BTreeMap<String, (String, usize)> = BTreeMap::new();

        for item in &visible {
            let s = &item.summary;
            let candidates: Vec<&str> = match kind {
                "fandom" => s.fandoms.iter().map(String::as_str).collect(),
                "character" => s.characters.iter().map(String::as_str).collect(),
                "relationship" => s.relationships.iter().map(String::as_str).collect(),
                "freeform" => s.additional_tags.iter().map(String::as_str).collect(),
                "pseud" => s.authors.iter().map(String::as_str).collect(),
                _ => s
                    .fandoms
                    .iter()
                    .chain(s.relationships.iter())
                    .chain(s.characters.iter())
                    .chain(s.additional_tags.iter())
                    .map(String::as_str)
                    .collect(),
            };
            for raw in candidates {
                let candidate = raw.trim();
                if candidate.is_empty() {
                    continue;
                }
                let lower = candidate.to_lowercase();
                if !lower.contains(&needle) {
                    continue;
                }
                let entry = counts
                    .entry(lower)
                    .or_insert_with(|| (candidate.to_string(), 0));
                entry.1 += 1;
            }
        }

        let mut ranked: Vec<(bool, usize, String)> = counts
            .into_iter()
            .map(|(lower, (display, freq))| (lower.starts_with(&needle), freq, display))
            .collect();
        ranked.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| b.1.cmp(&a.1))
                .then_with(|| a.2.cmp(&b.2))
        });
        ranked.truncate(25);
        Ok(ranked
            .into_iter()
            .map(|(_, _, name)| AutocompleteHit {
                id: name.clone(),
                name,
            })
            .collect())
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
        let resp = self
            .fetch_get_lane(RequestLane::Search, account_id, path)
            .await?;
        if resp.status != 200 {
            return Err(status_to_error(&resp, "live search"));
        }
        let mut parsed = parse_search_results(&resp.body)?;
        ensure_facets(&mut parsed);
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

fn ensure_facets(results: &mut LiveSearchResults) {
    if results.facets.is_empty() && !results.works.is_empty() {
        results.facets = LiveTagFacets::from_works(&results.works);
    }
}

fn extract_tag_redirect_path(location: &str) -> Option<String> {
    let trimmed = location.trim();
    if trimmed.starts_with("/tags/") {
        return Some(trimmed.to_string());
    }
    let after_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))?;
    let (_, rest) = after_scheme.split_once('/')?;
    let path = format!("/{rest}");
    path.starts_with("/tags/").then_some(path)
}

fn extract_canonical_tag_from_path(path: &str) -> Option<String> {
    let rest = path.strip_prefix("/tags/")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let segment = &rest[..end];
    if segment.is_empty() {
        return None;
    }
    let decoded = unescape_ao3_tag_param(segment);
    let trimmed = decoded.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ao3_tag_param_round_trips_special_characters() {
        let samples = [
            "A/B & C.D?E#F",
            "Harry Potter - J. K. Rowling",
            "Alternate Universe - Coffee Shops & Cafés",
            "Slow Burn",
            "Dr. Who / River Song? #1",
        ];
        for sample in samples {
            let encoded = ao3_tag_param(sample);
            assert_eq!(unescape_ao3_tag_param(&encoded), sample);
        }
    }

    #[test]
    fn extracts_redirect_path_and_canonical_tag() {
        let rel = extract_tag_redirect_path("/tags/A*s*B%20*a*%20C/works?page=2").unwrap();
        assert_eq!(rel, "/tags/A*s*B%20*a*%20C/works?page=2");
        assert_eq!(
            extract_canonical_tag_from_path(&rel).as_deref(),
            Some("A/B & C")
        );

        let abs = extract_tag_redirect_path(
            "https://archiveofourown.org/tags/Alternate%20Universe%20-%20Canon%20Divergence/works",
        )
        .unwrap();
        assert_eq!(
            extract_canonical_tag_from_path(&abs).as_deref(),
            Some("Alternate Universe - Canon Divergence")
        );

        assert!(extract_tag_redirect_path("https://archiveofourown.org/users/login").is_none());
    }

    #[tokio::test]
    async fn autocomplete_falls_back_to_local_tags_respecting_restricted_isolation() {
        use std::sync::Arc;

        use crate::config::Ao3Config;
        use crate::crypto::PlaintextTestCipher;
        use crate::db::Ao3Db;
        use crate::parser::work::WorkPage;

        let db = Ao3Db::open_in_memory().await.unwrap();
        let cfg = Ao3Config {
            // Disabled forces offline local fallback without touching network.
            enabled: false,
            ..Ao3Config::default()
        };
        let svc = Ao3Service::from_db(db, cfg, Arc::new(PlaintextTestCipher)).unwrap();

        let public_tags: Vec<String> = (1..=30).map(|i| format!("Slow Tag {i:02}")).collect();
        let public_work = WorkPage {
            ao3_id: "1".into(),
            title: "Public Work".into(),
            authors: vec!["Alice".into()],
            summary: None,
            fandoms: vec!["Steampunk".into()],
            relationships: vec![],
            characters: vec![],
            additional_tags: public_tags,
            warnings: vec![],
            categories: vec![],
            rating: None,
            language: None,
            published_at: None,
            complete: None,
            word_count: None,
            kudos: None,
            comment_count: None,
            hits: None,
            bookmarks: None,
            chapter_count: 1,
            chapters: vec![],
            comment_form_present: false,
            restricted: false,
        };
        let restricted_work = WorkPage {
            ao3_id: "2".into(),
            title: "Restricted Work".into(),
            authors: vec!["SecretAuthor".into()],
            summary: None,
            fandoms: vec!["Secret Fandom".into()],
            relationships: vec![],
            characters: vec![],
            additional_tags: vec!["Secret Vault Tag".into()],
            warnings: vec![],
            categories: vec![],
            rating: None,
            language: None,
            published_at: None,
            complete: None,
            word_count: None,
            kudos: None,
            comment_count: None,
            hits: None,
            bookmarks: None,
            chapter_count: 1,
            chapters: vec![],
            comment_form_present: false,
            restricted: true,
        };
        svc.save_work_to_db(&public_work).await.unwrap();
        svc.save_work_to_db(&restricted_work).await.unwrap();
        sqlx::query(
            "INSERT INTO ao3_restricted_access (account_id, work_id, verified_at) VALUES (1, '2', 100)",
        )
        .execute(svc.db().pool())
        .await
        .unwrap();

        // Truncates to 25 hits.
        let hits = svc.autocomplete(None, "freeform", "slow").await.unwrap();
        assert_eq!(hits.len(), 25);

        // Restricted tag is invisible to anonymous & account 2.
        let anon_secret = svc.autocomplete(None, "freeform", "secret").await.unwrap();
        assert!(anon_secret.is_empty());
        let acct2_secret = svc
            .autocomplete(Some(2), "freeform", "secret")
            .await
            .unwrap();
        assert!(acct2_secret.is_empty());

        // Account 1 with verified access sees the restricted tag.
        let acct1_secret = svc
            .autocomplete(Some(1), "freeform", "secret")
            .await
            .unwrap();
        assert_eq!(acct1_secret.len(), 1);
        assert_eq!(acct1_secret[0].name, "Secret Vault Tag");
    }
}
