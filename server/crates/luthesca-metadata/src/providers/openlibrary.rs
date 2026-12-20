//! Open Library REST metadata provider (Books & Novels, Tier 1 zero-config).
//!
//! Uses `cover_i` numeric cover IDs with `?default=false` so missing covers
//! return 404 cleanly instead of a 1x1 blank GIF.

use std::time::Instant;

use async_trait::async_trait;
use serde::Deserialize;

use crate::error::{MetadataError, Result};
use crate::provider::{MetadataProvider, clean_description};
use crate::providers::{ProviderContext, health_from_probe};
use crate::types::{
    ExternalId, MatchQuery, MediaKind, MetadataCandidate, ProviderCapabilities, ProviderHealth,
    ProviderId, TagItem,
};

const BASE_URL: &str = "https://openlibrary.org";
const COVER_BASE: &str = "https://covers.openlibrary.org/b/id";

/// Open Library REST provider.
pub struct OpenlibraryProvider {
    ctx: ProviderContext,
}

impl OpenlibraryProvider {
    #[must_use]
    pub fn new(ctx: ProviderContext) -> Self {
        Self { ctx }
    }

    async fn get_json(&self, url: &str, query: &[(&str, &str)]) -> Result<serde_json::Value> {
        self.ctx
            .governor
            .acquire(ProviderId::Openlibrary, false)
            .await?;
        let resp = self
            .ctx
            .client
            .get(url)
            .query(query)
            .send()
            .await
            .map_err(|e| {
                self.ctx
                    .governor
                    .record_error(ProviderId::Openlibrary, e.to_string());
                MetadataError::Http {
                    provider: ProviderId::Openlibrary.as_str(),
                    message: e.to_string(),
                }
            })?;
        let status = resp.status().as_u16();
        self.ctx
            .governor
            .observe_response(ProviderId::Openlibrary, status, resp.headers());
        if status == 429 || status == 503 {
            return Err(MetadataError::RateLimited {
                provider: ProviderId::Openlibrary.as_str(),
                retry_after_secs: 30,
            });
        }
        if status == 404 {
            return Err(MetadataError::NotFound {
                provider: ProviderId::Openlibrary.as_str(),
            });
        }
        if !(200..300).contains(&status) {
            return Err(MetadataError::HttpStatus {
                provider: ProviderId::Openlibrary.as_str(),
                status,
            });
        }
        resp.json::<serde_json::Value>()
            .await
            .map_err(|e| MetadataError::Parse {
                provider: ProviderId::Openlibrary.as_str(),
                message: e.to_string(),
            })
    }

    async fn fetch_work_detail(&self, work_olid: &str) -> Result<Option<OlWorkDetail>> {
        let key = work_olid.trim_start_matches("/works/");
        let raw = match self
            .get_json(&format!("{BASE_URL}/works/{key}.json"), &[])
            .await
        {
            Ok(v) => v,
            Err(MetadataError::NotFound { .. }) => return Ok(None),
            Err(e) => return Err(e),
        };
        let detail: OlWorkDetail =
            serde_json::from_value(raw).map_err(|e| MetadataError::Parse {
                provider: ProviderId::Openlibrary.as_str(),
                message: e.to_string(),
            })?;
        Ok(Some(detail))
    }
}

#[async_trait]
impl MetadataProvider for OpenlibraryProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Openlibrary
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            media_kinds: &[MediaKind::Book, MediaKind::Novel],
            supports_isbn: true,
            requires_api_key: false,
            max_requests_per_min: 90,
        }
    }

    async fn search(&self, query: &MatchQuery) -> Result<Vec<MetadataCandidate>> {
        let mut params = vec![
            ("title", query.title.trim()),
            ("limit", "8"),
            (
                "fields",
                "key,title,author_name,first_publish_year,cover_i,subject",
            ),
        ];
        let author_owned = query.author.clone().unwrap_or_default();
        if !author_owned.trim().is_empty() {
            params.push(("author", author_owned.trim()));
        }
        let raw = self
            .get_json(&format!("{BASE_URL}/search.json"), &params)
            .await?;
        let parsed: OlSearchEnvelope =
            serde_json::from_value(raw).map_err(|e| MetadataError::Parse {
                provider: ProviderId::Openlibrary.as_str(),
                message: e.to_string(),
            })?;
        Ok(parsed.docs.into_iter().map(convert_doc).collect())
    }

    async fn get_by_id(&self, external_id: &str) -> Result<Option<MetadataCandidate>> {
        let key = external_id.trim().trim_start_matches("/works/");
        if key.is_empty() {
            return Ok(None);
        }
        let Some(detail) = self.fetch_work_detail(key).await? else {
            return Ok(None);
        };
        Ok(Some(convert_work_detail(key, detail, None)))
    }

    async fn get_by_isbn(&self, isbn: &str) -> Result<Option<MetadataCandidate>> {
        let raw = match self
            .get_json(&format!("{BASE_URL}/isbn/{}.json", isbn.trim()), &[])
            .await
        {
            Ok(v) => v,
            Err(MetadataError::NotFound { .. }) => return Ok(None),
            Err(e) => return Err(e),
        };
        let edition: OlEdition = serde_json::from_value(raw).map_err(|e| MetadataError::Parse {
            provider: ProviderId::Openlibrary.as_str(),
            message: e.to_string(),
        })?;
        let work_key = edition
            .works
            .first()
            .and_then(|w| w.key.strip_prefix("/works/"))
            .map(str::to_owned);
        let edition_cover = edition.covers.first().copied();
        if let Some(work_key) = work_key
            && let Some(detail) = self.fetch_work_detail(&work_key).await?
        {
            return Ok(Some(convert_work_detail(&work_key, detail, edition_cover)));
        }

        let key = edition
            .key
            .as_deref()
            .unwrap_or(isbn)
            .trim_start_matches("/books/")
            .to_owned();
        let url = format!("{BASE_URL}/books/{key}");
        Ok(Some(MetadataCandidate {
            provider: ProviderId::Openlibrary,
            external_id: key.clone(),
            url: Some(url.clone()),
            title: edition.title.unwrap_or_else(|| isbn.to_owned()),
            alt_titles: Vec::new(),
            author: None,
            artists: Vec::new(),
            summary: extract_ol_description(&edition.description)
                .as_deref()
                .and_then(clean_description),
            tags: edition
                .subjects
                .into_iter()
                .take(12)
                .map(TagItem::genre)
                .collect(),
            status: None,
            release_year: edition
                .publish_date
                .as_deref()
                .and_then(extract_four_digit_year),
            chapter_count: None,
            cover_url: edition_cover.map(|id| format!("{COVER_BASE}/{id}-L.jpg?default=false")),
            format_hint: Some("book".to_owned()),
            external_ids: vec![ExternalId {
                provider: ProviderId::Openlibrary.as_str().to_owned(),
                external_id: key,
                url: Some(url),
            }],
            confidence: 0.0,
        }))
    }

    async fn ping(&self) -> ProviderHealth {
        let started = Instant::now();
        let res = self
            .get_json(
                &format!("{BASE_URL}/search.json"),
                &[("title", "Dune"), ("limit", "1"), ("fields", "key")],
            )
            .await
            .map(|_| ());
        health_from_probe(ProviderId::Openlibrary, started, res)
    }
}

#[derive(Debug, Deserialize)]
struct OlSearchEnvelope {
    #[serde(default)]
    docs: Vec<OlSearchDoc>,
}

#[derive(Debug, Deserialize)]
struct OlSearchDoc {
    key: String,
    title: String,
    #[serde(default)]
    author_name: Vec<String>,
    first_publish_year: Option<i32>,
    cover_i: Option<i64>,
    #[serde(default)]
    subject: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct OlEdition {
    key: Option<String>,
    title: Option<String>,
    publish_date: Option<String>,
    description: Option<serde_json::Value>,
    #[serde(default)]
    covers: Vec<i64>,
    #[serde(default)]
    subjects: Vec<String>,
    #[serde(default)]
    works: Vec<OlRef>,
}

#[derive(Debug, Deserialize)]
struct OlRef {
    key: String,
}

#[derive(Debug, Deserialize)]
struct OlWorkDetail {
    title: Option<String>,
    description: Option<serde_json::Value>,
    first_publish_date: Option<String>,
    #[serde(default)]
    covers: Vec<i64>,
    #[serde(default)]
    subjects: Vec<String>,
}

fn extract_ol_description(val: &Option<serde_json::Value>) -> Option<String> {
    match val {
        Some(serde_json::Value::String(s)) => Some(s.clone()),
        Some(serde_json::Value::Object(map)) => {
            map.get("value").and_then(|v| v.as_str()).map(str::to_owned)
        }
        _ => None,
    }
}

fn extract_four_digit_year(raw: &str) -> Option<i32> {
    for token in raw.split(|c: char| !c.is_ascii_digit()) {
        if token.len() == 4
            && let Ok(y) = token.parse::<i32>()
            && (1800..=2100).contains(&y)
        {
            return Some(y);
        }
    }
    None
}

fn convert_doc(doc: OlSearchDoc) -> MetadataCandidate {
    let id = doc.key.trim_start_matches("/works/").to_owned();
    let url = format!("{BASE_URL}/works/{id}");
    MetadataCandidate {
        provider: ProviderId::Openlibrary,
        external_id: id.clone(),
        url: Some(url.clone()),
        title: doc.title,
        alt_titles: Vec::new(),
        author: doc.author_name.into_iter().next(),
        artists: Vec::new(),
        summary: None,
        tags: doc
            .subject
            .into_iter()
            .filter(|s| s.len() <= 48)
            .take(12)
            .map(TagItem::genre)
            .collect(),
        status: None,
        release_year: doc.first_publish_year,
        chapter_count: None,
        cover_url: doc
            .cover_i
            .map(|cid| format!("{COVER_BASE}/{cid}-L.jpg?default=false")),
        format_hint: Some("book".to_owned()),
        external_ids: vec![ExternalId {
            provider: ProviderId::Openlibrary.as_str().to_owned(),
            external_id: id,
            url: Some(url),
        }],
        confidence: 0.0,
    }
}

fn convert_work_detail(
    key: &str,
    detail: OlWorkDetail,
    edition_cover: Option<i64>,
) -> MetadataCandidate {
    let url = format!("{BASE_URL}/works/{key}");
    let cover_id = edition_cover.or_else(|| detail.covers.into_iter().find(|&id| id > 0));
    MetadataCandidate {
        provider: ProviderId::Openlibrary,
        external_id: key.to_owned(),
        url: Some(url.clone()),
        title: detail.title.unwrap_or_else(|| key.to_owned()),
        alt_titles: Vec::new(),
        author: None,
        artists: Vec::new(),
        summary: extract_ol_description(&detail.description)
            .as_deref()
            .and_then(clean_description),
        tags: detail
            .subjects
            .into_iter()
            .filter(|s| s.len() <= 48)
            .take(12)
            .map(TagItem::genre)
            .collect(),
        status: None,
        release_year: detail
            .first_publish_date
            .as_deref()
            .and_then(extract_four_digit_year),
        chapter_count: None,
        cover_url: cover_id.map(|cid| format!("{COVER_BASE}/{cid}-L.jpg?default=false")),
        format_hint: Some("book".to_owned()),
        external_ids: vec![ExternalId {
            provider: ProviderId::Openlibrary.as_str().to_owned(),
            external_id: key.to_owned(),
            url: Some(url),
        }],
        confidence: 0.0,
    }
}
