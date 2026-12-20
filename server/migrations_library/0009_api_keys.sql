-- API keys for third-party clients, their instance policy, and work likes.

CREATE TABLE IF NOT EXISTS api_keys (
    id              TEXT PRIMARY KEY,
    account_id      TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    name            TEXT NOT NULL,
    prefix          TEXT NOT NULL UNIQUE,
    token_hash      TEXT NOT NULL UNIQUE,
    scopes_json     TEXT NOT NULL DEFAULT '[]',
    created_at      INTEGER NOT NULL,
    last_used_at    INTEGER,
    expires_at      INTEGER,
    revoked_at      INTEGER
);
CREATE INDEX IF NOT EXISTS idx_api_keys_account ON api_keys (account_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_api_keys_active ON api_keys (revoked_at, expires_at);

CREATE TABLE IF NOT EXISTS api_settings (
    id                      INTEGER PRIMARY KEY CHECK (id = 1),
    enabled                 INTEGER NOT NULL DEFAULT 1,
    user_keys_enabled       INTEGER NOT NULL DEFAULT 1,
    admin_keys_enabled      INTEGER NOT NULL DEFAULT 1,
    max_keys_per_account    INTEGER NOT NULL DEFAULT 20,
    max_requests_per_minute INTEGER NOT NULL DEFAULT 120,
    default_expiry_days     INTEGER NOT NULL DEFAULT 90,
    updated_at              INTEGER NOT NULL DEFAULT 0
);
INSERT OR IGNORE INTO api_settings (id, updated_at) VALUES (1, 0);

CREATE TABLE IF NOT EXISTS work_likes (
    account_id      TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    work_id         TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    created_at      INTEGER NOT NULL,
    PRIMARY KEY (account_id, work_id)
);
CREATE INDEX IF NOT EXISTS idx_work_likes_work ON work_likes (work_id, created_at DESC);
