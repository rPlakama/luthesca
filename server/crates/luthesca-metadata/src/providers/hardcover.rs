//! Hardcover GraphQL metadata provider (Books & Novels, Tier 2 personal API key).

use std::time::Instant;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::json;

use crate::error::{MetadataError, Result};
use crate::provider::{MetadataProvider, clean_description};
use crate::providers::{ProviderContext, health_from_probe};
use crate::types::{
    ExternalId, MatchQuery, MediaKind, MetadataCandidate, ProviderCapabilities, ProviderHealth,
    ProviderId, TagItem,
};

const ENDPOINT: &str = "https://api.hardcover.app/v1/graphql";

const SEARCH_QUERY: &str = r#"
query ($q: String!) {
  search(query: $q, query_type: "Book", per_page: 8, page: 1) {
    results
  }
}
"#;

const BY_ID_QUERY: &str = r#"
query ($id: Int!) {
  books_by_pk(id: $id) {
    id
    slug
    title
    description
    release_year
    image { url }
    cached_contributors
    cached_tags
  }
}
"#;

const BY_ISBN_QUERY: &str = r#"
query ($isbn: String!) {
  editions(where: { _or: [{ isbn_13: { _eq: $isbn } }, { isbn_10: { _eq: $isbn } }] }, limit: 1) {
    book {
      id
      slug
      title
      description
      release_year
      image { url }
      cached_contributors
      cached_tags
    }
  }
}
"#;

/// Hardcover GraphQL provider (requires user's personal API token).
pub struct HardcoverProvider {
    ctx: ProviderContext,
    api_key: Option<String>,
}

impl HardcoverProvider {
    #[must_use]
    pub fn new(ctx: ProviderContext, api_key: Option<String>) -> Self {
        let api_key = api_key
            .map(|k| k.trim().to_owned())
            .filter(|k| !k.is_empty());
        Self { ctx, api_key }
    }

    async fn post_graphql(&self, payload: serde_json::Value) -> Result<serde_json::Value> {
        let Some(token) = self.api_key.as_deref() else {
            return Err(MetadataError::NotConfigured {
                provider: ProviderId::Hardcover.as_str(),
                reason: "Hardcover API token is not set",
            });
        };
        let auth_header = if token.to_ascii_lowercase().starts_with("bearer ") {
            token.to_owned()
        } else {
            format!("Bearer {token}")
        };
        self.ctx
            .governor
            .acquire(ProviderId::Hardcover, false)
            .await?;
        let resp = self
            .ctx
            .client
            .post(ENDPOINT)
            .header(reqwest::header::AUTHORIZATION, auth_header)
            .json(&payload)
            .send()
            .await
            .map_err(|e| {
                self.ctx
                    .governor
                    .record_error(ProviderId::Hardcover, e.to_string());
                MetadataError::Http {
                    provider: ProviderId::Hardcover.as_str(),
                    message: e.to_string(),
                }
            })?;
        let status = resp.status().as_u16();
        self.ctx
            .governor
            .observe_response(ProviderId::Hardcover, status, resp.headers());
        if status == 401 || status == 403 {
            return Err(MetadataError::AuthRejected {
                provider: ProviderId::Hardcover.as_str(),
                status,
            });
        }
        if status == 429 || status == 503 {
            return Err(MetadataError::RateLimited {
                provider: ProviderId::Hardcover.as_str(),
                retry_after_secs: 30,
            });
        }
        if !(200..300).contains(&status) {
            return Err(MetadataError::HttpStatus {
                provider: ProviderId::Hardcover.as_str(),
                status,
            });
        }
        resp.json::<serde_json::Value>()
            .await
            .map_err(|e| MetadataError::Parse {
                provider: ProviderId::Hardcover.as_str(),
                message: e.to_string(),
            })
    }
}

#[async_trait]
impl MetadataProvider for HardcoverProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Hardcover
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            media_kinds: &[MediaKind::Book, MediaKind::Novel],
            supports_isbn: true,
            requires_api_key: true,
            max_requests_per_min: 50,
        }
    }

    async fn search(&self, query: &MatchQuery) -> Result<Vec<MetadataCandidate>> {
        let q = match query
            .author
            .as_deref()
            .map(str::trim)
            .filter(|a| !a.is_empty())
        {
            Some(author) => format!("{} {author}", query.title.trim()),
            None => query.title.trim().to_owned(),
        };
        let raw = self
            .post_graphql(json!({
                "query": SEARCH_QUERY,
                "variables": { "q": q }
            }))
            .await?;
        let hits = raw
            .pointer("/data/search/results/hits")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let mut out = Vec::with_capacity(hits.len());
        for hit in hits {
            let Some(doc) = hit.get("document") else {
                continue;
            };
            if let Some(cand) = convert_search_doc(doc) {
                out.push(cand);
            }
        }
        Ok(out)
    }

    async fn get_by_id(&self, external_id: &str) -> Result<Option<MetadataCandidate>> {
        let Ok(id_num) = external_id.trim().parse::<i64>() else {
            return Ok(None);
        };
        let raw = self
            .post_graphql(json!({
                "query": BY_ID_QUERY,
                "variables": { "id": id_num }
            }))
            .await?;
        let Some(book_val) = raw.pointer("/data/books_by_pk") else {
            return Ok(None);
        };
        if book_val.is_null() {
            return Ok(None);
        }
        let book: HcBook =
            serde_json::from_value(book_val.clone()).map_err(|e| MetadataError::Parse {
                provider: ProviderId::Hardcover.as_str(),
                message: e.to_string(),
            })?;
        Ok(Some(convert_book(book)))
    }

    async fn get_by_isbn(&self, isbn: &str) -> Result<Option<MetadataCandidate>> {
        let raw = self
            .post_graphql(json!({
                "query": BY_ISBN_QUERY,
                "variables": { "isbn": isbn.trim() }
            }))
            .await?;
        let Some(book_val) = raw.pointer("/data/editions/0/book") else {
            return Ok(None);
        };
        if book_val.is_null() {
            return Ok(None);
        }
        let book: HcBook =
            serde_json::from_value(book_val.clone()).map_err(|e| MetadataError::Parse {
                provider: ProviderId::Hardcover.as_str(),
                message: e.to_string(),
            })?;
        Ok(Some(convert_book(book)))
    }

    async fn ping(&self) -> ProviderHealth {
        let started = Instant::now();
        let res = self
            .post_graphql(json!({ "query": "query { me { id } }" }))
            .await
            .map(|_| ());
        health_from_probe(ProviderId::Hardcover, started, res)
    }
}

#[derive(Debug, Deserialize)]
struct HcBook {
    id: i64,
    slug: Option<String>,
    title: String,
    description: Option<String>,
    release_year: Option<i32>,
    image: Option<HcImage>,
    cached_contributors: Option<serde_json::Value>,
    cached_tags: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct HcImage {
    url: Option<String>,
}

fn convert_search_doc(doc: &serde_json::Value) -> Option<MetadataCandidate> {
    let id = doc.get("id").and_then(|v| {
        v.as_str()
            .map(str::to_owned)
            .or_else(|| v.as_i64().map(|n| n.to_string()))
    })?;
    let title = doc.get("title").and_then(|v| v.as_str())?.trim().to_owned();
    let slug = doc.get("slug").and_then(|v| v.as_str());
    let url = slug.map(|s| format!("https://hardcover.app/books/{s}"));
    let author = doc
        .get("author_names")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .and_then(|v| v.as_str())
        .map(str::to_owned);
    let cover_url = doc
        .pointer("/image/url")
        .and_then(|v| v.as_str())
        .map(str::to_owned);
    let release_year = doc
        .get("release_year")
        .and_then(serde_json::Value::as_i64)
        .and_then(|y| i32::try_from(y).ok());
    let summary = doc
        .get("description")
        .and_then(|v| v.as_str())
        .and_then(clean_description);
    let tags = doc
        .get("genres")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str())
                .map(TagItem::genre)
                .collect()
        })
        .unwrap_or_default();

    Some(MetadataCandidate {
        provider: ProviderId::Hardcover,
        external_id: id.clone(),
        url: url.clone(),
        title,
        alt_titles: Vec::new(),
        author,
        artists: Vec::new(),
        summary,
        tags,
        status: None,
        release_year,
        chapter_count: None,
        cover_url,
        format_hint: Some("book".to_owned()),
        external_ids: vec![ExternalId {
            provider: ProviderId::Hardcover.as_str().to_owned(),
            external_id: id,
            url,
        }],
        confidence: 0.0,
    })
}

fn convert_book(b: HcBook) -> MetadataCandidate {
    let id = b.id.to_string();
    let url = b.slug.map(|s| format!("https://hardcover.app/books/{s}"));
    let author = b
        .cached_contributors
        .as_ref()
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.first())
        .and_then(|c| c.pointer("/author/name").and_then(|n| n.as_str()))
        .map(str::to_owned);
    let mut tags = Vec::new();
    if let Some(obj) = b.cached_tags.as_ref().and_then(|v| v.as_object()) {
        for (group, list) in obj {
            let kind = if group.eq_ignore_ascii_case("genre") {
                "genre"
            } else {
                "theme"
            };
            if let Some(arr) = list.as_array() {
                for item in arr.iter().take(10) {
                    if let Some(name) = item.get("tag").and_then(|v| v.as_str()) {
                        tags.push(TagItem {
                            kind: kind.to_owned(),
                            name: name.to_owned(),
                        });
                    }
                }
            }
        }
    }

    MetadataCandidate {
        provider: ProviderId::Hardcover,
        external_id: id.clone(),
        url: url.clone(),
        title: b.title,
        alt_titles: Vec::new(),
        author,
        artists: Vec::new(),
        summary: b.description.as_deref().and_then(clean_description),
        tags,
        status: None,
        release_year: b.release_year,
        chapter_count: None,
        cover_url: b.image.and_then(|i| i.url),
        format_hint: Some("book".to_owned()),
        external_ids: vec![ExternalId {
            provider: ProviderId::Hardcover.as_str().to_owned(),
            external_id: id,
            url,
        }],
        confidence: 0.0,
    }
}
