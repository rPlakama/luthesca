-- Persistent standalone store of valid public AO3 tags (`ao3_known_tags.db`).
-- Contains ONLY public valid AO3 tags (never sessions, credentials, user data,
-- or restricted works) so operators can safely share or swap this `.db` file.
--
-- Uses an explicit `id INTEGER PRIMARY KEY` so SQLite `VACUUM` / `VACUUM INTO`
-- preserves rowids verbatim and keeps the external-content FTS5 index valid.
CREATE TABLE IF NOT EXISTS ao3_known_tags (
    id             INTEGER PRIMARY KEY,
    kind           TEXT NOT NULL,
    name_lower     TEXT NOT NULL,
    name           TEXT NOT NULL,
    canonical      INTEGER NOT NULL DEFAULT 0,
    canonical_name TEXT,
    work_count     INTEGER,
    use_count      INTEGER NOT NULL DEFAULT 1,
    source         TEXT NOT NULL DEFAULT 'observed',
    first_seen_at  INTEGER NOT NULL,
    last_seen_at   INTEGER NOT NULL,
    UNIQUE (kind, name_lower)
);

CREATE INDEX IF NOT EXISTS idx_ao3_known_tags_kind_rank
    ON ao3_known_tags(kind, canonical DESC, work_count DESC, use_count DESC, name_lower ASC);

CREATE INDEX IF NOT EXISTS idx_ao3_known_tags_name_lower
    ON ao3_known_tags(name_lower);

-- External-content FTS5 index anchored to stable `id` and kept strictly in sync.
CREATE VIRTUAL TABLE IF NOT EXISTS ao3_known_tags_fts USING fts5(
    name,
    content='ao3_known_tags',
    content_rowid='id',
    tokenize='unicode61'
);

CREATE TRIGGER IF NOT EXISTS ao3_known_tags_ai AFTER INSERT ON ao3_known_tags BEGIN
    INSERT INTO ao3_known_tags_fts(rowid, name) VALUES (new.id, new.name);
END;

CREATE TRIGGER IF NOT EXISTS ao3_known_tags_ad AFTER DELETE ON ao3_known_tags BEGIN
    INSERT INTO ao3_known_tags_fts(ao3_known_tags_fts, rowid, name)
    VALUES ('delete', old.id, old.name);
END;

CREATE TRIGGER IF NOT EXISTS ao3_known_tags_au AFTER UPDATE OF name ON ao3_known_tags
WHEN old.name IS NOT new.name BEGIN
    INSERT INTO ao3_known_tags_fts(ao3_known_tags_fts, rowid, name)
    VALUES ('delete', old.id, old.name);
    INSERT INTO ao3_known_tags_fts(rowid, name) VALUES (new.id, new.name);
END;
