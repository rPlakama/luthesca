//! MangaDex REST v5 metadata provider (Manga + cross-ID hub, Tier 1 zero-config).
//!
//! Covers are returned as `uploads.mangadex.org` URLs and MUST be downloaded
//! and cached locally by Luthesca (MangaDex forbids hotlinking).

use std::collections::HashMap;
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

const BASE_URL: &str = "https://api.mangadex.org";

/// MangaDex REST v5 provider.
pub struct MangadexProvider {
    ctx: ProviderContext,
}

impl MangadexProvider {
    #[must_use]
    pub fn new(ctx: ProviderContext) -> Self {
        Self { ctx }
    }

    async fn get_json(&self, url: &str, query: &[(&str, &str)]) -> Result<serde_json::Value> {
        self.ctx
            .governor
            .acquire(ProviderId::Mangadex, false)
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
                    .record_error(ProviderId::Mangadex, e.to_string());
                MetadataError::Http {
                    provider: ProviderId::Mangadex.as_str(),
                    message: e.to_string(),
                }
            })?;
        let status = resp.status().as_u16();
        self.ctx
            .governor
            .observe_response(ProviderId::Mangadex, status, resp.headers());
        if status == 429 || status == 503 {
            return Err(MetadataError::RateLimited {
                provider: ProviderId::Mangadex.as_str(),
                retry_after_secs: 30,
            });
        }
        if status == 404 {
            return Err(MetadataError::NotFound {
                provider: ProviderId::Mangadex.as_str(),
            });
        }
        if !(200..300).contains(&status) {
            return Err(MetadataError::HttpStatus {
                provider: ProviderId::Mangadex.as_str(),
                status,
            });
        }
        resp.json::<serde_json::Value>()
            .await
            .map_err(|e| MetadataError::Parse {
                provider: ProviderId::Mangadex.as_str(),
                message: e.to_string(),
            })
    }
}

#[async_trait]
impl MetadataProvider for MangadexProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Mangadex
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            media_kinds: &[MediaKind::Manga],
            supports_isbn: false,
            requires_api_key: false,
            max_requests_per_min: 120,
        }
    }

    async fn search(&self, query: &MatchQuery) -> Result<Vec<MetadataCandidate>> {
        let raw = self
            .get_json(
                &format!("{BASE_URL}/manga"),
                &[
                    ("title", query.title.trim()),
                    ("limit", "8"),
                    ("includes[]", "cover_art"),
                    ("includes[]", "author"),
                    ("includes[]", "artist"),
                    ("contentRating[]", "safe"),
                    ("contentRating[]", "suggestive"),
                    ("contentRating[]", "erotica"),
                ],
            )
            .await?;
        let parsed: MdListEnvelope =
            serde_json::from_value(raw).map_err(|e| MetadataError::Parse {
                provider: ProviderId::Mangadex.as_str(),
                message: e.to_string(),
            })?;
        Ok(parsed.data.into_iter().map(convert_manga).collect())
    }

    async fn get_by_id(&self, external_id: &str) -> Result<Option<MetadataCandidate>> {
        let id = external_id.trim();
        if id.is_empty() {
            return Ok(None);
        }
        let raw = match self
            .get_json(
                &format!("{BASE_URL}/manga/{id}"),
                &[
                    ("includes[]", "cover_art"),
                    ("includes[]", "author"),
                    ("includes[]", "artist"),
                ],
            )
            .await
        {
            Ok(v) => v,
            Err(MetadataError::NotFound { .. }) => return Ok(None),
            Err(e) => return Err(e),
        };
        let parsed: MdSingleEnvelope =
            serde_json::from_value(raw).map_err(|e| MetadataError::Parse {
                provider: ProviderId::Mangadex.as_str(),
                message: e.to_string(),
            })?;
        Ok(Some(convert_manga(parsed.data)))
    }

    async fn ping(&self) -> ProviderHealth {
        let started = Instant::now();
        let res = self
            .get_json(&format!("{BASE_URL}/ping"), &[])
            .await
            .map(|_| ())
            // `/ping` returns plain text `"pong"`, so Parse error means 200 OK!
            .or_else(|e| match e {
                MetadataError::Parse { .. } => Ok(()),
                other => Err(other),
            });
        health_from_probe(ProviderId::Mangadex, started, res)
    }
}

#[derive(Debug, Deserialize)]
struct MdListEnvelope {
    #[serde(default)]
    data: Vec<MdManga>,
}

#[derive(Debug, Deserialize)]
struct MdSingleEnvelope {
    data: MdManga,
}

#[derive(Debug, Deserialize)]
struct MdManga {
    id: String,
    attributes: MdAttributes,
    #[serde(default)]
    relationships: Vec<MdRelationship>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MdAttributes {
    #[serde(default)]
    title: HashMap<String, String>,
    #[serde(default)]
    alt_titles: Vec<HashMap<String, String>>,
    #[serde(default)]
    description: HashMap<String, String>,
    #[serde(default)]
    links: Option<HashMap<String, String>>,
    status: Option<String>,
    year: Option<i32>,
    last_chapter: Option<String>,
    publication_demographic: Option<String>,
    #[serde(default)]
    tags: Vec<MdTag>,
}

#[derive(Debug, Deserialize)]
struct MdTag {
    attributes: MdTagAttrs,
}

#[derive(Debug, Deserialize)]
struct MdTagAttrs {
    #[serde(default)]
    name: HashMap<String, String>,
    group: Option<String>,
}

#[derive(Debug, Deserialize)]
struct MdRelationship {
    #[serde(rename = "type")]
    kind: String,
    attributes: Option<serde_json::Value>,
}

fn pick_lang(map: &HashMap<String, String>) -> Option<String> {
    for key in ["en", "ja-ro", "ja"] {
        if let Some(val) = map.get(key)
            && !val.trim().is_empty()
        {
            return Some(val.trim().to_owned());
        }
    }
    map.values()
        .find(|v| !v.trim().is_empty())
        .map(|v| v.trim().to_owned())
}

fn convert_manga(m: MdManga) -> MetadataCandidate {
    let title = pick_lang(&m.attributes.title).unwrap_or_else(|| m.id.clone());
    let mut alt_titles = Vec::new();
    for val in m.attributes.title.values() {
        let v = val.trim();
        if !v.is_empty() && v != title && !alt_titles.iter().any(|a| a == v) {
            alt_titles.push(v.to_owned());
        }
    }
    for alt_map in &m.attributes.alt_titles {
        for val in alt_map.values() {
            let v = val.trim();
            if !v.is_empty() && v != title && !alt_titles.iter().any(|a| a == v) {
                alt_titles.push(v.to_owned());
            }
        }
    }

    let mut author = None;
    let mut artists = Vec::new();
    let mut cover_file = None;
    for rel in &m.relationships {
        let Some(attrs) = &rel.attributes else {
            continue;
        };
        match rel.kind.as_str() {
            "author" => {
                if author.is_none()
                    && let Some(name) = attrs.get("name").and_then(|v| v.as_str())
                {
                    author = Some(name.trim().to_owned());
                }
            }
            "artist" => {
                if let Some(name) = attrs.get("name").and_then(|v| v.as_str()) {
                    let s = name.trim().to_owned();
                    if !s.is_empty() && !artists.contains(&s) {
                        artists.push(s);
                    }
                }
            }
            "cover_art" => {
                if cover_file.is_none()
                    && let Some(fname) = attrs.get("fileName").and_then(|v| v.as_str())
                {
                    cover_file = Some(fname.trim().to_owned());
                }
            }
            _ => {}
        }
    }

    let cover_url = cover_file.map(|fname| {
        format!(
            "https://uploads.mangadex.org/covers/{}/{fname}.512.jpg",
            m.id
        )
    });

    let mut tags = Vec::new();
    if let Some(demo) = m.attributes.publication_demographic.as_deref()
        && !demo.trim().is_empty()
    {
        tags.push(TagItem::demographic(demo.trim()));
    }
    for tag in &m.attributes.tags {
        if let Some(name) = pick_lang(&tag.attributes.name) {
            let kind = match tag.attributes.group.as_deref() {
                Some("genre") => "genre",
                Some("theme" | "format") => "theme",
                _ => "custom",
            };
            tags.push(TagItem {
                kind: kind.to_owned(),
                name,
            });
        }
    }

    let status = m.attributes.status.as_deref().map(|s| match s {
        "ongoing" => PublicationStatus::Ongoing,
        "completed" => PublicationStatus::Completed,
        "hiatus" => PublicationStatus::Hiatus,
        "cancelled" => PublicationStatus::Cancelled,
        _ => PublicationStatus::Unknown,
    });

    let mut external_ids = vec![ExternalId {
        provider: ProviderId::Mangadex.as_str().to_owned(),
        external_id: m.id.clone(),
        url: Some(format!("https://mangadex.org/title/{}", m.id)),
    }];
    if let Some(links) = m.attributes.links {
        if let Some(al) = links.get("al") {
            external_ids.push(ExternalId {
                provider: ProviderId::Anilist.as_str().to_owned(),
                external_id: al.clone(),
                url: Some(format!("https://anilist.co/manga/{al}")),
            });
        }
        if let Some(mal) = links.get("mal") {
            external_ids.push(ExternalId {
                provider: "mal".to_owned(),
                external_id: mal.clone(),
                url: Some(format!("https://myanimelist.net/manga/{mal}")),
            });
        }
        if let Some(mu) = links.get("mu") {
            external_ids.push(ExternalId {
                provider: ProviderId::Mangaupdates.as_str().to_owned(),
                external_id: mu.clone(),
                url: Some(format!("https://www.mangaupdates.com/series/{mu}")),
            });
        }
    }

    MetadataCandidate {
        provider: ProviderId::Mangadex,
        external_id: m.id.clone(),
        url: Some(format!("https://mangadex.org/title/{}", m.id)),
        title,
        alt_titles,
        author,
        artists,
        summary: pick_lang(&m.attributes.description)
            .as_deref()
            .and_then(clean_description),
        tags,
        status,
        release_year: m.attributes.year,
        chapter_count: m
            .attributes
            .last_chapter
            .as_deref()
            .and_then(|raw| raw.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v > 0.0)
            .map(|v| v.floor() as u32),
        cover_url,
        format_hint: Some("manga".to_owned()),
        external_ids,
        confidence: 0.0,
    }
}
