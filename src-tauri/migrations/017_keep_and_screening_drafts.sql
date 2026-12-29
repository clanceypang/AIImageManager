-- Migration 017 · 普通保留（Keep）与单作用域筛图断点草稿（docs/22 V3-04）
-- 严格遵守 D1 / D2 / D3：
-- 1) 独立存储普通保留，不改写旧表，不回填历史 assets.favorite = 1；
-- 2) 所有记录绑定 root_id 实现跨库隔离，并记录资产内容哈希快照防止原地替换错指；
-- 3) 仅存索引与挑选元数据，绝不触发原图文件变动。

-- 1. 普通保留确认批次表（审计与幂等键）
CREATE TABLE IF NOT EXISTS keep_batches (
    id                 TEXT    PRIMARY KEY,       -- UUID v4
    root_id            INTEGER NOT NULL REFERENCES roots(id) ON DELETE CASCADE,
    source             TEXT    NOT NULL,          -- 'screening' | 'favorite'
    scope_key          TEXT    NOT NULL DEFAULT '',
    client_request_id  TEXT,                      -- 可选前端幂等键
    requested_count    INTEGER NOT NULL DEFAULT 0,
    newly_kept_count   INTEGER NOT NULL DEFAULT 0,
    already_kept_count INTEGER NOT NULL DEFAULT 0,
    created_at         INTEGER NOT NULL,
    UNIQUE(root_id, client_request_id)
);

CREATE INDEX IF NOT EXISTS idx_keep_batches_root_time
    ON keep_batches(root_id, created_at DESC);

-- 2. 普通保留主表（每库每资产至多一条当前状态记录）
CREATE TABLE IF NOT EXISTS asset_keeps (
    root_id       INTEGER NOT NULL REFERENCES roots(id) ON DELETE CASCADE,
    asset_id      INTEGER NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
    status        TEXT    NOT NULL DEFAULT 'active',    -- 'active' | 'revoked'
    source        TEXT    NOT NULL DEFAULT 'screening', -- 'screening' | 'favorite'
    content_hash  TEXT,                                 -- 确认时 BLAKE3 快照
    rel_path      TEXT    NOT NULL DEFAULT '',          -- 确认时相对路径快照
    file_size     INTEGER NOT NULL DEFAULT 0,
    file_mtime    INTEGER NOT NULL DEFAULT 0,
    last_batch_id TEXT    REFERENCES keep_batches(id) ON DELETE SET NULL,
    kept_at       INTEGER NOT NULL,
    revoked_at    INTEGER,
    updated_at    INTEGER NOT NULL,
    PRIMARY KEY (root_id, asset_id),
    CHECK (status IN ('active', 'revoked')),
    CHECK (source IN ('screening', 'favorite'))
);

CREATE INDEX IF NOT EXISTS idx_asset_keeps_root_status
    ON asset_keeps(root_id, status, kept_at DESC);

CREATE INDEX IF NOT EXISTS idx_asset_keeps_asset
    ON asset_keeps(asset_id, status);

-- 3. 筛图草稿与断点主表（单库 + 单作用域唯一，D1）
CREATE TABLE IF NOT EXISTS screening_drafts (
    id                   INTEGER PRIMARY KEY,
    root_id              INTEGER NOT NULL REFERENCES roots(id) ON DELETE CASCADE,
    scope_key            TEXT    NOT NULL,
    character_name       TEXT    NOT NULL,
    filter_scope         TEXT    NOT NULL DEFAULT 'all', -- 'all' | 'favorite' | 'rating4'
    version              INTEGER NOT NULL DEFAULT 1,
    current_asset_id     INTEGER,
    current_content_hash TEXT,
    current_rel_path     TEXT,
    current_filename     TEXT,
    anchor_asset_id      INTEGER,
    scroll_top           INTEGER NOT NULL DEFAULT 0,
    loaded_count         INTEGER NOT NULL DEFAULT 100,
    total_snapshot       INTEGER NOT NULL DEFAULT 0,
    updated_at           INTEGER NOT NULL,
    UNIQUE(root_id, scope_key),
    CHECK (filter_scope IN ('all', 'favorite', 'rating4'))
);

CREATE INDEX IF NOT EXISTS idx_screening_drafts_root_updated
    ON screening_drafts(root_id, updated_at DESC);

-- 4. 筛图草稿已挑明细表（规范化存储稳定身份快照，禁止以数组下标为键）
CREATE TABLE IF NOT EXISTS screening_draft_items (
    draft_id     INTEGER NOT NULL REFERENCES screening_drafts(id) ON DELETE CASCADE,
    asset_id     INTEGER NOT NULL,
    seq          INTEGER NOT NULL,
    content_hash TEXT,
    rel_path     TEXT    NOT NULL DEFAULT '',
    filename     TEXT    NOT NULL DEFAULT '',
    file_size    INTEGER NOT NULL DEFAULT 0,
    file_mtime   INTEGER NOT NULL DEFAULT 0,
    picked_at    INTEGER NOT NULL,
    PRIMARY KEY (draft_id, asset_id)
);

CREATE INDEX IF NOT EXISTS idx_screening_draft_items_draft_seq
    ON screening_draft_items(draft_id, seq ASC);
