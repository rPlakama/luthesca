//! RanobeDB REST v0 metadata provider (Light Novels + ISBN, Tier 1 zero-config).

use std::time::Instant;

use async_trait::async_trait;
use serde::Deserialize;

use crate::error::{MetadataError, Result};
use crate::provider::{MetadataProvider, clean_description};
use crate::providers::{ProviderContext, health_from_probe};
use crate::types::{
    ExternalId, MatchQuery, MediaKind, MetadataCandidate, ProviderCapabilities, ProviderHealth,
    ProviderId, PublicationStatus, TagItem,
};

const BASE_URL: &str = "https://ranobedb.org/api/v0";
const IMAGE_BASE: &str = "https://images.ranobedb.org";

/// RanobeDB REST v0 provider.
pub struct RanobedbProvider {
    ctx: ProviderContext,
}

impl RanobedbProvider {
    #[must_use]
    pub fn new(ctx: ProviderContext) -> Self {
        Self { ctx }
    }

    async fn get_json(&self, url: &str, query: &[(&str, &str)]) -> Result<serde_json::Value> {
        self.ctx
            .governor
            .acquire(ProviderId::Ranobedb, false)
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
                    .record_error(ProviderId::Ranobedb, e.to_string());
                MetadataError::Http {
                    provider: ProviderId::Ranobedb.as_str(),
                    message: e.to_string(),
                }
            })?;
        let status = resp.status().as_u16();
        self.ctx
            .governor
            .observe_response(ProviderId::Ranobedb, status, resp.headers());
        if status == 429 || status == 503 {
            return Err(MetadataError::RateLimited {
                provider: ProviderId::Ranobedb.as_str(),
                retry_after_secs: 30,
            });
        }
        if status == 404 {
            return Err(MetadataError::NotFound {
                provider: ProviderId::Ranobedb.as_str(),
            });
        }
        if !(200..300).contains(&status) {
            return Err(MetadataError::HttpStatus {
                provider: ProviderId::Ranobedb.as_str(),
                status,
            });
        }
        resp.json::<serde_json::Value>()
            .await
            .map_err(|e| MetadataError::Parse {
                provider: ProviderId::Ranobedb.as_str(),
                message: e.to_string(),
            })
    }
}

#[async_trait]
impl MetadataProvider for RanobedbProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Ranobedb
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            media_kinds: &[MediaKind::Novel],
            supports_isbn: true,
            requires_api_key: false,
            max_requests_per_min: 45,
        }
    }

    async fn search(&self, query: &MatchQuery) -> Result<Vec<MetadataCandidate>> {
        let raw = self
            .get_json(
                &format!("{BASE_URL}/series"),
                &[("q", query.title.trim()), ("limit", "8")],
            )
            .await?;
        let parsed: RdbSeriesList =
            serde_json::from_value(raw).map_err(|e| MetadataError::Parse {
                provider: ProviderId::Ranobedb.as_str(),
                message: e.to_string(),
            })?;
        Ok(parsed.series.into_iter().map(convert_series).collect())
    }

    async fn get_by_id(&self, external_id: &str) -> Result<Option<MetadataCandidate>> {
        let id = external_id.trim();
        if id.is_empty() {
            return Ok(None);
        }
        let raw = match self.get_json(&format!("{BASE_URL}/series/{id}"), &[]).await {
            Ok(v) => v,
            Err(MetadataError::NotFound { .. }) => return Ok(None),
            Err(e) => return Err(e),
        };
        let parsed: RdbSeriesSingle =
            serde_json::from_value(raw).map_err(|e| MetadataError::Parse {
                provider: ProviderId::Ranobedb.as_str(),
                message: e.to_string(),
            })?;
        Ok(parsed.series.map(convert_series))
    }

    async fn get_by_isbn(&self, isbn: &str) -> Result<Option<MetadataCandidate>> {
        let raw = match self
            .get_json(
                &format!("{BASE_URL}/books"),
                &[("q", isbn.trim()), ("limit", "1")],
            )
            .await
        {
            Ok(v) => v,
            Err(MetadataError::NotFound { .. }) => return Ok(None),
            Err(e) => return Err(e),
        };
        let series_id = raw
            .get("books")
            .and_then(|v| v.as_array())
            .and_then(|arr| arr.first())
            .and_then(|b| b.get("series"))
            .and_then(|s| s.get("id"))
            .and_then(serde_json::Value::as_i64);
        match series_id {
            Some(id) => self.get_by_id(&id.to_string()).await,
            None => Ok(None),
        }
    }

    async fn ping(&self) -> ProviderHealth {
        let started = Instant::now();
        let res = self
            .get_json(&format!("{BASE_URL}/series"), &[("limit", "1")])
            .await
            .map(|_| ());
        health_from_probe(ProviderId::Ranobedb, started, res)
    }
}

#[derive(Debug, Deserialize)]
struct RdbSeriesList {
    #[serde(default)]
    series: Vec<RdbSeries>,
}

#[derive(Debug, Deserialize)]
struct RdbSeriesSingle {
    series: Option<RdbSeries>,
}

#[derive(Debug, Deserialize)]
struct RdbSeries {
    id: i64,
    title: String,
    title_orig: Option<String>,
    romaji: Option<String>,
    book_description: Option<RdbDescription>,
    publication_status: Option<String>,
    start_date: Option<i64>,
    #[serde(default)]
    tags: Vec<RdbTag>,
    #[serde(default)]
    staff: Vec<RdbStaff>,
    book: Option<RdbBookCover>,
}

#[derive(Debug, Deserialize)]
struct RdbDescription {
    description: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RdbTag {
    name: String,
    ttype: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RdbStaff {
    name: Option<String>,
    romaji: Option<String>,
    role_type: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RdbBookCover {
    image: Option<RdbImage>,
}

#[derive(Debug, Deserialize)]
struct RdbImage {
    filename: Option<String>,
}

fn convert_series(s: RdbSeries) -> MetadataCandidate {
    let mut alt_titles = Vec::new();
    for cand in [s.romaji, s.title_orig].into_iter().flatten() {
        let c = cand.trim();
        if !c.is_empty() && c != s.title && !alt_titles.iter().any(|a| a == c) {
            alt_titles.push(c.to_owned());
        }
    }

    let mut author = None;
    let mut artists = Vec::new();
    for st in s.staff {
        let name = st
            .romaji
            .or(st.name)
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty());
        let Some(name) = name else {
            continue;
        };
        let role = st.role_type.unwrap_or_default().to_ascii_lowercase();
        if role.contains("artist") || role.contains("illustrator") {
            if !artists.contains(&name) {
                artists.push(name);
            }
        } else if author.is_none() {
            author = Some(name);
        }
    }

    let tags: Vec<TagItem> = s
        .tags
        .into_iter()
        .filter(|t| !t.name.trim().is_empty())
        .map(|t| match t.ttype.as_deref() {
            Some("genre") => TagItem::genre(t.name),
            Some("demographic") => TagItem::demographic(t.name),
            _ => TagItem::theme(t.name),
        })
        .collect();

    let status = s.publication_status.as_deref().map(|st| match st {
        "ongoing" => PublicationStatus::Ongoing,
        "completed" => PublicationStatus::Completed,
        "hiatus" => PublicationStatus::Hiatus,
        "cancelled" | "stalled" => PublicationStatus::Cancelled,
        _ => PublicationStatus::Unknown,
    });

    // RanobeDB stores dates as YYYYMMDD integers.
    let release_year = s.start_date.and_then(|d| {
        let y = d / 10_000;
        i32::try_from(y)
            .ok()
            .filter(|&yr| (1900..=2100).contains(&yr))
    });

    let cover_url = s
        .book
        .and_then(|b| b.image)
        .and_then(|img| img.filename)
        .filter(|f| !f.trim().is_empty())
        .map(|f| format!("{IMAGE_BASE}/{f}"));

    let id_str = s.id.to_string();
    let url = format!("https://ranobedb.org/series/{id_str}");

    MetadataCandidate {
        provider: ProviderId::Ranobedb,
        external_id: id_str.clone(),
        url: Some(url.clone()),
        title: s.title,
        alt_titles,
        author,
        artists,
        summary: s
            .book_description
            .and_then(|d| d.description)
            .as_deref()
            .and_then(clean_description),
        tags,
        status,
        release_year,
        chapter_count: None,
        cover_url,
        format_hint: Some("novel".to_owned()),
        external_ids: vec![ExternalId {
            provider: ProviderId::Ranobedb.as_str().to_owned(),
            external_id: id_str,
            url: Some(url),
        }],
        confidence: 0.0,
    }
}
