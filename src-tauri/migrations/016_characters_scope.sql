-- Migration 016 · Library-scoped character metadata (docs/10 P0.1)
-- Character profile metadata (display name, source, author, rating, note,
-- cover, next_seq) is human-curated state and must be isolated per library
-- just like history/AI organizing decisions. Key the table by (root_id, name).
-- Legacy rows are assigned to the root that owns assets in that folder (or
-- the first root) — the previous single-root model had one owner only.

CREATE TABLE characters_v2 (
    root_id       INTEGER NOT NULL DEFAULT 1,
    name          TEXT    NOT NULL,
    display_name  TEXT    NOT NULL DEFAULT '',
    next_seq      INTEGER NOT NULL DEFAULT 1,
    sort_order    INTEGER NOT NULL DEFAULT 0,
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL,
    source        TEXT    NOT NULL DEFAULT '',
    author        TEXT    NOT NULL DEFAULT '',
    rating        INTEGER NOT NULL DEFAULT 1,
    note          TEXT    NOT NULL DEFAULT '',
    cover_asset_id INTEGER,
    PRIMARY KEY (root_id, name)
);

INSERT OR IGNORE INTO characters_v2
    (root_id, name, display_name, next_seq, sort_order, created_at, updated_at,
     source, author, rating, note, cover_asset_id)
SELECT COALESCE(
           (SELECT a.root_id FROM assets a WHERE a.folder = c.name ORDER BY a.id ASC LIMIT 1),
           (SELECT id FROM roots ORDER BY id ASC LIMIT 1),
           1),
       c.name, c.display_name, c.next_seq, c.sort_order, c.created_at, c.updated_at,
       c.source, c.author, c.rating, c.note, c.cover_asset_id
FROM characters c;

DROP TABLE characters;
ALTER TABLE characters_v2 RENAME TO characters;
