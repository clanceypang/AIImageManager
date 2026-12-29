-- Migration 002 · 图片资产索引
-- 物理文件夹为真源，DB 存索引与可撤销元数据（见 02-技术选型与架构.md §6.1）。
-- M1 只落地浏览所需的核心列；评分/标签/AI 状态等在 M3/M4 增量补充。

CREATE TABLE IF NOT EXISTS assets (
    id            INTEGER PRIMARY KEY,
    root_id       INTEGER NOT NULL REFERENCES roots(id),
    rel_path      TEXT    NOT NULL,
    path          TEXT    NOT NULL,
    folder        TEXT    NOT NULL,              -- 一级目录 = 人物
    filename      TEXT    NOT NULL,
    ext           TEXT    NOT NULL,
    size          INTEGER NOT NULL,
    mtime         INTEGER NOT NULL,
    width         INTEGER NOT NULL DEFAULT 0,
    height        INTEGER NOT NULL DEFAULT 0,
    content_hash  TEXT,                          -- BLAKE3，缩略图缓存键 + 完全重复标识
    status        TEXT    NOT NULL DEFAULT 'active', -- active|missing|quarantined|deleted
    added_at      INTEGER NOT NULL,
    UNIQUE(root_id, rel_path)
);

CREATE INDEX IF NOT EXISTS idx_assets_folder ON assets(folder);
CREATE INDEX IF NOT EXISTS idx_assets_hash   ON assets(content_hash);
