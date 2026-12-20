-- Luthesca `library.db` schema (InitialIMPL.md §A.1.3, task T1.1).
-- WAL + foreign_keys are enforced per connection by `crate::db`.

-- Accounts & Auth
CREATE TABLE IF NOT EXISTS accounts (
    id              TEXT PRIMARY KEY,              -- UUIDv7 / ULID
    username        TEXT NOT NULL UNIQUE COLLATE NOCASE,
    display_name    TEXT NOT NULL,
    password_hash   TEXT NOT NULL,                 -- $osl-scrypt$ln=15,r=8,p=1$<salt_hex>$<dk_hex>
    role            TEXT NOT NULL DEFAULT 'user' CHECK (role IN ('admin', 'user')),
    is_active       INTEGER NOT NULL DEFAULT 1,
    prefs_json      TEXT NOT NULL DEFAULT '{}',    -- Theme, M3 spec/variant, reader typography defaults
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS sessions (
    token_hash      TEXT PRIMARY KEY,              -- HMAC-SHA256(SecretKey-derived pepper, raw_token)
    account_id      TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    csrf_secret_enc TEXT NOT NULL,                 -- AES-256-GCM (AAD: b"luthesca/session-csrf")
    user_agent      TEXT,
    created_at      INTEGER NOT NULL,
    last_seen_at    INTEGER NOT NULL,              -- Instant WAL commit (0 fsync; batched at checkpoint)
    expires_at      INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_sessions_account ON sessions (account_id);
CREATE INDEX IF NOT EXISTS idx_sessions_expires ON sessions (expires_at);

-- Library Roots & Per-Account Access Control
CREATE TABLE IF NOT EXISTS library_roots (
    id              TEXT PRIMARY KEY,
    name            TEXT NOT NULL,
    media_type      TEXT NOT NULL CHECK (media_type IN ('manga', 'novel', 'book')),
    paths_json      TEXT NOT NULL,                 -- JSON array of canonical Linux paths
    enabled         INTEGER NOT NULL DEFAULT 1,
    last_scan_at    INTEGER,
    last_scan_ms    INTEGER,
    created_at      INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS account_library_access (
    account_id      TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    library_id      TEXT NOT NULL REFERENCES library_roots(id) ON DELETE CASCADE,
    can_read        INTEGER NOT NULL DEFAULT 1,
    PRIMARY KEY (account_id, library_id)
);

-- Future C.1 Seam (unused in A.1/B.1; zero runtime coupling)
CREATE TABLE IF NOT EXISTS external_connectors (
    id              TEXT PRIMARY KEY,
    kind            TEXT NOT NULL,                 -- e.g. 'ao3instance'
    base_url        TEXT NOT NULL,
    auth_blob_enc   TEXT,                          -- AES-256-GCM (AAD: b"luthesca/ext-cred")
    enabled         INTEGER NOT NULL DEFAULT 0,
    created_at      INTEGER NOT NULL
);

-- Catalog: Series, Works, Chapters, Tags
CREATE TABLE IF NOT EXISTS series (
    id              TEXT PRIMARY KEY,
    library_id      TEXT NOT NULL REFERENCES library_roots(id) ON DELETE CASCADE,
    title           TEXT NOT NULL,
    sort_title      TEXT NOT NULL,
    author          TEXT,
    summary         TEXT,
    cover_id        TEXT,
    updated_at      INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_series_lib_sort ON series (library_id, sort_title);

CREATE TABLE IF NOT EXISTS works (
    id                  TEXT PRIMARY KEY,
    library_id          TEXT NOT NULL REFERENCES library_roots(id) ON DELETE CASCADE,
    series_id           TEXT REFERENCES series(id) ON DELETE SET NULL,
    series_order        REAL,
    media_type          TEXT NOT NULL CHECK (media_type IN ('manga', 'novel', 'book')),
    format              TEXT NOT NULL CHECK (format IN (
                            'cbz', 'cbr', 'cb7', 'cbt', 'img_dir',
                            'pdf', 'xps', 'djvu',
                            'epub', 'epub_fxl', 'fb2', 'mobi', 'azw3',
                            'html', 'txt', 'md', 'docx', 'odt', 'rtf'
                        )),
    render_pipeline     TEXT NOT NULL CHECK (render_pipeline IN ('pages', 'text')),
    title               TEXT NOT NULL,
    sort_title          TEXT NOT NULL,
    author              TEXT,
    summary             TEXT,
    language            TEXT,
    fs_path             TEXT NOT NULL UNIQUE,      -- Canonical UTF-8 or lossy-display path; fs_path_b64 for raw non-UTF-8 Linux paths if needed
    fs_inode            INTEGER NOT NULL,
    fs_size             INTEGER NOT NULL,
    fs_mtime_ns         INTEGER NOT NULL,
    content_hash        TEXT,
    page_count          INTEGER NOT NULL DEFAULT 0,
    chapter_count       INTEGER NOT NULL DEFAULT 0,
    cover_id            TEXT,
    -- Reserved C.1 external source columns:
    source_kind         TEXT NOT NULL DEFAULT 'local' CHECK (source_kind IN ('local', 'ao3instance', 'external')),
    source_connector_id TEXT REFERENCES external_connectors(id) ON DELETE SET NULL,
    external_id         TEXT,
    added_at            INTEGER NOT NULL,
    updated_at          INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_works_library_sort ON works (library_id, sort_title);
CREATE INDEX IF NOT EXISTS idx_works_series_order ON works (series_id, series_order);
CREATE INDEX IF NOT EXISTS idx_works_added_at ON works (added_at DESC);

CREATE TABLE IF NOT EXISTS chapters (
    id              TEXT PRIMARY KEY,
    work_id         TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    idx             INTEGER NOT NULL,              -- 1-based display order
    title           TEXT NOT NULL,
    href            TEXT NOT NULL,                 -- Archive entry path / spine href / dir subpath
    page_count      INTEGER NOT NULL DEFAULT 0,    -- Manga pages or PDF page span
    word_count      INTEGER NOT NULL DEFAULT 0,    -- Novel/Book word count
    UNIQUE (work_id, idx)
);
CREATE INDEX IF NOT EXISTS idx_chapters_work_idx ON chapters (work_id, idx);

CREATE TABLE IF NOT EXISTS tags (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    kind            TEXT NOT NULL DEFAULT 'genre', -- 'genre' | 'fandom' | 'author' | 'character' | 'custom'
    name            TEXT NOT NULL,
    UNIQUE (kind, name)
);

CREATE TABLE IF NOT EXISTS work_tags (
    work_id         TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    tag_id          INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY (work_id, tag_id)
);
CREATE INDEX IF NOT EXISTS idx_work_tags_tag ON work_tags (tag_id, work_id);

-- Multi-Account User State (Content-Anchored Progress compatible with ao3instance)
CREATE TABLE IF NOT EXISTS reading_progress (
    account_id      TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    work_id         TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    chapter_idx     INTEGER NOT NULL DEFAULT 1,
    page_idx        INTEGER NOT NULL DEFAULT 0,    -- Manga/PDF 0-based page index
    block_idx       INTEGER NOT NULL DEFAULT 0,    -- Novel/EPUB deterministic block anchor (ao3instance parity)
    char_offset     INTEGER NOT NULL DEFAULT 0,    -- Novel/EPUB intra-block offset
    pct             REAL NOT NULL DEFAULT 0.0,     -- 0.0..=1.0
    completed       INTEGER NOT NULL DEFAULT 0,
    updated_at      INTEGER NOT NULL,              -- Millisecond epoch for LWW conflict resolution
    PRIMARY KEY (account_id, work_id)
);
CREATE INDEX IF NOT EXISTS idx_progress_account_updated ON reading_progress (account_id, updated_at DESC);

CREATE TABLE IF NOT EXISTS bookmarks (
    id              TEXT PRIMARY KEY,
    account_id      TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    work_id         TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    chapter_idx     INTEGER NOT NULL DEFAULT 1,
    page_idx        INTEGER NOT NULL DEFAULT 0,
    block_idx       INTEGER NOT NULL DEFAULT 0,
    char_offset     INTEGER NOT NULL DEFAULT 0,
    label           TEXT NOT NULL DEFAULT '',
    created_at      INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_bookmarks_account_work ON bookmarks (account_id, work_id);

CREATE TABLE IF NOT EXISTS collections (
    id              TEXT PRIMARY KEY,
    account_id      TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    name            TEXT NOT NULL,
    description     TEXT NOT NULL DEFAULT '',
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL,
    UNIQUE (account_id, name)
);

CREATE TABLE IF NOT EXISTS collection_items (
    collection_id   TEXT NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
    work_id         TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    position        INTEGER NOT NULL DEFAULT 0,
    added_at        INTEGER NOT NULL,
    PRIMARY KEY (collection_id, work_id)
);

CREATE TABLE IF NOT EXISTS read_history (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id      TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    work_id         TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    chapter_idx     INTEGER NOT NULL DEFAULT 1,
    opened_at       INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_history_account_time ON read_history (account_id, opened_at DESC);

-- Full-Text Search (Standalone FTS5 kept in sync via revision-gated rebuild)
CREATE VIRTUAL TABLE IF NOT EXISTS work_search USING fts5(
    work_id UNINDEXED,
    library_id UNINDEXED,
    media_type UNINDEXED,
    title,
    author,
    series_title,
    tags_text,
    tokenize = 'unicode61 remove_diacritics 2'
);

CREATE TABLE IF NOT EXISTS meta (
    key             TEXT PRIMARY KEY,
    value           TEXT NOT NULL
);
