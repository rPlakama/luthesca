-- T3.3: Store zstd-compressed scoped publisher CSS per chapter in media.db.

ALTER TABLE chapter_cache ADD COLUMN css_zstd BLOB NOT NULL DEFAULT X'';
