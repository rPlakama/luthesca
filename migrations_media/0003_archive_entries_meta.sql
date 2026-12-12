-- T1.1: Pre-indexed page dimensions, MIME types, and wide-spread flags for
-- O(1) `/api/v1/works/{id}/page-manifest` serving.

ALTER TABLE archive_entries ADD COLUMN fs_mtime_ns INTEGER NOT NULL DEFAULT 0;
ALTER TABLE archive_entries ADD COLUMN fs_size INTEGER NOT NULL DEFAULT 0;
ALTER TABLE archive_entries ADD COLUMN mime TEXT NOT NULL DEFAULT '';
ALTER TABLE archive_entries ADD COLUMN is_wide INTEGER NOT NULL DEFAULT 0;

CREATE INDEX IF NOT EXISTS idx_archive_entries_work_version
    ON archive_entries (work_id, fs_mtime_ns, fs_size);
