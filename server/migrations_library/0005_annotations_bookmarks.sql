-- T4.4: Per-account text highlights/annotations and in-reader bookmarks.

CREATE TABLE IF NOT EXISTS annotations (
    id              TEXT PRIMARY KEY,
    account_id      TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    work_id         TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    chapter_idx     INTEGER NOT NULL,
    start_block     INTEGER NOT NULL,
    start_offset    INTEGER NOT NULL,
    end_block       INTEGER NOT NULL,
    end_offset      INTEGER NOT NULL,
    selected_text   TEXT NOT NULL,
    note_md         TEXT NOT NULL DEFAULT '',
    color_slot      INTEGER NOT NULL DEFAULT 0,
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_annotations_account_work
    ON annotations (account_id, work_id, chapter_idx);

CREATE TABLE IF NOT EXISTS reader_bookmarks (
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

CREATE INDEX IF NOT EXISTS idx_reader_bookmarks_account_work
    ON reader_bookmarks (account_id, work_id, created_at DESC);
