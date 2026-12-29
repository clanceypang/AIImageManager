-- Migration 010 · Asset full-text search (FTS5 trigram)
-- Indexes filename + folder for substring search (>= 3 chars); tags and
-- character metadata are matched by subqueries in core::search.

CREATE VIRTUAL TABLE IF NOT EXISTS assets_fts USING fts5(
    filename,
    folder,
    tokenize = 'trigram'
);

INSERT INTO assets_fts(rowid, filename, folder)
SELECT id, filename, folder FROM assets
WHERE id NOT IN (SELECT rowid FROM assets_fts);

CREATE TRIGGER IF NOT EXISTS assets_fts_ai AFTER INSERT ON assets BEGIN
    INSERT INTO assets_fts(rowid, filename, folder) VALUES (new.id, new.filename, new.folder);
END;

CREATE TRIGGER IF NOT EXISTS assets_fts_au AFTER UPDATE OF filename, folder ON assets BEGIN
    DELETE FROM assets_fts WHERE rowid = old.id;
    INSERT INTO assets_fts(rowid, filename, folder) VALUES (new.id, new.filename, new.folder);
END;

CREATE TRIGGER IF NOT EXISTS assets_fts_ad AFTER DELETE ON assets BEGIN
    DELETE FROM assets_fts WHERE rowid = old.id;
END;
