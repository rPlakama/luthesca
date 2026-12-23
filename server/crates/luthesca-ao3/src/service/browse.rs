//! Live AO3 search, tag/media browsing, and known-tag-first autocomplete.

use serde::{Deserialize, Serialize};

use crate::consts::{DIRECTORY_CACHE_TTL_SECS, PAGE_CACHE_TTL_SECS};
use crate::crypto::sha256_hex;
use crate::error::{Ao3Error, Result};
use crate::parser::lists::{
    LiveFandom, LiveMedium, LiveMediumFandoms, LiveTagHit, LiveTagSearchResults, parse_media_index,
    parse_medium_fandoms, parse_tag_search,
};
use crate::parser::parse::{SpaceMode, percent_decode, percent_encode};
use crate::parser::search::{
    LiveSearchQuery, LiveSearchResults, LiveTagFacets, ao3_tag_param, parse_search_results,
};
use crate::solver::extract_json_body;
use crate::time::now_secs;

use super::known_tags::{AutocompleteResult, KnownTagsQuery, TagLookupSource, display_tag_kind};
use super::{Ao3Service, RequestLane, status_to_error};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutocompleteHit {
    pub id: String,
    pub name: String,
}

/// Result of browsing `/tags/<tag>/works`, including any canonical redirect tag.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagWorksResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canonical_tag: Option<String>,
    pub results: LiveSearchResults,
}

/// Result of a tag search including whether hits came from Known Tags or AO3.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagSearchOutcome {
    pub results: LiveTagSearchResults,
    pub source: TagLookupSource,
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
        if !force_refresh
            && let Some(mut parsed) = self
                .load_search_cache::<TagWorksResult>(&hash, PAGE_CACHE_TTL_SECS)
                .await?
        {
            ensure_facets(&mut parsed.results);
            return Ok(parsed);
        }

        // If this tag is already known to be a synonym of a canonical AO3 tag,
        // jump straight to `/tags/<canonical>/works` in one request instead of two.
        let known_canon = if !force_refresh {
            self.lookup_known_canonical_tag(tag).await
        } else {
            None
        };
        if let Some(ref canon) = known_canon {
            let canon_path = query.tag_works_path(canon, words_from, words_to, page);
            let canon_hash = sha256_hex(format!("tag_works:{canon_path}").as_bytes());
            if let Some(mut parsed) = self
                .load_search_cache::<TagWorksResult>(&canon_hash, PAGE_CACHE_TTL_SECS)
                .await?
            {
                ensure_facets(&mut parsed.results);
                parsed.canonical_tag = Some(canon.clone());
                return Ok(parsed);
            }
            let _cfg = self.ensure_enabled()?;
            let resp = self
                .fetch_get_lane(RequestLane::Search, account_id, &canon_path)
                .await?;
            if resp.status == 200 {
                let mut results = parse_search_results(&resp.body)?;
                ensure_facets(&mut results);
                let canon_outcome = TagWorksResult {
                    canonical_tag: None,
                    results: results.clone(),
                };
                let outcome = TagWorksResult {
                    canonical_tag: Some(canon.clone()),
                    results,
                };
                let facets_for_harvest = (account_id.is_none()
                    && !outcome.results.works.iter().any(|w| w.restricted))
                .then_some(&outcome.results.facets);
                self.harvest_tag_resolution(tag, Some(canon)).await;
                self.harvest_live_works_tags(
                    &outcome.results.works,
                    facets_for_harvest,
                    "tag_works",
                )
                .await;
                self.store_search_cache(&hash, &outcome).await;
                self.store_search_cache(&canon_hash, &canon_outcome).await;
                return Ok(outcome);
            } else if matches!(resp.status, 429 | 403 | 503) {
                return Err(status_to_error(&resp, "tag works canonical"));
            }
        }

        let _cfg = self.ensure_enabled()?;
        let resp = self
            .fetch_get_lane(RequestLane::Search, account_id, &path)
            .await?;
        let mut validated_tag = false;
        let outcome = if resp.status == 200 {
            validated_tag = true;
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
                self.tag_works_fallback_result(
                    account_id,
                    tag,
                    canonical_tag,
                    query,
                    words_from,
                    words_to,
                    page,
                    force_refresh,
                )
                .await?
            } else if resp2.status != 200 {
                return Err(status_to_error(&resp2, "tag works redirect"));
            } else {
                validated_tag = true;
                let mut results = parse_search_results(&resp2.body)?;
                ensure_facets(&mut results);
                TagWorksResult {
                    canonical_tag,
                    results,
                }
            }
        } else if resp.status == 404 {
            self.tag_works_fallback_result(
                account_id,
                tag,
                None,
                query,
                words_from,
                words_to,
                page,
                force_refresh,
            )
            .await?
        } else {
            return Err(status_to_error(&resp, "tag works"));
        };

        if validated_tag {
            self.harvest_tag_resolution(tag, outcome.canonical_tag.as_deref())
                .await;
        }
        // Only harvest facets when anonymous and no restricted works are present
        // so restricted work tags never leak into the shared Known Tags DB.
        let facets_for_harvest = (account_id.is_none()
            && !outcome.results.works.iter().any(|w| w.restricted))
        .then_some(&outcome.results.facets);
        self.harvest_live_works_tags(&outcome.results.works, facets_for_harvest, "tag_works")
            .await;
        self.store_search_cache(&hash, &outcome).await;
        Ok(outcome)
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "fallback shares tag_works filter parameters"
    )]
    async fn tag_works_fallback_result(
        &self,
        account_id: Option<i64>,
        tag: &str,
        canonical_tag: Option<String>,
        query: &LiveSearchQuery,
        words_from: Option<&str>,
        words_to: Option<&str>,
        page: i64,
        force_refresh: bool,
    ) -> Result<TagWorksResult> {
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
        let mut results = self
            .live_search(account_id, &fallback, page, force_refresh)
            .await?;
        ensure_facets(&mut results);
        Ok(TagWorksResult {
            canonical_tag,
            results,
        })
    }

    pub async fn tag_search(
        &self,
        account_id: Option<i64>,
        name: &str,
        tag_type: Option<&str>,
        page: i64,
    ) -> Result<LiveTagSearchResults> {
        self.tag_search_with_options(account_id, name, tag_type, page, false)
            .await
            .map(|o| o.results)
    }

    /// Searches tags using locally stored Known Tags first when `!force_refresh`,
    /// falling back to AO3 `/tags/search` (cached and harvested into
    /// `ao3_known_tags`) when no local tags match or `force_refresh` is set.
    pub async fn tag_search_with_options(
        &self,
        account_id: Option<i64>,
        name: &str,
        tag_type: Option<&str>,
        page: i64,
        force_refresh: bool,
    ) -> Result<TagSearchOutcome> {
        let trimmed = name.trim();
        let page = page.max(1);

        if !force_refresh && page == 1 && !trimmed.is_empty() {
            let known = self
                .list_known_tags(&KnownTagsQuery {
                    q: Some(trimmed.to_string()),
                    kind: tag_type.map(str::to_string),
                    canonical_only: false,
                    limit: 50,
                    offset: 0,
                })
                .await?;
            if !known.tags.is_empty() {
                let hits: Vec<LiveTagHit> = known
                    .tags
                    .into_iter()
                    .map(|t| LiveTagHit {
                        kind: display_tag_kind(&t.kind).to_string(),
                        name: t.name,
                        canonical: t.canonical,
                        count: t.work_count.unwrap_or(0),
                    })
                    .collect();
                let total = known.total;
                return Ok(TagSearchOutcome {
                    results: LiveTagSearchResults {
                        total,
                        total_pages: 1,
                        hits,
                    },
                    source: TagLookupSource::Known,
                });
            }
        }

        let mut path = format!(
            "/tags/search?tag_search%5Bname%5D={}",
            percent_encode(trimmed, SpaceMode::Percent20)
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

        let hash = sha256_hex(format!("tag_search:{path}").as_bytes());
        if !force_refresh
            && let Some(cached) = self
                .load_search_cache::<LiveTagSearchResults>(&hash, PAGE_CACHE_TTL_SECS)
                .await?
        {
            return Ok(TagSearchOutcome {
                results: cached,
                source: TagLookupSource::Ao3,
            });
        }

        let _cfg = self.ensure_enabled()?;
        let resp = self
            .fetch_get_lane(RequestLane::Search, account_id, &path)
            .await?;
        if resp.status != 200 {
            return Err(status_to_error(&resp, "tag search"));
        }
        let parsed = parse_tag_search(&resp.body);
        self.harvest_tag_search_hits(&parsed.hits).await;
        self.store_search_cache(&hash, &parsed).await;
        Ok(TagSearchOutcome {
            results: parsed,
            source: TagLookupSource::Ao3,
        })
    }

    pub async fn media_index(&self, account_id: Option<i64>) -> Result<Vec<LiveMedium>> {
        self.media_index_with_refresh(account_id, false).await
    }

    pub async fn media_index_with_refresh(
        &self,
        account_id: Option<i64>,
        force_refresh: bool,
    ) -> Result<Vec<LiveMedium>> {
        let hash = sha256_hex(b"directory:/media");
        if !force_refresh
            && let Some(cached) = self
                .load_search_cache::<Vec<LiveMedium>>(&hash, DIRECTORY_CACHE_TTL_SECS)
                .await?
        {
            return Ok(cached);
        }

        let _cfg = self.ensure_enabled()?;
        let resp = self
            .fetch_get_lane(RequestLane::Search, account_id, "/media")
            .await?;
        if resp.status != 200 {
            return Err(status_to_error(&resp, "media index"));
        }
        let media = parse_media_index(&resp.body);
        let all_fandoms: Vec<LiveFandom> = media
            .iter()
            .flat_map(|m| m.fandoms.iter().cloned())
            .collect();
        self.harvest_fandoms(&all_fandoms).await;
        self.store_search_cache(&hash, &media).await;
        Ok(media)
    }

    pub async fn medium_fandoms(
        &self,
        account_id: Option<i64>,
        slug: &str,
    ) -> Result<LiveMediumFandoms> {
        self.medium_fandoms_with_refresh(account_id, slug, false)
            .await
    }

    pub async fn medium_fandoms_with_refresh(
        &self,
        account_id: Option<i64>,
        slug: &str,
        force_refresh: bool,
    ) -> Result<LiveMediumFandoms> {
        let path = format!("/media/{}/fandoms", ao3_tag_param(slug));
        let hash = sha256_hex(format!("directory:{path}").as_bytes());
        if !force_refresh
            && let Some(cached) = self
                .load_search_cache::<LiveMediumFandoms>(&hash, DIRECTORY_CACHE_TTL_SECS)
                .await?
        {
            return Ok(cached);
        }

        let _cfg = self.ensure_enabled()?;
        let resp = self
            .fetch_get_lane(RequestLane::Search, account_id, &path)
            .await?;
        if resp.status != 200 {
            return Err(status_to_error(&resp, "medium fandoms"));
        }
        let parsed = parse_medium_fandoms(&resp.body);
        let all_fandoms: Vec<LiveFandom> = parsed
            .groups
            .iter()
            .flat_map(|(_, fandoms)| fandoms.iter().cloned())
            .collect();
        self.harvest_fandoms(&all_fandoms).await;
        self.store_search_cache(&hash, &parsed).await;
        Ok(parsed)
    }

    /// Resolves tag autocomplete using locally stored Known Tags first to avoid
    /// unnecessary AO3 requests, falling back to AO3's
    /// `/autocomplete/<kind>.json?term=<term>` only when no known tags match.
    pub async fn autocomplete(
        &self,
        account_id: Option<i64>,
        kind: &str,
        term: &str,
    ) -> Result<Vec<AutocompleteHit>> {
        self.autocomplete_with_options(account_id, kind, term, false)
            .await
            .map(|r| r.items)
    }

    /// Autocomplete with explicit live-fetch control and provenance reporting.
    ///
    /// - When `force_live` is `false`, serves immediately from `ao3_known_tags`
    ///   (plus account-visible restricted works) with zero AO3 requests whenever
    ///   at least one known tag matches.
    /// - When no known tags match (or `force_live` is `true`), queries AO3
    ///   `/autocomplete/<kind>.json` (with 30-min cache for repeated misses),
    ///   persists all returned valid tags into `ao3_known_tags`, and returns them.
    pub async fn autocomplete_with_options(
        &self,
        account_id: Option<i64>,
        kind: &str,
        term: &str,
        force_live: bool,
    ) -> Result<AutocompleteResult> {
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
            return Ok(AutocompleteResult {
                items: Vec::new(),
                source: TagLookupSource::Known,
            });
        }

        if !force_live {
            let local_hits = self.known_autocomplete(account_id, kind, trimmed).await?;
            if !local_hits.is_empty() {
                return Ok(AutocompleteResult {
                    items: local_hits,
                    source: TagLookupSource::Known,
                });
            }
        }

        let cache_key = format!("ac:{kind}:{}", trimmed.to_lowercase());
        let hash = sha256_hex(cache_key.as_bytes());
        if !force_live
            && let Some(mut hits) = self
                .load_search_cache::<Vec<AutocompleteHit>>(&hash, PAGE_CACHE_TTL_SECS)
                .await?
        {
            hits.truncate(25);
            return Ok(AutocompleteResult {
                items: hits,
                source: TagLookupSource::Ao3,
            });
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
                    self.harvest_autocomplete_hits(kind, &hits).await;
                    self.store_search_cache(&hash, &hits).await;
                    return Ok(AutocompleteResult {
                        items: hits,
                        source: TagLookupSource::Ao3,
                    });
                }
            }
        }

        let fallback = self.known_autocomplete(account_id, kind, trimmed).await?;
        Ok(AutocompleteResult {
            items: fallback,
            source: TagLookupSource::Known,
        })
    }

    async fn cached_search_fetch(
        &self,
        account_id: Option<i64>,
        path: &str,
        force_refresh: bool,
    ) -> Result<LiveSearchResults> {
        let hash = sha256_hex(path.as_bytes());
        if !force_refresh
            && let Some(parsed) = self
                .load_search_cache::<LiveSearchResults>(&hash, PAGE_CACHE_TTL_SECS)
                .await?
        {
            return Ok(parsed);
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
        let facets_for_harvest = (account_id.is_none()
            && !parsed.works.iter().any(|w| w.restricted))
        .then_some(&parsed.facets);
        self.harvest_live_works_tags(&parsed.works, facets_for_harvest, "search")
            .await;
        self.store_search_cache(&hash, &parsed).await;
        Ok(parsed)
    }

    async fn load_search_cache<T: serde::de::DeserializeOwned>(
        &self,
        hash: &str,
        ttl_secs: i64,
    ) -> Result<Option<T>> {
        let row: Option<(String, i64)> = sqlx::query_as(
            "SELECT payload_json, fetched_at FROM ao3_search_cache WHERE query_hash = ?",
        )
        .bind(hash)
        .fetch_optional(self.db.pool())
        .await
        .map_err(|e| Ao3Error::Db(format!("load ao3_search_cache: {e}")))?;

        if let Some((json, fetched_at)) = row
            && now_secs().saturating_sub(fetched_at) < ttl_secs
            && let Ok(parsed) = serde_json::from_str::<T>(&json)
        {
            return Ok(Some(parsed));
        }
        Ok(None)
    }

    async fn store_search_cache<T: Serialize>(&self, hash: &str, value: &T) {
        if let Ok(json) = serde_json::to_string(value) {
            let _ = sqlx::query(
                "INSERT OR REPLACE INTO ao3_search_cache (query_hash, payload_json, fetched_at) \
                 VALUES (?, ?, ?)",
            )
            .bind(hash)
            .bind(&json)
            .bind(now_secs())
            .execute(self.db.pool())
            .await;
        }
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
#[path = "browse_tests.rs"]
mod tests;
