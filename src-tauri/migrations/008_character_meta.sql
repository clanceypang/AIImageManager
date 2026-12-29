-- Migration 008 · 人物资料与封面
-- 人物 = 一级文件夹（真源）；作品/作者/评分/备注/封面是 DB 元数据，不改文件。

ALTER TABLE characters ADD COLUMN source        TEXT    NOT NULL DEFAULT '';
ALTER TABLE characters ADD COLUMN author        TEXT    NOT NULL DEFAULT '';
ALTER TABLE characters ADD COLUMN rating        INTEGER NOT NULL DEFAULT 1;
ALTER TABLE characters ADD COLUMN note          TEXT    NOT NULL DEFAULT '';
ALTER TABLE characters ADD COLUMN cover_asset_id INTEGER;
