-- Migration 014 · Operation safety, content identity and library scoping
-- (docs/10 P0.1–P0.4).
--
-- * ops.root_id: library ownership persisted on the journal (history, undo,
--   redo, recovery and purge are scoped to the active library). Legacy rows
--   are backfilled only when ownership can be proven; unproven rows stay NULL
--   and are read-only in the UI.
-- * ops.redo_invalidated: set on the undone branch when a newer write
--   operation succeeds in the same library.
-- * op_items.content_hash: BLAKE3 identity of the file recorded at plan time
--   and re-verified live before every undo/redo/recovery file action.
-- * dup_runs/groups/items snapshots: membership content hash + folder recorded
--   at detection time so stale groups can never process replaced/moved files.
-- * ai_runs/ai_feedback scoped to the library and model/content identity.

ALTER TABLE ops ADD COLUMN root_id INTEGER;
ALTER TABLE ops ADD COLUMN redo_invalidated INTEGER NOT NULL DEFAULT 0;

ALTER TABLE op_items ADD COLUMN content_hash TEXT;

CREATE INDEX IF NOT EXISTS idx_ops_root_status ON ops(root_id, status);

ALTER TABLE dup_runs ADD COLUMN root_id INTEGER;
ALTER TABLE dup_groups ADD COLUMN kind TEXT;
ALTER TABLE dup_groups ADD COLUMN threshold INTEGER;
ALTER TABLE dup_items ADD COLUMN content_hash TEXT;
ALTER TABLE dup_items ADD COLUMN folder TEXT;
ALTER TABLE dup_items ADD COLUMN rel_path TEXT;

ALTER TABLE ai_runs ADD COLUMN root_id INTEGER;
ALTER TABLE ai_runs ADD COLUMN model_version TEXT;

ALTER TABLE ai_feedback ADD COLUMN root_id INTEGER;
ALTER TABLE ai_feedback ADD COLUMN content_hash TEXT;
ALTER TABLE ai_feedback ADD COLUMN suggestion_key TEXT;

CREATE INDEX IF NOT EXISTS idx_ai_feedback_root_asset ON ai_feedback(root_id, asset_id);
CREATE INDEX IF NOT EXISTS idx_ai_runs_root_kind ON ai_runs(root_id, kind, id DESC);
