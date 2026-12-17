//! Shared domain types for metadata providers, queries, candidates, and policies.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Canonical provider identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderId {
    Anilist,
    Mangadex,
    Mangaupdates,
    Ranobedb,
    Openlibrary,
    Hardcover,
}

impl ProviderId {
    /// Every supported provider in Wave 1, in stable display order.
    pub const ALL: &'static [Self] = &[
        Self::Anilist,
        Self::Mangadex,
        Self::Mangaupdates,
        Self::Ranobedb,
        Self::Openlibrary,
        Self::Hardcover,
    ];

    /// Stable lowercase wire identifier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Anilist => "anilist",
            Self::Mangadex => "mangadex",
            Self::Mangaupdates => "mangaupdates",
            Self::Ranobedb => "ranobedb",
            Self::Openlibrary => "openlibrary",
            Self::Hardcover => "hardcover",
        }
    }

    /// Human-readable display name.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Anilist => "AniList",
            Self::Mangadex => "MangaDex",
            Self::Mangaupdates => "MangaUpdates",
            Self::Ranobedb => "RanobeDB",
            Self::Openlibrary => "Open Library",
            Self::Hardcover => "Hardcover",
        }
    }

    /// Whether this provider requires an admin-supplied API key (Tier 2).
    #[must_use]
    pub const fn requires_api_key(self) -> bool {
        matches!(self, Self::Hardcover)
    }

    /// Parses a provider id (case-insensitive, accepts common short aliases).
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "anilist" | "al" | "alid" => Some(Self::Anilist),
            "mangadex" | "md" => Some(Self::Mangadex),
            "mangaupdates" | "mu" | "baka" => Some(Self::Mangaupdates),
            "ranobedb" | "rdb" => Some(Self::Ranobedb),
            "openlibrary" | "ol" | "olid" => Some(Self::Openlibrary),
            "hardcover" | "hc" => Some(Self::Hardcover),
            _ => None,
        }
    }

    /// Default ordered provider waterfall for a library media type.
    #[must_use]
    pub const fn default_waterfall(media: MediaKind) -> &'static [Self] {
        match media {
            MediaKind::Manga => &[Self::Anilist, Self::Mangadex, Self::Mangaupdates],
            MediaKind::Novel => &[
                Self::Anilist,
                Self::Ranobedb,
                Self::Mangaupdates,
                Self::Hardcover,
                Self::Openlibrary,
            ],
            MediaKind::Book => &[Self::Hardcover, Self::Openlibrary],
        }
    }
}

impl fmt::Display for ProviderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Library media family matching `library_roots.media_type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    Manga,
    Novel,
    Book,
}

impl MediaKind {
    /// Parse from `library_roots.media_type` / `works.media_type`.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "manga" => Some(Self::Manga),
            "novel" => Some(Self::Novel),
            "book" => Some(Self::Book),
            _ => None,
        }
    }

    /// Wire string representation.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Manga => "manga",
            Self::Novel => "novel",
            Self::Book => "book",
        }
    }
}

/// Target entity granularity for matching.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetKind {
    Series,
    Work,
}

impl TargetKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Series => "series",
            Self::Work => "work",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "series" => Some(Self::Series),
            "work" => Some(Self::Work),
            _ => None,
        }
    }
}

/// Normalized publication status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PublicationStatus {
    Ongoing,
    Completed,
    Hiatus,
    Cancelled,
    Unknown,
}

impl PublicationStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ongoing => "ongoing",
            Self::Completed => "completed",
            Self::Hiatus => "hiatus",
            Self::Cancelled => "cancelled",
            Self::Unknown => "unknown",
        }
    }
}

/// One external identifier link (provider + id + optional canonical URL).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalId {
    pub provider: String,
    pub external_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// One categorized tag returned by a provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagItem {
    /// `'genre' | 'theme' | 'demographic' | 'custom'` (stored in `tags.kind`).
    pub kind: String,
    pub name: String,
}

impl TagItem {
    #[must_use]
    pub fn genre(name: impl Into<String>) -> Self {
        Self {
            kind: "genre".to_owned(),
            name: name.into(),
        }
    }

    #[must_use]
    pub fn theme(name: impl Into<String>) -> Self {
        Self {
            kind: "theme".to_owned(),
            name: name.into(),
        }
    }

    #[must_use]
    pub fn demographic(name: impl Into<String>) -> Self {
        Self {
            kind: "demographic".to_owned(),
            name: name.into(),
        }
    }
}

/// Search input passed to metadata providers and the scorer.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MatchQuery {
    pub title: String,
    #[serde(default)]
    pub alt_titles: Vec<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub year: Option<i32>,
    pub media_kind: Option<MediaKind>,
    #[serde(default)]
    pub isbn: Option<String>,
    #[serde(default)]
    pub external_ids: Vec<ExternalId>,
    #[serde(default)]
    pub volume_count: Option<u32>,
}

/// Normalized metadata candidate returned by a provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetadataCandidate {
    pub provider: ProviderId,
    pub external_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub title: String,
    #[serde(default)]
    pub alt_titles: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default)]
    pub artists: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default)]
    pub tags: Vec<TagItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<PublicationStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_year: Option<i32>,
    /// Total or latest known chapter count from the provider, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chapter_count: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cover_url: Option<String>,
    /// Format hint from provider (`manga`, `novel`, `one_shot`, `book`, ...).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format_hint: Option<String>,
    /// Cross-linked external IDs discovered on this provider.
    #[serde(default)]
    pub external_ids: Vec<ExternalId>,
    /// Confidence score in `0.0..=1.0` assigned by the matcher.
    #[serde(default)]
    pub confidence: f64,
}

/// Static capabilities advertised by a [`crate::provider::MetadataProvider`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ProviderCapabilities {
    pub media_kinds: &'static [MediaKind],
    pub supports_isbn: bool,
    pub requires_api_key: bool,
    pub max_requests_per_min: u32,
}

/// Live health probe result for `POST /api/v1/admin/external/metadata/providers/{id}/ping`.
#[derive(Debug, Clone, Serialize)]
pub struct ProviderHealth {
    pub provider: ProviderId,
    pub reachable: bool,
    pub latency_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Per-library or global field overwrite policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MatchPolicy {
    /// Fill cover when missing, or always replace unlocked cover.
    pub fetch_cover: bool,
    pub overwrite_cover: bool,
    pub fetch_summary: bool,
    pub overwrite_summary: bool,
    pub fetch_tags: bool,
    pub overwrite_tags: bool,
    pub fetch_author: bool,
    pub overwrite_author: bool,
    pub fetch_status_year: bool,
    /// Optional explicit provider order override.
    #[serde(default)]
    pub provider_order: Vec<ProviderId>,
}

impl Default for MatchPolicy {
    fn default() -> Self {
        Self {
            fetch_cover: true,
            // Safe default: fill missing covers; admins can opt into replacing embedded covers.
            overwrite_cover: false,
            fetch_summary: true,
            overwrite_summary: false,
            fetch_tags: true,
            overwrite_tags: false,
            fetch_author: true,
            overwrite_author: false,
            fetch_status_year: true,
            provider_order: Vec::new(),
        }
    }
}
