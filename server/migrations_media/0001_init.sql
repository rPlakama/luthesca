-- Luthesca `media.db` schema (InitialIMPL.md §A.1.3, task T1.1).

CREATE TABLE IF NOT EXISTS covers (
    id              TEXT PRIMARY KEY,              -- Content/source hash
    file_orig       TEXT,                          -- Capped <= 4096px blob relative filename
    file_thumb      TEXT NOT NULL,                 -- <= 320px WebP/JPEG thumbnail relative filename
    hash            TEXT NOT NULL,                 -- SHA-256/MD5 of cover bytes
    width           INTEGER NOT NULL,
    height          INTEGER NOT NULL,
    mime            TEXT NOT NULL,
    size_bytes      INTEGER NOT NULL,
    fetched_at      INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS color_seed (
    cover_hash      TEXT NOT NULL,
    mode            TEXT NOT NULL,                 -- 'dominant' | 'colorful'
    engine          TEXT NOT NULL,                 -- 'seed-v1'
    seed            INTEGER NOT NULL,              -- ARGB u32
    colorfulness    REAL NOT NULL,
    used            INTEGER NOT NULL,
    PRIMARY KEY (cover_hash, mode, engine)
);

CREATE TABLE IF NOT EXISTS cover_color (
    cover_id        TEXT PRIMARY KEY,
    cover_hash      TEXT NOT NULL,
    scheme          TEXT NOT NULL,
    seed            INTEGER NOT NULL,
    colorfulness    REAL NOT NULL,
    dark_json       TEXT NOT NULL,                 -- 32 M3 roles (#rrggbb)
    light_json      TEXT NOT NULL,                 -- 32 M3 roles (#rrggbb)
    generator       TEXT NOT NULL,                 -- luthesca-theme/<spec>/<variant>/<source>/<contrast>/<sat>
    role_hash       TEXT NOT NULL,
    generated_at    INTEGER NOT NULL
);

-- Pre-indexed page lists & dimensions for fast manga/PDF random page access
CREATE TABLE IF NOT EXISTS archive_entries (
    work_id         TEXT NOT NULL,
    page_idx        INTEGER NOT NULL,
    chapter_idx     INTEGER NOT NULL DEFAULT 1,
    entry_name      TEXT NOT NULL,
    width           INTEGER,
    height          INTEGER,
    byte_size       INTEGER,
    PRIMARY KEY (work_id, page_idx)
);

CREATE TABLE IF NOT EXISTS media_meta (
    key             TEXT PRIMARY KEY,
    value           TEXT NOT NULL
);
