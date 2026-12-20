-- External connector config persistence and AO3 collection items.
-- Adds `config_json` and `updated_at` to `external_connectors`, plus a
-- dedicated `collection_ao3_items` table so AO3 works can be placed into
-- Luthesca collections without weakening `collection_items.work_id` FKs.

ALTER TABLE external_connectors ADD COLUMN config_json TEXT NOT NULL DEFAULT '{}';
ALTER TABLE external_connectors ADD COLUMN updated_at INTEGER NOT NULL DEFAULT 0;

CREATE TABLE IF NOT EXISTS collection_ao3_items (
    collection_id   TEXT NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
    ao3_work_id     TEXT NOT NULL,
    position        INTEGER NOT NULL DEFAULT 0,
    added_at        INTEGER NOT NULL,
    PRIMARY KEY (collection_id, ao3_work_id)
);
CREATE INDEX IF NOT EXISTS idx_collection_ao3_items_pos
    ON collection_ao3_items (collection_id, position, added_at);
