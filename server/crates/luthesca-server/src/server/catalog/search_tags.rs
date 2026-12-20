//! Tag-filter resolution for `GET /api/v1/search` (`@tag` / `!@tag`).

use std::collections::{HashMap, HashSet};

use sqlx::AssertSqlSafe;

use super::{cover_url, push_placeholders};
use crate::search::{ParsedSearchQuery, normalize_tag_key};
use crate::server::ApiError;
use crate::server::AppState;
use crate::server::services::{decode, decode_opt};

const IN_BATCH: usize = crate::db::IN_BATCH;

/// Pre-resolved sets of matching and excluded work/series IDs for a search.
#[derive(Debug, Default)]
pub(super) struct TagFilter {
    /// True when an included tag does not exist in the catalog at all.
    pub impossible: bool,
    /// `Some(set)` when at least one include tag was specified.
    include_works: Option<HashSet<String>>,
    exclude_works: HashSet<String>,
    /// `Some(set)` when at least one include tag was specified.
    include_series: Option<HashSet<String>>,
    exclude_series: HashSet<String>,
    /// Normalized include/exclude keys for matching AO3 fandoms.
    include_keys: Vec<String>,
    exclude_keys: Vec<String>,
}

impl TagFilter {
    /// Returns `true` if `work_id` satisfies all `@tag` / `!@tag` constraints.
    pub(super) fn matches_work(&self, work_id: &str) -> bool {
        if self.impossible || self.exclude_works.contains(work_id) {
            return false;
        }
        self.include_works
            .as_ref()
            .is_none_or(|allowed| allowed.contains(work_id))
    }

    /// Returns `true` if `series_id` satisfies all `@tag` / `!@tag` constraints.
    pub(super) fn matches_series(&self, series_id: &str) -> bool {
        if self.impossible || self.exclude_series.contains(series_id) {
            return false;
        }
        self.include_series
            .as_ref()
            .is_none_or(|allowed| allowed.contains(series_id))
    }

    /// Returns `true` if an AO3 hit's fandoms satisfy all tag constraints.
    pub(super) fn matches_ao3_fandoms(&self, fandoms: &[String]) -> bool {
        if self.include_keys.is_empty() && self.exclude_keys.is_empty() {
            return true;
        }
        let normalized: HashSet<String> = fandoms.iter().map(|f| normalize_tag_key(f)).collect();
        if self.exclude_keys.iter().any(|k| normalized.contains(k)) {
            return false;
        }
        self.include_keys.iter().all(|k| normalized.contains(k))
    }
}

/// Resolves `parsed.include_tags` and `parsed.exclude_tags` against `tags`,
/// `work_tags`, and `series_tags` scoped to `allowed_ids`.
pub(super) async fn resolve_tag_filter(
    state: &AppState,
    allowed_ids: &[String],
    parsed: &ParsedSearchQuery,
) -> Result<TagFilter, ApiError> {
    let mut filter = TagFilter {
        include_keys: parsed
            .include_tags
            .iter()
            .map(|t| normalize_tag_key(t))
            .collect(),
        exclude_keys: parsed
            .exclude_tags
            .iter()
            .map(|t| normalize_tag_key(t))
            .collect(),
        ..TagFilter::default()
    };

    if !parsed.has_tags() || allowed_ids.is_empty() {
        return Ok(filter);
    }

    let rows = sqlx::query("SELECT id, name FROM tags")
        .fetch_all(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("load tags for search filter", error))?;

    let mut by_key: HashMap<String, Vec<i64>> = HashMap::new();
    for row in rows {
        let id: i64 = decode(&row, "id")?;
        let name: String = decode(&row, "name")?;
        by_key.entry(normalize_tag_key(&name)).or_default().push(id);
    }

    for key in &filter.include_keys {
        let Some(tag_ids) = by_key.get(key) else {
            filter.impossible = true;
            return Ok(filter);
        };
        let (works, series) = load_entities_for_tags(state, allowed_ids, tag_ids).await?;
        filter.include_works = Some(match filter.include_works.take() {
            Some(existing) => existing.intersection(&works).cloned().collect(),
            None => works,
        });
        filter.include_series = Some(match filter.include_series.take() {
            Some(existing) => existing.intersection(&series).cloned().collect(),
            None => series,
        });
        let works_empty = filter.include_works.as_ref().is_some_and(HashSet::is_empty);
        let series_empty = filter
            .include_series
            .as_ref()
            .is_some_and(HashSet::is_empty);
        if works_empty && series_empty {
            filter.impossible = true;
            return Ok(filter);
        }
    }

    let mut all_excluded_ids = Vec::new();
    for key in &filter.exclude_keys {
        if let Some(tag_ids) = by_key.get(key) {
            all_excluded_ids.extend_from_slice(tag_ids);
        }
    }
    if !all_excluded_ids.is_empty() {
        let (works, series) = load_entities_for_tags(state, allowed_ids, &all_excluded_ids).await?;
        filter.exclude_works = works;
        filter.exclude_series = series;
    }

    Ok(filter)
}

/// Loads all visible `(work_ids, series_ids)` tagged with any id in `tag_ids`.
///
/// Works inherit tags from `work_tags` and their parent `series_tags`; series
/// inherit tags from `series_tags` and any visible member work's `work_tags`.
async fn load_entities_for_tags(
    state: &AppState,
    allowed_ids: &[String],
    tag_ids: &[i64],
) -> Result<(HashSet<String>, HashSet<String>), ApiError> {
    let mut works = HashSet::new();
    let mut series = HashSet::new();
    let mut lib_in = String::new();
    push_placeholders(&mut lib_in, allowed_ids.len());

    for chunk in tag_ids.chunks(IN_BATCH) {
        let mut tag_in = String::new();
        push_placeholders(&mut tag_in, chunk.len());

        let work_sql = format!(
            "SELECT DISTINCT w.id, w.series_id \
             FROM works w \
             WHERE w.library_id IN ({lib_in}) \
               AND (EXISTS (SELECT 1 FROM work_tags wt WHERE wt.work_id = w.id AND wt.tag_id IN ({tag_in})) \
                 OR (w.series_id IS NOT NULL AND EXISTS (SELECT 1 FROM series_tags st WHERE st.series_id = w.series_id AND st.tag_id IN ({tag_in}))))"
        );
        let mut q = sqlx::query(AssertSqlSafe(work_sql));
        for lid in allowed_ids {
            q = q.bind(lid);
        }
        for tid in chunk {
            q = q.bind(tid);
        }
        for tid in chunk {
            q = q.bind(tid);
        }
        let rows = q
            .fetch_all(&state.databases.library_read)
            .await
            .map_err(|error| ApiError::database("load tagged works", error))?;
        for row in rows {
            let wid: String = decode(&row, "id")?;
            let sid: Option<String> = decode_opt(&row, "series_id")?;
            works.insert(wid);
            if let Some(sid) = sid {
                series.insert(sid);
            }
        }

        let series_sql = format!(
            "SELECT DISTINCT s.id \
             FROM series s \
             JOIN series_tags st ON st.series_id = s.id \
             WHERE s.library_id IN ({lib_in}) AND st.tag_id IN ({tag_in})"
        );
        let mut sq = sqlx::query(AssertSqlSafe(series_sql));
        for lid in allowed_ids {
            sq = sq.bind(lid);
        }
        for tid in chunk {
            sq = sq.bind(tid);
        }
        let srows = sq
            .fetch_all(&state.databases.library_read)
            .await
            .map_err(|error| ApiError::database("load tagged series", error))?;
        for row in srows {
            series.insert(decode(&row, "id")?);
        }
    }

    Ok((works, series))
}

/// Pure-tag work query (when there is no free-text query to pass to nucleo/FTS).
pub(super) async fn search_works_by_tags_only(
    state: &AppState,
    allowed_ids: &[String],
    filter: &TagFilter,
    limit: i64,
) -> Result<Vec<super::search::SearchHitView>, ApiError> {
    if filter.impossible || allowed_ids.is_empty() || limit <= 0 {
        return Ok(Vec::new());
    }
    let mut lib_in = String::new();
    push_placeholders(&mut lib_in, allowed_ids.len());

    // When include_works is known, fetch only candidate rows in bounded IN_BATCH
    // chunks (excluding excluded IDs up front) instead of scanning the entire
    // `works` table.
    let mut rows = Vec::new();
    if let Some(include_set) = filter.include_works.as_ref() {
        let candidates: Vec<&String> = include_set
            .iter()
            .filter(|id| !filter.exclude_works.contains(*id))
            .collect();
        if candidates.is_empty() {
            return Ok(Vec::new());
        }
        for chunk in candidates.chunks(IN_BATCH) {
            let mut id_in = String::new();
            push_placeholders(&mut id_in, chunk.len());
            let sql = format!(
                "SELECT w.id, w.library_id, w.media_type, w.title, w.sort_title, w.author, w.cover_id, \
                        s.title AS series_title \
                 FROM works w \
                 LEFT JOIN series s ON s.id = w.series_id \
                 WHERE w.library_id IN ({lib_in}) AND w.id IN ({id_in}) \
                 ORDER BY w.sort_title ASC, w.id ASC \
                 LIMIT ?"
            );
            let mut q = sqlx::query(AssertSqlSafe(sql));
            for lid in allowed_ids {
                q = q.bind(lid);
            }
            for wid in chunk {
                q = q.bind(*wid);
            }
            q = q.bind(limit);
            let chunk_rows = q
                .fetch_all(&state.databases.library_read)
                .await
                .map_err(|error| ApiError::database("search works by tags", error))?;
            rows.extend(chunk_rows);
        }
        rows.sort_by(|a, b| {
            let a_sort: String = decode(a, "sort_title").unwrap_or_default();
            let b_sort: String = decode(b, "sort_title").unwrap_or_default();
            a_sort.cmp(&b_sort).then_with(|| {
                let a_id: String = decode(a, "id").unwrap_or_default();
                let b_id: String = decode(b, "id").unwrap_or_default();
                a_id.cmp(&b_id)
            })
        });
        rows.truncate(limit as usize);
    } else {
        // Pure-exclusion tag search (`!@tag`): push exclusion into SQL when it
        // fits in one batch, and bound the query with LIMIT.
        let excluded: Vec<&String> = filter.exclude_works.iter().collect();
        let mut sql = format!(
            "SELECT w.id, w.library_id, w.media_type, w.title, w.author, w.cover_id, \
                    s.title AS series_title \
             FROM works w \
             LEFT JOIN series s ON s.id = w.series_id \
             WHERE w.library_id IN ({lib_in})"
        );
        let inline_exclude = !excluded.is_empty() && excluded.len() <= IN_BATCH;
        if inline_exclude {
            sql.push_str(" AND w.id NOT IN (");
            push_placeholders(&mut sql, excluded.len());
            sql.push(')');
        }
        sql.push_str(" ORDER BY w.sort_title ASC, w.id ASC LIMIT ?");
        let fetch_limit = if inline_exclude {
            limit
        } else {
            limit.saturating_add(excluded.len() as i64)
        };
        let mut q = sqlx::query(AssertSqlSafe(sql));
        for lid in allowed_ids {
            q = q.bind(lid);
        }
        if inline_exclude {
            for wid in &excluded {
                q = q.bind(*wid);
            }
        }
        q = q.bind(fetch_limit);
        rows = q
            .fetch_all(&state.databases.library_read)
            .await
            .map_err(|error| ApiError::database("search works by tags", error))?;
    }

    let mut out = Vec::with_capacity((limit as usize).min(rows.len()));
    for row in rows {
        let wid: String = decode(&row, "id")?;
        if !filter.matches_work(&wid) {
            continue;
        }
        let cover_id: Option<String> = decode_opt(&row, "cover_id")?;
        out.push(super::search::SearchHitView {
            kind: "work",
            cover_url: cover_url(&wid, cover_id.as_deref()),
            work_id: wid,
            library_id: decode(&row, "library_id")?,
            media_type: decode(&row, "media_type")?,
            title: decode(&row, "title")?,
            author: decode_opt(&row, "author")?,
            series_title: decode_opt(&row, "series_title")?,
            tags_text: None,
            score: 100,
            cover_id,
            series_id: None,
            work_count: None,
            ao3_work_id: None,
            fandoms: Vec::new(),
            rating: None,
            word_count: None,
        });
        if out.len() as i64 >= limit {
            break;
        }
    }
    Ok(out)
}
