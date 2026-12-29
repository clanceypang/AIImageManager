-- Migration 007 · AI 反馈回流
-- 记录用户对识图建议的接受/纠正/拒绝，用于后续校准与难例挖掘（E4-08）。

CREATE TABLE IF NOT EXISTS ai_feedback (
    id             INTEGER PRIMARY KEY,
    asset_id       INTEGER,
    suggested_char TEXT,
    accepted_char  TEXT,
    action         TEXT NOT NULL,   -- accepted|corrected|rejected
    score          REAL,
    created_at     INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_ai_feedback_asset ON ai_feedback(asset_id);
