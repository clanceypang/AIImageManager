-- Migration 005 · 评分与收藏（M3 整理工具箱的基础元数据）
-- 评分/收藏只存在 DB，不改变文件（ADR-003）；可后续加 tags/collections。

ALTER TABLE assets ADD COLUMN rating   INTEGER NOT NULL DEFAULT 0; -- 0..5
ALTER TABLE assets ADD COLUMN favorite INTEGER NOT NULL DEFAULT 0; -- 0/1

CREATE INDEX IF NOT EXISTS idx_assets_rating   ON assets(rating);
CREATE INDEX IF NOT EXISTS idx_assets_favorite ON assets(favorite);
