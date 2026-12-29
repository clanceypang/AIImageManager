-- Migration 004 · 查重分组
-- 完全重复按 BLAKE3 分组；相似重复按 pHash 汉明距离分组（见 §8、§9）。
-- 分组结果可重新计算，不改变文件；处理动作走 ops 引擎。

CREATE TABLE IF NOT EXISTS dup_runs (
    id          INTEGER PRIMARY KEY,
    kind        TEXT NOT NULL,            -- exact|near
    params_json TEXT NOT NULL,
    stats_json  TEXT,
    created_at  INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS dup_groups (
    id               INTEGER PRIMARY KEY,
    run_id          INTEGER NOT NULL REFERENCES dup_runs(id) ON DELETE CASCADE,
    keeper_asset_id INTEGER,
    ignored         INTEGER NOT NULL DEFAULT 0,
    note            TEXT
);

CREATE TABLE IF NOT EXISTS dup_items (
    group_id      INTEGER NOT NULL REFERENCES dup_groups(id) ON DELETE CASCADE,
    asset_id      INTEGER NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
    distance_bits INTEGER,
    PRIMARY KEY(group_id, asset_id)
);

CREATE INDEX IF NOT EXISTS idx_dup_items_group ON dup_items(group_id);
