//! `luthesca-metadata`: Respectful, rate-limit-aware external metadata providers
//! and matching engine for Luthesca.

pub mod error;
pub mod governor;
pub mod images;
pub mod matcher;
pub mod provider;
pub mod providers;
pub mod types;

pub use error::{MetadataError, Result};
pub use governor::{ProviderGovernorDiag, ProviderRateSpec, RateGovernor};
pub use images::{FetchedCover, MAX_COVER_BYTES, fetch_cover_image, validate_cover_url};
pub use matcher::{
    DEFAULT_AMBIGUITY_MARGIN, DEFAULT_AUTO_MATCH_THRESHOLD, MatchDecision, evaluate_candidates,
    extract_ids_from_text, jaro_winkler, normalize_isbn, normalize_title, parse_magic_input,
    score_candidate,
};
pub use provider::{MetadataProvider, build_user_agent, clean_description};
pub use providers::{ProviderContext, build_providers};
pub use types::{
    ExternalId, MatchPolicy, MatchQuery, MediaKind, MetadataCandidate, ProviderCapabilities,
    ProviderHealth, ProviderId, PublicationStatus, TagItem, TargetKind,
};
