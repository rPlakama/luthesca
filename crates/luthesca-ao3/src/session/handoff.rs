//! Applying WebView / cURL / extension handoffs to a live [`AccountSession`].

use crate::crypto::SecretString;
use crate::error::{Ao3Error, Result};
use crate::session_store::StoredSession;
use crate::time::now_secs;

use super::{AccountSession, SessionState};

impl AccountSession {
    /// True when this session is pinned to a captured WebView User-Agent.
    pub fn uses_captured_user_agent(&self) -> bool {
        self.captured_user_agent.is_some()
    }

    /// The captured WebView User-Agent bound to a handoff session, if any.
    pub fn captured_user_agent(&self) -> Option<&str> {
        self.captured_user_agent.as_deref()
    }

    /// Clears any handoff User-Agent (and its solver hint) before a new login/import.
    pub(super) fn clear_captured_user_agent(&mut self) {
        if self.captured_user_agent.take().is_some() {
            self.client.clear_solver_user_agent();
        }
    }

    /// Applies a validated handoff session, resolving the AO3 username from the
    /// hint when supplied or from AO3 when absent.
    pub async fn apply_stored_session(
        &mut self,
        stored: &StoredSession,
        username_hint: Option<&str>,
    ) -> Result<SessionState> {
        let jar = stored.to_jar();
        if !jar.is_complete() {
            return Err(Ao3Error::Validation(
                "handoff session is missing _otwarchive_session or user_credentials for archiveofourown.org"
                    .into(),
            ));
        }

        let snapshot = (
            self.ao3_username.clone(),
            self.ao3_login.clone(),
            self.stored_password.clone(),
            self.client.jar().clone(),
            self.csrf.clone(),
            self.pseuds.clone(),
            self.verified_at,
            self.state,
            self.captured_user_agent.clone(),
        );
        let restore = |session: &mut Self| {
            session.ao3_username = snapshot.0;
            session.ao3_login = snapshot.1;
            session.stored_password = snapshot.2;
            session.client.set_jar(snapshot.3);
            session.csrf = snapshot.4;
            session.pseuds = snapshot.5;
            session.verified_at = snapshot.6;
            session.state = snapshot.7;
            session.captured_user_agent = snapshot.8;
            session.client.clear_clearance();
            if session.captured_user_agent.is_none() {
                session.client.clear_solver_user_agent();
            }
            session.sync_user_agent();
        };

        let user_agent = stored.user_agent.trim();
        self.client.clear_clearance();
        if user_agent.is_empty() {
            self.captured_user_agent = None;
            self.client.clear_solver_user_agent();
        } else {
            self.captured_user_agent = Some(user_agent.to_string());
        }
        self.sync_user_agent();
        self.csrf = stored
            .csrf_token
            .as_deref()
            .map(str::trim)
            .filter(|token| !token.is_empty())
            .map(|token| SecretString::new(token.to_string()));
        self.pseuds.clear();
        self.ao3_login = None;
        self.stored_password = None;

        let hint = username_hint.map(str::trim).filter(|hint| !hint.is_empty());
        let (username, discovered_csrf) = match hint {
            Some(username) => (username.to_string(), None),
            None => match self.discover_username_from_jar(&jar).await {
                Ok(found) => found,
                Err(err) => {
                    restore(self);
                    return Err(err);
                }
            },
        };
        if username.is_empty() {
            restore(self);
            return Err(Ao3Error::Validation(
                "could not determine the AO3 username for the handoff session".into(),
            ));
        }

        self.ao3_username = username;
        self.client.set_jar(jar);
        if self.csrf.is_none()
            && let Some(token) = discovered_csrf
        {
            self.csrf = Some(SecretString::new(token));
        }
        self.state = if stored.is_authenticated {
            SessionState::Active
        } else {
            SessionState::Imported
        };
        self.verified_at = Some(now_secs());
        Ok(self.state)
    }

    /// Applies the persisted User-Agent / CSRF metadata without any network I/O.
    /// Returns `true` when a captured WebView User-Agent is active.
    pub fn apply_stored_session_offline(&mut self, stored: &StoredSession) -> Result<bool> {
        let user_agent = stored.user_agent.trim();
        if !user_agent.is_empty() {
            self.captured_user_agent = Some(user_agent.to_string());
            self.client.clear_clearance();
            self.sync_user_agent();
        }
        if self.csrf.is_none()
            && let Some(token) = stored
                .csrf_token
                .as_deref()
                .map(str::trim)
                .filter(|token| !token.is_empty())
        {
            self.csrf = Some(SecretString::new(token.to_string()));
        }
        let stored_jar = stored.to_jar();
        if !self.client.jar().is_complete() && stored_jar.is_complete() {
            self.client.set_jar(stored_jar);
        }
        if self.state == SessionState::SessionIncomplete && self.client.jar().is_complete() {
            self.state = SessionState::Imported;
        }
        Ok(self.captured_user_agent.is_some())
    }
}
