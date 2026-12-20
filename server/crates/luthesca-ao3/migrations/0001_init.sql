-- Luthesca AO3 database schema (ao3.db).
-- Multi-account isolated: all user-specific tables are keyed by `account_id`.

CREATE TABLE IF NOT EXISTS ao3_sessions (
    account_id     INTEGER PRIMARY KEY,
    ao3_username   TEXT NOT NULL,
    cookie_jar_enc TEXT NOT NULL,
    pseuds_json    TEXT NOT NULL DEFAULT '[]',
    state          TEXT NOT NULL DEFAULT 'imported',
    updated_at     INTEGER NOT NULL,
    verified_at    INTEGER
);

CREATE TABLE IF NOT EXISTS ao3_works (
    work_id              TEXT PRIMARY KEY,
    title                TEXT NOT NULL,
    authors_json         TEXT NOT NULL DEFAULT '[]',
    summary_html         TEXT,
    fandoms_json         TEXT NOT NULL DEFAULT '[]',
    relationships_json   TEXT NOT NULL DEFAULT '[]',
    characters_json      TEXT NOT NULL DEFAULT '[]',
    additional_tags_json TEXT NOT NULL DEFAULT '[]',
    warnings_json        TEXT NOT NULL DEFAULT '[]',
    categories_json      TEXT NOT NULL DEFAULT '[]',
    rating               TEXT,
    language             TEXT,
    published_at         TEXT,
    complete             INTEGER,
    word_count           INTEGER,
    kudos                INTEGER,
    comment_count        INTEGER,
    hits                 INTEGER,
    bookmarks            INTEGER,
    chapter_count        INTEGER NOT NULL DEFAULT 1,
    comment_form_present INTEGER NOT NULL DEFAULT 0,
    restricted           INTEGER NOT NULL DEFAULT 0,
    fetched_at           INTEGER NOT NULL
);

-- Standalone FTS5 table synced via helper / triggers for offline work search.
CREATE VIRTUAL TABLE IF NOT EXISTS ao3_works_fts USING fts5(
    work_id UNINDEXED,
    title,
    authors,
    summary_text,
    fandoms,
    relationships,
    characters,
    additional_tags
);

CREATE TABLE IF NOT EXISTS ao3_chapters (
    work_id           TEXT NOT NULL,
    chapter_idx       INTEGER NOT NULL,
    ao3_chapter_id    TEXT,
    title             TEXT,
    summary_html      TEXT,
    notes_before_html TEXT,
    body_html         TEXT NOT NULL,
    notes_after_html  TEXT,
    word_count        INTEGER,
    fetched_at        INTEGER NOT NULL,
    PRIMARY KEY (work_id, chapter_idx),
    FOREIGN KEY (work_id) REFERENCES ao3_works(work_id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS ao3_restricted_access (
    account_id  INTEGER NOT NULL,
    work_id     TEXT NOT NULL,
    verified_at INTEGER NOT NULL,
    PRIMARY KEY (account_id, work_id)
);

CREATE TABLE IF NOT EXISTS ao3_images (
    hash       TEXT PRIMARY KEY,
    source_url TEXT NOT NULL,
    mime       TEXT NOT NULL,
    bytes      BLOB NOT NULL,
    fetched_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS ao3_comments (
    work_id       TEXT NOT NULL,
    chapter_idx   INTEGER NOT NULL DEFAULT 0,
    total_count   INTEGER,
    has_more      INTEGER NOT NULL DEFAULT 0,
    comments_json TEXT NOT NULL DEFAULT '[]',
    fetched_at    INTEGER NOT NULL,
    PRIMARY KEY (work_id, chapter_idx)
);

CREATE TABLE IF NOT EXISTS ao3_list_cache (
    account_id   INTEGER NOT NULL,
    list_kind    TEXT NOT NULL,
    page         INTEGER NOT NULL DEFAULT 1,
    payload_json TEXT NOT NULL,
    fetched_at   INTEGER NOT NULL,
    PRIMARY KEY (account_id, list_kind, page)
);

CREATE TABLE IF NOT EXISTS ao3_search_cache (
    query_hash   TEXT PRIMARY KEY,
    payload_json TEXT NOT NULL,
    fetched_at   INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS ao3_progress (
    account_id  INTEGER NOT NULL,
    work_id     TEXT NOT NULL,
    chapter_idx INTEGER NOT NULL DEFAULT 1,
    block_idx   INTEGER NOT NULL DEFAULT 0,
    char_offset INTEGER NOT NULL DEFAULT 0,
    pct         REAL NOT NULL DEFAULT 0.0,
    updated_at  INTEGER NOT NULL,
    PRIMARY KEY (account_id, work_id)
);
CREATE INDEX IF NOT EXISTS idx_ao3_progress_recent
    ON ao3_progress(account_id, updated_at DESC);

CREATE TABLE IF NOT EXISTS ao3_kudos_sent (
    account_id INTEGER NOT NULL,
    work_id    TEXT NOT NULL,
    sent_at    INTEGER NOT NULL,
    PRIMARY KEY (account_id, work_id)
);

CREATE TABLE IF NOT EXISTS ao3_subscriptions (
    account_id      INTEGER NOT NULL,
    target_kind     TEXT NOT NULL,
    target_id       TEXT NOT NULL,
    subscription_id INTEGER,
    title           TEXT,
    updated_at      INTEGER NOT NULL,
    PRIMARY KEY (account_id, target_kind, target_id)
);

CREATE TABLE IF NOT EXISTS ao3_bookmarks_local (
    account_id  INTEGER NOT NULL,
    work_id     TEXT NOT NULL,
    bookmark_id INTEGER,
    notes       TEXT NOT NULL DEFAULT '',
    tags        TEXT NOT NULL DEFAULT '',
    is_private  INTEGER NOT NULL DEFAULT 0,
    is_rec      INTEGER NOT NULL DEFAULT 0,
    updated_at  INTEGER NOT NULL,
    PRIMARY KEY (account_id, work_id)
);

CREATE TABLE IF NOT EXISTS ao3_reading_flags (
    account_id       INTEGER NOT NULL,
    work_id          TEXT NOT NULL,
    marked_for_later INTEGER NOT NULL DEFAULT 0,
    updated_at       INTEGER NOT NULL,
    PRIMARY KEY (account_id, work_id)
);

CREATE TABLE IF NOT EXISTS ao3_audit_log (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id INTEGER NOT NULL,
    action     TEXT NOT NULL,
    target_id  TEXT NOT NULL,
    status     TEXT NOT NULL,
    detail     TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_ao3_audit_account
    ON ao3_audit_log(account_id, created_at DESC);

CREATE TABLE IF NOT EXISTS ao3_http_errors (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    direction     TEXT NOT NULL,
    method        TEXT NOT NULL,
    path          TEXT NOT NULL,
    status        INTEGER,
    error_kind    TEXT NOT NULL,
    message       TEXT NOT NULL,
    latency_ms    INTEGER,
    retry_after   INTEGER,
    location_path TEXT,
    server_header TEXT,
    cf_ray        TEXT,
    content_type  TEXT,
    created_at    INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS ao3_translation_prefs (
    account_id        INTEGER PRIMARY KEY,
    target_lang       TEXT NOT NULL DEFAULT 'pt-BR',
    engine_kind       TEXT NOT NULL DEFAULT 'ollama',
    endpoint_url      TEXT NOT NULL DEFAULT '',
    model             TEXT NOT NULL DEFAULT '',
    api_key_enc       TEXT NOT NULL DEFAULT '',
    use_admin_default INTEGER NOT NULL DEFAULT 0,
    translate_notes   INTEGER NOT NULL DEFAULT 1,
    glossary_json     TEXT NOT NULL DEFAULT '[]',
    updated_at        INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS ao3_translation_cache (
    work_id         TEXT NOT NULL,
    chapter_idx     INTEGER NOT NULL,
    target_lang     TEXT NOT NULL,
    engine_key      TEXT NOT NULL,
    block_hash      TEXT NOT NULL,
    translated_html TEXT NOT NULL,
    updated_at      INTEGER NOT NULL,
    PRIMARY KEY (work_id, chapter_idx, target_lang, engine_key, block_hash)
);
