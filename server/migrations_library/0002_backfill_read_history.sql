-- Backfill read_history from pre-existing reading_progress rows once on upgrade
-- so accounts with prior reading activity immediately appear in /history.
INSERT INTO read_history (account_id, work_id, chapter_idx, opened_at)
SELECT rp.account_id, rp.work_id, rp.chapter_idx, rp.updated_at
FROM reading_progress rp
WHERE NOT EXISTS (
    SELECT 1 FROM read_history rh
    WHERE rh.account_id = rp.account_id AND rh.work_id = rp.work_id
);
