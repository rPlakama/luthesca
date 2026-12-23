//! High-level `Ao3Service` facade for `luthesca-server`.

mod author_api;
mod browse;
mod handoff;
mod known_tags;
mod known_tags_harvest;
mod lists_api;
mod mirrors;
mod progress_api;
mod session_api;
mod solver_fetch;
mod translate_api;
mod works_api;
mod works_db;
mod writes_api;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex as AsyncMutex, OnceCell};

use crate::client::{Ao3Client, ErrorSink, Response};
use crate::config::Ao3Config;
use crate::crypto::SecretCipher;
use crate::db::{Ao3Db, CheckpointMode, KnownTagsDb, default_known_tags_db_path};
use crate::diag::{Ao3Diagnostics, HttpErrorEvent, list_http_errors, record_http_error};
use crate::error::{Ao3Error, Result};
use crate::governor::WriteGovernor;
use crate::session::{AccountSession, SessionStatus};
use crate::solver::{SolverDiagnostics, SolverGate, SolverMode, SolverStatus};
use crate::time::now_secs;
use crate::translate::jobs::TranslationRunner;

pub use browse::{AutocompleteHit, TagSearchOutcome, TagWorksResult, unescape_ao3_tag_param};
pub use known_tags::{
    AutocompleteResult, KnownTag, KnownTagsImportReport, KnownTagsPage, KnownTagsQuery,
    TagLookupSource,
};
pub use lists_api::{LiveListKind, LiveListPayload};
pub use mirrors::{MirrorHealthStatus, RequestLane};
pub use works_db::{CachedFacets, CachedWorksFilter};
pub use writes_api::{BookmarkCreateRequest, CommentEditGuard};

/// Reading progress for one `(account_id, work_id)`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReadingProgress {
    pub account_id: i64,
    pub work_id: String,
    pub chapter_idx: i64,
    pub block_idx: i64,
    pub char_offset: i64,
    pub pct: f64,
    pub updated_at: i64,
}

/// Continue-reading item joining `ao3_progress` with `ao3_works`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContinueReadingItem {
    pub progress: ReadingProgress,
    pub title: String,
    pub authors: Vec<String>,
    pub chapter_count: usize,
}

/// Cached work summary for library/search listings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedWorkSummary {
    pub work_id: String,
    pub title: String,
    pub authors: Vec<String>,
    pub fandoms: Vec<String>,
    #[serde(default)]
    pub relationships: Vec<String>,
    #[serde(default)]
    pub characters: Vec<String>,
    #[serde(default)]
    pub additional_tags: Vec<String>,
    pub rating: Option<String>,
    pub language: Option<String>,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub complete: Option<bool>,
    pub word_count: Option<u64>,
    pub chapter_count: usize,
    pub restricted: bool,
    pub fetched_at: i64,
}

/// Facade managing AO3 database, per-account sessions, HTTP client, write
/// governor, image cache, and translation jobs.
pub struct Ao3Service {
    db: Ao3Db,
    known_tags_db: KnownTagsDb,
    cipher: Arc<dyn SecretCipher>,
    config: RwLock<Ao3Config>,
    governor: WriteGovernor,
    sessions: AsyncMutex<HashMap<i64, Arc<AsyncMutex<AccountSession>>>>,
    anon_client: AsyncMutex<Ao3Client>,
    mirror_pool: mirrors::MirrorPool,
    solver_lock: AsyncMutex<()>,
    solver_gate: AsyncMutex<SolverGate>,
    solver_user_agent: RwLock<Option<String>>,
    solver_cache: parking_lot::Mutex<Option<solver_fetch::CachedSolver>>,
    translation: TranslationRunner,
    error_sink: ErrorSink,
    known_tags_backfilled: OnceCell<()>,
}

impl Ao3Service {
    /// Opens `ao3.db` and its sibling shareable `ao3_known_tags.db` and
    /// initializes `Ao3Service`.
    pub async fn open(
        db_path: &Path,
        config: Ao3Config,
        cipher: Arc<dyn SecretCipher>,
    ) -> Result<Self> {
        let known_tags_path = default_known_tags_db_path(db_path);
        Self::open_with_known_tags_db(db_path, &known_tags_path, config, cipher).await
    }

    /// Opens `ao3.db` alongside an explicit `ao3_known_tags.db` path.
    pub async fn open_with_known_tags_db(
        db_path: &Path,
        known_tags_db_path: &Path,
        config: Ao3Config,
        cipher: Arc<dyn SecretCipher>,
    ) -> Result<Self> {
        let db = Ao3Db::open(db_path).await?;
        let known_tags_db = KnownTagsDb::open(known_tags_db_path).await?;
        Self::from_dbs(db, known_tags_db, config, cipher)
    }

    #[cfg(test)]
    pub(crate) async fn from_db(
        db: Ao3Db,
        config: Ao3Config,
        cipher: Arc<dyn SecretCipher>,
    ) -> Result<Self> {
        let known_tags_db = KnownTagsDb::open_in_memory().await?;
        Self::from_dbs(db, known_tags_db, config, cipher)
    }

    pub(crate) fn from_dbs(
        db: Ao3Db,
        known_tags_db: KnownTagsDb,
        config: Ao3Config,
        cipher: Arc<dyn SecretCipher>,
    ) -> Result<Self> {
        let pool_for_sink = db.pool().clone();
        let error_sink: ErrorSink = Arc::new(move |event: HttpErrorEvent| {
            let pool = pool_for_sink.clone();
            tokio::spawn(async move {
                let _ = record_http_error(&pool, &event).await;
            });
        });

        let mut anon_client = Ao3Client::new(
            &config.normalized_base_url(),
            crate::consts::USER_AGENT,
            config.min_spacing(),
        )?;
        anon_client.set_error_sink(Arc::clone(&error_sink));

        let governor = WriteGovernor::new(config.min_spacing());
        Ok(Self {
            db,
            known_tags_db,
            cipher,
            config: RwLock::new(config),
            governor,
            sessions: AsyncMutex::new(HashMap::new()),
            anon_client: AsyncMutex::new(anon_client),
            mirror_pool: mirrors::MirrorPool::new(),
            solver_lock: AsyncMutex::new(()),
            solver_gate: AsyncMutex::new(SolverGate::default()),
            solver_user_agent: RwLock::new(None),
            solver_cache: parking_lot::Mutex::new(None),
            translation: TranslationRunner::new(),
            error_sink,
            known_tags_backfilled: OnceCell::new(),
        })
    }

    pub fn db(&self) -> &Ao3Db {
        &self.db
    }

    pub fn known_tags_db(&self) -> &KnownTagsDb {
        &self.known_tags_db
    }

    /// Returns a persistent store for WebView-handoff AO3 session state.
    pub fn session_store(&self) -> crate::session_store::SessionStore {
        crate::session_store::SessionStore::from_pool(
            self.db.pool().clone(),
            Arc::clone(&self.cipher),
        )
    }

    pub async fn checkpoint(&self, mode: CheckpointMode) -> Result<(i64, i64, i64)> {
        self.db.checkpoint(mode).await
    }

    pub async fn checkpoint_known_tags(&self, mode: CheckpointMode) -> Result<(i64, i64, i64)> {
        self.known_tags_db.checkpoint(mode).await
    }

    /// Exports a compacted, self-contained `ao3_known_tags.db` SQLite snapshot.
    pub async fn export_known_tags_db(&self) -> Result<Vec<u8>> {
        self.ensure_known_tags_backfilled().await;
        self.known_tags_db.export_snapshot_bytes().await
    }

    pub fn config(&self) -> Ao3Config {
        self.config.read().clone()
    }

    pub async fn update_config(&self, next: Ao3Config) {
        {
            let mut cfg = self.config.write();
            *cfg = next.clone();
        }
        let base_url = next.normalized_base_url();
        let spacing = next.min_spacing();
        {
            let mut anon = self.anon_client.lock().await;
            anon.set_base_url(&base_url);
            anon.set_user_agent(crate::consts::USER_AGENT);
            anon.set_spacing(spacing);
        }
        self.mirror_pool.update_spacing(spacing).await;
        let sessions: Vec<Arc<AsyncMutex<AccountSession>>> = {
            let map = self.sessions.lock().await;
            map.values().cloned().collect()
        };
        for sess_arc in sessions {
            let mut sess = sess_arc.lock().await;
            let client = sess.client_mut();
            client.set_base_url(&base_url);
            client.set_spacing(spacing);
        }
    }

    pub fn mirror_health(&self) -> Vec<MirrorHealthStatus> {
        let cfg = self.config();
        self.mirror_pool.snapshot(&cfg)
    }

    pub async fn diagnostics(&self, limit: i64) -> Result<Vec<HttpErrorEvent>> {
        list_http_errors(self.db.pool(), limit).await
    }

    pub async fn solver_diagnostics(&self) -> SolverDiagnostics {
        let cfg = self.config();
        let mut gate = self.solver_gate.lock().await;
        gate.diagnostics(&cfg)
    }

    pub async fn full_diagnostics(&self, limit: i64) -> Result<Ao3Diagnostics> {
        let recent_errors = list_http_errors(self.db.pool(), limit).await?;
        let solver = self.solver_diagnostics().await;
        Ok(Ao3Diagnostics {
            recent_errors,
            solver,
        })
    }

    pub async fn probe_solver(&self) -> SolverStatus {
        let cfg = self.config();
        let mode = SolverMode::parse_str(&cfg.flaresolverr_mode);
        let status = match self.solver_client(&cfg) {
            Ok((solver, _)) => solver.probe().await,
            Err(err) => {
                let mut gate = self.solver_gate.lock().await;
                gate.record_failure(&err.to_string());
                SolverStatus {
                    mode,
                    reachable: false,
                    version: None,
                    checked_at: now_secs(),
                }
            }
        };
        let mut gate = self.solver_gate.lock().await;
        gate.set_status(status.clone());
        status
    }

    pub(crate) fn ensure_enabled(&self) -> Result<Ao3Config> {
        let cfg = self.config();
        if !cfg.enabled {
            return Err(Ao3Error::Disabled);
        }
        Ok(cfg)
    }

    pub(crate) async fn get_or_load_session(
        &self,
        account_id: i64,
    ) -> Result<Arc<AsyncMutex<AccountSession>>> {
        let mut map = self.sessions.lock().await;
        if let Some(existing) = map.get(&account_id) {
            return Ok(Arc::clone(existing));
        }
        let cfg = self.config();
        let mut loaded = AccountSession::load_from_db(
            account_id,
            self.db.pool(),
            self.cipher.as_ref(),
            &cfg,
            Some(Arc::clone(&self.error_sink)),
        )
        .await?;
        let handoff_active = self
            .apply_stored_handoff_state(account_id, &mut loaded)
            .await?;
        if !handoff_active {
            if let Some(ua) = self.solver_user_agent.read().as_deref() {
                loaded.client_mut().set_solver_user_agent(ua);
            }
            if let Some((ua, cookie_hdr, expires_at)) =
                self.anon_client.lock().await.clearance_snapshot()
            {
                loaded
                    .client_mut()
                    .set_clearance(&ua, &cookie_hdr, expires_at);
            }
        }
        let arc = Arc::new(AsyncMutex::new(loaded));
        map.insert(account_id, Arc::clone(&arc));
        Ok(arc)
    }

    /// Returns the AO3 session status for `account_id`.
    pub async fn session_status(&self, account_id: i64) -> Result<SessionStatus> {
        let sess_arc = self.get_or_load_session(account_id).await?;
        let sess = sess_arc.lock().await;
        Ok(sess.status())
    }
}

pub(crate) fn status_to_error(resp: &Response, context: &str) -> Ao3Error {
    match resp.status {
        302 | 303 if resp.location_contains("/users/login") => Ao3Error::LoggedOut,
        302 | 303 if resp.location_contains("/lost_cookie") => Ao3Error::SessionIncomplete,
        302 | 303 if resp.location_contains("/auth_error") => Ao3Error::CsrfExpired,
        302 | 303 if resp.location_contains("/timeout_error") => Ao3Error::UpstreamTimeout,
        302 | 303 if resp.location_contains("/404") => {
            Ao3Error::NotFound(format!("{context}: not found"))
        }
        429 => Ao3Error::RateLimited {
            retry_after: resp.retry_after,
        },
        445 => Ao3Error::SearchUnavailable,
        403 | 503 => Ao3Error::BlockedByEdge {
            status: resp.status,
        },
        404 => Ao3Error::NotFound(format!("{context}: not found")),
        s => Ao3Error::UpstreamChanged(format!("{context} returned HTTP {s}")),
    }
}
