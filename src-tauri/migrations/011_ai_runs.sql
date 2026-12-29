-- Migration 011 · Persisted AI runs (R4)
-- Latest identify / cluster / calibrate results are stored so the AI page can
-- restore them after switching modes or restarting.

CREATE TABLE IF NOT EXISTS ai_runs (
    id          INTEGER PRIMARY KEY,
    kind        TEXT NOT NULL,             -- identify | cluster | calibrate
    params_json TEXT NOT NULL DEFAULT '{}',
    result_json TEXT NOT NULL DEFAULT '{}',
    created_at  INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_ai_runs_kind ON ai_runs(kind, id DESC);
