-- Migration 013 · Monotonic undo sequence for deterministic redo order
-- undo_op assigns MAX(undo_seq)+1 so "redo latest" always redoes the most
-- recently undone operation (undone_at alone has 1-second resolution).
ALTER TABLE ops ADD COLUMN undo_seq INTEGER;
