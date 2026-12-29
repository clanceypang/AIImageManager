-- Migration 003 · 人物、操作日志与撤销
-- 人物 = 一级文件夹（物理为真源）；操作日志是撤销与崩溃恢复的唯一前提（ADR-004）。
-- 见 02-技术选型与架构.md §6.1、§8。op_items 存显式 before/after 字段，便于撤销与恢复。

CREATE TABLE IF NOT EXISTS characters (
    name         TEXT PRIMARY KEY,          -- 文件夹名，真源
    display_name TEXT NOT NULL DEFAULT '',
    next_seq     INTEGER NOT NULL DEFAULT 1,
    sort_order   INTEGER NOT NULL DEFAULT 0,
    created_at   INTEGER NOT NULL,
    updated_at   INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS ops (
    id           TEXT PRIMARY KEY,          -- uuid
    kind         TEXT NOT NULL,             -- assign|rename_char|recycle|...
    summary      TEXT NOT NULL,
    status       TEXT NOT NULL DEFAULT 'planned', -- planned|running|done|partial|failed|undone
    created_at   INTEGER NOT NULL,
    finished_at  INTEGER,
    undone_at    INTEGER
);

CREATE TABLE IF NOT EXISTS op_items (
    id              INTEGER PRIMARY KEY,
    op_id           TEXT NOT NULL REFERENCES ops(id) ON DELETE CASCADE,
    seq             INTEGER NOT NULL,
    asset_id        INTEGER,
    before_path     TEXT,
    after_path      TEXT,
    before_rel      TEXT,
    after_rel       TEXT,
    before_folder   TEXT,
    after_folder    TEXT,
    before_filename TEXT,
    after_filename  TEXT,
    result          TEXT NOT NULL DEFAULT 'pending'  -- pending|done|failed|skipped
);

CREATE INDEX IF NOT EXISTS idx_op_items_op ON op_items(op_id, seq);
