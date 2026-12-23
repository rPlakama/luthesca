//! SQLite persistence helpers for cached AO3 works and chapters.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::db::sanitize_fts_query;
use crate::error::{Ao3Error, Result};
use crate::parser::html::strip_html_to_text;
use crate::parser::search::TagFacet;
use crate::parser::work::{Chapter, WorkPage};
use crate::time::now_secs;

use super::{Ao3Service, CachedWorkSummary};

/// Filter and pagination parameters for offline cached AO3 library browsing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedWorksFilter {
    pub q: Option<String>,
    pub rating: Option<String>,
    pub fandom: Option<String>,
    pub author: Option<String>,
    pub tag: Option<String>,
    pub language: Option<String>,
    pub complete: Option<bool>,
    pub sort: Option<String>,
    pub page: i64,
    pub limit: i64,
}

/// Aggregated facet counts across all cached AO3 works visible to an account.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedFacets {
    pub ratings: Vec<TagFacet>,
    pub fandoms: Vec<TagFacet>,
    pub authors: Vec<TagFacet>,
    pub tags: Vec<TagFacet>,
    pub languages: Vec<TagFacet>,
}

#[derive(sqlx::FromRow)]
struct CachedMetaRow {
    work_id: String,
    title: String,
    authors_json: String,
    fandoms_json: String,
    relationships_json: String,
    characters_json: String,
    additional_tags_json: String,
    warnings_json: String,
    categories_json: String,
    rating: Option<String>,
    language: Option<String>,
    published_at: Option<String>,
    complete: Option<i64>,
    word_count: Option<i64>,
    chapter_count: i64,
    restricted: i64,
    fetched_at: i64,
}

pub(crate) struct ParsedCachedMeta {
    pub(crate) summary: CachedWorkSummary,
    pub(crate) warnings: Vec<String>,
    pub(crate) categories: Vec<String>,
}

impl From<CachedMetaRow> for ParsedCachedMeta {
    fn from(row: CachedMetaRow) -> Self {
        Self {
            summary: CachedWorkSummary {
                work_id: row.work_id,
                title: row.title,
                authors: serde_json::from_str(&row.authors_json).unwrap_or_default(),
                fandoms: serde_json::from_str(&row.fandoms_json).unwrap_or_default(),
                relationships: serde_json::from_str(&row.relationships_json).unwrap_or_default(),
                characters: serde_json::from_str(&row.characters_json).unwrap_or_default(),
                additional_tags: serde_json::from_str(&row.additional_tags_json)
                    .unwrap_or_default(),
                rating: row.rating,
                language: row.language,
                published_at: row.published_at,
                complete: row.complete.map(|v| v != 0),
                word_count: row.word_count.and_then(|v| u64::try_from(v).ok()),
                chapter_count: usize::try_from(row.chapter_count).unwrap_or(1),
                restricted: row.restricted != 0,
                fetched_at: row.fetched_at,
            },
            warnings: serde_json::from_str(&row.warnings_json).unwrap_or_default(),
            categories: serde_json::from_str(&row.categories_json).unwrap_or_default(),
        }
    }
}

#[derive(sqlx::FromRow)]
struct WorkRow {
    title: String,
    authors_json: String,
    summary_html: Option<String>,
    fandoms_json: String,
    relationships_json: String,
    characters_json: String,
    additional_tags_json: String,
    warnings_json: String,
    categories_json: String,
    rating: Option<String>,
    language: Option<String>,
    published_at: Option<String>,
    complete: Option<i64>,
    word_count: Option<i64>,
    kudos: Option<i64>,
    comment_count: Option<i64>,
    hits: Option<i64>,
    bookmarks: Option<i64>,
    chapter_count: i64,
    comment_form_present: i64,
    restricted: i64,
}

impl Ao3Service {
    pub(crate) async fn load_cached_work(&self, work_id: &str) -> Result<Option<WorkPage>> {
        let row: Option<WorkRow> = sqlx::query_as(
            "SELECT title, authors_json, summary_html, fandoms_json, relationships_json, \
                    characters_json, additional_tags_json, warnings_json, categories_json, \
                    rating, language, published_at, complete, word_count, kudos, comment_count, \
                    hits, bookmarks, chapter_count, comment_form_present, restricted \
             FROM ao3_works WHERE work_id = ?",
        )
        .bind(work_id)
        .fetch_optional(self.db.pool())
        .await
        .map_err(|e| Ao3Error::Db(format!("load ao3_works: {e}")))?;

        let Some(row) = row else {
            return Ok(None);
        };

        #[allow(clippy::type_complexity, reason = "SQLite tuple for ao3_chapters")]
        let ch_rows: Vec<(
            i64,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            String,
            Option<String>,
        )> = sqlx::query_as(
            "SELECT chapter_idx, ao3_chapter_id, title, summary_html, notes_before_html, \
                    body_html, notes_after_html \
             FROM ao3_chapters WHERE work_id = ? ORDER BY chapter_idx ASC",
        )
        .bind(work_id)
        .fetch_all(self.db.pool())
        .await
        .map_err(|e| Ao3Error::Db(format!("load ao3_chapters: {e}")))?;

        let chapters = ch_rows
            .into_iter()
            .map(
                |(
                    idx,
                    ao3_id,
                    title,
                    summary_html,
                    notes_before_html,
                    body_html,
                    notes_after_html,
                )| {
                    Chapter {
                        index: usize::try_from(idx).unwrap_or(1),
                        title,
                        ao3_id,
                        summary_html,
                        notes_before_html,
                        body_html,
                        notes_after_html,
                    }
                },
            )
            .collect();

        Ok(Some(WorkPage {
            ao3_id: work_id.to_string(),
            title: row.title,
            authors: serde_json::from_str(&row.authors_json).unwrap_or_default(),
            summary: row.summary_html,
            fandoms: serde_json::from_str(&row.fandoms_json).unwrap_or_default(),
            relationships: serde_json::from_str(&row.relationships_json).unwrap_or_default(),
            characters: serde_json::from_str(&row.characters_json).unwrap_or_default(),
            additional_tags: serde_json::from_str(&row.additional_tags_json).unwrap_or_default(),
            warnings: serde_json::from_str(&row.warnings_json).unwrap_or_default(),
            categories: serde_json::from_str(&row.categories_json).unwrap_or_default(),
            rating: row.rating,
            language: row.language,
            published_at: row.published_at,
            complete: row.complete.map(|c| c != 0),
            word_count: row.word_count.and_then(|v| u64::try_from(v).ok()),
            kudos: row.kudos.and_then(|v| u64::try_from(v).ok()),
            comment_count: row.comment_count.and_then(|v| u64::try_from(v).ok()),
            hits: row.hits.and_then(|v| u64::try_from(v).ok()),
            bookmarks: row.bookmarks.and_then(|v| u64::try_from(v).ok()),
            chapter_count: usize::try_from(row.chapter_count).unwrap_or(1),
            chapters,
            comment_form_present: row.comment_form_present != 0,
            restricted: row.restricted != 0,
        }))
    }

    pub(crate) async fn save_work_to_db(&self, work: &WorkPage) -> Result<()> {
        let now = now_secs();
        sqlx::query(
            "INSERT OR REPLACE INTO ao3_works \
             (work_id, title, authors_json, summary_html, fandoms_json, relationships_json, \
              characters_json, additional_tags_json, warnings_json, categories_json, rating, \
              language, published_at, complete, word_count, kudos, comment_count, hits, \
              bookmarks, chapter_count, comment_form_present, restricted, fetched_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&work.ao3_id)
        .bind(&work.title)
        .bind(serde_json::to_string(&work.authors).unwrap_or_else(|_| "[]".into()))
        .bind(&work.summary)
        .bind(serde_json::to_string(&work.fandoms).unwrap_or_else(|_| "[]".into()))
        .bind(serde_json::to_string(&work.relationships).unwrap_or_else(|_| "[]".into()))
        .bind(serde_json::to_string(&work.characters).unwrap_or_else(|_| "[]".into()))
        .bind(serde_json::to_string(&work.additional_tags).unwrap_or_else(|_| "[]".into()))
        .bind(serde_json::to_string(&work.warnings).unwrap_or_else(|_| "[]".into()))
        .bind(serde_json::to_string(&work.categories).unwrap_or_else(|_| "[]".into()))
        .bind(&work.rating)
        .bind(&work.language)
        .bind(&work.published_at)
        .bind(work.complete.map(i64::from))
        .bind(work.word_count.and_then(|v| i64::try_from(v).ok()))
        .bind(work.kudos.and_then(|v| i64::try_from(v).ok()))
        .bind(work.comment_count.and_then(|v| i64::try_from(v).ok()))
        .bind(work.hits.and_then(|v| i64::try_from(v).ok()))
        .bind(work.bookmarks.and_then(|v| i64::try_from(v).ok()))
        .bind(i64::try_from(work.chapter_count).unwrap_or(1))
        .bind(i64::from(work.comment_form_present))
        .bind(i64::from(work.restricted))
        .bind(now)
        .execute(self.db.pool())
        .await
        .map_err(|e| Ao3Error::Db(format!("save ao3_works: {e}")))?;

        for ch in &work.chapters {
            let wc = strip_html_to_text(&ch.body_html).split_whitespace().count() as i64;
            sqlx::query(
                "INSERT OR REPLACE INTO ao3_chapters \
                 (work_id, chapter_idx, ao3_chapter_id, title, summary_html, notes_before_html, \
                  body_html, notes_after_html, word_count, fetched_at) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&work.ao3_id)
            .bind(i64::try_from(ch.index).unwrap_or(1))
            .bind(&ch.ao3_id)
            .bind(&ch.title)
            .bind(&ch.summary_html)
            .bind(&ch.notes_before_html)
            .bind(&ch.body_html)
            .bind(&ch.notes_after_html)
            .bind(wc)
            .bind(now)
            .execute(self.db.pool())
            .await
            .map_err(|e| Ao3Error::Db(format!("save ao3_chapters: {e}")))?;
        }

        let summary_text = work
            .summary
            .as_deref()
            .map(strip_html_to_text)
            .unwrap_or_default();
        self.db
            .sync_work_fts(
                &work.ao3_id,
                &work.title,
                &work.authors.join(" "),
                &summary_text,
                &work.fandoms.join(" "),
                &work.relationships.join(" "),
                &work.characters.join(" "),
                &work.additional_tags.join(" "),
            )
            .await?;
        self.harvest_work_page_tags(work).await;
        Ok(())
    }

    pub(crate) async fn load_visible_cached_meta(
        &self,
        account_id: Option<i64>,
    ) -> Result<Vec<ParsedCachedMeta>> {
        let rows: Vec<CachedMetaRow> = match account_id {
            Some(aid) => sqlx::query_as(
                "SELECT w.work_id, w.title, w.authors_json, w.fandoms_json, \
                        w.relationships_json, w.characters_json, w.additional_tags_json, \
                        w.warnings_json, w.categories_json, w.rating, w.language, \
                        w.published_at, w.complete, w.word_count, w.chapter_count, \
                        w.restricted, w.fetched_at \
                 FROM ao3_works w \
                 WHERE w.restricted = 0 OR EXISTS ( \
                     SELECT 1 FROM ao3_restricted_access ra \
                     WHERE ra.account_id = ? AND ra.work_id = w.work_id \
                 )",
            )
            .bind(aid)
            .fetch_all(self.db.pool())
            .await
            .map_err(|e| Ao3Error::Db(format!("load visible ao3_works: {e}")))?,
            None => sqlx::query_as(
                "SELECT w.work_id, w.title, w.authors_json, w.fandoms_json, \
                        w.relationships_json, w.characters_json, w.additional_tags_json, \
                        w.warnings_json, w.categories_json, w.rating, w.language, \
                        w.published_at, w.complete, w.word_count, w.chapter_count, \
                        w.restricted, w.fetched_at \
                 FROM ao3_works w \
                 WHERE w.restricted = 0",
            )
            .fetch_all(self.db.pool())
            .await
            .map_err(|e| Ao3Error::Db(format!("load public ao3_works: {e}")))?,
        };
        Ok(rows.into_iter().map(ParsedCachedMeta::from).collect())
    }

    /// Lists cached works visible to `account_id` matching `filter`, returning
    /// `(page_items, total_matching)`.
    pub async fn list_cached_works_filtered(
        &self,
        account_id: Option<i64>,
        filter: &CachedWorksFilter,
    ) -> Result<(Vec<CachedWorkSummary>, usize)> {
        let fts_ids: Option<HashSet<String>> =
            match filter.q.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(raw_q) => {
                    let fts_q = sanitize_fts_query(raw_q);
                    if fts_q.is_empty() {
                        return Ok((Vec::new(), 0));
                    }
                    let rows: Vec<(String,)> = sqlx::query_as(
                        "SELECT work_id FROM ao3_works_fts WHERE ao3_works_fts MATCH ?",
                    )
                    .bind(&fts_q)
                    .fetch_all(self.db.pool())
                    .await
                    .map_err(|e| Ao3Error::Db(format!("fts filter search: {e}")))?;
                    Some(rows.into_iter().map(|(id,)| id).collect())
                }
                None => None,
            };

        let rating_f = trim_opt(filter.rating.as_deref());
        let fandom_f = trim_opt(filter.fandom.as_deref());
        let author_f = trim_opt(filter.author.as_deref());
        let tag_f = trim_opt(filter.tag.as_deref());
        let lang_f = trim_opt(filter.language.as_deref());

        let visible = self.load_visible_cached_meta(account_id).await?;
        let mut matched: Vec<CachedWorkSummary> = visible
            .into_iter()
            .filter(|item| {
                let s = &item.summary;
                if let Some(ref ids) = fts_ids
                    && !ids.contains(&s.work_id)
                {
                    return false;
                }
                if let Some(r) = rating_f
                    && !s
                        .rating
                        .as_deref()
                        .is_some_and(|v| v.eq_ignore_ascii_case(r))
                {
                    return false;
                }
                if let Some(f) = fandom_f
                    && !s.fandoms.iter().any(|v| v.eq_ignore_ascii_case(f))
                {
                    return false;
                }
                if let Some(a) = author_f
                    && !s.authors.iter().any(|v| v.eq_ignore_ascii_case(a))
                {
                    return false;
                }
                if let Some(t) = tag_f {
                    let any_tag = s.fandoms.iter().any(|v| v.eq_ignore_ascii_case(t))
                        || s.relationships.iter().any(|v| v.eq_ignore_ascii_case(t))
                        || s.characters.iter().any(|v| v.eq_ignore_ascii_case(t))
                        || s.additional_tags.iter().any(|v| v.eq_ignore_ascii_case(t))
                        || item.warnings.iter().any(|v| v.eq_ignore_ascii_case(t))
                        || item.categories.iter().any(|v| v.eq_ignore_ascii_case(t));
                    if !any_tag {
                        return false;
                    }
                }
                if let Some(l) = lang_f
                    && !s
                        .language
                        .as_deref()
                        .is_some_and(|v| v.eq_ignore_ascii_case(l))
                {
                    return false;
                }
                if let Some(want_complete) = filter.complete
                    && s.complete != Some(want_complete)
                {
                    return false;
                }
                true
            })
            .map(|item| item.summary)
            .collect();

        match filter.sort.as_deref().map(str::trim) {
            Some("title") => matched.sort_by(|a, b| {
                a.title
                    .to_lowercase()
                    .cmp(&b.title.to_lowercase())
                    .then_with(|| b.fetched_at.cmp(&a.fetched_at))
            }),
            Some("words") => matched.sort_by(|a, b| {
                b.word_count
                    .unwrap_or(0)
                    .cmp(&a.word_count.unwrap_or(0))
                    .then_with(|| b.fetched_at.cmp(&a.fetched_at))
            }),
            Some("updated") => matched.sort_by(|a, b| {
                b.published_at
                    .as_deref()
                    .unwrap_or("")
                    .cmp(a.published_at.as_deref().unwrap_or(""))
                    .then_with(|| b.fetched_at.cmp(&a.fetched_at))
            }),
            _ => matched.sort_by(|a, b| {
                b.fetched_at
                    .cmp(&a.fetched_at)
                    .then_with(|| a.work_id.cmp(&b.work_id))
            }),
        }

        let total = matched.len();
        let page = filter.page.max(1);
        let limit = if filter.limit <= 0 {
            60
        } else {
            filter.limit.clamp(1, 200)
        };
        let offset = usize::try_from((page - 1).saturating_mul(limit)).unwrap_or(0);
        let limit_usize = usize::try_from(limit).unwrap_or(60);
        let items = matched.into_iter().skip(offset).take(limit_usize).collect();
        Ok((items, total))
    }

    /// Computes facet counts across all cached works visible to `account_id`.
    pub async fn cached_library_facets(&self, account_id: Option<i64>) -> Result<CachedFacets> {
        let visible = self.load_visible_cached_meta(account_id).await?;
        let mut ratings: BTreeMap<String, u64> = BTreeMap::new();
        let mut fandoms: BTreeMap<String, u64> = BTreeMap::new();
        let mut authors: BTreeMap<String, u64> = BTreeMap::new();
        let mut tags: BTreeMap<String, u64> = BTreeMap::new();
        let mut languages: BTreeMap<String, u64> = BTreeMap::new();

        for item in &visible {
            let s = &item.summary;
            if let Some(r) = s.rating.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
                *ratings.entry(r.to_string()).or_insert(0) += 1;
            }
            if let Some(l) = s
                .language
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
            {
                *languages.entry(l.to_string()).or_insert(0) += 1;
            }
            bump_unique(&mut fandoms, s.fandoms.iter().map(String::as_str));
            bump_unique(&mut authors, s.authors.iter().map(String::as_str));
            bump_unique(
                &mut tags,
                s.relationships
                    .iter()
                    .chain(s.characters.iter())
                    .chain(s.additional_tags.iter())
                    .map(String::as_str),
            );
        }

        Ok(CachedFacets {
            ratings: sort_facets(ratings),
            fandoms: sort_facets(fandoms),
            authors: sort_facets(authors),
            tags: sort_facets(tags),
            languages: sort_facets(languages),
        })
    }
}

fn trim_opt(val: Option<&str>) -> Option<&str> {
    val.map(str::trim).filter(|s| !s.is_empty())
}

fn bump_unique<'a>(counts: &mut BTreeMap<String, u64>, values: impl Iterator<Item = &'a str>) {
    let mut seen = HashSet::new();
    for raw in values {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && seen.insert(trimmed) {
            *counts.entry(trimmed.to_string()).or_insert(0) += 1;
        }
    }
}

fn sort_facets(counts: BTreeMap<String, u64>) -> Vec<TagFacet> {
    let mut out: Vec<TagFacet> = counts
        .into_iter()
        .map(|(name, count)| TagFacet {
            name,
            count: Some(count),
        })
        .collect();
    out.sort_by(|a, b| {
        b.count
            .unwrap_or(0)
            .cmp(&a.count.unwrap_or(0))
            .then_with(|| a.name.cmp(&b.name))
    });
    out
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::config::Ao3Config;
    use crate::crypto::SecretCipher;
    use crate::db::Ao3Db;
    use crate::error::Result;
    use crate::parser::work::WorkPage;

    use super::*;

    struct NoopCipher;
    impl SecretCipher for NoopCipher {
        fn encrypt(&self, _aad: &[u8], plaintext: &str) -> Result<String> {
            Ok(plaintext.to_string())
        }
        fn decrypt(&self, _aad: &[u8], ciphertext: &str) -> Result<String> {
            Ok(ciphertext.to_string())
        }
    }

    async fn test_service() -> Ao3Service {
        let db = Ao3Db::open_in_memory().await.unwrap();
        Ao3Service::from_db(db, Ao3Config::default(), Arc::new(NoopCipher))
            .await
            .unwrap()
    }

    #[allow(clippy::too_many_arguments, reason = "test work fixture builder")]
    fn make_work(
        id: &str,
        title: &str,
        author: &str,
        fandom: &str,
        rating: &str,
        lang: &str,
        complete: bool,
        words: u64,
        published_at: &str,
        tags: &[&str],
        restricted: bool,
    ) -> WorkPage {
        WorkPage {
            ao3_id: id.into(),
            title: title.into(),
            authors: vec![author.into()],
            summary: Some(format!("<p>Summary for {title}</p>")),
            fandoms: vec![fandom.into()],
            relationships: vec![],
            characters: vec![],
            additional_tags: tags.iter().map(|t| (*t).to_string()).collect(),
            warnings: vec![],
            categories: vec![],
            rating: Some(rating.into()),
            language: Some(lang.into()),
            published_at: Some(published_at.into()),
            complete: Some(complete),
            word_count: Some(words),
            kudos: None,
            comment_count: None,
            hits: None,
            bookmarks: None,
            chapter_count: 1,
            chapters: vec![],
            comment_form_present: false,
            restricted,
        }
    }

    #[tokio::test]
    async fn cached_facets_and_filtered_listing_respect_restricted_isolation() {
        let svc = test_service().await;

        let w1 = make_work(
            "101",
            "Brass Ferry",
            "Alice",
            "Steampunk",
            "General Audiences",
            "English",
            true,
            5000,
            "2025-02-01",
            &["Fluff", "Slow Burn"],
            false,
        );
        let w2 = make_work(
            "102",
            "Amber Harbor",
            "Bob",
            "Steampunk",
            "Teen And Up Audiences",
            "Portuguese",
            false,
            12000,
            "2025-03-01",
            &["Angst", "Fluff"],
            false,
        );
        let w3 = make_work(
            "103",
            "Secret Vault",
            "Alice",
            "Mystery",
            "Mature",
            "English",
            true,
            8000,
            "2025-04-01",
            &["Restricted Tag"],
            true,
        );

        svc.save_work_to_db(&w1).await.unwrap();
        svc.save_work_to_db(&w2).await.unwrap();
        svc.save_work_to_db(&w3).await.unwrap();

        // Grant account 1 access to restricted work 103; account 2 has no access.
        sqlx::query(
            "INSERT INTO ao3_restricted_access (account_id, work_id, verified_at) VALUES (1, '103', 100)",
        )
        .execute(svc.db().pool())
        .await
        .unwrap();

        // Anonymous & account 2 see only 2 public works.
        let (anon_works, anon_total) = svc
            .list_cached_works_filtered(None, &CachedWorksFilter::default())
            .await
            .unwrap();
        assert_eq!(anon_total, 2);
        assert_eq!(anon_works.len(), 2);

        let (acct2_works, acct2_total) = svc
            .list_cached_works_filtered(Some(2), &CachedWorksFilter::default())
            .await
            .unwrap();
        assert_eq!(acct2_total, 2);
        assert!(acct2_works.iter().all(|w| !w.restricted));

        // Account 1 sees all 3 works.
        let (acct1_works, acct1_total) = svc
            .list_cached_works_filtered(Some(1), &CachedWorksFilter::default())
            .await
            .unwrap();
        assert_eq!(acct1_total, 3);
        assert_eq!(acct1_works.len(), 3);

        // Facets for account 2 omit restricted work tags/fandoms.
        let facets2 = svc.cached_library_facets(Some(2)).await.unwrap();
        assert_eq!(facets2.fandoms.len(), 1);
        assert_eq!(facets2.fandoms[0].name, "Steampunk");
        assert_eq!(facets2.fandoms[0].count, Some(2));
        assert!(facets2.tags.iter().all(|t| t.name != "Restricted Tag"));
        assert_eq!(facets2.tags[0].name, "Fluff");
        assert_eq!(facets2.tags[0].count, Some(2));

        // Facets for account 1 include Mystery & Restricted Tag.
        let facets1 = svc.cached_library_facets(Some(1)).await.unwrap();
        assert!(facets1.fandoms.iter().any(|f| f.name == "Mystery"));
        assert!(facets1.tags.iter().any(|t| t.name == "Restricted Tag"));

        // Multi-facet filter + sort + pagination.
        let (filtered, total) = svc
            .list_cached_works_filtered(
                Some(1),
                &CachedWorksFilter {
                    fandom: Some("steampunk".into()),
                    tag: Some("fluff".into()),
                    complete: Some(true),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(total, 1);
        assert_eq!(filtered[0].work_id, "101");

        // Sort by words DESC with limit=1, page=2.
        let (page2, total_all) = svc
            .list_cached_works_filtered(
                Some(1),
                &CachedWorksFilter {
                    sort: Some("words".into()),
                    page: 2,
                    limit: 1,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(total_all, 3);
        assert_eq!(page2.len(), 1);
        assert_eq!(page2[0].work_id, "103"); // 12000 -> 8000 -> 5000

        // FTS query filter.
        let (fts_hits, fts_total) = svc
            .list_cached_works_filtered(
                Some(2),
                &CachedWorksFilter {
                    q: Some("vault".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(fts_total, 0); // Restricted work hidden from account 2 even via FTS
        assert!(fts_hits.is_empty());

        let (fts_hits1, fts_total1) = svc
            .list_cached_works_filtered(
                Some(1),
                &CachedWorksFilter {
                    q: Some("vault".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(fts_total1, 1);
        assert_eq!(fts_hits1[0].work_id, "103");
    }
}
