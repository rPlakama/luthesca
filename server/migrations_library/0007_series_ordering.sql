-- Structured series-position evidence, ordering provenance and the canonical
-- sort key used by every series-ordered catalog query.
--
-- `series_order` stays populated for backwards compatibility; the new columns
-- split chapter/volume evidence and store the precomputed lexicographic key
-- (`rank|primary|secondary|kind|natural-title`, see
-- `scanner::series_order`).

ALTER TABLE works ADD COLUMN series_volume REAL;
ALTER TABLE works ADD COLUMN series_chapter REAL;
ALTER TABLE works ADD COLUMN series_sub REAL;
ALTER TABLE works ADD COLUMN series_kind TEXT;
ALTER TABLE works ADD COLUMN series_order_source TEXT;
ALTER TABLE works ADD COLUMN series_sort_key TEXT;

CREATE INDEX IF NOT EXISTS idx_works_series_canonical
    ON works (series_id, series_sort_key, id);

-- Reserved for the later consensus-scheme pass; nullable until inferred.
ALTER TABLE series ADD COLUMN numbering_scheme TEXT;
ALTER TABLE series ADD COLUMN numbering_scheme_confidence REAL;
