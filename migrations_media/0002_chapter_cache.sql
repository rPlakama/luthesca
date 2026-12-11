-- Pre-indexed, zstd-compressed sanitized chapters for sub-millisecond novel/book reads.
-- Keyed by (work_id, chapter_idx) and validated against the source file's (fs_mtime_ns, fs_size).

CREATE TABLE IF NOT EXISTS chapter_cache (
    work_id         TEXT NOT NULL,
    chapter_idx     INTEGER NOT NULL,
    fs_mtime_ns     INTEGER NOT NULL,
    fs_size         INTEGER NOT NULL,
    title           TEXT NOT NULL,
    word_count      INTEGER NOT NULL,
    etag            TEXT NOT NULL,
    blocks_json     TEXT NOT NULL,
    html_zstd       BLOB NOT NULL,
    cached_at       INTEGER NOT NULL,
    PRIMARY KEY (work_id, chapter_idx)
);
