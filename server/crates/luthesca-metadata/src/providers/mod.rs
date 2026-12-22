//! Concrete metadata providers (Tier 1 zero-config + Tier 2 Hardcover).

pub mod anilist;
pub mod hardcover;
pub mod mangadex;
pub mod mangaupdates;
pub mod openlibrary;
pub mod ranobedb;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::Client;

use crate::error::{MetadataError, Result};
use crate::governor::RateGovernor;
use crate::provider::{MetadataProvider, build_user_agent};
use crate::types::{ProviderHealth, ProviderId};

/// Shared HTTP client + governor context held by every provider.
#[derive(Clone)]
pub struct ProviderContext {
    pub client: Client,
    pub governor: Arc<RateGovernor>,
    /// Honest `User-Agent` shared with pinned cover-image downloads.
    pub user_agent: String,
}

impl ProviderContext {
    /// Builds a shared `reqwest::Client` with an honest `User-Agent` and timeout.
    ///
    /// Redirects are disabled (`Policy::none()`): every provider endpoint is a
    /// fixed `https://` API URL, so following an unexpected redirect would let
    /// a compromised upstream bounce requests to arbitrary internal hosts.
    pub fn new(contact: Option<&str>, governor: Arc<RateGovernor>) -> Result<Self> {
        let ua = build_user_agent(contact);
        let client = Client::builder()
            .user_agent(ua.clone())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(20))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| MetadataError::Http {
                provider: "client",
                message: e.to_string(),
            })?;
        Ok(Self {
            client,
            governor,
            user_agent: ua,
        })
    }
}

/// Builds the full Wave-1 provider map keyed by [`ProviderId`].
#[must_use]
pub fn build_providers(
    ctx: &ProviderContext,
    hardcover_api_key: Option<String>,
) -> HashMap<ProviderId, Arc<dyn MetadataProvider>> {
    let mut map: HashMap<ProviderId, Arc<dyn MetadataProvider>> = HashMap::new();
    map.insert(
        ProviderId::Anilist,
        Arc::new(anilist::AnilistProvider::new(ctx.clone())),
    );
    map.insert(
        ProviderId::Mangadex,
        Arc::new(mangadex::MangadexProvider::new(ctx.clone())),
    );
    map.insert(
        ProviderId::Mangaupdates,
        Arc::new(mangaupdates::MangaupdatesProvider::new(ctx.clone())),
    );
    map.insert(
        ProviderId::Ranobedb,
        Arc::new(ranobedb::RanobedbProvider::new(ctx.clone())),
    );
    map.insert(
        ProviderId::Openlibrary,
        Arc::new(openlibrary::OpenlibraryProvider::new(ctx.clone())),
    );
    map.insert(
        ProviderId::Hardcover,
        Arc::new(hardcover::HardcoverProvider::new(
            ctx.clone(),
            hardcover_api_key,
        )),
    );
    map
}

/// Helper to build a [`ProviderHealth`] result from a timed probe.
pub(crate) fn health_from_probe(
    provider: ProviderId,
    started: Instant,
    outcome: Result<()>,
) -> ProviderHealth {
    let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    match outcome {
        Ok(()) => ProviderHealth {
            provider,
            reachable: true,
            latency_ms,
            message: None,
        },
        Err(err) => ProviderHealth {
            provider,
            reachable: false,
            latency_ms,
            message: Some(err.to_string()),
        },
    }
}
