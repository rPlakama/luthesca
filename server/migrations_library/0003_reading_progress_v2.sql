-- Reading-progress v2 (EPUB/text reader remediation, P2 of
-- docs/epub-reader-analysis/03-synthesis.md, finding D4).
--
-- `pct` keeps its v1 meaning: the fraction *inside* the current chapter for
-- `render_pipeline = 'text'` (block+offset anchor, see
-- `crates/luthesca-wasm/src/novel/anchor.rs`) and the whole-work page fraction
-- for `render_pipeline = 'pages'`. The shared UI rendered `pct` as whole-work
-- progress, which was dishonest for text works. `total_pct` is the honest,
-- server-computed, whole-work progression; it is additive and backfilled here.
--
-- `finished_at` stamps the first time a work was observed as finished (0 means
-- "not finished"). The server never clears it once set (re-reading keeps the
-- original completion; see `server/user_state/progress.rs`).
--
-- 0001/0002 are checksum-immutable, so the v2 fields land as a new migration.

ALTER TABLE reading_progress ADD COLUMN total_pct REAL NOT NULL DEFAULT 0.0;
ALTER TABLE reading_progress ADD COLUMN finished_at INTEGER NOT NULL DEFAULT 0;

-- Pages pipeline: `pct` already is work-level progression.
UPDATE reading_progress
SET total_pct = MIN(MAX(pct, 0.0), 1.0)
WHERE work_id IN (SELECT id FROM works WHERE render_pipeline = 'pages');

-- Text pipeline: word-count-weighted position across the *readable* chapters
-- (`chapters.word_count > 0`):
--   total_pct = (Σ words(idx < chapter_idx) + pct × words(chapter_idx))
--               / Σ words(readable chapters)
-- Correlated scalar subqueries are used instead of `UPDATE ... FROM` so the
-- statement runs on every SQLite the server can be linked against (the UPDATE
-- FROM form needs 3.33+).
UPDATE reading_progress
SET total_pct = CASE
        WHEN (
            SELECT COALESCE(SUM(c.word_count), 0)
            FROM chapters AS c
            WHERE c.work_id = reading_progress.work_id AND c.word_count > 0
        ) > 0
        THEN MIN(
            MAX(
                (
                    (
                        SELECT COALESCE(SUM(c.word_count), 0)
                        FROM chapters AS c
                        WHERE c.work_id = reading_progress.work_id
                          AND c.word_count > 0
                          AND c.idx < reading_progress.chapter_idx
                    ) + reading_progress.pct * (
                        SELECT COALESCE(MAX(c.word_count), 0)
                        FROM chapters AS c
                        WHERE c.work_id = reading_progress.work_id
                          AND c.word_count > 0
                          AND c.idx = reading_progress.chapter_idx
                    )
                ) / (
                    SELECT SUM(c.word_count)
                    FROM chapters AS c
                    WHERE c.work_id = reading_progress.work_id AND c.word_count > 0
                ),
                0.0
            ),
            1.0
        )
        -- No readable word weights (e.g. a pre-extraction text work): fall
        -- back to the uniform chapter model used by the v1 UI.
        ELSE MIN(
            MAX(
                (reading_progress.chapter_idx - 1 + reading_progress.pct) / MAX(
                    COALESCE(
                        (SELECT w.chapter_count FROM works AS w
                         WHERE w.id = reading_progress.work_id),
                        0
                    ),
                    1
                ),
                0.0
            ),
            1.0
        )
    END
WHERE work_id IN (SELECT id FROM works WHERE render_pipeline = 'text');
