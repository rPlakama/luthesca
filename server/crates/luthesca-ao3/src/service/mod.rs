//! High-level `Ao3Service` facade for `luthesca-server`.

mod author_api;
mod browse;
mod handoff;
mod mirrors;
mod solver_fetch;
mod translate_api;
mod works_db;
mod writes_api;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex as AsyncMutex;

use crate::client::{Ao3Client, ErrorSink, Response};
use crate::config::Ao3Config;
use crate::cookie_file::parse_cookie_file;
use crate::crypto::{SecretCipher, SecretString};
use crate::db::{Ao3Db, CheckpointMode};
use crate::diag::{Ao3Diagnostics, HttpErrorEvent, list_http_errors, record_http_error};
use crate::error::{Ao3Error, Result};
use crate::governor::WriteGovernor;
use crate::images::{CachedImage, ImageFetcher, load_cached_image, rewrite_image_srcs};
use crate::parser::comments::{ParsedComments, parse_comments_page};
use crate::parser::html::sanitize_userstuff_html;
use crate::parser::work::{Chapter, WorkPage, parse_work_page};
use crate::session::{AccountSession, SessionPingResult, SessionStatus, SessionTokenRefreshResult};
use crate::solver::{SolverDiagnostics, SolverGate, SolverMode, SolverStatus};
use crate::time::now_secs;
use crate::translate::jobs::TranslationRunner;

pub use browse::{
    AutocompleteHit, LiveListKind, LiveListPayload, TagWorksResult, unescape_ao3_tag_param,
};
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
}

impl Ao3Service {
    /// Opens `ao3.db` and initializes `Ao3Service`.
    pub async fn open(
        db_path: &Path,
        config: Ao3Config,
        cipher: Arc<dyn SecretCipher>,
    ) -> Result<Self> {
        let db = Ao3Db::open(db_path).await?;
        Self::from_db(db, config, cipher)
    }

    pub(crate) fn from_db(
        db: Ao3Db,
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
        })
    }

    pub fn db(&self) -> &Ao3Db {
        &self.db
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

    /// Imports cookies (Netscape `cookies.txt`, Cookie-Editor JSON, or raw `Cookie:` header),
    /// resolves the AO3 username (using FlareSolverr when enabled if not supplied),
    /// and persists encrypted for `account_id`.
    pub async fn import_cookies(
        &self,
        account_id: i64,
        username_hint: Option<&str>,
        cookie_text: &str,
    ) -> Result<SessionStatus> {
        let cfg = self.ensure_enabled()?;
        let imported = parse_cookie_file(cookie_text)?;
        self.reset_solver_session(&cfg).await;
        let mut resolved_hint = username_hint
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        if resolved_hint.is_none()
            && SolverMode::parse_str(&cfg.flaresolverr_mode).is_enabled()
            && let Some(resp) = self
                .try_solve_get_with_cookies(
                    Some(account_id),
                    "/",
                    &imported.jar.active_pairs(),
                    &cfg,
                    false,
                )
                .await
            && resp.status == 200
        {
            resolved_hint = crate::parser::parse::logged_in_account_from_html(&resp.body);
        }

        let sess_arc = self.get_or_load_session(account_id).await?;
        let mut sess = sess_arc.lock().await;
        let _state = sess
            .import_jar(resolved_hint.as_deref(), imported.jar)
            .await?;
        sess.save_to_db(self.db.pool(), self.cipher.as_ref())
            .await?;
        self.clear_handoff_store(account_id).await?;
        Ok(sess.status())
    }

    /// Logs in with AO3 username + password and stores the encrypted AO3
    /// session + credentials for this Luthesca `account_id`.
    ///
    /// When FlareSolverr is enabled, runs login through FlareSolverr first so
    /// Cloudflare challenges are solved transparently.
    pub async fn login_password(
        &self,
        account_id: i64,
        username: &str,
        password: SecretString,
    ) -> Result<SessionStatus> {
        let cfg = self.ensure_enabled()?;
        let trimmed = username.trim();
        if trimmed.is_empty() {
            return Err(Ao3Error::Validation("AO3 username is empty".into()));
        }
        if password.is_empty() {
            return Err(Ao3Error::Validation("AO3 password is empty".into()));
        }

        let sess_arc = self.get_or_load_session(account_id).await?;
        if SolverMode::parse_str(&cfg.flaresolverr_mode).is_enabled()
            && let Some(status) = self
                .try_login_via_solver(account_id, trimmed, password.clone(), &cfg)
                .await?
        {
            return Ok(status);
        }

        self.ensure_solver_clearance(account_id).await;
        let status = {
            let mut sess = sess_arc.lock().await;
            let _state = sess.login_password(trimmed, password).await?;
            sess.save_to_db(self.db.pool(), self.cipher.as_ref())
                .await?;
            self.clear_handoff_store(account_id).await?;
            sess.status()
        };
        self.reset_solver_session(&cfg).await;
        Ok(status)
    }

    async fn try_login_via_solver(
        &self,
        account_id: i64,
        login: &str,
        password: SecretString,
        cfg: &Ao3Config,
    ) -> Result<Option<SessionStatus>> {
        for attempt in 0..2 {
            // Start each attempt from a clean browser session so stale AO3
            // cookies cannot conflict with the freshly parsed form CSRF token.
            self.reset_solver_session(cfg).await;
            let Some(page) = self
                .try_solve_get_with_cookies(None, crate::consts::LOGIN_PATH, &[], cfg, attempt > 0)
                .await
            else {
                return Ok(None);
            };
            if page.status == 429 {
                return Err(Ao3Error::RateLimited {
                    retry_after: page.retry_after,
                });
            }
            if page.status != 200 {
                return Ok(None);
            }
            let Some(csrf) = crate::parser::parse::csrf_token_from_html(&page.body) else {
                return Ok(None);
            };
            let pre_cookies: Vec<(String, String)> = page
                .set_cookies
                .iter()
                .filter_map(|line| {
                    let first = line.split(';').next()?.trim();
                    let (k, v) = first.split_once('=')?;
                    Some((k.trim().to_string(), v.trim().to_string()))
                })
                .collect();
            let form_body = crate::client::form_urlencode(&[
                ("user[login]", login),
                ("user[password]", password.expose()),
                ("user[remember_me]", "1"),
                ("authenticity_token", &csrf),
            ]);
            let Some((post_resp, solution_url)) = self
                .try_solve_post_with_cookies(
                    None,
                    crate::consts::LOGIN_PATH,
                    &form_body,
                    &pre_cookies,
                    cfg,
                    true,
                )
                .await
            else {
                return Ok(None);
            };
            if post_resp.status == 429 {
                return Err(Ao3Error::RateLimited {
                    retry_after: post_resp.retry_after,
                });
            }

            let applied = {
                let sess_arc = self.get_or_load_session(account_id).await?;
                let mut sess = sess_arc.lock().await;
                match sess.apply_solver_login(login, password.clone(), &post_resp, &solution_url) {
                    Ok(_) => {
                        sess.save_to_db(self.db.pool(), self.cipher.as_ref())
                            .await?;
                        self.clear_handoff_store(account_id).await?;
                        Ok(Some(sess.status()))
                    }
                    Err(err) => Err(err),
                }
            };
            match applied {
                Ok(status) => return Ok(status),
                Err(Ao3Error::CsrfExpired) if attempt == 0 => {
                    tracing::info!(
                        account_id,
                        "AO3 FlareSolverr login CSRF mismatch; retrying with a fresh browser session"
                    );
                    continue;
                }
                Err(Ao3Error::CsrfExpired) => return Ok(None),
                Err(err) => return Err(err),
            }
        }
        Ok(None)
    }

    /// Wipes local AO3 session and stored credentials for `account_id`
    /// (sending a best-effort `DELETE /users/logout` to AO3 for password-logged-in sessions).
    pub async fn logout(&self, account_id: i64) -> Result<SessionStatus> {
        let cfg = self.config();
        let status = {
            let sess_arc = self.get_or_load_session(account_id).await?;
            let mut sess = sess_arc.lock().await;
            sess.logout_remote_best_effort().await;
            sess.save_to_db(self.db.pool(), self.cipher.as_ref())
                .await?;
            self.clear_handoff_store(account_id).await?;
            sess.status()
        };
        self.reset_solver_session(&cfg).await;
        Ok(status)
    }

    /// Actively pings AO3 to check whether the stored account session is connected.
    /// Routes through FlareSolverr first whenever FlareSolverr is enabled.
    pub async fn ping_session(
        &self,
        account_id: i64,
    ) -> Result<(SessionPingResult, SessionStatus)> {
        let cfg = self.ensure_enabled()?;
        let sess_arc = self.get_or_load_session(account_id).await?;

        let handoff_active = sess_arc.lock().await.uses_captured_user_agent();
        if !handoff_active && SolverMode::parse_str(&cfg.flaresolverr_mode).is_enabled() {
            let username_opt = {
                let sess = sess_arc.lock().await;
                if sess.ao3_username().is_empty()
                    || (!sess.client().jar().is_complete()
                        && !sess.client().jar().has_remember_token())
                {
                    None
                } else {
                    Some(sess.ao3_username().to_string())
                }
            };
            if let Some(username) = username_opt {
                let path = format!(
                    "/users/{}/subscriptions",
                    crate::parser::parse::percent_encode(
                        &username,
                        crate::parser::parse::SpaceMode::Percent20,
                    )
                );
                if let Some(resp) = self.try_solve_get(Some(account_id), &path, &cfg).await {
                    let mut sess = sess_arc.lock().await;
                    let ping = sess.classify_ping_response(&resp, resp.latency_ms);
                    if ping.ok {
                        let _ = sess.save_to_db(self.db.pool(), self.cipher.as_ref()).await;
                        let _ = self.sync_handoff_store(account_id, &sess).await;
                    }
                    let status = sess.status();
                    return Ok((ping, status));
                }
            }
        }

        let mut sess = sess_arc.lock().await;
        let ping = sess.ping().await;
        if ping.ok {
            let _ = sess.save_to_db(self.db.pool(), self.cipher.as_ref()).await;
            let _ = self.sync_handoff_store(account_id, &sess).await;
        }
        let status = sess.status();
        Ok((ping, status))
    }

    /// Refreshes the AO3 session token (using FlareSolverr first when enabled,
    /// re-minting via `remember_user_token` or stored credentials, or fetching a
    /// fresh CSRF token for cookie-imported sessions).
    pub async fn refresh_token(
        &self,
        account_id: i64,
    ) -> Result<(SessionTokenRefreshResult, SessionStatus)> {
        let cfg = self.ensure_enabled()?;
        let sess_arc = self.get_or_load_session(account_id).await?;

        let handoff_active = sess_arc.lock().await.uses_captured_user_agent();
        if !handoff_active && SolverMode::parse_str(&cfg.flaresolverr_mode).is_enabled() {
            let (username, has_remember, stored_creds) = {
                let sess = sess_arc.lock().await;
                (
                    sess.ao3_username().to_string(),
                    sess.client().jar().has_remember_token(),
                    sess.stored_login_credentials(),
                )
            };

            if !username.is_empty() {
                let path = if has_remember {
                    format!(
                        "/users/{}/subscriptions",
                        crate::parser::parse::percent_encode(
                            &username,
                            crate::parser::parse::SpaceMode::Percent20,
                        )
                    )
                } else {
                    crate::consts::TOKEN_PATH.to_string()
                };
                if let Some(resp) = self.try_solve_get(Some(account_id), &path, &cfg).await {
                    if resp.status == 200 {
                        let token = if path == crate::consts::TOKEN_PATH {
                            let raw_json = crate::solver::extract_json_body(&resp.body);
                            serde_json::from_str::<serde_json::Value>(&raw_json)
                                .ok()
                                .and_then(|v| v.get("token")?.as_str().map(str::to_string))
                        } else {
                            crate::parser::parse::csrf_token_from_html(&resp.body)
                        };
                        let mut sess = sess_arc.lock().await;
                        sess.mark_token_refreshed(token);
                        sess.save_to_db(self.db.pool(), self.cipher.as_ref())
                            .await?;
                        self.sync_handoff_store(account_id, &sess).await?;
                        let status = sess.status();
                        let res = SessionTokenRefreshResult {
                            ok: true,
                            refreshed_session: has_remember,
                            ao3_username: Some(username.clone()),
                            state: status.state,
                            message: if has_remember {
                                format!("Refreshed AO3 session via remember token for {username}")
                            } else {
                                format!("Refreshed AO3 CSRF token for {username}")
                            },
                            verified_at: status.verified_at,
                        };
                        return Ok((res, status));
                    } else if let Some((login, pw)) = stored_creds
                        && let Some(status) = self
                            .try_login_via_solver(account_id, &login, pw, &cfg)
                            .await?
                    {
                        let res = SessionTokenRefreshResult {
                            ok: true,
                            refreshed_session: true,
                            ao3_username: status.ao3_username.clone(),
                            state: status.state,
                            message: format!(
                                "Obtained a new AO3 session token for {}",
                                status.ao3_username.as_deref().unwrap_or(&login)
                            ),
                            verified_at: status.verified_at,
                        };
                        return Ok((res, status));
                    }
                }
            }
        }

        self.ensure_solver_clearance(account_id).await;
        let mut sess = sess_arc.lock().await;
        let result = sess.refresh_token().await?;
        sess.save_to_db(self.db.pool(), self.cipher.as_ref())
            .await?;
        self.sync_handoff_store(account_id, &sess).await?;
        let status = sess.status();
        Ok((result, status))
    }

    /// Fetches a work (from SQLite cache unless `force_refresh` is true, or
    /// fetches live from AO3 and caches all chapters + optional images).
    pub async fn get_work(
        &self,
        account_id: Option<i64>,
        work_id: &str,
        force_refresh: bool,
    ) -> Result<WorkPage> {
        let work_id = work_id.trim();
        if work_id.is_empty() || !work_id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Ao3Error::Validation("invalid AO3 work id".into()));
        }

        if !force_refresh && let Some(cached) = self.load_cached_work(work_id).await? {
            if cached.restricted {
                self.verify_restricted_access(account_id, work_id).await?;
            }
            return Ok(cached);
        }

        let cfg = self.ensure_enabled()?;
        let full_path = format!("/works/{work_id}?view_adult=true&view_full_work=true");
        let resp = match self
            .fetch_get_lane(RequestLane::Work, account_id, &full_path)
            .await
        {
            Ok(r) if r.status != 403 => r,
            Ok(_) | Err(Ao3Error::BlockedByEdge { .. }) => {
                // AO3 edge rules occasionally block `?view_full_work=true`; retry
                // the standard single-chapter work URL before surfacing 403/502.
                let fallback_path = format!("/works/{work_id}?view_adult=true");
                self.fetch_get_lane(RequestLane::Work, account_id, &fallback_path)
                    .await?
            }
            Err(err) => return Err(err),
        };
        if resp.is_redirect() && resp.location_contains("/users/login") {
            return Err(Ao3Error::RestrictedWork);
        }
        if resp.status == 404 {
            return Err(Ao3Error::NotFound(format!("work {work_id} not found")));
        }
        if resp.status != 200 {
            return Err(status_to_error(&resp, "work fetch"));
        }

        let mut work = parse_work_page(&resp.body)?;
        if work.ao3_id.is_empty() {
            work.ao3_id = work_id.to_string();
        }

        // Sanitize HTML & optionally cache images.
        let referer = format!("{}/works/{work_id}", cfg.normalized_base_url());
        let image_ua = self
            .solver_user_agent
            .read()
            .clone()
            .unwrap_or_else(|| crate::consts::USER_AGENT.to_string());
        let fetcher = cfg
            .image_cache_enabled
            .then(|| ImageFetcher::new(&image_ua));

        if let Some(summary) = work.summary.take() {
            work.summary = Some(sanitize_userstuff_html(&summary));
        }
        for ch in &mut work.chapters {
            if let Some(ref f) = fetcher {
                let map = f
                    .cache_html_images(
                        self.db.pool(),
                        &ch.body_html,
                        &cfg.normalized_base_url(),
                        &referer,
                    )
                    .await;
                ch.body_html = rewrite_image_srcs(&ch.body_html, &map);
            }
            ch.body_html = sanitize_userstuff_html(&ch.body_html);
            if let Some(s) = ch.summary_html.take() {
                ch.summary_html = Some(sanitize_userstuff_html(&s));
            }
            if let Some(n) = ch.notes_before_html.take() {
                ch.notes_before_html = Some(sanitize_userstuff_html(&n));
            }
            if let Some(n) = ch.notes_after_html.take() {
                ch.notes_after_html = Some(sanitize_userstuff_html(&n));
            }
        }

        self.save_work_to_db(&work).await?;
        if work.restricted
            && let Some(aid) = account_id
        {
            sqlx::query(
                "INSERT OR REPLACE INTO ao3_restricted_access (account_id, work_id, verified_at) \
                 VALUES (?, ?, ?)",
            )
            .bind(aid)
            .bind(&work.ao3_id)
            .bind(now_secs())
            .execute(self.db.pool())
            .await
            .map_err(|e| Ao3Error::Db(format!("save ao3_restricted_access: {e}")))?;
        }
        Ok(work)
    }

    /// Returns one chapter (1-based `chapter_idx`), fetching the work if needed.
    pub async fn get_chapter(
        &self,
        account_id: Option<i64>,
        work_id: &str,
        chapter_idx: usize,
    ) -> Result<Chapter> {
        let work = self.get_work(account_id, work_id, false).await?;
        work.chapters
            .into_iter()
            .find(|c| c.index == chapter_idx)
            .ok_or_else(|| Ao3Error::NotFound(format!("chapter {chapter_idx} of work {work_id}")))
    }

    /// Lists cached works ordered by most recently fetched.
    pub async fn list_cached_works(
        &self,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<CachedWorkSummary>> {
        #[allow(
            clippy::type_complexity,
            reason = "SQLite tuple projection for cached works"
        )]
        let rows: Vec<(
            String,
            String,
            String,
            String,
            Option<String>,
            Option<String>,
            Option<i64>,
            i64,
            i64,
            i64,
        )> = sqlx::query_as(
            "SELECT work_id, title, authors_json, fandoms_json, rating, language, \
                    word_count, chapter_count, restricted, fetched_at \
             FROM ao3_works ORDER BY fetched_at DESC LIMIT ? OFFSET ?",
        )
        .bind(limit.clamp(1, 200))
        .bind(offset.max(0))
        .fetch_all(self.db.pool())
        .await
        .map_err(|e| Ao3Error::Db(format!("list ao3_works: {e}")))?;

        Ok(rows
            .into_iter()
            .map(
                |(
                    work_id,
                    title,
                    authors_json,
                    fandoms_json,
                    rating,
                    language,
                    word_count,
                    chapter_count,
                    restricted,
                    fetched_at,
                )| CachedWorkSummary {
                    work_id,
                    title,
                    authors: serde_json::from_str(&authors_json).unwrap_or_default(),
                    fandoms: serde_json::from_str(&fandoms_json).unwrap_or_default(),
                    relationships: Vec::new(),
                    characters: Vec::new(),
                    additional_tags: Vec::new(),
                    rating,
                    language,
                    published_at: None,
                    complete: None,
                    word_count: word_count.and_then(|v| u64::try_from(v).ok()),
                    chapter_count: usize::try_from(chapter_count).unwrap_or(1),
                    restricted: restricted != 0,
                    fetched_at,
                },
            )
            .collect())
    }

    /// Searches cached works offline via SQLite FTS5.
    pub async fn search_cached_fts(
        &self,
        query: &str,
        limit: i64,
    ) -> Result<Vec<CachedWorkSummary>> {
        let ids = self.db.search_fts(query, limit).await?;
        let mut results = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(work) = self.load_cached_work(&id).await? {
                results.push(CachedWorkSummary {
                    work_id: work.ao3_id,
                    title: work.title,
                    authors: work.authors,
                    fandoms: work.fandoms,
                    relationships: work.relationships,
                    characters: work.characters,
                    additional_tags: work.additional_tags,
                    rating: work.rating,
                    language: work.language,
                    published_at: work.published_at,
                    complete: work.complete,
                    word_count: work.word_count,
                    chapter_count: work.chapter_count,
                    restricted: work.restricted,
                    fetched_at: now_secs(),
                });
            }
        }
        Ok(results)
    }

    /// Fetches comments for a work (or chapter) and caches in `ao3_comments`.
    pub async fn get_comments(
        &self,
        account_id: Option<i64>,
        work_id: &str,
        chapter_idx: i64,
        force_refresh: bool,
    ) -> Result<ParsedComments> {
        if !force_refresh {
            let row: Option<(Option<i64>, i64, String)> = sqlx::query_as(
                "SELECT total_count, has_more, comments_json FROM ao3_comments \
                 WHERE work_id = ? AND chapter_idx = ?",
            )
            .bind(work_id)
            .bind(chapter_idx)
            .fetch_optional(self.db.pool())
            .await
            .map_err(|e| Ao3Error::Db(format!("load ao3_comments: {e}")))?;
            if let Some((total, has_more, json)) = row {
                return Ok(ParsedComments {
                    comments: serde_json::from_str(&json).unwrap_or_default(),
                    total: total.and_then(|v| u64::try_from(v).ok()),
                    has_more: has_more != 0,
                });
            }
        }

        let _cfg = self.ensure_enabled()?;
        let path = format!("/works/{work_id}?show_comments=true&view_adult=true");
        let resp = self
            .fetch_get_lane(RequestLane::Work, account_id, &path)
            .await?;
        if resp.status != 200 {
            return Err(status_to_error(&resp, "comments fetch"));
        }
        let mut parsed = parse_comments_page(&resp.body)?;
        for c in &mut parsed.comments {
            c.body_html = sanitize_userstuff_html(&c.body_html);
        }
        let json = serde_json::to_string(&parsed.comments).unwrap_or_else(|_| "[]".into());
        sqlx::query(
            "INSERT OR REPLACE INTO ao3_comments \
             (work_id, chapter_idx, total_count, has_more, comments_json, fetched_at) \
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(work_id)
        .bind(chapter_idx)
        .bind(parsed.total.and_then(|v| i64::try_from(v).ok()))
        .bind(i64::from(parsed.has_more))
        .bind(&json)
        .bind(now_secs())
        .execute(self.db.pool())
        .await
        .map_err(|e| Ao3Error::Db(format!("save ao3_comments: {e}")))?;

        Ok(parsed)
    }

    /// Loads a cached author-embedded image by SHA-256 hash.
    pub async fn get_image(&self, hash: &str) -> Result<Option<CachedImage>> {
        load_cached_image(self.db.pool(), hash).await
    }

    /// Manually fetches and caches a single author-embedded image for a cached
    /// AO3 work using the SSRF-guarded `ImageFetcher`, and rewrites its `<img src>`
    /// in `ao3_chapters` and `ao3_works` so future reads serve it from cache.
    pub async fn fetch_and_cache_image(&self, work_id: &str, raw_url: &str) -> Result<String> {
        let cfg = self.ensure_enabled()?;
        let trimmed = raw_url.trim();
        if trimmed.is_empty() || trimmed.len() > crate::consts::IMAGE_MAX_URL_CHARS {
            return Err(Ao3Error::Validation("invalid image URL".into()));
        }
        let base_url = cfg.normalized_base_url();
        let referer = format!("{base_url}/works/{work_id}");
        let fetcher = ImageFetcher::new(&cfg.user_agent);
        let cached = fetcher.fetch(trimmed, &referer).await?;
        crate::images::save_cached_image(self.db.pool(), trimmed, &cached).await?;

        let mut map = HashMap::new();
        map.insert(trimmed.to_string(), cached.hash.clone());

        // Rewrite cached chapter HTML & work summary so future opens use the local copy.
        type ChapterHtmlRow = (i64, String, Option<String>, Option<String>, Option<String>);
        let ch_rows: Vec<ChapterHtmlRow> = sqlx::query_as(
            "SELECT chapter_idx, body_html, summary_html, notes_before_html, notes_after_html \
             FROM ao3_chapters WHERE work_id = ?",
        )
        .bind(work_id)
        .fetch_all(self.db.pool())
        .await
        .unwrap_or_default();
        for (idx, body, sum, before, after) in ch_rows {
            let new_body = rewrite_image_srcs(&body, &map);
            let new_sum = sum.as_deref().map(|s| rewrite_image_srcs(s, &map));
            let new_before = before.as_deref().map(|s| rewrite_image_srcs(s, &map));
            let new_after = after.as_deref().map(|s| rewrite_image_srcs(s, &map));
            if new_body != body || new_sum != sum || new_before != before || new_after != after {
                let _ = sqlx::query(
                    "UPDATE ao3_chapters \
                     SET body_html = ?, summary_html = ?, notes_before_html = ?, notes_after_html = ? \
                     WHERE work_id = ? AND chapter_idx = ?",
                )
                .bind(&new_body)
                .bind(&new_sum)
                .bind(&new_before)
                .bind(&new_after)
                .bind(work_id)
                .bind(idx)
                .execute(self.db.pool())
                .await;
            }
        }
        if let Ok(Some(Some(work_sum))) = sqlx::query_scalar::<_, Option<String>>(
            "SELECT summary_html FROM ao3_works WHERE work_id = ?",
        )
        .bind(work_id)
        .fetch_optional(self.db.pool())
        .await
        {
            let new_sum = rewrite_image_srcs(&work_sum, &map);
            if new_sum != work_sum {
                let _ = sqlx::query("UPDATE ao3_works SET summary_html = ? WHERE work_id = ?")
                    .bind(&new_sum)
                    .bind(work_id)
                    .execute(self.db.pool())
                    .await;
            }
        }

        Ok(cached.hash)
    }

    /// Saves reading progress for `(account_id, work_id)`.
    pub async fn save_progress(
        &self,
        account_id: i64,
        work_id: &str,
        chapter_idx: i64,
        block_idx: i64,
        char_offset: i64,
        pct: f64,
    ) -> Result<ReadingProgress> {
        let updated_at = now_secs();
        let clamped_pct = pct.clamp(0.0, 100.0);
        sqlx::query(
            "INSERT OR REPLACE INTO ao3_progress \
             (account_id, work_id, chapter_idx, block_idx, char_offset, pct, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(account_id)
        .bind(work_id)
        .bind(chapter_idx.max(1))
        .bind(block_idx.max(0))
        .bind(char_offset.max(0))
        .bind(clamped_pct)
        .bind(updated_at)
        .execute(self.db.pool())
        .await
        .map_err(|e| Ao3Error::Db(format!("save ao3_progress: {e}")))?;

        Ok(ReadingProgress {
            account_id,
            work_id: work_id.to_string(),
            chapter_idx: chapter_idx.max(1),
            block_idx: block_idx.max(0),
            char_offset: char_offset.max(0),
            pct: clamped_pct,
            updated_at,
        })
    }

    /// Returns recently read works for `account_id`.
    pub async fn continue_reading(
        &self,
        account_id: i64,
        limit: i64,
    ) -> Result<Vec<ContinueReadingItem>> {
        #[allow(
            clippy::type_complexity,
            reason = "SQLite join tuple for continue_reading"
        )]
        let rows: Vec<(String, i64, i64, i64, f64, i64, String, String, i64)> = sqlx::query_as(
            "SELECT p.work_id, p.chapter_idx, p.block_idx, p.char_offset, p.pct, p.updated_at, \
                    w.title, w.authors_json, w.chapter_count \
             FROM ao3_progress p \
             JOIN ao3_works w ON w.work_id = p.work_id \
             WHERE p.account_id = ? \
             ORDER BY p.updated_at DESC LIMIT ?",
        )
        .bind(account_id)
        .bind(limit.clamp(1, 100))
        .fetch_all(self.db.pool())
        .await
        .map_err(|e| Ao3Error::Db(format!("continue_reading: {e}")))?;

        Ok(rows
            .into_iter()
            .map(
                |(
                    work_id,
                    chapter_idx,
                    block_idx,
                    char_offset,
                    pct,
                    updated_at,
                    title,
                    authors_json,
                    chapter_count,
                )| ContinueReadingItem {
                    progress: ReadingProgress {
                        account_id,
                        work_id,
                        chapter_idx,
                        block_idx,
                        char_offset,
                        pct,
                        updated_at,
                    },
                    title,
                    authors: serde_json::from_str(&authors_json).unwrap_or_default(),
                    chapter_count: usize::try_from(chapter_count).unwrap_or(1),
                },
            )
            .collect())
    }

    async fn verify_restricted_access(&self, account_id: Option<i64>, work_id: &str) -> Result<()> {
        let Some(aid) = account_id else {
            return Err(Ao3Error::RestrictedWork);
        };
        let verified: Option<i64> = sqlx::query_scalar(
            "SELECT verified_at FROM ao3_restricted_access WHERE account_id = ? AND work_id = ?",
        )
        .bind(aid)
        .bind(work_id)
        .fetch_optional(self.db.pool())
        .await
        .map_err(|e| Ao3Error::Db(format!("check restricted_access: {e}")))?;
        if verified.is_some() {
            return Ok(());
        }
        let sess_arc = self.get_or_load_session(aid).await?;
        let mut sess = sess_arc.lock().await;
        if sess.ensure_active().await?.is_usable() {
            Ok(())
        } else {
            Err(Ao3Error::RestrictedWork)
        }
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
