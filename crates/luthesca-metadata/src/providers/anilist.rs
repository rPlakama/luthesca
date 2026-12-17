//! AniList GraphQL metadata provider (Manga & Light Novels, Tier 1 zero-config).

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

const ENDPOINT: &str = "https://graphql.anilist.co";

const SEARCH_QUERY: &str = r#"
query ($search: String, $formats: [MediaFormat]) {
  Page(page: 1, perPage: 8) {
    media(search: $search, type: MANGA, format_in: $formats, sort: SEARCH_MATCH) {
      id
      idMal
      siteUrl
      format
      status
      chapters
      startDate { year }
      title { romaji english native }
      synonyms
      description(asHtml: false)
      genres
      tags { name isMediaSpoiler rank }
      coverImage { extraLarge large }
      staff(perPage: 10) {
        edges {
          role
          node { name { full } }
        }
      }
    }
  }
}
"#;

const BY_ID_QUERY: &str = r#"
query ($id: Int) {
  Media(id: $id, type: MANGA) {
    id
    idMal
    siteUrl
    format
    status
    chapters
    startDate { year }
    title { romaji english native }
    synonyms
    description(asHtml: false)
    genres
    tags { name isMediaSpoiler rank }
    coverImage { extraLarge large }
    staff(perPage: 10) {
      edges {
        role
        node { name { full } }
      }
    }
  }
}
"#;

/// AniList GraphQL provider.
pub struct AnilistProvider {
    ctx: ProviderContext,
}

impl AnilistProvider {
    #[must_use]
    pub fn new(ctx: ProviderContext) -> Self {
        Self { ctx }
    }

    async fn post_graphql(&self, payload: serde_json::Value) -> Result<serde_json::Value> {
        self.ctx
            .governor
            .acquire(ProviderId::Anilist, false)
            .await?;
        let resp = self
            .ctx
            .client
            .post(ENDPOINT)
            .json(&payload)
            .send()
            .await
            .map_err(|e| {
                self.ctx
                    .governor
                    .record_error(ProviderId::Anilist, e.to_string());
                MetadataError::Http {
                    provider: ProviderId::Anilist.as_str(),
                    message: e.to_string(),
                }
            })?;

        let status = resp.status().as_u16();
        self.ctx
            .governor
            .observe_response(ProviderId::Anilist, status, resp.headers());
        if status == 429 || status == 503 {
            return Err(MetadataError::RateLimited {
                provider: ProviderId::Anilist.as_str(),
                retry_after_secs: 30,
            });
        }
        if status == 404 {
            return Err(MetadataError::NotFound {
                provider: ProviderId::Anilist.as_str(),
            });
        }
        if !(200..300).contains(&status) {
            return Err(MetadataError::HttpStatus {
                provider: ProviderId::Anilist.as_str(),
                status,
            });
        }
        resp.json::<serde_json::Value>()
            .await
            .map_err(|e| MetadataError::Parse {
                provider: ProviderId::Anilist.as_str(),
                message: e.to_string(),
            })
    }
}

#[async_trait]
impl MetadataProvider for AnilistProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Anilist
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            media_kinds: &[MediaKind::Manga, MediaKind::Novel],
            supports_isbn: false,
            requires_api_key: false,
            max_requests_per_min: 25,
        }
    }

    async fn search(&self, query: &MatchQuery) -> Result<Vec<MetadataCandidate>> {
        let formats: &[&str] = match query.media_kind {
            Some(MediaKind::Novel) => &["NOVEL"],
            Some(MediaKind::Manga) => &["MANGA", "ONE_SHOT"],
            Some(MediaKind::Book) | None => &["MANGA", "ONE_SHOT", "NOVEL"],
        };
        let body = json!({
            "query": SEARCH_QUERY,
            "variables": {
                "search": query.title.trim(),
                "formats": formats,
            }
        });
        let raw = self.post_graphql(body).await?;
        let parsed: SearchEnvelope =
            serde_json::from_value(raw).map_err(|e| MetadataError::Parse {
                provider: ProviderId::Anilist.as_str(),
                message: e.to_string(),
            })?;
        Ok(parsed
            .data
            .and_then(|d| d.page)
            .map(|p| p.media.into_iter().map(convert_media).collect())
            .unwrap_or_default())
    }

    async fn get_by_id(&self, external_id: &str) -> Result<Option<MetadataCandidate>> {
        let Ok(id_num) = external_id.trim().parse::<i64>() else {
            return Ok(None);
        };
        let body = json!({
            "query": BY_ID_QUERY,
            "variables": { "id": id_num }
        });
        let raw = match self.post_graphql(body).await {
            Ok(v) => v,
            Err(MetadataError::NotFound { .. }) => return Ok(None),
            Err(e) => return Err(e),
        };
        let parsed: SingleEnvelope =
            serde_json::from_value(raw).map_err(|e| MetadataError::Parse {
                provider: ProviderId::Anilist.as_str(),
                message: e.to_string(),
            })?;
        Ok(parsed.data.and_then(|d| d.media).map(convert_media))
    }

    async fn ping(&self) -> ProviderHealth {
        let started = Instant::now();
        let res = self
            .post_graphql(json!({ "query": "query { Media(id: 30002, type: MANGA) { id } }" }))
            .await
            .map(|_| ());
        health_from_probe(ProviderId::Anilist, started, res)
    }
}

#[derive(Debug, Deserialize)]
struct SearchEnvelope {
    data: Option<SearchData>,
}

#[derive(Debug, Deserialize)]
struct SearchData {
    #[serde(rename = "Page")]
    page: Option<SearchPage>,
}

#[derive(Debug, Deserialize)]
struct SearchPage {
    #[serde(default)]
    media: Vec<AlMedia>,
}

#[derive(Debug, Deserialize)]
struct SingleEnvelope {
    data: Option<SingleData>,
}

#[derive(Debug, Deserialize)]
struct SingleData {
    #[serde(rename = "Media")]
    media: Option<AlMedia>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AlMedia {
    id: i64,
    id_mal: Option<i64>,
    site_url: Option<String>,
    format: Option<String>,
    status: Option<String>,
    chapters: Option<u32>,
    start_date: Option<AlDate>,
    title: Option<AlTitle>,
    #[serde(default)]
    synonyms: Vec<String>,
    description: Option<String>,
    #[serde(default)]
    genres: Vec<String>,
    #[serde(default)]
    tags: Vec<AlTag>,
    cover_image: Option<AlCover>,
    staff: Option<AlStaffConnection>,
}

#[derive(Debug, Deserialize)]
struct AlDate {
    year: Option<i32>,
}

#[derive(Debug, Deserialize)]
struct AlTitle {
    romaji: Option<String>,
    english: Option<String>,
    native: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AlTag {
    name: String,
    #[serde(default)]
    is_media_spoiler: bool,
    #[serde(default)]
    rank: Option<i32>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AlCover {
    extra_large: Option<String>,
    large: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AlStaffConnection {
    #[serde(default)]
    edges: Vec<AlStaffEdge>,
}

#[derive(Debug, Deserialize)]
struct AlStaffEdge {
    role: Option<String>,
    node: Option<AlStaffNode>,
}

#[derive(Debug, Deserialize)]
struct AlStaffNode {
    name: Option<AlStaffName>,
}

#[derive(Debug, Deserialize)]
struct AlStaffName {
    full: Option<String>,
}

fn convert_media(m: AlMedia) -> MetadataCandidate {
    let mut alt_titles = Vec::new();
    let title = if let Some(t) = &m.title {
        let primary = t
            .english
            .clone()
            .or_else(|| t.romaji.clone())
            .or_else(|| t.native.clone())
            .unwrap_or_else(|| format!("AniList #{}", m.id));
        for cand in [&t.english, &t.romaji, &t.native] {
            if let Some(s) = cand
                && s != &primary
                && !s.trim().is_empty()
                && !alt_titles.contains(s)
            {
                alt_titles.push(s.clone());
            }
        }
        primary
    } else {
        format!("AniList #{}", m.id)
    };
    for syn in m.synonyms {
        let s = syn.trim();
        if !s.is_empty() && s != title && !alt_titles.iter().any(|a| a == s) {
            alt_titles.push(s.to_owned());
        }
    }

    let mut author = None;
    let mut artists = Vec::new();
    if let Some(staff) = m.staff {
        for edge in staff.edges {
            let Some(name) = edge
                .node
                .and_then(|n| n.name)
                .and_then(|n| n.full)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let role = edge.role.unwrap_or_default().to_ascii_lowercase();
            if (role.contains("story") || role.contains("original creator")) && author.is_none() {
                author = Some(name.clone());
            }
            if role.contains("art") && !artists.contains(&name) {
                artists.push(name);
            }
        }
    }

    let mut tags: Vec<TagItem> = m
        .genres
        .into_iter()
        .filter(|g| !g.trim().is_empty())
        .map(TagItem::genre)
        .collect();
    for tag in m.tags {
        if !tag.is_media_spoiler && tag.rank.unwrap_or(60) >= 60 && !tag.name.trim().is_empty() {
            tags.push(TagItem::theme(tag.name));
        }
    }

    let status = m.status.as_deref().map(|s| match s {
        "RELEASING" => PublicationStatus::Ongoing,
        "FINISHED" => PublicationStatus::Completed,
        "HIATUS" => PublicationStatus::Hiatus,
        "CANCELLED" => PublicationStatus::Cancelled,
        _ => PublicationStatus::Unknown,
    });

    let format_hint = m.format.as_deref().map(|f| match f {
        "NOVEL" => "novel".to_owned(),
        "ONE_SHOT" => "one_shot".to_owned(),
        _ => "manga".to_owned(),
    });

    let cover_url = m.cover_image.and_then(|c| c.extra_large.or(c.large));
    let mut external_ids = vec![ExternalId {
        provider: ProviderId::Anilist.as_str().to_owned(),
        external_id: m.id.to_string(),
        url: m
            .site_url
            .clone()
            .or_else(|| Some(format!("https://anilist.co/manga/{}", m.id))),
    }];
    if let Some(mal) = m.id_mal {
        external_ids.push(ExternalId {
            provider: "mal".to_owned(),
            external_id: mal.to_string(),
            url: Some(format!("https://myanimelist.net/manga/{mal}")),
        });
    }

    MetadataCandidate {
        provider: ProviderId::Anilist,
        external_id: m.id.to_string(),
        url: m
            .site_url
            .or_else(|| Some(format!("https://anilist.co/manga/{}", m.id))),
        title,
        alt_titles,
        author,
        artists,
        summary: m.description.as_deref().and_then(clean_description),
        tags,
        status,
        release_year: m.start_date.and_then(|d| d.year),
        chapter_count: m.chapters,
        cover_url,
        format_hint,
        external_ids,
        confidence: 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_anilist_response_fixture() {
        let fixture = json!({
            "data": {
                "Media": {
                    "id": 30002,
                    "idMal": 2,
                    "siteUrl": "https://anilist.co/manga/30002",
                    "format": "MANGA",
                    "status": "RELEASING",
                    "startDate": { "year": 1989 },
                    "title": { "romaji": "Berserk", "english": "Berserk", "native": "ベルセルク" },
                    "synonyms": ["Berserk: The Prototype"],
                    "description": "Guts, a former mercenary.<br><br><i>Dark fantasy.</i>",
                    "genres": ["Action", "Dark Fantasy"],
                    "tags": [
                        { "name": "Demons", "isMediaSpoiler": false, "rank": 92 },
                        { "name": "Secret Ending", "isMediaSpoiler": true, "rank": 95 }
                    ],
                    "coverImage": { "extraLarge": "https://s4.anilist.co/cover.jpg" },
                    "staff": {
                        "edges": [
                            { "role": "Story & Art", "node": { "name": { "full": "Kentaro Miura" } } }
                        ]
                    }
                }
            }
        });
        let env: SingleEnvelope = serde_json::from_value(fixture).expect("decode");
        let cand = convert_media(env.data.expect("data").media.expect("media"));
        assert_eq!(cand.title, "Berserk");
        assert_eq!(cand.author.as_deref(), Some("Kentaro Miura"));
        assert_eq!(cand.release_year, Some(1989));
        assert_eq!(cand.status, Some(PublicationStatus::Ongoing));
        assert!(cand.tags.iter().any(|t| t.name == "Demons"));
        assert!(!cand.tags.iter().any(|t| t.name == "Secret Ending"));
        assert!(
            cand.external_ids
                .iter()
                .any(|e| e.provider == "mal" && e.external_id == "2")
        );
    }
}
