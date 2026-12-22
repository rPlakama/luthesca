//! Cached work/chapter retrieval, offline FTS search, comments, and embedded images.

use std::collections::HashMap;

use crate::error::{Ao3Error, Result};
use crate::images::{CachedImage, ImageFetcher, load_cached_image, rewrite_image_srcs};
use crate::parser::comments::{ParsedComments, parse_comments_page};
use crate::parser::html::sanitize_userstuff_html;
use crate::parser::work::{Chapter, WorkPage, parse_work_page};
use crate::time::now_secs;

use super::{Ao3Service, CachedWorkSummary, RequestLane, status_to_error};

impl Ao3Service {
    /// Fetches a work (from SQLite cache unless `force_refresh` is true, or
    /// fetches live from AO3 and caches all chapters + optional images).
    pub async fn get_work(
        &self,
        account_id: Option<i64>,
        work_id: &str,
        force_refresh: bool,
    ) -> Result<WorkPage> {
        let work_id = work_id.trim();
        if work_id.is_empty() || !work_id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Ao3Error::Validation("invalid AO3 work id".into()));
        }

        if !force_refresh && let Some(cached) = self.load_cached_work(work_id).await? {
            if cached.restricted {
                self.verify_restricted_access(account_id, work_id).await?;
            }
            return Ok(cached);
        }

        let cfg = self.ensure_enabled()?;
        let full_path = format!("/works/{work_id}?view_adult=true&view_full_work=true");
        let resp = match self
            .fetch_get_lane(RequestLane::Work, account_id, &full_path)
            .await
        {
            Ok(r) if r.status != 403 => r,
            Ok(_) | Err(Ao3Error::BlockedByEdge { .. }) => {
                // AO3 edge rules occasionally block `?view_full_work=true`; retry
                // the standard single-chapter work URL before surfacing 403/502.
                let fallback_path = format!("/works/{work_id}?view_adult=true");
                self.fetch_get_lane(RequestLane::Work, account_id, &fallback_path)
                    .await?
            }
            Err(err) => return Err(err),
        };
        if resp.is_redirect() && resp.location_contains("/users/login") {
            return Err(Ao3Error::RestrictedWork);
        }
        if resp.status == 404 {
            return Err(Ao3Error::NotFound(format!("work {work_id} not found")));
        }
        if resp.status != 200 {
            return Err(status_to_error(&resp, "work fetch"));
        }

        let mut work = parse_work_page(&resp.body)?;
        if work.ao3_id.is_empty() {
            work.ao3_id = work_id.to_string();
        }

        // Sanitize HTML & optionally cache images.
        let referer = format!("{}/works/{work_id}", cfg.normalized_base_url());
        let image_ua = self
            .solver_user_agent
            .read()
            .clone()
            .unwrap_or_else(|| crate::consts::USER_AGENT.to_string());
        let fetcher = cfg
            .image_cache_enabled
            .then(|| ImageFetcher::new(&image_ua));

        if let Some(summary) = work.summary.take() {
            work.summary = Some(sanitize_userstuff_html(&summary));
        }
        for ch in &mut work.chapters {
            if let Some(ref f) = fetcher {
                let map = f
                    .cache_html_images(
                        self.db.pool(),
                        &ch.body_html,
                        &cfg.normalized_base_url(),
                        &referer,
                    )
                    .await;
                ch.body_html = rewrite_image_srcs(&ch.body_html, &map);
            }
            ch.body_html = sanitize_userstuff_html(&ch.body_html);
            if let Some(s) = ch.summary_html.take() {
                ch.summary_html = Some(sanitize_userstuff_html(&s));
            }
            if let Some(n) = ch.notes_before_html.take() {
                ch.notes_before_html = Some(sanitize_userstuff_html(&n));
            }
            if let Some(n) = ch.notes_after_html.take() {
                ch.notes_after_html = Some(sanitize_userstuff_html(&n));
            }
        }

        self.save_work_to_db(&work).await?;
        if work.restricted
            && let Some(aid) = account_id
        {
            sqlx::query(
                "INSERT OR REPLACE INTO ao3_restricted_access (account_id, work_id, verified_at) \
                 VALUES (?, ?, ?)",
            )
            .bind(aid)
            .bind(&work.ao3_id)
            .bind(now_secs())
            .execute(self.db.pool())
            .await
            .map_err(|e| Ao3Error::Db(format!("save ao3_restricted_access: {e}")))?;
        }
        Ok(work)
    }

    /// Returns one chapter (1-based `chapter_idx`), fetching the work if needed.
    pub async fn get_chapter(
        &self,
        account_id: Option<i64>,
        work_id: &str,
        chapter_idx: usize,
    ) -> Result<Chapter> {
        let work = self.get_work(account_id, work_id, false).await?;
        work.chapters
            .into_iter()
            .find(|c| c.index == chapter_idx)
            .ok_or_else(|| Ao3Error::NotFound(format!("chapter {chapter_idx} of work {work_id}")))
    }

    /// Lists cached works ordered by most recently fetched.
    pub async fn list_cached_works(
        &self,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<CachedWorkSummary>> {
        #[allow(
            clippy::type_complexity,
            reason = "SQLite tuple projection for cached works"
        )]
        let rows: Vec<(
            String,
            String,
            String,
            String,
            Option<String>,
            Option<String>,
            Option<i64>,
            i64,
            i64,
            i64,
        )> = sqlx::query_as(
            "SELECT work_id, title, authors_json, fandoms_json, rating, language, \
                    word_count, chapter_count, restricted, fetched_at \
             FROM ao3_works ORDER BY fetched_at DESC LIMIT ? OFFSET ?",
        )
        .bind(limit.clamp(1, 200))
        .bind(offset.max(0))
        .fetch_all(self.db.pool())
        .await
        .map_err(|e| Ao3Error::Db(format!("list ao3_works: {e}")))?;

        Ok(rows
            .into_iter()
            .map(
                |(
                    work_id,
                    title,
                    authors_json,
                    fandoms_json,
                    rating,
                    language,
                    word_count,
                    chapter_count,
                    restricted,
                    fetched_at,
                )| CachedWorkSummary {
                    work_id,
                    title,
                    authors: serde_json::from_str(&authors_json).unwrap_or_default(),
                    fandoms: serde_json::from_str(&fandoms_json).unwrap_or_default(),
                    relationships: Vec::new(),
                    characters: Vec::new(),
                    additional_tags: Vec::new(),
                    rating,
                    language,
                    published_at: None,
                    complete: None,
                    word_count: word_count.and_then(|v| u64::try_from(v).ok()),
                    chapter_count: usize::try_from(chapter_count).unwrap_or(1),
                    restricted: restricted != 0,
                    fetched_at,
                },
            )
            .collect())
    }

    /// Searches cached works offline via SQLite FTS5.
    pub async fn search_cached_fts(
        &self,
        query: &str,
        limit: i64,
    ) -> Result<Vec<CachedWorkSummary>> {
        let ids = self.db.search_fts(query, limit).await?;
        let mut results = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(work) = self.load_cached_work(&id).await? {
                results.push(CachedWorkSummary {
                    work_id: work.ao3_id,
                    title: work.title,
                    authors: work.authors,
                    fandoms: work.fandoms,
                    relationships: work.relationships,
                    characters: work.characters,
                    additional_tags: work.additional_tags,
                    rating: work.rating,
                    language: work.language,
                    published_at: work.published_at,
                    complete: work.complete,
                    word_count: work.word_count,
                    chapter_count: work.chapter_count,
                    restricted: work.restricted,
                    fetched_at: now_secs(),
                });
            }
        }
        Ok(results)
    }

    /// Fetches comments for a work (or chapter) and caches in `ao3_comments`.
    pub async fn get_comments(
        &self,
        account_id: Option<i64>,
        work_id: &str,
        chapter_idx: i64,
        force_refresh: bool,
    ) -> Result<ParsedComments> {
        if !force_refresh {
            let row: Option<(Option<i64>, i64, String)> = sqlx::query_as(
                "SELECT total_count, has_more, comments_json FROM ao3_comments \
                 WHERE work_id = ? AND chapter_idx = ?",
            )
            .bind(work_id)
            .bind(chapter_idx)
            .fetch_optional(self.db.pool())
            .await
            .map_err(|e| Ao3Error::Db(format!("load ao3_comments: {e}")))?;
            if let Some((total, has_more, json)) = row {
                return Ok(ParsedComments {
                    comments: serde_json::from_str(&json).unwrap_or_default(),
                    total: total.and_then(|v| u64::try_from(v).ok()),
                    has_more: has_more != 0,
                });
            }
        }

        let _cfg = self.ensure_enabled()?;
        let path = format!("/works/{work_id}?show_comments=true&view_adult=true");
        let resp = self
            .fetch_get_lane(RequestLane::Work, account_id, &path)
            .await?;
        if resp.status != 200 {
            return Err(status_to_error(&resp, "comments fetch"));
        }
        let mut parsed = parse_comments_page(&resp.body)?;
        for c in &mut parsed.comments {
            c.body_html = sanitize_userstuff_html(&c.body_html);
        }
        let json = serde_json::to_string(&parsed.comments).unwrap_or_else(|_| "[]".into());
        sqlx::query(
            "INSERT OR REPLACE INTO ao3_comments \
             (work_id, chapter_idx, total_count, has_more, comments_json, fetched_at) \
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(work_id)
        .bind(chapter_idx)
        .bind(parsed.total.and_then(|v| i64::try_from(v).ok()))
        .bind(i64::from(parsed.has_more))
        .bind(&json)
        .bind(now_secs())
        .execute(self.db.pool())
        .await
        .map_err(|e| Ao3Error::Db(format!("save ao3_comments: {e}")))?;

        Ok(parsed)
    }

    /// Loads a cached author-embedded image by SHA-256 hash.
    pub async fn get_image(&self, hash: &str) -> Result<Option<CachedImage>> {
        load_cached_image(self.db.pool(), hash).await
    }

    /// Manually fetches and caches a single author-embedded image for a cached
    /// AO3 work using the SSRF-guarded `ImageFetcher`, and rewrites its `<img src>`
    /// in `ao3_chapters` and `ao3_works` so future reads serve it from cache.
    pub async fn fetch_and_cache_image(&self, work_id: &str, raw_url: &str) -> Result<String> {
        let cfg = self.ensure_enabled()?;
        let trimmed = raw_url.trim();
        if trimmed.is_empty() || trimmed.len() > crate::consts::IMAGE_MAX_URL_CHARS {
            return Err(Ao3Error::Validation("invalid image URL".into()));
        }
        let base_url = cfg.normalized_base_url();
        let referer = format!("{base_url}/works/{work_id}");
        let fetcher = ImageFetcher::new(&cfg.user_agent);
        let cached = fetcher.fetch(trimmed, &referer).await?;
        crate::images::save_cached_image(self.db.pool(), trimmed, &cached).await?;

        let mut map = HashMap::new();
        map.insert(trimmed.to_string(), cached.hash.clone());

        // Rewrite cached chapter HTML & work summary so future opens use the local copy.
        type ChapterHtmlRow = (i64, String, Option<String>, Option<String>, Option<String>);
        let ch_rows: Vec<ChapterHtmlRow> = sqlx::query_as(
            "SELECT chapter_idx, body_html, summary_html, notes_before_html, notes_after_html \
             FROM ao3_chapters WHERE work_id = ?",
        )
        .bind(work_id)
        .fetch_all(self.db.pool())
        .await
        .unwrap_or_default();
        for (idx, body, sum, before, after) in ch_rows {
            let new_body = rewrite_image_srcs(&body, &map);
            let new_sum = sum.as_deref().map(|s| rewrite_image_srcs(s, &map));
            let new_before = before.as_deref().map(|s| rewrite_image_srcs(s, &map));
            let new_after = after.as_deref().map(|s| rewrite_image_srcs(s, &map));
            if new_body != body || new_sum != sum || new_before != before || new_after != after {
                let _ = sqlx::query(
                    "UPDATE ao3_chapters \
                     SET body_html = ?, summary_html = ?, notes_before_html = ?, notes_after_html = ? \
                     WHERE work_id = ? AND chapter_idx = ?",
                )
                .bind(&new_body)
                .bind(&new_sum)
                .bind(&new_before)
                .bind(&new_after)
                .bind(work_id)
                .bind(idx)
                .execute(self.db.pool())
                .await;
            }
        }
        if let Ok(Some(Some(work_sum))) = sqlx::query_scalar::<_, Option<String>>(
            "SELECT summary_html FROM ao3_works WHERE work_id = ?",
        )
        .bind(work_id)
        .fetch_optional(self.db.pool())
        .await
        {
            let new_sum = rewrite_image_srcs(&work_sum, &map);
            if new_sum != work_sum {
                let _ = sqlx::query("UPDATE ao3_works SET summary_html = ? WHERE work_id = ?")
                    .bind(&new_sum)
                    .bind(work_id)
                    .execute(self.db.pool())
                    .await;
            }
        }

        Ok(cached.hash)
    }
}
