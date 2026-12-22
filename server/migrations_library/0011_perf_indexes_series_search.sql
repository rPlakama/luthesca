-- W1-S2: hot keyset-ordering indexes, the collection-item reverse lookup, a
-- backfill of the canonical series sort key, and the standalone FTS5
-- projection used by series search.

-- Added / updated orderings include the `id` tie-break so keyset pages never
-- need a temp B-tree sort. `updated_at` composites exist in 0010; re-declaring
-- them with IF NOT EXISTS keeps this migration self-describing.
CREATE INDEX IF NOT EXISTS idx_works_added_id
    ON works (added_at DESC, id DESC);

CREATE INDEX IF NOT EXISTS idx_works_lib_added_id
    ON works (library_id, added_at DESC, id DESC);

CREATE INDEX IF NOT EXISTS idx_works_updated_id
    ON works (updated_at DESC, id DESC);

CREATE INDEX IF NOT EXISTS idx_works_lib_sort_title_id
    ON works (library_id, sort_title ASC, id ASC);

CREATE INDEX IF NOT EXISTS idx_series_updated_id
    ON series (updated_at DESC, id DESC);

CREATE INDEX IF NOT EXISTS idx_series_sort_title_id
    ON series (sort_title ASC, id ASC);

-- Reverse lookup for "which collections contain this work" and FK cascades.
CREATE INDEX IF NOT EXISTS idx_collection_items_work
    ON collection_items (work_id);

-- Backfill canonical series keys for series works scanned before 0007 stored
-- them. The expression mirrors `catalog::keyset::SERIES_ORDER_KEY_SQL` so the
-- composite `(series_id, series_sort_key, id)` index can answer series-ordered
-- keyset pages without a per-row fallback expression.
UPDATE works
SET series_sort_key = CASE
        WHEN series_order IS NOT NULL THEN
            '0|' || printf('%012d',
                CAST(ROUND(CASE WHEN series_order < 0 THEN 0 ELSE series_order END * 10000)
                    AS INTEGER))
                || '|000000000000|0|' || sort_title
        ELSE '2|000000000000|000000000000|4|' || sort_title
    END
WHERE series_id IS NOT NULL AND series_sort_key IS NULL;

-- Series text search projection; rebuilt revision-gated alongside
-- `work_search` by `search::rebuild_from_library`.
CREATE VIRTUAL TABLE IF NOT EXISTS series_search USING fts5(
    series_id UNINDEXED,
    library_id UNINDEXED,
    title,
    author,
    tokenize = 'unicode61 remove_diacritics 2'
);
