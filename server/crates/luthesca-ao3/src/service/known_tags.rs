//! Persistent store and lookup for valid AO3 tags ("Known Tags").
//!
//! Automatically harvests valid tags observed in public AO3 responses
//! (autocomplete, tag search, media/fandom directories, live search works and
//! facets, canonical tag redirects, and public cached works) so future tag
//! searches and autocomplete queries can be served locally from the standalone,
//! shareable `ao3_known_tags.db` without repeatedly fetching from AO3.
//!
//! Restricted works (`restricted = true`) are NEVER harvested into the shared
//! `ao3_known_tags` table; account-scoped restricted work tags are merged at
//! query time only for accounts with verified `ao3_restricted_access`.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::consts::TAG_MAX_CHARS;
use crate::db::sanitize_fts_query;
use crate::error::{Ao3Error, Result};

use super::Ao3Service;
use super::browse::AutocompleteHit;

/// Indicates whether a tag lookup or autocomplete response was served from
/// locally stored Known Tags or fetched live from AO3.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TagLookupSource {
    Known,
    Ao3,
}

/// Result of an AO3 autocomplete lookup including its provenance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutocompleteResult {
    pub items: Vec<AutocompleteHit>,
    pub source: TagLookupSource,
}

/// One persisted valid AO3 tag stored in `ao3_known_tags`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownTag {
    pub kind: String,
    pub name: String,
    pub canonical: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canonical_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_count: Option<u64>,
    pub use_count: u64,
    pub source: String,
    pub last_seen_at: i64,
}

/// Query parameters for browsing/searching stored Known Tags.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownTagsQuery {
    pub q: Option<String>,
    pub kind: Option<String>,
    #[serde(default)]
    pub canonical_only: bool,
    #[serde(default)]
    pub limit: i64,
    #[serde(default)]
    pub offset: i64,
}

/// Paginated response for `GET /api/v1/ao3/known-tags`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownTagsPage {
    pub tags: Vec<KnownTag>,
    pub total: usize,
    pub counts: BTreeMap<String, usize>,
}

/// Summary returned after merging an imported `ao3_known_tags.db` file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownTagsImportReport {
    pub imported: usize,
    pub total: usize,
}

/// Internal record batch item for upserting into `ao3_known_tags`.
pub(crate) struct KnownTagInput<'a> {
    pub kind: &'a str,
    pub name: &'a str,
    pub canonical: bool,
    pub canonical_name: Option<&'a str>,
    pub work_count: Option<u64>,
    pub source: &'a str,
}

#[derive(sqlx::FromRow)]
struct KnownTagRow {
    kind: String,
    name: String,
    canonical: i64,
    canonical_name: Option<String>,
    work_count: Option<i64>,
    use_count: i64,
    source: String,
    last_seen_at: i64,
}

impl From<KnownTagRow> for KnownTag {
    fn from(row: KnownTagRow) -> Self {
        Self {
            kind: row.kind,
            name: row.name,
            canonical: row.canonical != 0,
            canonical_name: row.canonical_name.filter(|s| !s.trim().is_empty()),
            work_count: row.work_count.and_then(|v| u64::try_from(v).ok()),
            use_count: u64::try_from(row.use_count.max(0)).unwrap_or(0),
            source: row.source,
            last_seen_at: row.last_seen_at,
        }
    }
}

/// Normalizes an AO3 tag type or autocomplete kind into one of our canonical
/// storage kinds: `"fandom"`, `"character"`, `"relationship"`, `"freeform"`,
/// `"pseud"`, or `"tag"`.
pub(crate) fn normalize_tag_kind(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "fandom" | "fandoms" => "fandom",
        "character" | "characters" => "character",
        "relationship" | "relationships" => "relationship",
        "freeform" | "freeforms" | "additional" | "additional tag" | "additional tags" => {
            "freeform"
        }
        "pseud" | "pseuds" | "author" | "creator" => "pseud",
        _ => "tag",
    }
}

/// Formats a storage kind back to AO3's display label for `/api/v1/ao3/tags`.
pub(crate) fn display_tag_kind(kind: &str) -> &'static str {
    match kind {
        "fandom" => "Fandom",
        "character" => "Character",
        "relationship" => "Relationship",
        "freeform" => "Freeform",
        "pseud" => "Pseud",
        _ => "Tag",
    }
}

pub(crate) fn sanitize_tag_name(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().count() > TAG_MAX_CHARS {
        return None;
    }
    Some(trimmed)
}

impl Ao3Service {
    /// Looks up a previously observed canonical tag name for a synonym tag so
    /// `/tags/<tag>/works` can skip the 302 redirect round-trip.
    pub(crate) async fn lookup_known_canonical_tag(&self, tag: &str) -> Option<String> {
        let lower = tag.trim().to_lowercase();
        if lower.is_empty() {
            return None;
        }
        let row: Option<(String,)> = sqlx::query_as(
            "SELECT canonical_name FROM ao3_known_tags \
             WHERE name_lower = ? AND canonical_name IS NOT NULL \
             ORDER BY last_seen_at DESC LIMIT 1",
        )
        .bind(&lower)
        .fetch_optional(self.known_tags_db.pool())
        .await
        .ok()
        .flatten();
        row.map(|(canon,)| canon)
            .filter(|c| !c.trim().is_empty() && !c.eq_ignore_ascii_case(tag.trim()))
    }

    /// Searches stored Known Tags for browsing (`GET /api/v1/ao3/known-tags`)
    /// or local-first tag search (`GET /api/v1/ao3/tags`).
    pub async fn list_known_tags(&self, query: &KnownTagsQuery) -> Result<KnownTagsPage> {
        self.ensure_known_tags_backfilled().await;

        let kind_filter = query
            .kind
            .as_deref()
            .map(str::trim)
            .filter(|k| !k.is_empty() && !k.eq_ignore_ascii_case("all"))
            .map(normalize_tag_kind);

        let term = query.q.as_deref().map(str::trim).unwrap_or("");
        let limit = if query.limit <= 0 {
            60
        } else {
            query.limit.clamp(1, 200)
        };
        let offset = query.offset.max(0);

        let counts = self.known_tag_counts().await?;
        if term.is_empty() && kind_filter.is_some() && kind_filter != Some("tag") {
            let specific = kind_filter;
            let want_canonical = i64::from(query.canonical_only);
            let total_i64: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM ao3_known_tags \
                 WHERE kind = ? AND (? = 0 OR canonical = 1)",
            )
            .bind(specific)
            .bind(want_canonical)
            .fetch_one(self.known_tags_db.pool())
            .await
            .map_err(|e| Ao3Error::Db(format!("count ao3_known_tags kind: {e}")))?;
            let rows: Vec<KnownTagRow> = sqlx::query_as(
                "SELECT kind, name, canonical, canonical_name, work_count, use_count, source, last_seen_at \
                 FROM ao3_known_tags \
                 WHERE kind = ? AND (? = 0 OR canonical = 1) \
                 ORDER BY canonical DESC, work_count DESC, use_count DESC, name_lower ASC \
                 LIMIT ? OFFSET ?",
            )
            .bind(specific)
            .bind(want_canonical)
            .bind(limit)
            .bind(offset)
            .fetch_all(self.known_tags_db.pool())
            .await
            .map_err(|e| Ao3Error::Db(format!("page ao3_known_tags kind: {e}")))?;
            return Ok(KnownTagsPage {
                tags: rows.into_iter().map(KnownTag::from).collect(),
                total: usize::try_from(total_i64.max(0)).unwrap_or(0),
                counts,
            });
        }

        if term.is_empty() {
            let want_canonical = i64::from(query.canonical_only);
            let total_i64: i64 = sqlx::query_scalar(
                "SELECT COUNT(DISTINCT name_lower) FROM ao3_known_tags \
                 WHERE kind != 'pseud' AND (? = 0 OR canonical = 1)",
            )
            .bind(want_canonical)
            .fetch_one(self.known_tags_db.pool())
            .await
            .map_err(|e| Ao3Error::Db(format!("count distinct ao3_known_tags: {e}")))?;
            let fetch_cap = offset
                .saturating_add(limit)
                .saturating_add(64)
                .clamp(64, 2_000);
            let mut matched = self
                .query_known_tags_raw(kind_filter, "", query.canonical_only, fetch_cap)
                .await?;
            dedup_by_name(&mut matched);
            let skip = usize::try_from(offset).unwrap_or(0);
            let take = usize::try_from(limit).unwrap_or(60);
            let tags = matched.into_iter().skip(skip).take(take).collect();
            return Ok(KnownTagsPage {
                tags,
                total: usize::try_from(total_i64.max(0)).unwrap_or(0),
                counts,
            });
        }

        let mut matched = self
            .query_known_tags_raw(kind_filter, term, query.canonical_only, 500)
            .await?;

        // Deduplicate by lowercase name when browsing across all tag kinds
        // (preferring specific kinds over generic "tag" and higher rank).
        if kind_filter.is_none() || kind_filter == Some("tag") {
            dedup_by_name(&mut matched);
        }

        let total = matched.len();
        let skip = usize::try_from(offset).unwrap_or(0);
        let take = usize::try_from(limit).unwrap_or(60);
        let tags = matched.into_iter().skip(skip).take(take).collect();

        Ok(KnownTagsPage {
            tags,
            total,
            counts,
        })
    }

    /// Queries locally stored Known Tags (plus any account-visible restricted
    /// works) for autocomplete.
    pub(crate) async fn known_autocomplete(
        &self,
        account_id: Option<i64>,
        kind: &str,
        term: &str,
    ) -> Result<Vec<AutocompleteHit>> {
        self.ensure_known_tags_backfilled().await;

        let kind_filter = if kind == "tag" {
            None
        } else {
            Some(normalize_tag_kind(kind))
        };
        let mut candidates = self
            .query_known_tags_raw(kind_filter, term, false, 60)
            .await?;

        // Merge tags from restricted works that THIS account has verified access
        // to (restricted works are never stored in the shared `ao3_known_tags`).
        let mut extra = self
            .restricted_work_autocomplete_candidates(account_id, kind, term)
            .await?;

        // If `ao3_known_tags` had no matches, also check public `ao3_works` in
        // case rows were inserted directly outside `save_work_to_db` (e.g. tests).
        if candidates.is_empty() {
            let public_extra = self.public_work_autocomplete_fallback(kind, term).await?;
            extra.extend(public_extra);
        }

        let mut seen: HashSet<String> = candidates.iter().map(|t| t.name.to_lowercase()).collect();
        for (name, freq) in extra {
            if seen.insert(name.to_lowercase()) {
                candidates.push(KnownTag {
                    kind: kind.to_string(),
                    name,
                    canonical: false,
                    canonical_name: None,
                    work_count: None,
                    use_count: freq as u64,
                    source: "work".to_string(),
                    last_seen_at: 0,
                });
            }
        }

        let needle = term.trim().to_lowercase();
        rank_known_tags(&mut candidates, &needle);
        dedup_by_name(&mut candidates);
        candidates.truncate(25);

        Ok(candidates
            .into_iter()
            .map(|tag| AutocompleteHit {
                id: tag.name.clone(),
                name: tag.name,
            })
            .collect())
    }

    async fn known_tag_counts(&self) -> Result<BTreeMap<String, usize>> {
        let rows: Vec<(String, i64)> =
            sqlx::query_as("SELECT kind, COUNT(*) FROM ao3_known_tags GROUP BY kind")
                .fetch_all(self.known_tags_db.pool())
                .await
                .map_err(|e| Ao3Error::Db(format!("count ao3_known_tags: {e}")))?;
        let mut out = BTreeMap::new();
        for (kind, count) in rows {
            out.insert(kind, usize::try_from(count.max(0)).unwrap_or(0));
        }
        Ok(out)
    }

    async fn query_known_tags_raw(
        &self,
        kind_filter: Option<&'static str>,
        term: &str,
        canonical_only: bool,
        cap: i64,
    ) -> Result<Vec<KnownTag>> {
        let cap = cap.clamp(1, 2_000);
        let needle = term.trim().to_lowercase();
        let want_canonical = i64::from(canonical_only);
        let specific_kind = kind_filter.filter(|k| *k != "tag");

        if needle.is_empty() {
            let rows: Vec<KnownTagRow> = sqlx::query_as(
                "SELECT kind, name, canonical, canonical_name, work_count, use_count, source, last_seen_at \
                 FROM ao3_known_tags \
                 WHERE ((? IS NULL AND kind != 'pseud') OR kind = ?) \
                   AND (? = 0 OR canonical = 1) \
                 ORDER BY canonical DESC, work_count DESC, use_count DESC, name_lower ASC \
                 LIMIT ?",
            )
            .bind(specific_kind)
            .bind(specific_kind)
            .bind(want_canonical)
            .bind(cap)
            .fetch_all(self.known_tags_db.pool())
            .await
            .map_err(|e| Ao3Error::Db(format!("list ao3_known_tags: {e}")))?;
            return Ok(rows.into_iter().map(KnownTag::from).collect());
        }

        let mut tags: Vec<KnownTag> = Vec::new();
        let mut seen_keys: HashSet<(String, String)> = HashSet::new();

        // 1. Fast FTS5 token-prefix match (`"word"*`) anchored to stable `t.id`.
        let fts_q = sanitize_fts_query(term);
        if !fts_q.is_empty() {
            let fts_rows: Vec<KnownTagRow> = sqlx::query_as(
                "SELECT t.kind, t.name, t.canonical, t.canonical_name, t.work_count, \
                        t.use_count, t.source, t.last_seen_at \
                 FROM ao3_known_tags_fts f \
                 JOIN ao3_known_tags t ON t.id = f.rowid \
                 WHERE ao3_known_tags_fts MATCH ? \
                   AND ((? IS NULL AND t.kind != 'pseud') OR t.kind = ?) \
                   AND (? = 0 OR t.canonical = 1) \
                 ORDER BY t.canonical DESC, t.work_count DESC, t.use_count DESC, t.name_lower ASC \
                 LIMIT ?",
            )
            .bind(&fts_q)
            .bind(specific_kind)
            .bind(specific_kind)
            .bind(want_canonical)
            .bind(cap)
            .fetch_all(self.known_tags_db.pool())
            .await
            .map_err(|e| Ao3Error::Db(format!("fts ao3_known_tags: {e}")))?;
            for row in fts_rows {
                let tag = KnownTag::from(row);
                if seen_keys.insert((tag.kind.clone(), tag.name.to_lowercase())) {
                    tags.push(tag);
                }
            }
        }

        // 2. Substring fallback only when FTS returned fewer than 25 hits or
        //    the query contains punctuation (e.g. "A/B", "&") not tokenized by FTS5.
        let cap_usize = usize::try_from(cap).unwrap_or(100);
        let has_punctuation = needle
            .chars()
            .any(|c| !c.is_alphanumeric() && !c.is_whitespace());
        if tags.len() < cap_usize.min(25) || (has_punctuation && tags.len() < cap_usize) {
            let sub_rows: Vec<KnownTagRow> = sqlx::query_as(
                "SELECT kind, name, canonical, canonical_name, work_count, use_count, source, last_seen_at \
                 FROM ao3_known_tags \
                 WHERE instr(name_lower, ?) > 0 \
                   AND ((? IS NULL AND kind != 'pseud') OR kind = ?) \
                   AND (? = 0 OR canonical = 1) \
                 ORDER BY canonical DESC, work_count DESC, use_count DESC, name_lower ASC \
                 LIMIT ?",
            )
            .bind(&needle)
            .bind(specific_kind)
            .bind(specific_kind)
            .bind(want_canonical)
            .bind(cap)
            .fetch_all(self.known_tags_db.pool())
            .await
            .map_err(|e| Ao3Error::Db(format!("substr ao3_known_tags: {e}")))?;
            for row in sub_rows {
                let tag = KnownTag::from(row);
                if seen_keys.insert((tag.kind.clone(), tag.name.to_lowercase())) {
                    tags.push(tag);
                    if tags.len() >= cap_usize {
                        break;
                    }
                }
            }
        }

        rank_known_tags(&mut tags, &needle);
        Ok(tags)
    }

    async fn restricted_work_autocomplete_candidates(
        &self,
        account_id: Option<i64>,
        kind: &str,
        term: &str,
    ) -> Result<Vec<(String, usize)>> {
        let Some(aid) = account_id else {
            return Ok(Vec::new());
        };
        let needle = term.trim().to_lowercase();
        if needle.is_empty() {
            return Ok(Vec::new());
        }
        let rows: Vec<(String, String, String, String, String)> = sqlx::query_as(
            "SELECT w.authors_json, w.fandoms_json, w.relationships_json, \
                    w.characters_json, w.additional_tags_json \
             FROM ao3_works w \
             INNER JOIN ao3_restricted_access ra \
                 ON ra.work_id = w.work_id AND ra.account_id = ? \
             WHERE w.restricted = 1",
        )
        .bind(aid)
        .fetch_all(self.db.pool())
        .await
        .map_err(|e| Ao3Error::Db(format!("load restricted work tags: {e}")))?;
        Ok(collect_matching_work_tag_rows(&rows, kind, &needle))
    }

    async fn public_work_autocomplete_fallback(
        &self,
        kind: &str,
        term: &str,
    ) -> Result<Vec<(String, usize)>> {
        let needle = term.trim().to_lowercase();
        if needle.is_empty() {
            return Ok(Vec::new());
        }
        let rows: Vec<(String, String, String, String, String)> = sqlx::query_as(
            "SELECT authors_json, fandoms_json, relationships_json, \
                    characters_json, additional_tags_json \
             FROM ao3_works WHERE restricted = 0",
        )
        .fetch_all(self.db.pool())
        .await
        .map_err(|e| Ao3Error::Db(format!("load public work tags: {e}")))?;
        Ok(collect_matching_work_tag_rows(&rows, kind, &needle))
    }
}

fn collect_matching_work_tag_rows(
    rows: &[(String, String, String, String, String)],
    kind: &str,
    needle: &str,
) -> Vec<(String, usize)> {
    let mut counts: BTreeMap<String, (String, usize)> = BTreeMap::new();
    for (authors_j, fandoms_j, rels_j, chars_j, freeforms_j) in rows {
        let authors: Vec<String> = serde_json::from_str(authors_j).unwrap_or_default();
        let fandoms: Vec<String> = serde_json::from_str(fandoms_j).unwrap_or_default();
        let rels: Vec<String> = serde_json::from_str(rels_j).unwrap_or_default();
        let chars: Vec<String> = serde_json::from_str(chars_j).unwrap_or_default();
        let freeforms: Vec<String> = serde_json::from_str(freeforms_j).unwrap_or_default();
        let candidates: Vec<&str> = match kind {
            "fandom" => fandoms.iter().map(String::as_str).collect(),
            "character" => chars.iter().map(String::as_str).collect(),
            "relationship" => rels.iter().map(String::as_str).collect(),
            "freeform" => freeforms.iter().map(String::as_str).collect(),
            "pseud" => authors.iter().map(String::as_str).collect(),
            _ => fandoms
                .iter()
                .chain(rels.iter())
                .chain(chars.iter())
                .chain(freeforms.iter())
                .map(String::as_str)
                .collect(),
        };
        for raw in candidates {
            let candidate = raw.trim();
            if candidate.is_empty() {
                continue;
            }
            let lower = candidate.to_lowercase();
            if !lower.contains(needle) {
                continue;
            }
            let entry = counts
                .entry(lower)
                .or_insert_with(|| (candidate.to_string(), 0));
            entry.1 += 1;
        }
    }
    counts.into_values().collect()
}

fn rank_known_tags(tags: &mut [KnownTag], needle: &str) {
    tags.sort_by(|a, b| {
        let a_low = a.name.to_lowercase();
        let b_low = b.name.to_lowercase();
        let a_exact = !needle.is_empty() && a_low == needle;
        let b_exact = !needle.is_empty() && b_low == needle;
        let a_prefix = !needle.is_empty() && a_low.starts_with(needle);
        let b_prefix = !needle.is_empty() && b_low.starts_with(needle);
        let a_specific = a.kind != "tag";
        let b_specific = b.kind != "tag";
        b_exact
            .cmp(&a_exact)
            .then_with(|| b_prefix.cmp(&a_prefix))
            .then_with(|| b.canonical.cmp(&a.canonical))
            .then_with(|| b.work_count.unwrap_or(0).cmp(&a.work_count.unwrap_or(0)))
            .then_with(|| b.use_count.cmp(&a.use_count))
            .then_with(|| b_specific.cmp(&a_specific))
            .then_with(|| a_low.cmp(&b_low))
    });
}

fn dedup_by_name(tags: &mut Vec<KnownTag>) {
    let mut seen = HashSet::new();
    tags.retain(|t| seen.insert(t.name.to_lowercase()));
}

#[cfg(test)]
#[path = "known_tags_tests.rs"]
mod tests;
