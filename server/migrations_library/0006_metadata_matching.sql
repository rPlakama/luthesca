-- Metadata matching & opt-in auto-match schema (Kavita / Jellyfin style).
-- Adds per-library auto-match opt-in, series/work match tracking & field locks,
-- series_tags, cross-provider external IDs, and a persistent SQLite match queue.

-- Per-library opt-in (default 0 = off) and policy overrides
ALTER TABLE library_roots ADD COLUMN auto_match INTEGER NOT NULL DEFAULT 0;
ALTER TABLE library_roots ADD COLUMN match_policy_json TEXT NOT NULL DEFAULT '{}';

-- Series-level enriched metadata, match tracking, and overwrite locks
ALTER TABLE series ADD COLUMN status TEXT;
ALTER TABLE series ADD COLUMN release_year INTEGER;
ALTER TABLE series ADD COLUMN alt_titles_json TEXT NOT NULL DEFAULT '[]';
ALTER TABLE series ADD COLUMN metadata_locked INTEGER NOT NULL DEFAULT 0;
ALTER TABLE series ADD COLUMN locked_fields_json TEXT NOT NULL DEFAULT '[]';
ALTER TABLE series ADD COLUMN match_status TEXT NOT NULL DEFAULT 'unmatched';
ALTER TABLE series ADD COLUMN match_provider TEXT;
ALTER TABLE series ADD COLUMN match_external_id TEXT;
ALTER TABLE series ADD COLUMN match_confidence REAL;
ALTER TABLE series ADD COLUMN matched_at INTEGER;
ALTER TABLE series ADD COLUMN last_match_attempt_at INTEGER;
ALTER TABLE series ADD COLUMN next_match_retry_at INTEGER;

-- Work-level enriched metadata, ISBN, match tracking, and overwrite locks
ALTER TABLE works ADD COLUMN release_year INTEGER;
ALTER TABLE works ADD COLUMN isbn TEXT;
ALTER TABLE works ADD COLUMN metadata_locked INTEGER NOT NULL DEFAULT 0;
ALTER TABLE works ADD COLUMN locked_fields_json TEXT NOT NULL DEFAULT '[]';
ALTER TABLE works ADD COLUMN match_status TEXT NOT NULL DEFAULT 'unmatched';
ALTER TABLE works ADD COLUMN match_provider TEXT;
ALTER TABLE works ADD COLUMN match_external_id TEXT;
ALTER TABLE works ADD COLUMN match_confidence REAL;
ALTER TABLE works ADD COLUMN matched_at INTEGER;
ALTER TABLE works ADD COLUMN last_match_attempt_at INTEGER;
ALTER TABLE works ADD COLUMN next_match_retry_at INTEGER;

-- Series-level tags (genre / theme / demographic / custom)
CREATE TABLE IF NOT EXISTS series_tags (
    series_id       TEXT NOT NULL REFERENCES series(id) ON DELETE CASCADE,
    tag_id          INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY (series_id, tag_id)
);
CREATE INDEX IF NOT EXISTS idx_series_tags_tag ON series_tags (tag_id, series_id);

-- Cross-provider external IDs discovered during matching or container inspection
CREATE TABLE IF NOT EXISTS metadata_external_ids (
    target_kind     TEXT NOT NULL CHECK (target_kind IN ('series', 'work')),
    target_id       TEXT NOT NULL,
    provider        TEXT NOT NULL,
    external_id     TEXT NOT NULL,
    url             TEXT,
    PRIMARY KEY (target_kind, target_id, provider)
);
CREATE INDEX IF NOT EXISTS idx_meta_ext_ids_lookup
    ON metadata_external_ids (provider, external_id);

-- Persistent background auto-match queue (survives restarts; priority-ordered)
CREATE TABLE IF NOT EXISTS metadata_match_jobs (
    id              TEXT PRIMARY KEY,
    target_kind     TEXT NOT NULL CHECK (target_kind IN ('series', 'work')),
    target_id       TEXT NOT NULL,
    library_id      TEXT NOT NULL REFERENCES library_roots(id) ON DELETE CASCADE,
    priority        INTEGER NOT NULL DEFAULT 0, -- 10=manual, 5=new scan, 0=refresh
    state           TEXT NOT NULL DEFAULT 'pending'
                        CHECK (state IN ('pending', 'running', 'done', 'failed', 'needs_review')),
    attempts        INTEGER NOT NULL DEFAULT 0,
    last_error      TEXT,
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL,
    UNIQUE (target_kind, target_id)
);
CREATE INDEX IF NOT EXISTS idx_match_jobs_queue
    ON metadata_match_jobs (state, priority DESC, created_at ASC);
