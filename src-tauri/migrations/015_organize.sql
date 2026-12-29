-- Migration 015 · Backlog organizing rounds (docs/10 P1)
--
-- A round fixes its member list (stable asset identity + content hash) so
-- progress never drifts while files move. Every member is in exactly one of
-- five mutually exclusive states: unprocessed | archived | pending_name |
-- deferred | conflict. Manual review decisions are recorded separately from
-- the archived count (deduped review records).

CREATE TABLE IF NOT EXISTS organize_rounds (
    id            INTEGER PRIMARY KEY,
    root_id       INTEGER NOT NULL,
    title         TEXT    NOT NULL DEFAULT '',
    status        TEXT    NOT NULL DEFAULT 'active', -- active|closed
    scope_json    TEXT    NOT NULL DEFAULT '{"folder":"未命名"}',
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL,
    docs_saved_at INTEGER,
    docs_error    TEXT
);

CREATE TABLE IF NOT EXISTS organize_groups (
    id          INTEGER PRIMARY KEY,
    round_id    INTEGER NOT NULL REFERENCES organize_rounds(id) ON DELETE CASCADE,
    label       TEXT    NOT NULL DEFAULT '',
    target_char TEXT,
    status      TEXT    NOT NULL DEFAULT 'open', -- open|archived
    origin      TEXT    NOT NULL DEFAULT 'manual', -- manual|cluster|pending|restored
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS organize_items (
    id               INTEGER PRIMARY KEY,
    round_id         INTEGER NOT NULL REFERENCES organize_rounds(id) ON DELETE CASCADE,
    asset_id         INTEGER NOT NULL,
    content_hash     TEXT    NOT NULL,
    orig_rel_path    TEXT    NOT NULL,
    orig_folder      TEXT    NOT NULL,
    orig_filename    TEXT    NOT NULL,
    state            TEXT    NOT NULL DEFAULT 'unprocessed',
                     -- unprocessed|archived|pending_name|deferred|conflict
    prev_state       TEXT,
    prev_group_id    INTEGER,
    group_id         INTEGER,
    locked           INTEGER NOT NULL DEFAULT 0,
    reason           TEXT,
    actual_rel_path  TEXT,
    archived_folder  TEXT,
    archive_op_id    TEXT,
    feedback_state   TEXT    NOT NULL DEFAULT 'none', -- none|pending|done
    feedback_error   TEXT,
    ai_json          TEXT,
    ai_content_hash  TEXT,
    ai_model_version TEXT,
    updated_at       INTEGER NOT NULL,
    UNIQUE(round_id, asset_id)
);

CREATE INDEX IF NOT EXISTS idx_organize_items_round_state ON organize_items(round_id, state);
CREATE INDEX IF NOT EXISTS idx_organize_items_asset ON organize_items(asset_id);

CREATE TABLE IF NOT EXISTS organize_decisions (
    id              INTEGER PRIMARY KEY,
    round_id        INTEGER NOT NULL REFERENCES organize_rounds(id) ON DELETE CASCADE,
    asset_id        INTEGER NOT NULL,
    content_hash    TEXT    NOT NULL,
    rel_path        TEXT    NOT NULL DEFAULT '',
    action          TEXT    NOT NULL,
    suggestion_char TEXT,
    chosen_char     TEXT,
    suggestion_key  TEXT,
    op_id           TEXT,
    created_at      INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_organize_decisions_round ON organize_decisions(round_id, action);
CREATE INDEX IF NOT EXISTS idx_organize_decisions_asset ON organize_decisions(round_id, asset_id);
