-- Migration 009 · Unified file operations journal (R2)
-- Extra journal/params columns used by core::fileops for recovery, undo/redo
-- and kind-specific snapshots (character metadata, copy/move mode, ...).

ALTER TABLE ops ADD COLUMN params_json TEXT NOT NULL DEFAULT '{}';
ALTER TABLE ops ADD COLUMN error TEXT;
ALTER TABLE op_items ADD COLUMN error TEXT;
