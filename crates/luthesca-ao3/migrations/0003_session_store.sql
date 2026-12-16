-- Persistent WebView AO3 session state, encrypted at rest with an
-- account-bound AAD (`luthesca/ao3-session-store/{account_id}`).
-- The decrypted payload follows the `StoredSession` JSON schema:
--   user_agent, cookies[], csrf_token, is_authenticated, updated_at.
CREATE TABLE IF NOT EXISTS ao3_session_store (
    account_id INTEGER PRIMARY KEY,
    state_enc  TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);
