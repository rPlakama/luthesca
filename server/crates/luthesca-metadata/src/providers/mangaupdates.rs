//! MangaUpdates (Baka-Updates) REST v1 provider (Manga/Manhwa/Manhua/Novels, Tier 1).

use std::time::Instant;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::json;

use crate::error::{MetadataError, Result};
use crate::provider::{MetadataProvider, clean_description};
use crate::providers::{ProviderContext, health_from_probe};
use crate::types::{
    ExternalId, MatchQuery, MediaKind, MetadataCandidate, ProviderCapabilities, ProviderHealth,
    ProviderId, PublicationStatus, TagItem,
};

const BASE_URL: &str = "https://api.mangaupdates.com/v1";

/// MangaUpdates REST v1 provider.
pub struct MangaupdatesProvider {
    ctx: ProviderContext,
}

impl MangaupdatesProvider {
    #[must_use]
    pub fn new(ctx: ProviderContext) -> Self {
        Self { ctx }
    }

    async fn send_req(&self, req: reqwest::RequestBuilder) -> Result<serde_json::Value> {
        self.ctx
            .governor
            .acquire(ProviderId::Mangaupdates, false)
            .await?;
        let resp = req.send().await.map_err(|e| {
            self.ctx
                .governor
                .record_error(ProviderId::Mangaupdates, e.to_string());
            MetadataError::Http {
                provider: ProviderId::Mangaupdates.as_str(),
                message: e.to_string(),
            }
        })?;
        let status = resp.status().as_u16();
        self.ctx
            .governor
            .observe_response(ProviderId::Mangaupdates, status, resp.headers());
        if status == 429 || status == 503 {
            return Err(MetadataError::RateLimited {
                provider: ProviderId::Mangaupdates.as_str(),
                retry_after_secs: 30,
            });
        }
        if status == 404 {
            return Err(MetadataError::NotFound {
                provider: ProviderId::Mangaupdates.as_str(),
            });
        }
        if !(200..300).contains(&status) {
            return Err(MetadataError::HttpStatus {
                provider: ProviderId::Mangaupdates.as_str(),
                status,
            });
        }
        resp.json::<serde_json::Value>()
            .await
            .map_err(|e| MetadataError::Parse {
                provider: ProviderId::Mangaupdates.as_str(),
                message: e.to_string(),
            })
    }
}

#[async_trait]
impl MetadataProvider for MangaupdatesProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Mangaupdates
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            media_kinds: &[MediaKind::Manga, MediaKind::Novel],
            supports_isbn: false,
            requires_api_key: false,
            max_requests_per_min: 60,
        }
    }

    async fn search(&self, query: &MatchQuery) -> Result<Vec<MetadataCandidate>> {
        let mut payload = json!({
            "search": query.title.trim(),
            "perpage": 8,
            "page": 1,
        });
        if let Some(MediaKind::Novel) = query.media_kind {
            payload["type"] = json!(["Novel"]);
        }
        let raw = self
            .send_req(
                self.ctx
                    .client
                    .post(format!("{BASE_URL}/series/search"))
                    .json(&payload),
            )
            .await?;
        let parsed: MuSearchEnvelope =
            serde_json::from_value(raw).map_err(|e| MetadataError::Parse {
                provider: ProviderId::Mangaupdates.as_str(),
                message: e.to_string(),
            })?;
        Ok(parsed
            .results
            .into_iter()
            .filter_map(|r| r.record)
            .map(convert_record)
            .collect())
    }

    async fn get_by_id(&self, external_id: &str) -> Result<Option<MetadataCandidate>> {
        let id = external_id.trim();
        if id.is_empty() {
            return Ok(None);
        }
        let raw = match self
            .send_req(self.ctx.client.get(format!("{BASE_URL}/series/{id}")))
            .await
        {
            Ok(v) => v,
            Err(MetadataError::NotFound { .. }) => return Ok(None),
            Err(e) => return Err(e),
        };
        let record: MuRecord = serde_json::from_value(raw).map_err(|e| MetadataError::Parse {
            provider: ProviderId::Mangaupdates.as_str(),
            message: e.to_string(),
        })?;
        Ok(Some(convert_record(record)))
    }

    async fn ping(&self) -> ProviderHealth {
        let started = Instant::now();
        let res = self
            .send_req(
                self.ctx
                    .client
                    .post(format!("{BASE_URL}/series/search"))
                    .json(&json!({ "search": "Berserk", "perpage": 1, "page": 1 })),
            )
            .await
            .map(|_| ());
        health_from_probe(ProviderId::Mangaupdates, started, res)
    }
}

#[derive(Debug, Deserialize)]
struct MuSearchEnvelope {
    #[serde(default)]
    results: Vec<MuSearchHit>,
}

#[derive(Debug, Deserialize)]
struct MuSearchHit {
    record: Option<MuRecord>,
}

#[derive(Debug, Deserialize)]
struct MuRecord {
    series_id: i64,
    title: String,
    url: Option<String>,
    description: Option<String>,
    #[serde(rename = "type")]
    media_type: Option<String>,
    year: Option<String>,
    image: Option<MuImage>,
    #[serde(default)]
    associated: Vec<MuAssoc>,
    #[serde(default)]
    genres: Vec<MuGenre>,
    #[serde(default)]
    categories: Vec<MuCategory>,
    #[serde(default)]
    authors: Vec<MuAuthor>,
    completed: Option<bool>,
    latest_chapter: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct MuImage {
    url: Option<MuImageUrl>,
}

#[derive(Debug, Deserialize)]
struct MuImageUrl {
    original: Option<String>,
    thumb: Option<String>,
}

#[derive(Debug, Deserialize)]
struct MuAssoc {
    title: String,
}

#[derive(Debug, Deserialize)]
struct MuGenre {
    genre: String,
}

#[derive(Debug, Deserialize)]
struct MuCategory {
    category: String,
}

#[derive(Debug, Deserialize)]
struct MuAuthor {
    name: String,
    #[serde(rename = "type")]
    role: Option<String>,
}

fn convert_record(r: MuRecord) -> MetadataCandidate {
    let mut author = None;
    let mut artists = Vec::new();
    for a in r.authors {
        let role = a.role.unwrap_or_default().to_ascii_lowercase();
        if role.contains("artist") {
            if !artists.contains(&a.name) {
                artists.push(a.name);
            }
        } else if author.is_none() {
            author = Some(a.name);
        }
    }

    let mut tags: Vec<TagItem> = r
        .genres
        .into_iter()
        .filter(|g| !g.genre.trim().is_empty())
        .map(|g| TagItem::genre(g.genre))
        .collect();
    for cat in r.categories.into_iter().take(12) {
        if !cat.category.trim().is_empty() {
            tags.push(TagItem::theme(cat.category));
        }
    }

    let release_year = r
        .year
        .as_deref()
        .and_then(|y| y.trim().get(..4))
        .and_then(|y| y.parse::<i32>().ok());

    let status = r.completed.map(|done| {
        if done {
            PublicationStatus::Completed
        } else {
            PublicationStatus::Ongoing
        }
    });

    let format_hint = r.media_type.as_deref().map(|t| {
        let lower = t.to_ascii_lowercase();
        if lower.contains("novel") {
            "novel".to_owned()
        } else {
            lower
        }
    });

    let cover_url = r
        .image
        .and_then(|i| i.url)
        .and_then(|u| u.original.or(u.thumb));

    let id_str = r.series_id.to_string();
    let url = r
        .url
        .or_else(|| Some(format!("https://www.mangaupdates.com/series/{id_str}")));

    MetadataCandidate {
        provider: ProviderId::Mangaupdates,
        external_id: id_str.clone(),
        url: url.clone(),
        title: r.title,
        alt_titles: r.associated.into_iter().map(|a| a.title).collect(),
        author,
        artists,
        summary: r.description.as_deref().and_then(clean_description),
        tags,
        status,
        release_year,
        chapter_count: r.latest_chapter,
        cover_url,
        format_hint,
        external_ids: vec![ExternalId {
            provider: ProviderId::Mangaupdates.as_str().to_owned(),
            external_id: id_str,
            url,
        }],
        confidence: 0.0,
    }
}
