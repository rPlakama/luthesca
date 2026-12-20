//! WebView / extension / `Copy as cURL` session handoff for [`super::Ao3Service`].

use crate::error::Result;
use crate::handoff::HandoffRequest;
use crate::session::{AccountSession, SessionState, SessionStatus};
use crate::session_store::StoredSession;

use super::Ao3Service;

impl Ao3Service {
    /// Applies a validated handoff session to `account_id`, persists it in both
    /// the runtime session table and the encrypted WebView session store, and
    /// returns the refreshed public status.
    pub async fn handoff_session(
        &self,
        account_id: i64,
        request: HandoffRequest,
    ) -> Result<SessionStatus> {
        let _cfg = self.ensure_enabled()?;
        let sess_arc = self.get_or_load_session(account_id).await?;
        let mut sess = sess_arc.lock().await;
        let _state = sess
            .apply_stored_session(&request.session, request.username_hint.as_deref())
            .await?;

        let mut persisted = request.session;
        if let Ok(token) = sess.csrf_token() {
            persisted.csrf_token = Some(token.to_string());
        }
        persisted.is_authenticated = _state == SessionState::Active;
        persisted.touch();

        sess.save_to_db(self.db.pool(), self.cipher.as_ref())
            .await?;
        self.session_store().save(account_id, &persisted).await?;
        Ok(sess.status())
    }

    /// Loads the encrypted handoff session for `account_id` and applies its
    /// captured User-Agent / CSRF token / cookies without network I/O.
    pub(crate) async fn apply_stored_handoff_state(
        &self,
        account_id: i64,
        session: &mut AccountSession,
    ) -> Result<bool> {
        let Some(stored) = self.session_store().load(account_id).await? else {
            return Ok(false);
        };
        session.apply_stored_session_offline(&stored)
    }

    /// Removes a previously handed-off session (used on cookie import, password
    /// login, and logout so a stale WebView User-Agent cannot leak into a new login).
    pub(crate) async fn clear_handoff_store(&self, account_id: i64) -> Result<()> {
        let _ = self.session_store().delete(account_id).await?;
        Ok(())
    }

    /// Keeps the encrypted handoff store aligned with the live jar/CSRF when a
    /// captured WebView User-Agent session receives refreshed cookies.
    pub(crate) async fn sync_handoff_store(
        &self,
        account_id: i64,
        session: &AccountSession,
    ) -> Result<()> {
        let Some(user_agent) = session.captured_user_agent() else {
            return Ok(());
        };
        let store = self.session_store();
        if !store.exists(account_id).await? {
            return Ok(());
        }
        let csrf = session.csrf_token().ok().map(str::to_string);
        let stored = StoredSession::from_jar(
            user_agent,
            session.client().jar(),
            ".archiveofourown.org",
            true,
            csrf,
            session.state() == SessionState::Active,
        );
        store.save(account_id, &stored).await
    }
}
