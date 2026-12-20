-- Composite performance indexes for hot catalog, series, and reading-history paths.

CREATE INDEX IF NOT EXISTS idx_works_updated_id
    ON works (updated_at DESC, id DESC);

CREATE INDEX IF NOT EXISTS idx_works_lib_updated_id
    ON works (library_id, updated_at DESC, id DESC);

CREATE INDEX IF NOT EXISTS idx_works_lib_media_sort
    ON works (library_id, media_type, sort_title, id);

CREATE INDEX IF NOT EXISTS idx_works_series_lib_sort
    ON works (series_id, library_id, series_sort_key, id);

CREATE INDEX IF NOT EXISTS idx_series_updated_id
    ON series (updated_at DESC, id DESC);

CREATE INDEX IF NOT EXISTS idx_history_account_work_time
    ON read_history (account_id, work_id, opened_at DESC, id DESC);
