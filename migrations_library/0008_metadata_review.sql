-- Persist scored candidate snapshots for metadata matches awaiting admin review
-- so the review pop-up loads immediately without re-querying external providers.

ALTER TABLE metadata_match_jobs ADD COLUMN candidates_json TEXT;
