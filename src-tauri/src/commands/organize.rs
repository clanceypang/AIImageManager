//! Backlog organizing workbench (docs/10 P1).
//!
//! A round fixes its member list (asset id + content hash + relative path) so
//! moving files never changes the denominator. Every member is in exactly one
//! of five mutually exclusive states: unprocessed | archived | pending_name |
//! deferred | conflict. Human decisions are stored separately (deduped review
//! count) and mirrored to `<library>/_aim_public_docs/organize_state.json` (versioned,
//! relative paths + content hashes, never absolute paths).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use tauri::State;

use crate::commands::ai::{
    self, identify_internal, CLUSTER_MAX_GROUP_SIZE, CLUSTER_MIN_SIMILARITY, CLUSTER_MIN_SIZE,
};
use crate::core::ai::MODEL_VERSION;

fn ai_run_version(state: &AppState) -> String {
    ai::current_run_version(state).unwrap_or_else(|_| MODEL_VERSION.to_string())
}
use crate::core::fileops::{self, FileMode, NewOp};
use crate::core::jobs::JobReporter;
use crate::core::paths;
use crate::AppState;

const UNNAMED: &str = "未命名";
const DOCS_DIR: &str = "_aim_public_docs";
const DOCS_FILE: &str = "organize_state.json";
const DOCS_VERSION: u32 = 1;

const ST_UNPROCESSED: &str = "unprocessed";
const ST_ARCHIVED: &str = "archived";
const ST_PENDING: &str = "pending_name";
const ST_DEFERRED: &str = "deferred";
const ST_CONFLICT: &str = "conflict";

fn is_person_folder(folder: &str) -> bool {
    !folder.is_empty() && folder != UNNAMED && !folder.starts_with('_')
}

fn mtime_nanos_of(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

fn db_mtime_matches(stored: i64, nanos: i64) -> bool {
    stored == nanos || (stored > 0 && stored < 1_000_000_000_000 && stored == nanos / 1_000_000_000)
}

fn active_root(conn: &Connection) -> Result<fileops::ActiveRoot, String> {
    fileops::active_root(conn)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "当前没有激活的图库".to_string())
}

/* ------------------------------- DTOs ---------------------------------- */

#[derive(serde::Serialize, Clone, Default)]
pub struct OrganizeCounts {
    pub archived: i64,
    pub pending_name: i64,
    pub deferred: i64,
    pub conflict: i64,
    pub unprocessed: i64,
}

#[derive(serde::Serialize, Clone)]
pub struct OrganizeRoundDto {
    pub id: i64,
    pub root_id: i64,
    pub title: String,
    pub status: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub total: i64,
    pub c1: String,
    pub active: bool,
}

/// High-confidence auto-precheck threshold for known person cards (docs/13 §5).
pub const KNOWN_RELIABLE_SCORE: f64 = 0.70;
/// Minimum Top-1 vs Top-2 cosine margin for high-confidence auto-precheck.
pub const KNOWN_RELIABLE_MARGIN: f64 = 0.08;
/// Minimum Top-1 cosine similarity for a face to enter a known person's
/// "需要核对" (review) card; scores below this floor are released back to
/// `unknown_pool` so strangers/new characters can form unknown-person groups.
pub const KNOWN_REVIEW_MIN_SCORE: f64 = 0.45;

#[derive(serde::Serialize)]
pub struct OrganizeState {
    pub round: Option<OrganizeRoundDto>,
    pub counts: OrganizeCounts,
    pub reviewed: i64,
    pub new_since_start: i64,
    pub docs_saved_at: Option<i64>,
    pub docs_error: Option<String>,
    pub can_start: bool,
    pub feedback_pending: i64,
    pub ai_pending: i64,
    /// Realtime active unnamed count in the current library (not limited to
    /// the fixed round manifest).
    pub unnamed_total: i64,
    /// ready | missing | stale
    pub reference_state: String,
    pub reference_message: Option<String>,
    /// True when the existing reference can still be used for identification
    /// (both `ready` and valid `stale` references where only samples changed).
    pub reference_usable: bool,
    /// True when unprocessed items still lack a valid conservative grouping
    /// snapshot (zero faces / no groups still count as processed).
    pub cluster_pending: bool,
}

#[derive(serde::Serialize, Clone)]
pub struct OrganizeItemDto {
    pub id: i64,
    pub asset_id: i64,
    pub content_hash: String,
    pub filename: String,
    pub folder: String,
    pub rel_path: String,
    pub orig_rel_path: String,
    pub state: String,
    pub locked: bool,
    pub group_id: Option<i64>,
    pub reason: Option<String>,
    pub actual_rel_path: Option<String>,
    pub archived_folder: Option<String>,
    pub feedback_state: String,
    pub feedback_error: Option<String>,
    pub thumb_hash: String,
    pub ai_state: String,
    pub face: Option<bool>,
    /// Real read/decode failure reason (ai_state == "error"); never treated
    /// as "no face".
    pub ai_error: Option<String>,
    pub candidates: Vec<serde_json::Value>,
    pub rejected_candidates: Vec<String>,
}

#[derive(serde::Serialize)]
pub struct OrganizeListResult {
    pub items: Vec<OrganizeItemDto>,
    pub total: i64,
}

#[derive(serde::Serialize)]
pub struct ReviewGroup {
    pub key: String,
    pub source: String,
    pub suggestion_key: String,
    pub suggested_char: Option<String>,
    pub avg_score: Option<f64>,
    pub min_score: Option<f64>,
    pub items: Vec<OrganizeItemDto>,
}

#[derive(serde::Serialize, Clone)]
pub struct ReviewCandidate {
    pub item: OrganizeItemDto,
    pub score: Option<f64>,
    pub reason: Option<String>,
}

#[derive(serde::Serialize)]
pub struct KnownPersonReview {
    pub char: String,
    pub suggested: Vec<ReviewCandidate>,
    pub review: Vec<ReviewCandidate>,
}

#[derive(serde::Serialize)]
pub struct UnknownGroupReview {
    pub key: String,
    pub items: Vec<OrganizeItemDto>,
    pub similarity: Option<f64>,
}

#[derive(serde::Serialize)]
pub struct OrganizeReviewResult {
    pub groups: Vec<ReviewGroup>,
    pub manual: Vec<OrganizeItemDto>,
    pub known: Vec<KnownPersonReview>,
    pub unknown: Vec<UnknownGroupReview>,
    pub uncertain: Vec<OrganizeItemDto>,
}

#[derive(serde::Serialize)]
pub struct OrganizeGroupDto {
    pub id: i64,
    pub label: String,
    pub target_char: Option<String>,
    pub status: String,
    pub origin: String,
    pub items: Vec<OrganizeItemDto>,
}

#[derive(serde::Serialize)]
pub struct ConfirmItemResult {
    pub item_id: i64,
    pub asset_id: Option<i64>,
    pub filename: String,
    pub outcome: String, // archived | conflict | skipped | failed
    pub reason: Option<String>,
    pub feedback: String, // ok | failed | none
    pub op_id: Option<String>,
}

#[derive(serde::Serialize)]
pub struct OrganizeConfirmResult {
    pub op_id: Option<String>,
    pub results: Vec<ConfirmItemResult>,
    pub archived: usize,
    pub conflicts: usize,
    pub feedback_failed: usize,
    pub docs_error: Option<String>,
    pub requested: usize,
    pub failed: usize,
    pub skipped: usize,
    pub partial: bool,
}

#[derive(serde::Serialize)]
pub struct OrganizeBatchResult {
    pub results: Vec<ConfirmItemResult>,
    pub docs_error: Option<String>,
}

#[derive(serde::Serialize)]
pub struct OrganizeAiResult {
    pub processed: usize,
    pub remaining: i64,
    pub cancelled: bool,
    pub job_id: String,
    /// Whether the conservative grouping snapshot was created/updated.
    pub cluster_updated: bool,
    /// Non-fatal grouping error for this batch (previous valid snapshot is
    /// kept; the next continue call retries).
    pub cluster_error: Option<String>,
    /// True when known-person identification was skipped because no usable
    /// reference library exists yet (clustering still runs on unnamed photos).
    pub identify_skipped: bool,
    pub identify_skipped_reason: Option<String>,
}

#[derive(serde::Serialize)]
pub struct FeedbackRetryResult {
    pub repaired: usize,
    pub failed: usize,
    pub errors: Vec<String>,
}

#[derive(serde::Serialize, Clone)]
pub struct RestoreIssue {
    pub source: String,
    pub rel_path: String,
    pub content_hash: String,
    pub reason: String,
}

#[derive(serde::Serialize)]
pub struct OrganizeRestoreResult {
    pub matched: usize,
    pub applied_groups: usize,
    pub applied_members: usize,
    pub applied_deferred: usize,
    pub applied_rejected: usize,
    pub ambiguous: Vec<RestoreIssue>,
    pub unmatched: Vec<RestoreIssue>,
    pub docs_error: Option<String>,
}

/* ----------------------------- round lookup ----------------------------- */

struct RoundRow {
    id: i64,
    root_id: i64,
    title: String,
    status: String,
    created_at: i64,
    updated_at: i64,
    docs_saved_at: Option<i64>,
    docs_error: Option<String>,
}

fn load_round(conn: &Connection, round_id: i64) -> Result<RoundRow, String> {
    conn.query_row(
        "SELECT id, root_id, title, status, created_at, updated_at, docs_saved_at, docs_error
         FROM organize_rounds WHERE id = ?1",
        [round_id],
        |r| {
            Ok(RoundRow {
                id: r.get(0)?,
                root_id: r.get(1)?,
                title: r.get(2)?,
                status: r.get(3)?,
                created_at: r.get(4)?,
                updated_at: r.get(5)?,
                docs_saved_at: r.get(6)?,
                docs_error: r.get(7)?,
            })
        },
    )
    .optional()
    .map_err(|e| e.to_string())?
    .ok_or_else(|| "整理轮次不存在".to_string())
}

/// Latest round of the active library (active first, else most recent).
fn resolve_round(
    conn: &Connection,
    round_id: Option<i64>,
) -> Result<(RoundRow, fileops::ActiveRoot), String> {
    let root = active_root(conn)?;
    let row = match round_id {
        Some(id) => Some(load_round(conn, id)?),
        None => conn
            .query_row(
                "SELECT id, root_id, title, status, created_at, updated_at, docs_saved_at, docs_error
                 FROM organize_rounds WHERE root_id = ?1
                 ORDER BY CASE status WHEN 'active' THEN 0 ELSE 1 END, id DESC LIMIT 1",
                [root.id],
                |r| {
                    Ok(RoundRow {
                        id: r.get(0)?,
                        root_id: r.get(1)?,
                        title: r.get(2)?,
                        status: r.get(3)?,
                        created_at: r.get(4)?,
                        updated_at: r.get(5)?,
                        docs_saved_at: r.get(6)?,
                        docs_error: r.get(7)?,
                    })
                },
            )
            .optional()
            .map_err(|e| e.to_string())?,
    };
    let round = row.ok_or_else(|| "尚未开始整理本轮清单".to_string())?;
    if round.root_id != root.id {
        return Err("该整理轮次属于其他图库，当前图库无法操作".into());
    }
    Ok((round, root))
}

/// Round used by mutating operations: must be the active round of the active
/// library.
fn resolve_active_round(
    conn: &Connection,
    round_id: Option<i64>,
) -> Result<(RoundRow, fileops::ActiveRoot), String> {
    let (round, root) = resolve_round(conn, round_id)?;
    if round.status != "active" {
        return Err("该整理轮次已结束，请开始新一轮".into());
    }
    Ok((round, root))
}

/* ------------------------------- rows ---------------------------------- */

#[derive(Debug, Clone)]
struct FullItem {
    id: i64,
    asset_id: i64,
    content_hash: String,
    orig_rel_path: String,
    orig_folder: String,
    orig_filename: String,
    state: String,
    prev_state: Option<String>,
    prev_group_id: Option<i64>,
    group_id: Option<i64>,
    locked: bool,
    reason: Option<String>,
    actual_rel_path: Option<String>,
    archived_folder: Option<String>,
    archive_op_id: Option<String>,
    feedback_state: String,
    feedback_error: Option<String>,
    ai_json: Option<String>,
    ai_content_hash: Option<String>,
    ai_model_version: Option<String>,
    // asset side
    a_status: Option<String>,
    a_root: Option<i64>,
    a_rel: Option<String>,
    a_path: Option<String>,
    a_folder: Option<String>,
    a_filename: Option<String>,
    a_hash: Option<String>,
    a_size: Option<i64>,
    a_mtime: Option<i64>,
}

fn load_full_items(conn: &Connection, round_id: i64) -> Result<Vec<FullItem>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT i.id, i.asset_id, i.content_hash, i.orig_rel_path, i.orig_folder, i.orig_filename,
                    i.state, i.prev_state, i.prev_group_id, i.group_id, i.locked, i.reason,
                    i.actual_rel_path, i.archived_folder, i.archive_op_id, i.feedback_state,
                    i.feedback_error, i.ai_json, i.ai_content_hash, i.ai_model_version,
                    a.status, a.root_id, a.rel_path, a.path, a.folder, a.filename, a.content_hash,
                    a.size, a.mtime
             FROM organize_items i
             LEFT JOIN assets a ON a.id = i.asset_id
             WHERE i.round_id = ?1
             ORDER BY i.id",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([round_id], |r| {
            Ok(FullItem {
                id: r.get(0)?,
                asset_id: r.get(1)?,
                content_hash: r.get(2)?,
                orig_rel_path: r.get(3)?,
                orig_folder: r.get(4)?,
                orig_filename: r.get(5)?,
                state: r.get(6)?,
                prev_state: r.get(7)?,
                prev_group_id: r.get(8)?,
                group_id: r.get(9)?,
                locked: r.get::<_, i64>(10)? != 0,
                reason: r.get(11)?,
                actual_rel_path: r.get(12)?,
                archived_folder: r.get(13)?,
                archive_op_id: r.get(14)?,
                feedback_state: r.get(15)?,
                feedback_error: r.get(16)?,
                ai_json: r.get(17)?,
                ai_content_hash: r.get(18)?,
                ai_model_version: r.get(19)?,
                a_status: r.get(20)?,
                a_root: r.get(21)?,
                a_rel: r.get(22)?,
                a_path: r.get(23)?,
                a_folder: r.get(24)?,
                a_filename: r.get(25)?,
                a_hash: r.get(26)?,
                a_size: r.get(27)?,
                a_mtime: r.get(28)?,
            })
        })
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| e.to_string())?);
    }
    Ok(out)
}

impl FullItem {
    fn asset_valid(&self, root_id: i64) -> bool {
        self.a_status.as_deref() == Some("active")
            && self.a_root == Some(root_id)
            && self.a_hash.as_deref() == Some(self.content_hash.as_str())
    }

    fn file_ok(&self) -> bool {
        let Some(path) = &self.a_path else {
            return false;
        };
        match std::fs::metadata(path) {
            Ok(md) => {
                md.is_file()
                    && Some(md.len() as i64) == self.a_size
                    && self
                        .a_mtime
                        .map(|m| db_mtime_matches(m, mtime_nanos_of(&md)))
                        .unwrap_or(false)
            }
            Err(_) => false,
        }
    }

    fn valid(&self, root_id: i64) -> bool {
        self.asset_valid(root_id) && self.file_ok()
    }

    fn invalid_reason(&self, root_id: i64) -> String {
        if self.a_status.is_none() {
            return "索引行缺失（可能已被删除）".into();
        }
        if self.a_status.as_deref() != Some("active") {
            return format!(
                "资产状态为 {}（可能已移入回收站或被外部修改）",
                self.a_status.as_deref().unwrap_or("?")
            );
        }
        if self.a_root != Some(root_id) {
            return "图片已不属于当前图库".into();
        }
        if self.a_hash.as_deref() != Some(self.content_hash.as_str()) {
            return "文件内容已变化（已重新扫描），需要人工确认".into();
        }
        if self
            .a_path
            .as_deref()
            .map(|p| !Path::new(p).exists())
            .unwrap_or(true)
        {
            return "文件缺失（可能被移动或删除，请重新扫描）".into();
        }
        "文件已被修改（大小或修改时间变化，请重新扫描）".into()
    }

    fn current_rel(&self, root_path: &Path) -> Option<String> {
        if let Some(p) = &self.a_path {
            if Path::new(p).exists() {
                if let Some(rel) = paths::rel_under(&root_path.to_string_lossy(), p) {
                    return Some(rel);
                }
                if let Some(r) = &self.a_rel {
                    return Some(r.clone());
                }
            }
        }
        None
    }

    fn actual_rel_with_lookup(
        &self,
        conn: &Connection,
        root: &fileops::ActiveRoot,
    ) -> Option<String> {
        if let Some(rel) = self.current_rel(&root.path) {
            return Some(rel);
        }
        // Same content may have been re-indexed under another path.
        if let Ok(Some((rel, path))) = conn
            .query_row(
                "SELECT rel_path, path FROM assets
                 WHERE root_id = ?1 AND content_hash = ?2 AND status = 'active' AND id <> ?3
                 ORDER BY id LIMIT 1",
                rusqlite::params![root.id, self.content_hash, self.asset_id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
        {
            if Path::new(&path).exists() {
                return Some(rel);
            }
        }
        None
    }
}

/// Reconcile all items of a round against current DB rows and on-disk facts.
/// Handles: archived undo (op status undone) → restore prior state; manual
/// moves into/out of person folders; same-path replacement / missing files →
/// conflict with reason + actual location; conflict resolution → prior state.
fn reconcile_round(
    conn: &Connection,
    round: &RoundRow,
    root: &fileops::ActiveRoot,
) -> Result<(), String> {
    let mut items = load_full_items(conn, round.id)?;
    // Cache op statuses referenced as archive ops.
    let mut op_status: HashMap<String, String> = HashMap::new();
    {
        let mut stmt = conn
            .prepare("SELECT id, status FROM ops WHERE root_id = ?1 AND status IN ('done', 'undone', 'partial', 'undoing')")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([root.id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?;
        for row in rows.flatten() {
            op_status.insert(row.0, row.1);
        }
    }
    let group_ids: HashSet<i64> = conn
        .prepare("SELECT id FROM organize_groups WHERE round_id = ?1")
        .map_err(|e| e.to_string())?
        .query_map([round.id], |r| r.get::<_, i64>(0))
        .map_err(|e| e.to_string())?
        .filter_map(|r| r.ok())
        .collect();

    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let mut dirty = false;
    for it in items.iter_mut() {
        let valid = it.valid(root.id);
        let old = it.clone();
        let restore_prev = |it: &mut FullItem| {
            let restore = it
                .prev_state
                .clone()
                .filter(|s| matches!(s.as_str(), ST_UNPROCESSED | ST_DEFERRED | ST_PENDING))
                .unwrap_or_else(|| ST_UNPROCESSED.to_string());
            it.state = restore.clone();
            it.group_id = it.prev_group_id;
            it.locked = restore == ST_PENDING && it.group_id.is_some();
            it.prev_state = None;
            it.prev_group_id = None;
            it.archived_folder = None;
            it.archive_op_id = None;
            it.reason = None;
            it.actual_rel_path = None;
        };

        if it.state == ST_ARCHIVED {
            let op_undone = it
                .archive_op_id
                .as_ref()
                .and_then(|id| op_status.get(id))
                .map(|s| s == "undone")
                .unwrap_or(false);
            if op_undone {
                restore_prev(it);
                // fall through to validity handling for the restored state
            } else if valid && is_person_folder(it.a_folder.as_deref().unwrap_or("")) {
                if it.archived_folder != it.a_folder {
                    it.archived_folder = it.a_folder.clone();
                }
                it.reason = None;
                it.actual_rel_path = None;
            } else if valid && it.a_folder.as_deref() == Some(UNNAMED) {
                // Moved back manually: no longer archived.
                restore_prev(it);
            } else {
                let reason = if valid {
                    "文件位于未确认的目录，需要人工处理".to_string()
                } else {
                    it.invalid_reason(root.id)
                };
                let actual = it.actual_rel_with_lookup(&tx, root);
                it.state = ST_CONFLICT.to_string();
                it.reason = Some(reason);
                it.actual_rel_path = actual;
                it.group_id = None;
                it.locked = false;
                it.prev_state = None;
            }
        }

        if it.state != ST_ARCHIVED {
            if valid {
                let folder = it.a_folder.clone().unwrap_or_default();
                if is_person_folder(&folder) {
                    // Manually moved into a confirmed person folder, or a
                    // previous conflict resolved: archive per current folder.
                    let prior = if it.state == ST_CONFLICT {
                        it.prev_state.clone().filter(|s| {
                            matches!(s.as_str(), ST_UNPROCESSED | ST_DEFERRED | ST_PENDING)
                        })
                    } else {
                        Some(it.state.clone())
                    };
                    if it.state != ST_ARCHIVED {
                        it.prev_state = prior;
                        it.prev_group_id = if it.state == ST_CONFLICT {
                            it.prev_group_id.or(it.group_id)
                        } else {
                            it.group_id
                        };
                    }
                    it.state = ST_ARCHIVED.to_string();
                    it.archived_folder = Some(folder);
                    it.group_id = None;
                    it.locked = false;
                    it.reason = None;
                    it.actual_rel_path = None;
                } else if it.state == ST_CONFLICT {
                    restore_prev(it);
                    // restore_prev sets unprocessed for unknown prior; keep
                    // pending membership consistent.
                    if it.state == ST_PENDING && it.group_id.is_none() {
                        it.state = ST_UNPROCESSED.to_string();
                        it.locked = false;
                    }
                } else if it.state == ST_PENDING
                    && (it.group_id.is_none() || !group_ids.contains(&it.group_id.unwrap_or(-1)))
                {
                    it.prev_state = Some(ST_PENDING.to_string());
                    it.state = ST_CONFLICT.to_string();
                    it.reason = Some("待命名组已不存在，需重新处理".into());
                    it.actual_rel_path = it.current_rel(&root.path);
                    it.locked = false;
                } else {
                    it.reason = None;
                    it.actual_rel_path = None;
                }
            } else {
                let reason = it.invalid_reason(root.id);
                if it.state != ST_CONFLICT {
                    it.prev_state = Some(it.state.clone());
                    it.prev_group_id = it.group_id;
                }
                it.state = ST_CONFLICT.to_string();
                it.reason = Some(reason);
                it.actual_rel_path = it.actual_rel_with_lookup(&tx, root);
            }
        }

        if !same_item(&old, it) {
            tx.execute(
                "UPDATE organize_items SET state = ?1, prev_state = ?2, prev_group_id = ?3,
                        group_id = ?4, locked = ?5, reason = ?6, actual_rel_path = ?7,
                        archived_folder = ?8, archive_op_id = ?9,
                        updated_at = strftime('%s','now')
                 WHERE id = ?10",
                rusqlite::params![
                    it.state,
                    it.prev_state,
                    it.prev_group_id,
                    it.group_id,
                    it.locked as i64,
                    it.reason,
                    it.actual_rel_path,
                    it.archived_folder,
                    it.archive_op_id,
                    it.id
                ],
            )
            .map_err(|e| e.to_string())?;
            dirty = true;
        }
        // Keep the local item's asset fields for later group status logic only
        // (no further use here).
    }

    // Group lifecycle follows member states.
    let groups: Vec<(i64, String)> = tx
        .prepare("SELECT id, status FROM organize_groups WHERE round_id = ?1")
        .map_err(|e| e.to_string())?
        .query_map([round.id], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(|e| e.to_string())?
        .filter_map(|r| r.ok())
        .collect();
    for (gid, old_status) in groups {
        let pending: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM organize_items
                 WHERE round_id = ?1 AND group_id = ?2 AND state = 'pending_name'",
                rusqlite::params![round.id, gid],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let archived: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM organize_items
                 WHERE round_id = ?1 AND (group_id = ?2 OR prev_group_id = ?2) AND state = 'archived'",
                rusqlite::params![round.id, gid],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let new_status = if pending > 0 {
            "open"
        } else if archived > 0 {
            "archived"
        } else {
            old_status.as_str()
        };
        if new_status != old_status {
            tx.execute(
                "UPDATE organize_groups SET status = ?1, updated_at = strftime('%s','now') WHERE id = ?2",
                rusqlite::params![new_status, gid],
            )
            .map_err(|e| e.to_string())?;
            dirty = true;
        }
    }
    if dirty {
        tx.execute(
            "UPDATE organize_rounds SET updated_at = strftime('%s','now') WHERE id = ?1",
            [round.id],
        )
        .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(())
}

fn same_item(a: &FullItem, b: &FullItem) -> bool {
    a.state == b.state
        && a.prev_state == b.prev_state
        && a.prev_group_id == b.prev_group_id
        && a.group_id == b.group_id
        && a.locked == b.locked
        && a.reason == b.reason
        && a.actual_rel_path == b.actual_rel_path
        && a.archived_folder == b.archived_folder
        && a.archive_op_id == b.archive_op_id
}

/* ----------------------------- item DTOs -------------------------------- */

fn parse_ai(
    item: &FullItem,
    model_version: &str,
) -> (String, Option<bool>, Vec<Value>, Option<String>) {
    match &item.ai_json {
        None => ("none".into(), None, Vec::new(), None),
        Some(raw) => {
            let fresh = item.ai_content_hash.as_deref() == Some(item.content_hash.as_str())
                && item.ai_model_version.as_deref() == Some(model_version);
            if !fresh {
                return ("stale".into(), None, Vec::new(), None);
            }
            let v: Value = serde_json::from_str(raw).unwrap_or(Value::Null);
            // Real decode/read errors must be checked BEFORE face == false so
            // a failed read is never shown as "no face". The sidecar emits
            // status="error" + error={code,message}; also accept a bare error
            // field for forward/backward compatibility.
            let status = v
                .get("status")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_ascii_lowercase())
                .unwrap_or_default();
            let error_val = v.get("error").filter(|e| !e.is_null());
            if status == "error" || error_val.is_some() {
                let msg = error_val
                    .and_then(|e| {
                        e.get("message")
                            .and_then(Value::as_str)
                            .or_else(|| e.as_str())
                    })
                    .map(str::trim)
                    .filter(|m| !m.is_empty())
                    .map(str::to_string)
                    .or_else(|| {
                        v.get("error_message")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .unwrap_or_else(|| "图片读取或解码失败".to_string());
                return ("error".into(), None, Vec::new(), Some(msg));
            }
            let face = v.get("face").and_then(Value::as_bool);
            let mut cands: Vec<Value> = v
                .get("candidates")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            cands.sort_by(|a, b| {
                let sa = a.get("score").and_then(Value::as_f64).unwrap_or(0.0);
                let sb = b.get("score").and_then(Value::as_f64).unwrap_or(0.0);
                sb.partial_cmp(&sa).unwrap_or(std::cmp::Ordering::Equal)
            });
            match face {
                Some(false) => {
                    if status.is_empty() {
                        // Legacy row written before decode failures were
                        // distinguished: re-verify instead of trusting a
                        // possible old failure as "no face".
                        ("stale".into(), None, Vec::new(), None)
                    } else {
                        ("no_face".into(), Some(false), Vec::new(), None)
                    }
                }
                Some(true) => ("ok".into(), Some(true), cands, None),
                None => ("stale".into(), None, Vec::new(), None),
            }
        }
    }
}

fn item_to_dto(
    item: &FullItem,
    root_path: &Path,
    existing_chars: &HashSet<String>,
    rejected_chars: &HashSet<String>,
    model_version: &str,
) -> OrganizeItemDto {
    let (ai_state, face, raw_cands, ai_error) = parse_ai(item, model_version);
    let mut candidates: Vec<Value> = Vec::new();
    for c in raw_cands {
        let Some(ch) = c.get("char").and_then(Value::as_str) else {
            continue;
        };
        if !existing_chars.is_empty() && !existing_chars.contains(ch) {
            continue;
        }
        if rejected_chars.contains(ch) {
            continue;
        }
        candidates.push(c);
    }
    let rel_path = item
        .a_rel
        .clone()
        .or_else(|| {
            item.a_path
                .as_deref()
                .and_then(|p| paths::rel_under(&root_path.to_string_lossy(), p))
        })
        .unwrap_or_else(|| item.orig_rel_path.clone());
    OrganizeItemDto {
        id: item.id,
        asset_id: item.asset_id,
        content_hash: item.content_hash.clone(),
        filename: item
            .a_filename
            .clone()
            .unwrap_or_else(|| item.orig_filename.clone()),
        folder: item
            .a_folder
            .clone()
            .unwrap_or_else(|| item.orig_folder.clone()),
        rel_path,
        orig_rel_path: item.orig_rel_path.clone(),
        state: item.state.clone(),
        locked: item.locked,
        group_id: item.group_id,
        reason: item.reason.clone(),
        actual_rel_path: item.actual_rel_path.clone(),
        archived_folder: item.archived_folder.clone(),
        feedback_state: item.feedback_state.clone(),
        feedback_error: item.feedback_error.clone(),
        thumb_hash: item.content_hash.clone(),
        ai_state,
        face,
        ai_error,
        candidates,
        rejected_candidates: rejected_chars.iter().cloned().collect(),
    }
}

fn existing_characters(
    conn: &Connection,
    root_id: i64,
    root_path: &Path,
) -> Result<HashSet<String>, String> {
    let mut out: HashSet<String> = HashSet::new();
    let mut stmt = conn
        .prepare("SELECT DISTINCT folder FROM assets WHERE status = 'active' AND root_id = ?1")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([root_id], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    for f in rows.flatten() {
        if is_person_folder(&f) {
            out.insert(f);
        }
    }
    let mut stmt = conn
        .prepare("SELECT name FROM characters WHERE root_id = ?1")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([root_id], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    for n in rows.flatten() {
        if is_person_folder(&n) && root_path.join(&n).exists() {
            out.insert(n);
        }
    }
    Ok(out)
}

/// Rejected candidate chars per content hash: organize reject/exclude/split
/// decisions plus AI feedback rejects for this library.
type RejectMaps = (
    HashMap<String, HashSet<String>>,
    HashMap<String, HashSet<String>>,
);

fn load_rejections(conn: &Connection, round_id: i64, root_id: i64) -> Result<RejectMaps, String> {
    // chars: content_hash -> rejected chars
    // keys:  content_hash -> rejected suggestion keys
    let mut chars: HashMap<String, HashSet<String>> = HashMap::new();
    let mut keys: HashMap<String, HashSet<String>> = HashMap::new();
    let mut stmt = conn
        .prepare(
            "SELECT content_hash, suggestion_char, suggestion_key, action FROM organize_decisions
             WHERE round_id = ?1 AND action IN ('rejected', 'excluded', 'split')",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([round_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, String>(3)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    for row in rows.flatten() {
        let (hash, ch, key, action) = row;
        if let Some(k) = key {
            keys.entry(hash.clone()).or_default().insert(k.clone());
            if let Some(c) = k.strip_prefix("char:") {
                chars.entry(hash.clone()).or_default().insert(c.to_string());
            }
        }
        if let Some(c) = ch {
            if action == "rejected" {
                chars.entry(hash.clone()).or_default().insert(c);
            }
        }
    }
    let mut stmt = conn
        .prepare(
            "SELECT content_hash, suggested_char FROM ai_feedback
             WHERE root_id = ?1 AND action = 'rejected' AND content_hash IS NOT NULL
               AND suggested_char IS NOT NULL AND suggested_char <> ''",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([root_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(|e| e.to_string())?;
    for row in rows.flatten() {
        let (hash, ch) = row;
        chars.entry(hash.clone()).or_default().insert(ch.clone());
        keys.entry(hash).or_default().insert(format!("char:{ch}"));
    }
    Ok((chars, keys))
}

/* --------------------- conservative grouping snapshot ------------------- */

const ORG_CLUSTER_KIND: &str = "organize_cluster";

fn ai_is_fresh(it: &FullItem, model_version: &str) -> bool {
    if !(it.ai_json.is_some()
        && it.ai_content_hash.as_deref() == Some(it.content_hash.as_str())
        && it.ai_model_version.as_deref() == Some(model_version))
    {
        return false;
    }
    let raw = it.ai_json.as_deref().unwrap_or("");
    let compact = raw.replace(' ', "");
    // Legacy rows without a status field cannot distinguish "no face" from
    // an old swallowed decode error; re-verify them via identify first.
    !(compact.contains("\"face\":false") && !compact.contains("\"status\""))
}

fn snapshot_matches_item(snap: &Value, it: &FullItem) -> bool {
    snap.get("content_hash").and_then(Value::as_str) == Some(it.content_hash.as_str())
        && snap.get("folder").and_then(Value::as_str) == it.a_folder.as_deref()
        && snap.get("filename").and_then(Value::as_str) == it.a_filename.as_deref()
}

fn snapshot_covers_item(snapshot: &Value, it: &FullItem) -> bool {
    snapshot
        .get("assets")
        .and_then(|a| a.get(it.asset_id.to_string()))
        .map(|snap| snapshot_matches_item(snap, it))
        .unwrap_or(false)
}

/// Unprocessed, valid, unnamed items that still need conservative grouping
/// (not covered by a valid snapshot). When `allow_unidentified` is false
/// (reference usable), only freshly identified items are included because
/// unidentified ones are counted by `remaining_ai_count` instead; when true
/// (no usable reference yet), all valid unnamed unprocessed items can proceed
/// directly to similar-face grouping.
fn cluster_backlog_items(
    items: &[FullItem],
    root_id: i64,
    snapshot: Option<&Value>,
    allow_unidentified: bool,
    model_version: &str,
) -> Vec<i64> {
    items
        .iter()
        .filter(|it| {
            it.state == ST_UNPROCESSED
                && it.valid(root_id)
                && it.a_folder.as_deref() == Some(UNNAMED)
                && (allow_unidentified || ai_is_fresh(it, model_version))
                && !snapshot
                    .map(|s| snapshot_covers_item(s, it))
                    .unwrap_or(false)
        })
        .map(|it| it.asset_id)
        .collect()
}

fn value_id(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.get("id").and_then(Value::as_i64))
}

fn filter_id_values(v: Option<&Value>, keep: &HashSet<i64>) -> Vec<Value> {
    v.and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter(|x| value_id(x).map(|id| keep.contains(&id)).unwrap_or(false))
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

fn ids_from_values(v: &[Value]) -> Vec<i64> {
    let mut out: Vec<i64> = v.iter().filter_map(value_id).collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Load and validate the latest automatic conservative grouping snapshot for
/// this library/round/model. Every asset entry is re-checked against the
/// current round item and asset row (content hash, folder, filename); stale
/// entries/groups are dropped. Returns `None` when no valid snapshot exists.
fn valid_organize_cluster_snapshot(
    conn: &Connection,
    round: &RoundRow,
    root: &fileops::ActiveRoot,
    items: &[FullItem],
    model_version: &str,
) -> Option<Value> {
    let rows: Vec<(String, String, Option<i64>)> = {
        let mut stmt = conn
            .prepare(
                "SELECT params_json, result_json, root_id FROM ai_runs
                 WHERE kind = ?1 AND (root_id = ?2 OR root_id IS NULL)
                 ORDER BY id DESC",
            )
            .ok()?;
        let mapped = stmt
            .query_map(rusqlite::params![ORG_CLUSTER_KIND, root.id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .ok()?;
        mapped.filter_map(|r| r.ok()).collect()
    };
    let valid_items: HashMap<i64, &FullItem> = items
        .iter()
        .filter(|it| {
            (it.state == ST_UNPROCESSED || it.state == ST_PENDING)
                && it.a_status.as_deref() == Some("active")
                && it.a_root == Some(root.id)
                && it.a_folder.as_deref() == Some(UNNAMED)
                && it.a_hash.as_deref() == Some(it.content_hash.as_str())
        })
        .map(|it| (it.asset_id, it))
        .collect();
    for (params_json, result_json, rid) in rows {
        let params: Value = serde_json::from_str(&params_json).unwrap_or(Value::Null);
        let params_root = params.get("root_id").and_then(Value::as_i64);
        let root_ok = match (rid, params_root) {
            (Some(r), Some(p)) => r == root.id && p == root.id,
            (Some(r), None) => r == root.id,
            (None, Some(p)) => p == root.id,
            (None, None) => false,
        };
        if !root_ok {
            continue;
        }
        if params.get("model_version").and_then(Value::as_str) != Some(model_version) {
            continue;
        }
        if params.get("mode").and_then(Value::as_str) != Some("conservative") {
            continue;
        }
        if params.get("round_id").and_then(Value::as_i64) != Some(round.id) {
            continue;
        }
        let result: Value = serde_json::from_str(&result_json).unwrap_or(Value::Null);
        let Some(assets) = result.get("assets").and_then(Value::as_object) else {
            continue;
        };
        let mut kept_assets = serde_json::Map::new();
        for (key, snap) in assets {
            let Ok(id) = key.parse::<i64>() else {
                continue;
            };
            let Some(it) = valid_items.get(&id) else {
                continue;
            };
            if snapshot_matches_item(snap, it) {
                kept_assets.insert(key.clone(), snap.clone());
            }
        }
        if kept_assets.is_empty() {
            continue;
        }
        let keep: HashSet<i64> = kept_assets
            .keys()
            .filter_map(|k| k.parse::<i64>().ok())
            .collect();
        let mut groups = Vec::new();
        for g in result
            .get("groups")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
        {
            let mut kept: Vec<i64> = g
                .get("items")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_i64)
                        .filter(|id| keep.contains(id))
                        .collect()
                })
                .unwrap_or_default();
            kept.dedup();
            if kept.len() >= 2 {
                let mut out = json!({ "items": kept, "size": kept.len() });
                if let Some(sim) = g.get("similarity") {
                    out["similarity"] = sim.clone();
                }
                groups.push(out);
            }
        }
        let grouped: HashSet<i64> = groups
            .iter()
            .filter_map(|g| g.get("items").and_then(Value::as_array))
            .flatten()
            .filter_map(Value::as_i64)
            .collect();
        let status_keep: HashSet<i64> = keep
            .iter()
            .copied()
            .filter(|id| !grouped.contains(id))
            .collect();
        let doubtful = filter_id_values(result.get("doubtful"), &status_keep);
        let no_face = filter_id_values(result.get("no_face"), &status_keep);
        let invalid = filter_id_values(result.get("invalid"), &status_keep);
        let decode_failed = filter_id_values(result.get("decode_failed"), &status_keep);
        let processed: Vec<i64> = keep.iter().copied().collect();
        return Some(json!({
            "mode": "conservative",
            "threshold": result.get("threshold").cloned().unwrap_or(json!(CLUSTER_MIN_SIMILARITY)),
            "min_size": result.get("min_size").cloned().unwrap_or(json!(CLUSTER_MIN_SIZE)),
            "max_group_size": result.get("max_group_size").cloned().unwrap_or(json!(CLUSTER_MAX_GROUP_SIZE)),
            "groups": groups,
            "doubtful": doubtful,
            "no_face": no_face,
            "invalid": invalid,
            "decode_failed": decode_failed,
            "processed": processed,
            "assets": kept_assets,
        }));
    }
    None
}

/// Merge a freshly computed conservative grouping result into the previous
/// valid cumulative snapshot. Only assets whose DB snapshot still matches are
/// kept; items in the new batch replace any stale overlap.
///
/// `cumulative == true` means the sidecar ran `conservative_update` over the
/// previous groups/doubtful plus the new batch and returned the complete
/// updated grouping (so previous groups/doubtful are replaced, not appended).
fn merge_cluster_snapshot(
    previous: Option<&Value>,
    new_result: &Value,
    items: &[FullItem],
    root_id: i64,
    cumulative: bool,
) -> Value {
    let current: HashMap<i64, &FullItem> = items
        .iter()
        .filter(|it| {
            (it.state == ST_UNPROCESSED || it.state == ST_PENDING)
                && it.a_status.as_deref() == Some("active")
                && it.a_root == Some(root_id)
                && it.a_folder.as_deref() == Some(UNNAMED)
                && it.a_hash.as_deref() == Some(it.content_hash.as_str())
        })
        .map(|it| (it.asset_id, it))
        .collect();
    let new_assets_raw = new_result.get("assets").and_then(Value::as_object);
    let mut new_assets = serde_json::Map::new();
    if let Some(map) = new_assets_raw {
        for (key, snap) in map {
            let Ok(id) = key.parse::<i64>() else {
                continue;
            };
            if let Some(it) = current.get(&id) {
                if snapshot_matches_item(snap, it) {
                    new_assets.insert(key.clone(), snap.clone());
                }
            }
        }
    }
    let new_keep: HashSet<i64> = new_assets
        .keys()
        .filter_map(|k| k.parse::<i64>().ok())
        .collect();
    let mut assets = serde_json::Map::new();
    let mut groups: Vec<Value> = Vec::new();
    let mut doubtful: Vec<Value> = Vec::new();
    let mut no_face: Vec<Value> = Vec::new();
    let mut invalid: Vec<Value> = Vec::new();
    let mut decode_failed: Vec<Value> = Vec::new();

    if let Some(prev) = previous {
        let prev_assets = prev.get("assets").and_then(Value::as_object);
        if let Some(map) = prev_assets {
            for (key, snap) in map {
                let Ok(id) = key.parse::<i64>() else {
                    continue;
                };
                if new_keep.contains(&id) {
                    continue;
                }
                let Some(it) = current.get(&id) else {
                    continue;
                };
                if snapshot_matches_item(snap, it) {
                    assets.insert(key.clone(), snap.clone());
                }
            }
        }
        let prev_keep: HashSet<i64> = assets
            .keys()
            .filter_map(|k| k.parse::<i64>().ok())
            .collect();
        if !cumulative {
            for g in prev
                .get("groups")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
            {
                let mut kept: Vec<i64> = g
                    .get("items")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_i64)
                            .filter(|id| prev_keep.contains(id))
                            .collect()
                    })
                    .unwrap_or_default();
                kept.dedup();
                if kept.len() >= 2 {
                    let mut out = json!({ "items": kept, "size": kept.len() });
                    if let Some(sim) = g.get("similarity") {
                        out["similarity"] = sim.clone();
                    }
                    groups.push(out);
                }
            }
        }
        let prev_grouped: HashSet<i64> = groups
            .iter()
            .filter_map(|g| g.get("items").and_then(Value::as_array))
            .flatten()
            .filter_map(Value::as_i64)
            .collect();
        let prev_status_keep: HashSet<i64> = prev_keep
            .iter()
            .copied()
            .filter(|id| !prev_grouped.contains(id))
            .collect();
        if !cumulative {
            doubtful = filter_id_values(prev.get("doubtful"), &prev_status_keep);
        }
        no_face = filter_id_values(prev.get("no_face"), &prev_status_keep);
        invalid = filter_id_values(prev.get("invalid"), &prev_status_keep);
        decode_failed = filter_id_values(prev.get("decode_failed"), &prev_status_keep);
    }

    // Append the new batch snapshot.
    for (k, v) in &new_assets {
        assets.insert(k.clone(), v.clone());
    }
    let all_keep: HashSet<i64> = assets
        .keys()
        .filter_map(|k| k.parse::<i64>().ok())
        .collect();
    // Groups come from the new result. In incremental mode the sidecar result
    // already contains updated previous groups + new groups.
    let mut new_groups = Vec::new();
    for g in new_result
        .get("groups")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        let mut kept: Vec<i64> = g
            .get("items")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_i64)
                    .filter(|id| all_keep.contains(id))
                    .collect()
            })
            .unwrap_or_default();
        kept.dedup();
        if kept.len() >= 2 {
            let mut out = json!({ "items": kept, "size": kept.len() });
            if let Some(sim) = g.get("similarity") {
                out["similarity"] = sim.clone();
            }
            new_groups.push(out);
        }
    }
    let new_grouped: HashSet<i64> = new_groups
        .iter()
        .filter_map(|g| g.get("items").and_then(Value::as_array))
        .flatten()
        .filter_map(Value::as_i64)
        .collect();
    groups.extend(new_groups);
    if cumulative {
        // Cumulative groups/doubtful replace the previous ones; keep the
        // previous status lists (no_face / invalid / decode_failed) above.
        let status_keep: HashSet<i64> = all_keep
            .iter()
            .copied()
            .filter(|id| !new_grouped.contains(id))
            .collect();
        let mut new_doubtful = filter_id_values(new_result.get("doubtful"), &status_keep);
        let grouped_all: HashSet<i64> = groups
            .iter()
            .filter_map(|g| g.get("items").and_then(Value::as_array))
            .flatten()
            .filter_map(Value::as_i64)
            .collect();
        new_doubtful.retain(|v| {
            value_id(v)
                .map(|id| !grouped_all.contains(&id))
                .unwrap_or(false)
        });
        doubtful = new_doubtful;
    } else {
        let new_status_keep: HashSet<i64> = new_keep
            .iter()
            .copied()
            .filter(|id| !new_grouped.contains(id))
            .collect();
        let extend_unique = |dst: &mut Vec<Value>, src: Vec<Value>| {
            let existing: HashSet<i64> = ids_from_values(dst).into_iter().collect();
            for v in src {
                if let Some(id) = value_id(&v) {
                    if !existing.contains(&id) {
                        dst.push(v);
                    }
                }
            }
        };
        extend_unique(
            &mut doubtful,
            filter_id_values(new_result.get("doubtful"), &new_status_keep),
        );
        extend_unique(
            &mut no_face,
            filter_id_values(new_result.get("no_face"), &new_status_keep),
        );
        extend_unique(
            &mut invalid,
            filter_id_values(new_result.get("invalid"), &new_status_keep),
        );
        extend_unique(
            &mut decode_failed,
            filter_id_values(new_result.get("decode_failed"), &new_status_keep),
        );
    }
    if cumulative {
        // Add the new batch's no_face / invalid / decode_failed statuses too.
        let grouped_all: HashSet<i64> = groups
            .iter()
            .filter_map(|g| g.get("items").and_then(Value::as_array))
            .flatten()
            .filter_map(Value::as_i64)
            .collect();
        let status_keep: HashSet<i64> = new_keep
            .iter()
            .copied()
            .filter(|id| !grouped_all.contains(id))
            .collect();
        let extend_unique = |dst: &mut Vec<Value>, src: Vec<Value>| {
            let existing: HashSet<i64> = ids_from_values(dst).into_iter().collect();
            for v in src {
                if let Some(id) = value_id(&v) {
                    if !existing.contains(&id) {
                        dst.push(v);
                    }
                }
            }
        };
        extend_unique(
            &mut no_face,
            filter_id_values(new_result.get("no_face"), &status_keep),
        );
        extend_unique(
            &mut invalid,
            filter_id_values(new_result.get("invalid"), &status_keep),
        );
        extend_unique(
            &mut decode_failed,
            filter_id_values(new_result.get("decode_failed"), &status_keep),
        );
    }
    let mut processed: Vec<i64> = assets
        .keys()
        .filter_map(|k| k.parse::<i64>().ok())
        .collect();
    processed.sort_unstable();
    json!({
        "mode": "conservative",
        "threshold": new_result.get("threshold").cloned().unwrap_or(json!(CLUSTER_MIN_SIMILARITY)),
        "min_size": new_result.get("min_size").cloned().unwrap_or(json!(CLUSTER_MIN_SIZE)),
        "max_group_size": new_result.get("max_group_size").cloned().unwrap_or(json!(CLUSTER_MAX_GROUP_SIZE)),
        "groups": groups,
        "doubtful": doubtful,
        "no_face": no_face,
        "invalid": invalid,
        "decode_failed": decode_failed,
        "processed": processed,
        "assets": assets,
    })
}

fn save_organize_cluster_run(
    conn: &Connection,
    root_id: i64,
    round_id: i64,
    batch_asset_ids: &[i64],
    rebuilt: bool,
    result: &Value,
    model_version: &str,
) -> Result<(), String> {
    let params = json!({
        "mode": "conservative",
        "source": "organize",
        "round_id": round_id,
        "root_id": root_id,
        "min_cluster_size": CLUSTER_MIN_SIZE,
        "min_size": CLUSTER_MIN_SIZE,
        "max_group_size": CLUSTER_MAX_GROUP_SIZE,
        "min_similarity": CLUSTER_MIN_SIMILARITY,
        "batch_asset_ids": batch_asset_ids,
        "rebuilt": rebuilt,
        "model_version": model_version,
    });
    conn.execute(
        "INSERT INTO ai_runs (kind, params_json, result_json, created_at, root_id, model_version)
         VALUES (?1, ?2, ?3, strftime('%s','now'), ?4, ?5)",
        rusqlite::params![
            ORG_CLUSTER_KIND,
            params.to_string(),
            result.to_string(),
            root_id,
            model_version
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/* --------------------------- organize_state ----------------------------- */

fn unnamed_total_count(conn: &Connection, root_id: i64) -> i64 {
    conn.query_row(
        "SELECT COUNT(*) FROM assets WHERE status = 'active' AND root_id = ?1 AND folder = ?2",
        rusqlite::params![root_id, UNNAMED],
        |r| r.get(0),
    )
    .unwrap_or(0)
}

fn reference_fields(state: &AppState) -> (String, Option<String>, bool) {
    match ai::reference_status(state) {
        Ok(st) => (st.state, st.message, st.usable),
        Err(e) => ("stale".into(), Some(e), false),
    }
}

fn compute_state(
    conn: &Connection,
    round: &RoundRow,
    root: &fileops::ActiveRoot,
    reference: (String, Option<String>, bool),
    model_version: &str,
) -> Result<OrganizeState, String> {
    let items = load_full_items(conn, round.id)?;
    let mut counts = OrganizeCounts::default();
    for it in &items {
        match it.state.as_str() {
            ST_ARCHIVED => counts.archived += 1,
            ST_PENDING => counts.pending_name += 1,
            ST_DEFERRED => counts.deferred += 1,
            ST_CONFLICT => counts.conflict += 1,
            _ => counts.unprocessed += 1,
        }
    }
    let total: i64 = counts.archived
        + counts.pending_name
        + counts.deferred
        + counts.conflict
        + counts.unprocessed;
    let reviewed: i64 = conn
        .query_row(
            "SELECT COUNT(DISTINCT asset_id) FROM organize_decisions
             WHERE round_id = ?1
               AND action IN ('accepted','corrected','rejected','deferred','undeferred',
                              'pending_name','group_add','group_remove','excluded','split')",
            [round.id],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let new_since_start: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM assets a
             WHERE a.status = 'active' AND a.root_id = ?1 AND a.folder = ?2
               AND NOT EXISTS (SELECT 1 FROM organize_items i
                               WHERE i.round_id = ?3 AND i.asset_id = a.id)",
            rusqlite::params![root.id, UNNAMED, round.id],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let feedback_pending: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM organize_items
             WHERE round_id = ?1 AND state = 'archived' AND feedback_state = 'pending'",
            [round.id],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let ref_usable = reference.2;
    let ai_pending = if ref_usable {
        remaining_ai_count(conn, round.id, root.id, model_version).unwrap_or(0)
    } else {
        0
    };
    let snapshot = valid_organize_cluster_snapshot(conn, round, root, &items, model_version);
    let cluster_pending = !cluster_backlog_items(
        &items,
        root.id,
        snapshot.as_ref(),
        !ref_usable,
        model_version,
    )
    .is_empty();
    let unnamed_total = unnamed_total_count(conn, root.id);
    // Latest docs error from the round row.
    let (docs_saved_at, docs_error): (Option<i64>, Option<String>) = conn
        .query_row(
            "SELECT docs_saved_at, docs_error FROM organize_rounds WHERE id = ?1",
            [round.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap_or((round.docs_saved_at, round.docs_error.clone()));
    Ok(OrganizeState {
        round: Some(OrganizeRoundDto {
            id: round.id,
            root_id: round.root_id,
            title: round.title.clone(),
            status: round.status.clone(),
            created_at: round.created_at,
            updated_at: round.updated_at,
            total,
            c1: "five_states".into(),
            active: round.status == "active",
        }),
        counts,
        reviewed,
        new_since_start,
        docs_saved_at,
        docs_error,
        can_start: false,
        feedback_pending,
        ai_pending,
        unnamed_total,
        reference_state: reference.0,
        reference_message: reference.1,
        reference_usable: ref_usable,
        cluster_pending,
    })
}

fn ensure_round_exists(conn: &Connection, root: &fileops::ActiveRoot) -> Result<RoundRow, String> {
    if let Ok((round, _)) = resolve_round(conn, None) {
        return Ok(round);
    }
    start_round_internal(conn, root)
}

fn start_round_internal(conn: &Connection, root: &fileops::ActiveRoot) -> Result<RoundRow, String> {
    let assets: Vec<(i64, String, String, String, String)> = {
        let mut stmt = conn
            .prepare(
                "SELECT id, rel_path, folder, filename, content_hash FROM assets
                 WHERE status = 'active' AND root_id = ?1 AND folder = ?2
                 ORDER BY filename, id",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params![root.id, UNNAMED], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in rows {
            let (id, rel, folder, filename, hash) = row.map_err(|e| e.to_string())?;
            let Some(h) = hash.filter(|h| !h.trim().is_empty()) else {
                return Err(format!(
                    "图片 {} 缺少内容标识，请重新扫描后再开始本轮整理",
                    filename
                ));
            };
            out.push((id, rel, folder, filename, h));
        }
        out
    };
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO organize_rounds (root_id, title, status, scope_json, created_at, updated_at)
         VALUES (?1, ?2, 'active', ?3, strftime('%s','now'), strftime('%s','now'))",
        rusqlite::params![
            root.id,
            format!("本轮整理 · {} 张未命名", assets.len()),
            json!({ "folder": UNNAMED }).to_string()
        ],
    )
    .map_err(|e| e.to_string())?;
    let round_id = tx.last_insert_rowid();
    {
        let mut stmt = tx
            .prepare(
                "INSERT INTO organize_items
                    (round_id, asset_id, content_hash, orig_rel_path, orig_folder, orig_filename,
                     state, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'unprocessed', strftime('%s','now'))",
            )
            .map_err(|e| e.to_string())?;
        for (id, rel, folder, filename, hash) in &assets {
            stmt.execute(rusqlite::params![round_id, id, hash, rel, folder, filename])
                .map_err(|e| e.to_string())?;
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    load_round(conn, round_id)
}

#[tauri::command]
pub async fn organize_start(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
) -> Result<OrganizeState, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let reference = reference_fields(&st);
        let model_version = ai_run_version(&st);
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        let root = active_root(&conn)?;
        let round = ensure_round_exists(&conn, &root)?;
        reconcile_round(&conn, &round, &root)?;
        let round = load_round(&conn, round.id)?;
        compute_state(&conn, &round, &root, reference, &model_version)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn organize_state(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    round_id: Option<i64>,
) -> Result<OrganizeState, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let reference = reference_fields(&st);
        let model_version = ai_run_version(&st);
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        let root = active_root(&conn)?;
        let existing: Option<RoundRow> = match round_id {
            Some(id) => Some(load_round(&conn, id)?),
            None => {
                let r: Option<(i64,)> = conn
                    .query_row(
                        "SELECT id FROM organize_rounds WHERE root_id = ?1 ORDER BY id DESC LIMIT 1",
                        [root.id],
                        |r| Ok((r.get(0)?,)),
                    )
                    .optional()
                    .map_err(|e| e.to_string())?;
                match r {
                    Some((id,)) => Some(load_round(&conn, id)?),
                    None => None,
                }
            }
        };
        let Some(round) = existing else {
            return Ok(OrganizeState {
                round: None,
                counts: OrganizeCounts::default(),
                reviewed: 0,
                new_since_start: 0,
                docs_saved_at: None,
                docs_error: None,
                can_start: true,
                feedback_pending: 0,
                ai_pending: 0,
                unnamed_total: unnamed_total_count(&conn, root.id),
                reference_state: reference.0,
                reference_message: reference.1,
                reference_usable: reference.2,
                cluster_pending: false,
            });
        };
        if round.root_id != root.id {
            return Err("该整理轮次属于其他图库，当前图库无法查看".into());
        }
        reconcile_round(&conn, &round, &root)?;
        let round = load_round(&conn, round.id)?;
        compute_state(&conn, &round, &root, reference, &model_version)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn organize_list(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    round_id: Option<i64>,
    filter: Option<String>,
    group_id: Option<i64>,
    search: Option<String>,
    limit: Option<i64>,
    offset: Option<i64>,
) -> Result<OrganizeListResult, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let model_version = ai_run_version(&st);
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        let (round, root) = resolve_round(&conn, round_id)?;
        reconcile_round(&conn, &round, &root)?;
        let items = load_full_items(&conn, round.id)?;
        let chars = existing_characters(&conn, root.id, &root.path)?;
        let (rej_chars, _) = load_rejections(&conn, round.id, root.id)?;
        let empty = HashSet::new();
        let filter = filter.unwrap_or_else(|| "all".to_string());
        let needle = search.unwrap_or_default().trim().to_lowercase();
        let mut out: Vec<OrganizeItemDto> = items
            .iter()
            .filter(|it| {
                if let Some(g) = group_id {
                    if it.group_id != Some(g) && it.prev_group_id != Some(g) {
                        return false;
                    }
                }
                match filter.as_str() {
                    "all" => true,
                    other => it.state == other,
                }
            })
            .map(|it| {
                let r = rej_chars.get(&it.content_hash).unwrap_or(&empty);
                item_to_dto(it, &root.path, &chars, r, &model_version)
            })
            .filter(|dto| {
                needle.is_empty()
                    || dto.filename.to_lowercase().contains(&needle)
                    || dto.rel_path.to_lowercase().contains(&needle)
                    || dto.orig_rel_path.to_lowercase().contains(&needle)
                    || dto.folder.to_lowercase().contains(&needle)
            })
            .collect();
        let total = out.len() as i64;
        let limit = limit.unwrap_or(500).clamp(1, 2000);
        let offset = offset.unwrap_or(0).max(0) as usize;
        let page: Vec<OrganizeItemDto> = out.drain(..).skip(offset).take(limit as usize).collect();
        Ok(OrganizeListResult { items: page, total })
    })
    .await
    .map_err(|e| e.to_string())?
}

fn cluster_suggestion_key(hashes: &[String]) -> String {
    let mut sorted = hashes.to_vec();
    sorted.sort();
    let joined = sorted.join("|");
    let h = blake3::hash(joined.as_bytes()).to_hex().to_string();
    format!("cluster:{}", &h[..16])
}

#[tauri::command]
pub async fn organize_review(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    round_id: Option<i64>,
    limit: Option<i64>,
) -> Result<OrganizeReviewResult, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let model_version = ai_run_version(&st);
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        let (round, root) = resolve_round(&conn, round_id)?;
        reconcile_round(&conn, &round, &root)?;
        let items = load_full_items(&conn, round.id)?;
        let chars = existing_characters(&conn, root.id, &root.path)?;
        let (rej_chars, rej_keys) = load_rejections(&conn, round.id, root.id)?;
        let empty: HashSet<String> = HashSet::new();

        // Latest cluster run for this library (validated against item hashes).
        let cluster_groups: Vec<Vec<i64>> = {
            let row: Option<(String, String, Option<i64>)> = conn
                .query_row(
                    "SELECT result_json, params_json, root_id FROM ai_runs
                     WHERE kind = 'cluster' AND (root_id = ?1 OR root_id IS NULL)
                       AND (model_version = ?2 OR model_version IS NULL)
                     ORDER BY id DESC LIMIT 1",
                    rusqlite::params![root.id, model_version],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            match row {
                Some((result_json, params_json, rid)) => {
                    let params: Value = serde_json::from_str(&params_json).unwrap_or(Value::Null);
                    let params_ok = rid.map(|r| r == root.id).unwrap_or(true)
                        && params
                            .get("model_version")
                            .and_then(Value::as_str)
                            .map(|v| v == model_version)
                            .unwrap_or(true);
                    if params_ok {
                        let v: Value = serde_json::from_str(&result_json).unwrap_or(Value::Null);
                        let snap_assets = v.get("assets").and_then(Value::as_object);
                        v.get("groups")
                            .and_then(Value::as_array)
                            .map(|gs| {
                                gs.iter()
                                    .filter_map(|g| {
                                        let ids: Vec<i64> = g
                                            .get("items")
                                            .and_then(Value::as_array)?
                                            .iter()
                                            .filter_map(Value::as_i64)
                                            .collect();
                                        let by_id: HashMap<i64, &FullItem> =
                                            items.iter().map(|it| (it.asset_id, it)).collect();
                                        let valid: Vec<i64> = ids
                                            .into_iter()
                                            .filter(|id| {
                                                let Some(it) = by_id.get(id) else {
                                                    return false;
                                                };
                                                if !it.valid(root.id) {
                                                    return false;
                                                }
                                                if let Some(sa) = snap_assets {
                                                    let Some(snap) = sa.get(&id.to_string()) else {
                                                        return false;
                                                    };
                                                    let sh = snap
                                                        .get("content_hash")
                                                        .and_then(Value::as_str);
                                                    let sf =
                                                        snap.get("folder").and_then(Value::as_str);
                                                    if sh != Some(it.content_hash.as_str()) {
                                                        return false;
                                                    }
                                                    if sf
                                                        != Some(
                                                            it.a_folder.as_deref().unwrap_or(""),
                                                        )
                                                    {
                                                        return false;
                                                    }
                                                }
                                                true
                                            })
                                            .collect();
                                        if valid.len() >= 2 {
                                            Some(valid)
                                        } else {
                                            None
                                        }
                                    })
                                    .collect()
                            })
                            .unwrap_or_default()
                    } else {
                        Vec::new()
                    }
                }
                None => Vec::new(),
            }
        };

        let pool: Vec<&FullItem> = items
            .iter()
            .filter(|it| {
                it.state == ST_UNPROCESSED
                    && it.valid(root.id)
                    && it.a_folder.as_deref() == Some(UNNAMED)
            })
            .collect();
        let by_asset: HashMap<i64, &FullItem> = pool.iter().map(|it| (it.asset_id, *it)).collect();

        let make_dto = |it: &FullItem| -> OrganizeItemDto {
            let r = rej_chars.get(&it.content_hash).unwrap_or(&empty);
            item_to_dto(it, &root.path, &chars, r, &model_version)
        };

        // --- cluster groups first (consistent groups are easy to confirm) ---
        let mut groups_out: Vec<ReviewGroup> = Vec::new();
        let mut used: HashSet<i64> = HashSet::new();
        for member_ids in &cluster_groups {
            let member_items: Vec<&FullItem> = member_ids
                .iter()
                .filter_map(|id| by_asset.get(id).copied())
                .filter(|it| !used.contains(&it.asset_id))
                .filter(|it| {
                    let keys = rej_keys.get(&it.content_hash);
                    let cluster_hashes: Vec<String> = member_ids
                        .iter()
                        .filter_map(|id| by_asset.get(id).map(|it| it.content_hash.clone()))
                        .collect();
                    let ck = cluster_suggestion_key(&cluster_hashes);
                    !keys.map(|s| s.contains(&ck)).unwrap_or(false)
                })
                .collect();
            if member_items.len() < 2 {
                continue;
            }
            let hashes: Vec<String> = member_items
                .iter()
                .map(|i| i.content_hash.clone())
                .collect();
            let suggestion_key = cluster_suggestion_key(&hashes);
            let mut top_counts: HashMap<String, usize> = HashMap::new();
            let mut scored: Vec<f64> = Vec::new();
            for it in &member_items {
                let dto = make_dto(it);
                if let Some(top) = dto.candidates.first() {
                    if let Some(ch) = top.get("char").and_then(Value::as_str) {
                        if top.get("score").and_then(Value::as_f64).unwrap_or(0.0) >= 0.4 {
                            *top_counts.entry(ch.to_string()).or_default() += 1;
                        }
                        if let Some(sc) = top.get("score").and_then(Value::as_f64) {
                            scored.push(sc);
                        }
                    }
                }
            }
            let suggested_char = top_counts
                .into_iter()
                .max_by_key(|(_, n)| *n)
                .filter(|(_, n)| *n * 2 >= member_items.len())
                .map(|(c, _)| c);
            for it in &member_items {
                used.insert(it.asset_id);
            }
            let dtos: Vec<OrganizeItemDto> = member_items.iter().map(|it| make_dto(it)).collect();
            let avg = if scored.is_empty() {
                None
            } else {
                Some(scored.iter().sum::<f64>() / scored.len() as f64)
            };
            let min = scored.iter().cloned().fold(None, |acc: Option<f64>, x| {
                Some(acc.map(|a| a.min(x)).unwrap_or(x))
            });
            groups_out.push(ReviewGroup {
                key: suggestion_key.clone(),
                source: "cluster".into(),
                suggestion_key,
                suggested_char,
                avg_score: avg,
                min_score: min,
                items: dtos,
            });
        }

        // --- candidate-consistent groups among the remaining pool ---
        let mut by_char: HashMap<String, Vec<&FullItem>> = HashMap::new();
        let mut manual_items: Vec<&FullItem> = Vec::new();
        let mut single_items: Vec<&FullItem> = Vec::new();
        for it in pool.iter().filter(|it| !used.contains(&it.asset_id)) {
            let dto = make_dto(it);
            if dto.ai_state != "ok" {
                manual_items.push(it);
                continue;
            }
            let Some(top) = dto.candidates.first() else {
                manual_items.push(it);
                continue;
            };
            let Some(ch) = top.get("char").and_then(Value::as_str) else {
                manual_items.push(it);
                continue;
            };
            let score = top.get("score").and_then(Value::as_f64).unwrap_or(0.0);
            let second = dto
                .candidates
                .get(1)
                .and_then(|c| c.get("score"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            let consistent = score >= 0.55 && (dto.candidates.len() == 1 || score - second >= 0.05);
            if consistent {
                by_char.entry(ch.to_string()).or_default().push(it);
            } else {
                single_items.push(it);
            }
        }
        let mut char_groups: Vec<(String, Vec<&FullItem>)> = by_char.into_iter().collect();
        char_groups.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| a.0.cmp(&b.0)));
        for (ch, members) in char_groups {
            if members.len() >= 2 {
                let mut scored: Vec<f64> = Vec::new();
                let mut dtos = Vec::new();
                for it in &members {
                    let dto = make_dto(it);
                    if let Some(sc) = dto
                        .candidates
                        .first()
                        .and_then(|c| c.get("score"))
                        .and_then(Value::as_f64)
                    {
                        scored.push(sc);
                    }
                    dtos.push(dto);
                }
                let avg = if scored.is_empty() {
                    None
                } else {
                    Some(scored.iter().sum::<f64>() / scored.len() as f64)
                };
                let min = scored.iter().cloned().fold(None, |acc: Option<f64>, x| {
                    Some(acc.map(|a| a.min(x)).unwrap_or(x))
                });
                groups_out.push(ReviewGroup {
                    key: format!("char:{ch}"),
                    source: "candidate".into(),
                    suggestion_key: format!("char:{ch}"),
                    suggested_char: Some(ch.clone()),
                    avg_score: avg,
                    min_score: min,
                    items: dtos,
                });
            } else {
                for it in members {
                    single_items.push(it);
                }
            }
        }
        // Single items with a usable candidate → single-item groups (easy
        // per-item confirmation); no candidate / no face / not run → manual.
        single_items.sort_by(|a, b| a.orig_filename.cmp(&b.orig_filename));
        for it in single_items {
            let dto = make_dto(it);
            if dto.candidates.is_empty() {
                manual_items.push(it);
                continue;
            }
            let ch = dto
                .candidates
                .first()
                .and_then(|c| c.get("char"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let score = dto
                .candidates
                .first()
                .and_then(|c| c.get("score"))
                .and_then(Value::as_f64);
            if !score.is_some_and(|s| s.is_finite() && s >= KNOWN_REVIEW_MIN_SCORE) {
                manual_items.push(it);
                continue;
            }
            groups_out.push(ReviewGroup {
                key: format!("single:{}:{ch}", it.id),
                source: "single".into(),
                suggestion_key: format!("char:{ch}"),
                suggested_char: if ch.is_empty() { None } else { Some(ch) },
                avg_score: score,
                min_score: score,
                items: vec![dto],
            });
        }
        // Order: cluster/candidate multi-groups first (already roughly ordered),
        // then singles.
        groups_out.sort_by_key(|g| match g.source.as_str() {
            "cluster" => 0,
            "candidate" => 1,
            _ => 2,
        });
        manual_items.sort_by(|a, b| a.orig_filename.cmp(&b.orig_filename));
        let manual: Vec<OrganizeItemDto> = manual_items.iter().map(|it| make_dto(it)).collect();

        // --- known person cards (docs/13 §5): same person aggregated across
        // batches, split into reliable (pre-checkable) and doubtful. Only the
        // top non-rejected candidate is considered per image, and matches
        // below `KNOWN_REVIEW_MIN_SCORE` are released back to `unknown_pool`
        // so strangers / new characters can form unknown-person groups. ---
        let mut known_map: HashMap<String, (Vec<ReviewCandidate>, Vec<ReviewCandidate>)> =
            HashMap::new();
        let mut known_asset_ids: HashSet<i64> = HashSet::new();
        for it in &pool {
            let dto = make_dto(it);
            if dto.ai_state != "ok" {
                continue;
            }
            let Some(top) = dto.candidates.first() else {
                continue;
            };
            let Some(ch) = top.get("char").and_then(Value::as_str).map(str::to_string) else {
                continue;
            };
            let score = top.get("score").and_then(Value::as_f64);
            let Some(s) = score.filter(|v| v.is_finite() && *v >= KNOWN_REVIEW_MIN_SCORE) else {
                continue;
            };
            let second = dto
                .candidates
                .get(1)
                .and_then(|c| c.get("score"))
                .and_then(Value::as_f64);
            let (reliable, reason) = if s < KNOWN_RELIABLE_SCORE {
                (
                    false,
                    Some(format!(
                        "相似度 {:.2} 低于可靠阈值 {:.2}",
                        s, KNOWN_RELIABLE_SCORE
                    )),
                )
            } else {
                match second {
                    Some(sec) if s - sec < KNOWN_RELIABLE_MARGIN => (
                        false,
                        Some(format!(
                            "领先第二名仅 {:.2}，低于可靠差距 {:.2}",
                            s - sec,
                            KNOWN_RELIABLE_MARGIN
                        )),
                    ),
                    _ => (true, None),
                }
            };
            let candidate = ReviewCandidate {
                item: dto,
                score: Some(s),
                reason,
            };
            let entry = known_map.entry(ch).or_default();
            if reliable {
                entry.0.push(candidate);
            } else {
                entry.1.push(candidate);
            }
            known_asset_ids.insert(it.asset_id);
        }
        let mut known: Vec<KnownPersonReview> = known_map
            .into_iter()
            .map(|(ch, (mut suggested, mut review))| {
                suggested.sort_by(|a, b| {
                    b.score
                        .partial_cmp(&a.score)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| a.item.filename.cmp(&b.item.filename))
                        .then_with(|| a.item.id.cmp(&b.item.id))
                });
                review.sort_by(|a, b| {
                    b.score
                        .partial_cmp(&a.score)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| a.item.filename.cmp(&b.item.filename))
                        .then_with(|| a.item.id.cmp(&b.item.id))
                });
                KnownPersonReview {
                    char: ch,
                    suggested,
                    review,
                }
            })
            .collect();
        known.sort_by(|a, b| {
            (b.suggested.len() + b.review.len())
                .cmp(&(a.suggested.len() + a.review.len()))
                .then_with(|| b.suggested.len().cmp(&a.suggested.len()))
                .then_with(|| a.char.cmp(&b.char))
        });

        // --- unknown cards: conservative complete-linkage groups only; the
        // pool is mutually exclusive with known.suggested/review. ---
        let unknown_pool: Vec<&FullItem> = pool
            .iter()
            .copied()
            .filter(|it| !known_asset_ids.contains(&it.asset_id))
            .collect();
        // Authoritative source: the validated automatic snapshot for this
        // exact root/round/model (manual default cluster runs never displace
        // or hide it, and older rounds are never used as a fallback).
        let conservative_run: Option<Value> =
            valid_organize_cluster_snapshot(&conn, &round, &root, &items, &model_version);
        let unknown_by_asset: HashMap<i64, &FullItem> =
            unknown_pool.iter().map(|it| (it.asset_id, *it)).collect();
        let mut unknown: Vec<UnknownGroupReview> = Vec::new();
        let mut grouped_asset_ids: HashSet<i64> = HashSet::new();
        if let Some(run) = &conservative_run {
            let snap_assets = run.get("assets").and_then(Value::as_object);
            for g in run
                .get("groups")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
            {
                let mut member_items: Vec<&FullItem> = Vec::new();
                let mut seen: HashSet<i64> = HashSet::new();
                for id in g
                    .get("items")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_i64).collect::<Vec<_>>())
                    .unwrap_or_default()
                {
                    if !seen.insert(id) {
                        continue;
                    }
                    let Some(it) = unknown_by_asset.get(&id).copied() else {
                        continue;
                    };
                    if let Some(sa) = snap_assets {
                        let Some(snap) = sa.get(&id.to_string()) else {
                            continue;
                        };
                        if !snapshot_matches_item(snap, it) {
                            continue;
                        }
                    }
                    member_items.push(it);
                }
                if member_items.len() < 2 {
                    continue;
                }
                let mut hashes: Vec<String> = member_items
                    .iter()
                    .map(|it| it.content_hash.clone())
                    .collect();
                hashes.sort();
                let h = blake3::hash(hashes.join("|").as_bytes())
                    .to_hex()
                    .to_string();
                let key = format!("unknown:{}", &h[..16]);
                let items: Vec<OrganizeItemDto> =
                    member_items.iter().map(|it| make_dto(it)).collect();
                for it in &member_items {
                    grouped_asset_ids.insert(it.asset_id);
                }
                unknown.push(UnknownGroupReview {
                    key,
                    items,
                    similarity: g.get("similarity").and_then(Value::as_f64),
                });
            }
        }
        unknown.sort_by(|a, b| {
            b.items
                .len()
                .cmp(&a.items.len())
                .then_with(|| {
                    b.similarity
                        .partial_cmp(&a.similarity)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .then_with(|| a.key.cmp(&b.key))
        });
        let mut uncertain_items: Vec<&FullItem> = unknown_pool
            .iter()
            .copied()
            .filter(|it| !grouped_asset_ids.contains(&it.asset_id))
            .collect();
        uncertain_items.sort_by(|a, b| {
            a.orig_filename
                .cmp(&b.orig_filename)
                .then_with(|| a.id.cmp(&b.id))
        });
        let uncertain: Vec<OrganizeItemDto> =
            uncertain_items.iter().map(|it| make_dto(it)).collect();

        let limit = limit.unwrap_or(60).clamp(1, 500) as usize;
        let truncated_groups = groups_out.into_iter().take(limit).collect();
        let truncated_manual = manual.into_iter().take(limit).collect();
        Ok(OrganizeReviewResult {
            groups: truncated_groups,
            manual: truncated_manual,
            known,
            unknown,
            uncertain,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/* --------------------------- groups & defer ----------------------------- */

#[tauri::command]
pub async fn organize_groups(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    round_id: Option<i64>,
) -> Result<Vec<OrganizeGroupDto>, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let model_version = ai_run_version(&st);
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        let (round, root) = resolve_round(&conn, round_id)?;
        reconcile_round(&conn, &round, &root)?;
        load_groups(&conn, &round, &root, &model_version)
    })
    .await
    .map_err(|e| e.to_string())?
}

fn load_groups(
    conn: &Connection,
    round: &RoundRow,
    root: &fileops::ActiveRoot,
    model_version: &str,
) -> Result<Vec<OrganizeGroupDto>, String> {
    let items = load_full_items(conn, round.id)?;
    let chars = existing_characters(conn, root.id, &root.path)?;
    let (rej_chars, _) = load_rejections(conn, round.id, root.id)?;
    let empty = HashSet::new();
    let mut stmt = conn
        .prepare(
            "SELECT id, label, target_char, status, origin FROM organize_groups
             WHERE round_id = ?1 ORDER BY id",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([round.id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        let (id, label, target_char, status, origin) = row.map_err(|e| e.to_string())?;
        let members: Vec<OrganizeItemDto> = items
            .iter()
            .filter(|it| it.group_id == Some(id) && it.state == ST_PENDING)
            .map(|it| {
                let r = rej_chars.get(&it.content_hash).unwrap_or(&empty);
                item_to_dto(it, &root.path, &chars, r, model_version)
            })
            .collect();
        if members.is_empty() && status != "archived" {
            continue;
        }
        out.push(OrganizeGroupDto {
            id,
            label,
            target_char,
            status,
            origin,
            items: members,
        });
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn insert_decision(
    conn: &Connection,
    round_id: i64,
    asset_id: i64,
    content_hash: &str,
    rel_path: &str,
    action: &str,
    suggestion_char: Option<&str>,
    chosen_char: Option<&str>,
    suggestion_key: Option<&str>,
    op_id: Option<&str>,
) -> Result<(), String> {
    conn.execute(
        "INSERT INTO organize_decisions
            (round_id, asset_id, content_hash, rel_path, action, suggestion_char,
             chosen_char, suggestion_key, op_id, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, strftime('%s','now'))",
        rusqlite::params![
            round_id,
            asset_id,
            content_hash,
            rel_path,
            action,
            suggestion_char,
            chosen_char,
            suggestion_key,
            op_id
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub async fn organize_defer(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    round_id: Option<i64>,
    item_ids: Vec<i64>,
) -> Result<OrganizeBatchResult, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        let (round, root) = resolve_active_round(&conn, round_id)?;
        reconcile_round(&conn, &round, &root)?;
        let mut results = Vec::new();
        for item_id in item_ids {
            let Some(it) = load_full_items(&conn, round.id)?
                .into_iter()
                .find(|i| i.id == item_id)
            else {
                results.push(ConfirmItemResult {
                    item_id,
                    asset_id: None,
                    filename: String::new(),
                    outcome: "failed".into(),
                    reason: Some("项目不在本轮清单".into()),
                    feedback: "none".into(),
                    op_id: None,
                });
                continue;
            };
            if it.state != ST_UNPROCESSED || it.locked {
                results.push(ConfirmItemResult {
                    item_id,
                    asset_id: Some(it.asset_id),
                    filename: it.orig_filename.clone(),
                    outcome: "skipped".into(),
                    reason: Some(if it.locked {
                        "锁定成员不可直接暂缓".into()
                    } else {
                        format!("当前状态（{}）不可暂缓", it.state)
                    }),
                    feedback: "none".into(),
                    op_id: None,
                });
                continue;
            }
            conn.execute(
                "UPDATE organize_items SET state = 'deferred', prev_state = ?1, prev_group_id = group_id,
                        group_id = NULL, locked = 0, reason = NULL, actual_rel_path = NULL,
                        updated_at = strftime('%s','now')
                 WHERE id = ?2",
                rusqlite::params![ST_UNPROCESSED, item_id],
            )
            .map_err(|e| e.to_string())?;
            insert_decision(
                &conn,
                round.id,
                it.asset_id,
                &it.content_hash,
                &it.orig_rel_path,
                "deferred",
                None,
                None,
                None,
                None,
            )?;
            results.push(ConfirmItemResult {
                item_id,
                asset_id: Some(it.asset_id),
                filename: it.orig_filename.clone(),
                outcome: "deferred".into(),
                reason: None,
                feedback: "none".into(),
                op_id: None,
            });
        }
        let docs_error = save_docs_best_effort(&conn, &root, round.id).err();
        Ok(OrganizeBatchResult {
            results,
            docs_error,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn organize_undefer(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    round_id: Option<i64>,
    item_ids: Vec<i64>,
) -> Result<OrganizeBatchResult, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        let (round, root) = resolve_active_round(&conn, round_id)?;
        reconcile_round(&conn, &round, &root)?;
        let mut results = Vec::new();
        let all = load_full_items(&conn, round.id)?;
        for item_id in item_ids {
            let Some(it) = all.iter().find(|i| i.id == item_id) else {
                results.push(ConfirmItemResult {
                    item_id,
                    asset_id: None,
                    filename: String::new(),
                    outcome: "failed".into(),
                    reason: Some("项目不在本轮清单".into()),
                    feedback: "none".into(),
                    op_id: None,
                });
                continue;
            };
            if it.state != ST_DEFERRED {
                results.push(ConfirmItemResult {
                    item_id,
                    asset_id: Some(it.asset_id),
                    filename: it.orig_filename.clone(),
                    outcome: "skipped".into(),
                    reason: Some("该项目不在暂缓列表".into()),
                    feedback: "none".into(),
                    op_id: None,
                });
                continue;
            }
            conn.execute(
                "UPDATE organize_items SET state = 'unprocessed', prev_state = NULL, prev_group_id = NULL,
                        reason = NULL, actual_rel_path = NULL, updated_at = strftime('%s','now')
                 WHERE id = ?1",
                [item_id],
            )
            .map_err(|e| e.to_string())?;
            insert_decision(
                &conn,
                round.id,
                it.asset_id,
                &it.content_hash,
                &it.orig_rel_path,
                "undeferred",
                None,
                None,
                None,
                None,
            )?;
            results.push(ConfirmItemResult {
                item_id,
                asset_id: Some(it.asset_id),
                filename: it.orig_filename.clone(),
                outcome: "restored".into(),
                reason: None,
                feedback: "none".into(),
                op_id: None,
            });
        }
        let docs_error = save_docs_best_effort(&conn, &root, round.id).err();
        Ok(OrganizeBatchResult {
            results,
            docs_error,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn organize_reject(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    round_id: Option<i64>,
    entries: Vec<Value>,
) -> Result<OrganizeBatchResult, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        let (round, root) = resolve_active_round(&conn, round_id)?;
        reconcile_round(&conn, &round, &root)?;
        let all = load_full_items(&conn, round.id)?;
        let mut results = Vec::new();
        for entry in entries {
            let item_id = entry.get("itemId").and_then(Value::as_i64).unwrap_or(0);
            let suggestion_key_raw = entry
                .get("suggestionKey")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let suggestion_char = entry
                .get("suggestionChar")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    suggestion_key_raw
                        .as_deref()
                        .and_then(|k| k.strip_prefix("char:"))
                        .map(|s| s.to_string())
                        .filter(|s| !s.is_empty())
                });
            let suggestion_key = suggestion_key_raw
                .or_else(|| suggestion_char.as_ref().map(|c| format!("char:{c}")));
            let score = entry.get("score").and_then(Value::as_f64);
            let Some(it) = all.iter().find(|i| i.id == item_id) else {
                results.push(ConfirmItemResult {
                    item_id,
                    asset_id: None,
                    filename: String::new(),
                    outcome: "failed".into(),
                    reason: Some("项目不在本轮清单".into()),
                    feedback: "none".into(),
                    op_id: None,
                });
                continue;
            };
            if suggestion_char.is_none() && suggestion_key.is_none() {
                results.push(ConfirmItemResult {
                    item_id,
                    asset_id: Some(it.asset_id),
                    filename: it.orig_filename.clone(),
                    outcome: "failed".into(),
                    reason: Some("缺少要拒绝的人物或建议标识".into()),
                    feedback: "none".into(),
                    op_id: None,
                });
                continue;
            }
            // Optional frozen snapshot fields: reject must target the same
            // image identity/content/state the user saw.
            let expected_asset = entry
                .get("assetId")
                .or_else(|| entry.get("asset_id"))
                .and_then(Value::as_i64);
            if let Some(a) = expected_asset {
                if a != it.asset_id {
                    results.push(ConfirmItemResult {
                        item_id,
                        asset_id: Some(it.asset_id),
                        filename: it.orig_filename.clone(),
                        outcome: "failed".into(),
                        reason: Some("图片身份与拒绝快照不一致（asset_id 已变化）".into()),
                        feedback: "none".into(),
                        op_id: None,
                    });
                    continue;
                }
            }
            let expected_hash = entry
                .get("contentHash")
                .or_else(|| entry.get("content_hash"))
                .and_then(Value::as_str);
            if let Some(h) = expected_hash {
                if !h.eq_ignore_ascii_case(&it.content_hash) {
                    results.push(ConfirmItemResult {
                        item_id,
                        asset_id: Some(it.asset_id),
                        filename: it.orig_filename.clone(),
                        outcome: "failed".into(),
                        reason: Some("图片内容标识与拒绝快照不一致（内容已变化）".into()),
                        feedback: "none".into(),
                        op_id: None,
                    });
                    continue;
                }
            }
            if let Some(st) = entry.get("state").and_then(Value::as_str) {
                if st != it.state {
                    results.push(ConfirmItemResult {
                        item_id,
                        asset_id: Some(it.asset_id),
                        filename: it.orig_filename.clone(),
                        outcome: "failed".into(),
                        reason: Some(format!(
                            "图片状态已变化（快照 {}，当前 {}），请刷新后重试",
                            st, it.state
                        )),
                        feedback: "none".into(),
                        op_id: None,
                    });
                    continue;
                }
            }
            // Reject write must succeed before we announce it saved; a failed
            // write keeps the item visible/retryable.
            let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
            let fb = tx.execute(
                "INSERT INTO ai_feedback
                    (asset_id, suggested_char, accepted_char, action, score, created_at,
                     root_id, content_hash, suggestion_key)
                 VALUES (?1, ?2, NULL, 'rejected', ?3, strftime('%s','now'), ?4, ?5, ?6)",
                rusqlite::params![
                    it.asset_id,
                    suggestion_char,
                    score,
                    root.id,
                    it.content_hash,
                    suggestion_key
                ],
            );
            let fb_ok = fb.is_ok();
            let dec = if fb_ok {
                tx.execute(
                    "INSERT INTO organize_decisions
                        (round_id, asset_id, content_hash, rel_path, action, suggestion_char,
                         chosen_char, suggestion_key, op_id, created_at)
                     VALUES (?1, ?2, ?3, ?4, 'rejected', ?5, NULL, ?6, NULL, strftime('%s','now'))",
                    rusqlite::params![
                        round.id,
                        it.asset_id,
                        it.content_hash,
                        it.orig_rel_path,
                        suggestion_char,
                        suggestion_key
                    ],
                )
            } else {
                Ok(1)
            };
            if fb_ok && dec.is_ok() {
                tx.commit().map_err(|e| e.to_string())?;
                results.push(ConfirmItemResult {
                    item_id,
                    asset_id: Some(it.asset_id),
                    filename: it.orig_filename.clone(),
                    outcome: "rejected".into(),
                    reason: None,
                    feedback: "ok".into(),
                    op_id: None,
                });
            } else {
                let err = match fb.err() {
                    Some(e) => e.to_string(),
                    None => dec.err().map(|e| e.to_string()).unwrap_or_default(),
                };
                // tx drops → rollback; item remains in the queue.
                results.push(ConfirmItemResult {
                    item_id,
                    asset_id: Some(it.asset_id),
                    filename: it.orig_filename.clone(),
                    outcome: "failed".into(),
                    reason: Some(format!("拒绝记录写入失败（可重试）：{err}")),
                    feedback: "failed".into(),
                    op_id: None,
                });
            }
        }
        let docs_error = save_docs_best_effort(&conn, &root, round.id).err();
        Ok(OrganizeBatchResult {
            results,
            docs_error,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn organize_exclude(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    round_id: Option<i64>,
    item_ids: Vec<i64>,
    suggestion_key: String,
    action: Option<String>,
) -> Result<OrganizeBatchResult, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        let (round, root) = resolve_active_round(&conn, round_id)?;
        reconcile_round(&conn, &round, &root)?;
        let all = load_full_items(&conn, round.id)?;
        let act = match action.as_deref() {
            Some("split") => "split",
            _ => "excluded",
        };
        let mut results = Vec::new();
        for item_id in item_ids {
            let Some(it) = all.iter().find(|i| i.id == item_id) else {
                results.push(ConfirmItemResult {
                    item_id,
                    asset_id: None,
                    filename: String::new(),
                    outcome: "failed".into(),
                    reason: Some("项目不在本轮清单".into()),
                    feedback: "none".into(),
                    op_id: None,
                });
                continue;
            };
            if it.state != ST_UNPROCESSED {
                results.push(ConfirmItemResult {
                    item_id,
                    asset_id: Some(it.asset_id),
                    filename: it.orig_filename.clone(),
                    outcome: "skipped".into(),
                    reason: Some("只有未处理项目可剔除/拆组".into()),
                    feedback: "none".into(),
                    op_id: None,
                });
                continue;
            }
            insert_decision(
                &conn,
                round.id,
                it.asset_id,
                &it.content_hash,
                &it.orig_rel_path,
                act,
                None,
                None,
                Some(&suggestion_key),
                None,
            )?;
            results.push(ConfirmItemResult {
                item_id,
                asset_id: Some(it.asset_id),
                filename: it.orig_filename.clone(),
                outcome: "excluded".into(),
                reason: Some("已回待审（仅排除该建议）".into()),
                feedback: "none".into(),
                op_id: None,
            });
        }
        let docs_error = save_docs_best_effort(&conn, &root, round.id).err();
        Ok(OrganizeBatchResult {
            results,
            docs_error,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn organize_group_create(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    round_id: Option<i64>,
    item_ids: Vec<i64>,
    label: Option<String>,
) -> Result<OrganizeGroupDto, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let model_version = ai_run_version(&st);
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        let (round, root) = resolve_active_round(&conn, round_id)?;
        reconcile_round(&conn, &round, &root)?;
        if item_ids.is_empty() {
            return Err("请选择要加入待命名组的图片".into());
        }
        let all = load_full_items(&conn, round.id)?;
        // Deduplicate while preserving order.
        let mut unique_ids: Vec<i64> = Vec::new();
        let mut seen_ids: HashSet<i64> = HashSet::new();
        for id in &item_ids {
            if seen_ids.insert(*id) {
                unique_ids.push(*id);
            }
        }
        let open_groups: HashSet<i64> = conn
            .prepare("SELECT id FROM organize_groups WHERE round_id = ?1 AND status = 'open'")
            .map_err(|e| e.to_string())?
            .query_map([round.id], |r| r.get::<_, i64>(0))
            .map_err(|e| e.to_string())?
            .filter_map(|r| r.ok())
            .collect();
        let mut source_groups: HashSet<i64> = HashSet::new();
        for id in &unique_ids {
            let Some(it) = all.iter().find(|i| i.id == *id) else {
                return Err("项目不在本轮清单".into());
            };
            let fresh = it.state == ST_UNPROCESSED && !it.locked;
            let mergeable = it.state == ST_PENDING
                && it
                    .group_id
                    .map(|g| open_groups.contains(&g))
                    .unwrap_or(false);
            if fresh {
                continue;
            }
            if mergeable {
                if let Some(g) = it.group_id {
                    source_groups.insert(g);
                }
                continue;
            }
            return Err(format!(
                "{} 当前不可加入待命名组（状态 {}）",
                it.orig_filename, it.state
            ));
        }
        let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO organize_groups (round_id, label, target_char, status, origin, created_at, updated_at)
             VALUES (?1, ?2, NULL, 'open', 'pending', strftime('%s','now'), strftime('%s','now'))",
            rusqlite::params![round.id, label.unwrap_or_default()],
        )
        .map_err(|e| e.to_string())?;
        let gid = tx.last_insert_rowid();
        for id in &unique_ids {
            let it = all.iter().find(|i| i.id == *id).unwrap();
            tx.execute(
                "UPDATE organize_items SET state = 'pending_name', prev_state = 'unprocessed',
                        group_id = ?1, locked = 1, reason = NULL, actual_rel_path = NULL,
                        updated_at = strftime('%s','now') WHERE id = ?2",
                rusqlite::params![gid, id],
            )
            .map_err(|e| e.to_string())?;
            tx.execute(
                "INSERT INTO organize_decisions
                    (round_id, asset_id, content_hash, rel_path, action, suggestion_char,
                     chosen_char, suggestion_key, op_id, created_at)
                 VALUES (?1, ?2, ?3, ?4, 'pending_name', NULL, NULL, NULL, NULL, strftime('%s','now'))",
                rusqlite::params![round.id, it.asset_id, it.content_hash, it.orig_rel_path],
            )
            .map_err(|e| e.to_string())?;
        }
        // Merging selected members out of existing open groups: drop source
        // groups that no longer hold any pending member.
        for src in source_groups {
            let remaining: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM organize_items
                     WHERE round_id = ?1 AND group_id = ?2 AND state = 'pending_name'",
                    rusqlite::params![round.id, src],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            if remaining == 0 {
                tx.execute(
                    "DELETE FROM organize_groups WHERE id = ?1 AND round_id = ?2",
                    rusqlite::params![src, round.id],
                )
                .map_err(|e| e.to_string())?;
            }
        }
        tx.commit().map_err(|e| e.to_string())?;
        let _ = save_docs_best_effort(&conn, &root, round.id);
        let round = load_round(&conn, round.id)?;
        let groups = load_groups(&conn, &round, &root, &model_version)?;
        groups
            .into_iter()
            .find(|g| g.id == gid)
            .ok_or_else(|| "创建待命名组失败".to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn organize_group_add(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    group_id: i64,
    item_ids: Vec<i64>,
) -> Result<OrganizeGroupDto, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let model_version = ai_run_version(&st);
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        let (round, root) = resolve_active_round(&conn, None)?;
        let (group_round, _label, _target, status): (i64, String, Option<String>, String) = conn
            .query_row(
                "SELECT round_id, label, target_char, status FROM organize_groups WHERE id = ?1",
                [group_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "待命名组不存在".to_string())?;
        if group_round != round.id {
            return Err("该待命名组不属于当前整理轮次".into());
        }
        if status != "open" {
            return Err("该待命名组已归档，不能加入成员".into());
        }
        reconcile_round(&conn, &round, &root)?;
        let all = load_full_items(&conn, round.id)?;
        for id in &item_ids {
            let Some(it) = all.iter().find(|i| i.id == *id) else {
                return Err("项目不在本轮清单".into());
            };
            if it.state != ST_UNPROCESSED || it.locked {
                return Err(format!(
                    "{} 当前不可加入待命名组（状态 {}）",
                    it.orig_filename, it.state
                ));
            }
        }
        let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        for id in &item_ids {
            let it = all.iter().find(|i| i.id == *id).unwrap();
            tx.execute(
                "UPDATE organize_items SET state = 'pending_name', prev_state = 'unprocessed',
                        group_id = ?1, locked = 1, reason = NULL, actual_rel_path = NULL,
                        updated_at = strftime('%s','now') WHERE id = ?2",
                rusqlite::params![group_id, id],
            )
            .map_err(|e| e.to_string())?;
            tx.execute(
                "INSERT INTO organize_decisions
                    (round_id, asset_id, content_hash, rel_path, action, suggestion_char,
                     chosen_char, suggestion_key, op_id, created_at)
                 VALUES (?1, ?2, ?3, ?4, 'group_add', NULL, NULL, NULL, NULL, strftime('%s','now'))",
                rusqlite::params![round.id, it.asset_id, it.content_hash, it.orig_rel_path],
            )
            .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        let _ = save_docs_best_effort(&conn, &root, round.id);
        let round = load_round(&conn, round.id)?;
        let groups = load_groups(&conn, &round, &root, &model_version)?;
        groups
            .into_iter()
            .find(|g| g.id == group_id)
            .ok_or_else(|| "待命名组不存在".to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn organize_group_unlock(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    group_id: i64,
    item_id: i64,
) -> Result<(), String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        let (round, root) = resolve_active_round(&conn, None)?;
        let all = load_full_items(&conn, round.id)?;
        let Some(it) = all
            .iter()
            .find(|i| i.id == item_id && i.group_id == Some(group_id))
        else {
            return Err("该成员不在待命名组中".into());
        };
        if it.state != ST_PENDING {
            return Err("只有待命名组成员可以移出".into());
        }
        conn.execute(
            "UPDATE organize_items SET state = 'unprocessed', prev_state = NULL, prev_group_id = NULL,
                    group_id = NULL, locked = 0, reason = NULL, actual_rel_path = NULL,
                    updated_at = strftime('%s','now') WHERE id = ?1",
            [item_id],
        )
        .map_err(|e| e.to_string())?;
        insert_decision(
            &conn,
            round.id,
            it.asset_id,
            &it.content_hash,
            &it.orig_rel_path,
            "group_remove",
            None,
            None,
            None,
            None,
        )?;
        let _ = save_docs_best_effort(&conn, &root, round.id);
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn organize_group_update(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    group_id: i64,
    label: Option<String>,
    target_char: Option<String>,
) -> Result<(), String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        let (round, root) = resolve_active_round(&conn, None)?;
        let g_round: i64 = conn
            .query_row(
                "SELECT round_id FROM organize_groups WHERE id = ?1",
                [group_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "待命名组不存在".to_string())?;
        if g_round != round.id {
            return Err("该待命名组不属于当前整理轮次".into());
        }
        let target = match &target_char {
            Some(t) if !t.trim().is_empty() => {
                Some(paths::validate_person_name(t).map_err(|e| e.to_string())?)
            }
            _ => None,
        };
        if let Some(l) = &label {
            conn.execute(
                "UPDATE organize_groups SET label = ?1, updated_at = strftime('%s','now') WHERE id = ?2",
                rusqlite::params![l.trim(), group_id],
            )
            .map_err(|e| e.to_string())?;
        }
        if target_char.is_some() {
            conn.execute(
                "UPDATE organize_groups SET target_char = ?1, updated_at = strftime('%s','now') WHERE id = ?2",
                rusqlite::params![target, group_id],
            )
            .map_err(|e| e.to_string())?;
        }
        let _ = save_docs_best_effort(&conn, &root, round.id);
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn organize_group_suggestions(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    group_id: i64,
) -> Result<Vec<OrganizeItemDto>, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let model_version = ai_run_version(&st);
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        let (round, root) = resolve_active_round(&conn, None)?;
        let g_round: i64 = conn
            .query_row(
                "SELECT round_id FROM organize_groups WHERE id = ?1",
                [group_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "待命名组不存在".to_string())?;
        if g_round != round.id {
            return Err("该待命名组不属于当前整理轮次".into());
        }
        reconcile_round(&conn, &round, &root)?;
        let all = load_full_items(&conn, round.id)?;
        let members: Vec<&FullItem> = all
            .iter()
            .filter(|it| it.group_id == Some(group_id) && it.state == ST_PENDING)
            .collect();
        if members.is_empty() {
            return Ok(Vec::new());
        }
        let chars = existing_characters(&conn, root.id, &root.path)?;
        let (rej_chars, _) = load_rejections(&conn, round.id, root.id)?;
        let empty = HashSet::new();
        let member_hashes: HashSet<String> =
            members.iter().map(|m| m.content_hash.clone()).collect();
        // 1) same conservative grouping snapshot as any locked member (only
        // the validated current root/round/model snapshot; manual default
        // cluster runs never leak in).
        let mut cluster_mates: HashSet<i64> = HashSet::new();
        if let Some(snap) =
            valid_organize_cluster_snapshot(&conn, &round, &root, &all, &model_version)
        {
            for g in snap
                .get("groups")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
            {
                let ids: Vec<i64> = g
                    .get("items")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_i64).collect())
                    .unwrap_or_default();
                let has_member = all.iter().any(|it| {
                    ids.contains(&it.asset_id) && member_hashes.contains(&it.content_hash)
                });
                if has_member {
                    for id in ids {
                        cluster_mates.insert(id);
                    }
                }
            }
        }
        // 2) majority top candidate among members
        let mut char_votes: HashMap<String, usize> = HashMap::new();
        for m in &members {
            let r = rej_chars.get(&m.content_hash).unwrap_or(&empty);
            let dto = item_to_dto(m, &root.path, &chars, r, &model_version);
            if let Some(ch) = dto
                .candidates
                .first()
                .and_then(|c| c.get("char"))
                .and_then(Value::as_str)
            {
                *char_votes.entry(ch.to_string()).or_default() += 1;
            }
        }
        let majority = char_votes
            .into_iter()
            .max_by_key(|(_, n)| *n)
            .filter(|(_, n)| *n * 2 >= members.len())
            .map(|(c, _)| c);
        let mut out = Vec::new();
        for it in &all {
            if it.state != ST_UNPROCESSED || it.locked || !it.valid(root.id) {
                continue;
            }
            let r = rej_chars.get(&it.content_hash).unwrap_or(&empty);
            let dto = item_to_dto(it, &root.path, &chars, r, &model_version);
            let by_cluster = cluster_mates.contains(&it.asset_id);
            let by_char = majority.as_ref().map(|maj| {
                dto.candidates
                    .first()
                    .and_then(|c| c.get("char"))
                    .and_then(Value::as_str)
                    == Some(maj.as_str())
            }) == Some(true);
            // Never auto-add: these are suggestions only; user must approve.
            if by_cluster || by_char {
                out.push(dto);
            }
        }
        out.truncate(100);
        Ok(out)
    })
    .await
    .map_err(|e| e.to_string())?
}

/* ------------------------------- confirm -------------------------------- */

#[allow(clippy::too_many_arguments)]
fn feedback_insert(
    conn: &Connection,
    root_id: i64,
    asset_id: i64,
    content_hash: &str,
    suggested: Option<&str>,
    chosen: &str,
    action: &str,
    score: Option<f64>,
) -> Result<(), String> {
    let suggestion_key = suggested.map(|s| format!("char:{s}"));
    let accepted: Option<&str> = if action == "rejected" || chosen.is_empty() {
        None
    } else {
        Some(chosen)
    };
    conn.execute(
        "INSERT INTO ai_feedback
            (asset_id, suggested_char, accepted_char, action, score, created_at,
             root_id, content_hash, suggestion_key)
         VALUES (?1, ?2, ?3, ?4, ?5, strftime('%s','now'), ?6, ?7, ?8)",
        rusqlite::params![
            asset_id,
            suggested,
            accepted,
            action,
            score,
            root_id,
            content_hash,
            suggestion_key
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

#[derive(Debug, Clone)]
struct ConfirmEntry {
    item_id: i64,
    char: String,
    suggested: Option<String>,
    score: Option<f64>,
    /// Optional frozen snapshot fields from the UI; when present they must
    /// match the round item / asset identity before anything moves.
    asset_id: Option<i64>,
    content_hash: Option<String>,
    state: Option<String>,
}

#[allow(clippy::too_many_arguments)]
fn mark_archived(
    conn: &Connection,
    root_id: i64,
    round_id: i64,
    it: &FullItem,
    char: &str,
    op_id: Option<&str>,
    suggested: Option<&str>,
    score: Option<f64>,
) -> ConfirmItemResult {
    let action = if suggested.map(|s| s != char).unwrap_or(false) {
        "corrected"
    } else {
        "accepted"
    };
    let _ = insert_decision(
        conn,
        round_id,
        it.asset_id,
        &it.content_hash,
        &it.orig_rel_path,
        action,
        suggested,
        Some(char),
        suggested.map(|s| format!("char:{s}")).as_deref(),
        op_id,
    );
    let (fb_state, fb_err) = match feedback_insert(
        conn,
        root_id,
        it.asset_id,
        &it.content_hash,
        suggested,
        char,
        action,
        score,
    ) {
        Ok(()) => ("done".to_string(), None),
        Err(e) => ("pending".to_string(), Some(e)),
    };
    let prior_state = if it.state == ST_CONFLICT {
        it.prev_state
            .clone()
            .filter(|s| matches!(s.as_str(), ST_UNPROCESSED | ST_DEFERRED | ST_PENDING))
            .unwrap_or_else(|| ST_UNPROCESSED.to_string())
    } else {
        it.state.clone()
    };
    let prev_group = if it.state == ST_CONFLICT {
        it.prev_group_id.or(it.group_id)
    } else {
        it.group_id
    };
    let _ = conn.execute(
        "UPDATE organize_items SET state = 'archived', prev_state = ?1, prev_group_id = ?2,
                group_id = NULL, locked = 0, archived_folder = ?3, archive_op_id = ?4,
                reason = NULL, actual_rel_path = NULL, feedback_state = ?5,
                feedback_error = ?6, updated_at = strftime('%s','now')
         WHERE id = ?7",
        rusqlite::params![
            prior_state,
            prev_group,
            char,
            op_id,
            fb_state,
            fb_err,
            it.id
        ],
    );
    ConfirmItemResult {
        item_id: it.id,
        asset_id: Some(it.asset_id),
        filename: it.orig_filename.clone(),
        outcome: "archived".into(),
        reason: if it.state == ST_CONFLICT {
            it.reason.clone()
        } else {
            None
        },
        feedback: if fb_state == "done" {
            "ok".into()
        } else {
            "failed".into()
        },
        op_id: op_id.map(str::to_string),
    }
}

fn mark_conflict(
    conn: &Connection,
    root: &fileops::ActiveRoot,
    round_id: i64,
    it: &FullItem,
    reason: &str,
) -> ConfirmItemResult {
    let prior_state = if it.state == ST_CONFLICT {
        it.prev_state.clone()
    } else {
        Some(it.state.clone())
    };
    let prior_group = if it.state == ST_CONFLICT {
        it.prev_group_id.or(it.group_id)
    } else {
        it.group_id
    };
    let actual = it
        .actual_rel_with_lookup(conn, root)
        .or_else(|| it.current_rel(&root.path));
    let _ = conn.execute(
        "UPDATE organize_items SET state = 'conflict', prev_state = ?1, prev_group_id = ?2,
                reason = ?3, actual_rel_path = ?4, updated_at = strftime('%s','now')
         WHERE id = ?5 AND round_id = ?6",
        rusqlite::params![prior_state, prior_group, reason, actual, it.id, round_id],
    );
    ConfirmItemResult {
        item_id: it.id,
        asset_id: Some(it.asset_id),
        filename: it.orig_filename.clone(),
        outcome: "conflict".into(),
        reason: Some(reason.to_string()),
        feedback: "none".into(),
        op_id: None,
    }
}

fn confirm_internal(
    conn: &Connection,
    round: &RoundRow,
    root: &fileops::ActiveRoot,
    entries: Vec<ConfirmEntry>,
) -> Result<OrganizeConfirmResult, String> {
    reconcile_round(conn, round, root)?;
    let all = load_full_items(conn, round.id)?;
    let by_id: HashMap<i64, &FullItem> = all.iter().map(|it| (it.id, it)).collect();
    let mut results: Vec<ConfirmItemResult> = Vec::new();
    let mut movable: Vec<(ConfirmEntry, String)> = Vec::new(); // entry + validated char
    let mut seen_items: HashSet<i64> = HashSet::new();

    for entry in entries {
        if !seen_items.insert(entry.item_id) {
            continue;
        }
        let Some(it) = by_id.get(&entry.item_id).copied() else {
            results.push(ConfirmItemResult {
                item_id: entry.item_id,
                asset_id: None,
                filename: String::new(),
                outcome: "failed".into(),
                reason: Some("项目不在本轮清单".into()),
                feedback: "none".into(),
                op_id: None,
            });
            continue;
        };
        // Snapshot identity checks (same library + same round + unchanged
        // identity/hash/state). Optional so legacy callers keep working.
        if let Some(expected_asset) = entry.asset_id {
            if expected_asset != it.asset_id {
                results.push(ConfirmItemResult {
                    item_id: it.id,
                    asset_id: Some(it.asset_id),
                    filename: it.orig_filename.clone(),
                    outcome: "failed".into(),
                    reason: Some("图片身份与确认快照不一致（asset_id 已变化）".into()),
                    feedback: "none".into(),
                    op_id: None,
                });
                continue;
            }
        }
        if let Some(expected_hash) = entry.content_hash.as_deref() {
            if !expected_hash.eq_ignore_ascii_case(&it.content_hash) {
                results.push(ConfirmItemResult {
                    item_id: it.id,
                    asset_id: Some(it.asset_id),
                    filename: it.orig_filename.clone(),
                    outcome: "failed".into(),
                    reason: Some("图片内容标识与确认快照不一致（内容已变化）".into()),
                    feedback: "none".into(),
                    op_id: None,
                });
                continue;
            }
        }
        if let Some(expected_state) = entry.state.as_deref() {
            if expected_state != it.state {
                results.push(ConfirmItemResult {
                    item_id: it.id,
                    asset_id: Some(it.asset_id),
                    filename: it.orig_filename.clone(),
                    outcome: "failed".into(),
                    reason: Some(format!(
                        "图片状态已变化（快照 {}，当前 {}），请刷新后重试",
                        expected_state, it.state
                    )),
                    feedback: "none".into(),
                    op_id: None,
                });
                continue;
            }
        }
        let char = match paths::validate_person_name(&entry.char) {
            Ok(c) => c,
            Err(e) => {
                results.push(ConfirmItemResult {
                    item_id: it.id,
                    asset_id: Some(it.asset_id),
                    filename: it.orig_filename.clone(),
                    outcome: "failed".into(),
                    reason: Some(format!("目标人物名称无效：{e}")),
                    feedback: "none".into(),
                    op_id: None,
                });
                continue;
            }
        };
        if it.state == ST_ARCHIVED {
            results.push(ConfirmItemResult {
                item_id: it.id,
                asset_id: Some(it.asset_id),
                filename: it.orig_filename.clone(),
                outcome: "skipped".into(),
                reason: Some("该图片已归档".into()),
                feedback: "none".into(),
                op_id: None,
            });
            continue;
        }
        if it.state == ST_PENDING && !it.locked {
            // unlocked pending shouldn't happen, treat as unprocessed
        }
        // Identity verification before any move.
        let live_ok = it.valid(root.id) && {
            match (&it.a_path, it.a_size, it.a_mtime) {
                (Some(path), Some(_), Some(_)) => {
                    fileops::verify_file_content(Path::new(path), &it.content_hash).is_ok()
                }
                _ => false,
            }
        };
        if !live_ok {
            let reason = if it.valid(root.id) {
                "文件内容与记录不一致，拒绝移动".to_string()
            } else {
                it.invalid_reason(root.id)
            };
            // Keep the asset's actual current folder when it was manually
            // moved into a confirmed person folder (reconcile would archive).
            results.push(mark_conflict(conn, root, round.id, it, &reason));
            continue;
        }
        if it.a_folder.as_deref() == Some(char.as_str()) {
            let res = mark_archived(
                conn,
                root.id,
                round.id,
                it,
                &char,
                None,
                entry.suggested.as_deref(),
                entry.score,
            );
            results.push(res);
            continue;
        }
        movable.push((
            ConfirmEntry {
                item_id: entry.item_id,
                char,
                suggested: entry.suggested,
                score: entry.score,
                asset_id: entry.asset_id,
                content_hash: entry.content_hash,
                state: entry.state,
            },
            String::new(),
        ));
    }

    // Plan one combined assign operation (one user confirmation = one op even
    // if different entries chose different characters).
    let mut op_id: Option<String> = None;
    if !movable.is_empty() {
        let mut by_char: HashMap<String, Vec<i64>> = HashMap::new();
        for (entry, _) in &movable {
            let it = by_id.get(&entry.item_id).unwrap();
            by_char
                .entry(entry.char.clone())
                .or_default()
                .push(it.asset_id);
        }
        let mut moves = Vec::new();
        let mut split_failed: HashSet<i64> = HashSet::new();
        let mut split_errors: HashMap<i64, String> = HashMap::new();
        let mut char_order: Vec<String> = by_char.keys().cloned().collect();
        char_order.sort();
        for ch in char_order {
            let ids = by_char.remove(&ch).unwrap_or_default();
            match fileops::plan_assign(conn, &root.path, &ids, &ch) {
                Ok(ms) => moves.extend(ms),
                Err(e) => {
                    for id in ids {
                        split_failed.insert(id);
                        split_errors.insert(id, format!("规划移动失败：{e}"));
                    }
                }
            }
        }
        let mut moved_ids: HashSet<i64> = HashSet::new();
        let mut item_errors: HashMap<i64, String> = HashMap::new();
        if !moves.is_empty() {
            let n = moves.len();
            let op = NewOp {
                op_id: uuid::Uuid::new_v4().to_string(),
                kind: fileops::KIND_ASSIGN.to_string(),
                summary: format!("整理归档 {n} 张"),
                params: json!({
                    "source": "organize",
                    "round_id": round.id,
                    "root": root.path.to_string_lossy(),
                }),
                mode: FileMode::Move,
                root: root.path.clone(),
                moves,
            };
            let outcome = fileops::run_op(conn, op, None).map_err(|e| e.to_string())?;
            op_id = Some(outcome.op_id.clone());
            for id in &outcome.moved_ids {
                moved_ids.insert(*id);
            }
            for ie in &outcome.item_errors {
                item_errors.insert(ie.asset_id, ie.error.clone());
            }
        }
        for (entry, _) in &movable {
            let it = by_id.get(&entry.item_id).unwrap();
            let asset_id = it.asset_id;
            if moved_ids.contains(&asset_id) {
                results.push(mark_archived(
                    conn,
                    root.id,
                    round.id,
                    it,
                    &entry.char,
                    op_id.as_deref(),
                    entry.suggested.as_deref(),
                    entry.score,
                ));
            } else {
                let reason = split_errors
                    .get(&asset_id)
                    .cloned()
                    .or_else(|| item_errors.get(&asset_id).cloned())
                    .or_else(|| {
                        if split_failed.contains(&asset_id) {
                            Some("规划移动失败".to_string())
                        } else {
                            None
                        }
                    })
                    .unwrap_or_else(|| {
                        if op_id.is_none() {
                            "未能规划移动（目标冲突或索引无效）".into()
                        } else {
                            "归档移动未成功（目标占用或文件不可用）".into()
                        }
                    });
                results.push(mark_conflict(conn, root, round.id, it, &reason));
            }
        }
    }

    // Group status follows member states.
    let round_after = load_round(conn, round.id)?;
    reconcile_round(conn, &round_after, root)?;

    let archived = results.iter().filter(|r| r.outcome == "archived").count();
    let conflicts = results.iter().filter(|r| r.outcome == "conflict").count();
    let failed = results.iter().filter(|r| r.outcome == "failed").count();
    let skipped = results.iter().filter(|r| r.outcome == "skipped").count();
    let requested = results.len();
    let feedback_failed = results.iter().filter(|r| r.feedback == "failed").count();
    let docs_error = save_docs_best_effort(conn, root, round.id).err();
    let partial = requested > 0 && archived < requested;
    Ok(OrganizeConfirmResult {
        op_id,
        results,
        archived,
        conflicts,
        feedback_failed,
        docs_error,
        requested,
        failed,
        skipped,
        partial,
    })
}

#[tauri::command]
pub async fn organize_confirm(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    round_id: Option<i64>,
    entries: Vec<Value>,
) -> Result<OrganizeConfirmResult, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        let (round, root) = resolve_active_round(&conn, round_id)?;
        let entries: Vec<ConfirmEntry> = entries
            .iter()
            .filter_map(|e| {
                Some(ConfirmEntry {
                    item_id: e.get("itemId").and_then(Value::as_i64)?,
                    char: e.get("char").and_then(Value::as_str)?.to_string(),
                    suggested: e
                        .get("suggested")
                        .and_then(Value::as_str)
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty()),
                    score: e.get("score").and_then(Value::as_f64),
                    asset_id: e
                        .get("assetId")
                        .or_else(|| e.get("asset_id"))
                        .and_then(Value::as_i64),
                    content_hash: e
                        .get("contentHash")
                        .or_else(|| e.get("content_hash"))
                        .and_then(Value::as_str)
                        .map(|s| s.to_string()),
                    state: e
                        .get("state")
                        .and_then(Value::as_str)
                        .map(|s| s.to_string()),
                })
            })
            .collect();
        if entries.is_empty() {
            return Err("请选择要确认归档的图片".into());
        }
        confirm_internal(&conn, &round, &root, entries)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn organize_group_archive(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    group_id: i64,
    char: String,
) -> Result<OrganizeConfirmResult, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        let (round, root) = resolve_active_round(&conn, None)?;
        let (g_round, target, status): (i64, Option<String>, String) = conn
            .query_row(
                "SELECT round_id, target_char, status FROM organize_groups WHERE id = ?1",
                [group_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "待命名组不存在".to_string())?;
        if g_round != round.id {
            return Err("该待命名组不属于当前整理轮次".into());
        }
        if status != "open" {
            return Err("该待命名组已归档".into());
        }
        reconcile_round(&conn, &round, &root)?;
        let all = load_full_items(&conn, round.id)?;
        let members: Vec<&FullItem> = all
            .iter()
            .filter(|it| it.group_id == Some(group_id) && it.state == ST_PENDING)
            .collect();
        if members.is_empty() {
            return Err("待命名组没有可归档的成员".into());
        }
        let entries: Vec<ConfirmEntry> = members
            .iter()
            .map(|it| ConfirmEntry {
                item_id: it.id,
                char: char.clone(),
                suggested: target.clone(),
                score: None,
                asset_id: None,
                content_hash: None,
                state: None,
            })
            .collect();
        let res = confirm_internal(&conn, &round, &root, entries)?;
        Ok(res)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn organize_retry_conflict(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    round_id: Option<i64>,
    item_ids: Vec<i64>,
) -> Result<OrganizeBatchResult, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        let (round, root) = resolve_active_round(&conn, round_id)?;
        reconcile_round(&conn, &round, &root)?;
        let all = load_full_items(&conn, round.id)?;
        let targets: Vec<&FullItem> = all
            .iter()
            .filter(|it| {
                it.state == ST_CONFLICT && (item_ids.is_empty() || item_ids.contains(&it.id))
            })
            .collect();
        let mut results = Vec::new();
        for it in targets {
            let valid = it.valid(root.id)
                && it
                    .a_path
                    .as_deref()
                    .map(|p| fileops::verify_file_content(Path::new(p), &it.content_hash).is_ok())
                    .unwrap_or(false);
            if valid {
                // Re-resolved via reconcile above only if folder is valid; if
                // it stayed conflict it means folder/index needs attention.
                if it.state == ST_CONFLICT {
                    let reason = it.reason.clone().unwrap_or_else(|| "仍处于冲突状态".into());
                    results.push(ConfirmItemResult {
                        item_id: it.id,
                        asset_id: Some(it.asset_id),
                        filename: it.orig_filename.clone(),
                        outcome: "conflict".into(),
                        reason: Some(format!("重试后仍未解决：{reason}")),
                        feedback: "none".into(),
                        op_id: None,
                    });
                }
            } else {
                // Refresh the conflict reason/location.
                let res = mark_conflict(&conn, &root, round.id, it, &it.invalid_reason(root.id));
                results.push(res);
            }
        }
        // Re-run reconcile once more to pick up any newly resolved items.
        reconcile_round(&conn, &round, &root)?;
        let after = load_full_items(&conn, round.id)?;
        let mut final_results = Vec::new();
        for it in after
            .iter()
            .filter(|it| results.iter().any(|r| r.item_id == it.id))
        {
            if it.state != ST_CONFLICT {
                final_results.push(ConfirmItemResult {
                    item_id: it.id,
                    asset_id: Some(it.asset_id),
                    filename: it.orig_filename.clone(),
                    outcome: if it.state == ST_ARCHIVED {
                        "archived".into()
                    } else {
                        "restored".into()
                    },
                    reason: None,
                    feedback: "none".into(),
                    op_id: it.archive_op_id.clone(),
                });
            } else {
                final_results.push(ConfirmItemResult {
                    item_id: it.id,
                    asset_id: Some(it.asset_id),
                    filename: it.orig_filename.clone(),
                    outcome: "conflict".into(),
                    reason: it.reason.clone(),
                    feedback: "none".into(),
                    op_id: None,
                });
            }
        }
        let docs_error = save_docs_best_effort(&conn, &root, round.id).err();
        Ok(OrganizeBatchResult {
            results: final_results,
            docs_error,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn organize_retry_feedback(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
) -> Result<FeedbackRetryResult, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        let (round, root) = resolve_active_round(&conn, None)?;
        let items = load_full_items(&conn, round.id)?;
        let mut repaired = 0usize;
        let mut failed = 0usize;
        let mut errors = Vec::new();
        for it in items
            .iter()
            .filter(|i| i.state == ST_ARCHIVED && i.feedback_state == "pending")
        {
            // Decision row holds the exact suggestion/chosen values.
            let dec: Option<(String, Option<String>, Option<String>)> = conn
                .query_row(
                    "SELECT action, suggestion_char, chosen_char FROM organize_decisions
                     WHERE round_id = ?1 AND asset_id = ?2 AND content_hash = ?3
                       AND action IN ('accepted', 'corrected')
                     ORDER BY id DESC LIMIT 1",
                    rusqlite::params![round.id, it.asset_id, it.content_hash],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            let Some((action, suggested, chosen)) = dec else {
                failed += 1;
                errors.push(format!("{}：缺少反馈记录", it.orig_filename));
                continue;
            };
            let chosen = chosen.unwrap_or_else(|| it.archived_folder.clone().unwrap_or_default());
            match feedback_insert(
                &conn,
                root.id,
                it.asset_id,
                &it.content_hash,
                suggested.as_deref(),
                &chosen,
                &action,
                None,
            ) {
                Ok(()) => {
                    conn.execute(
                        "UPDATE organize_items SET feedback_state = 'done', feedback_error = NULL,
                                updated_at = strftime('%s','now') WHERE id = ?1",
                        [it.id],
                    )
                    .ok();
                    repaired += 1;
                }
                Err(e) => {
                    let _ = conn.execute(
                        "UPDATE organize_items SET feedback_error = ?1 WHERE id = ?2",
                        rusqlite::params![e, it.id],
                    );
                    failed += 1;
                    errors.push(format!("{}：{e}", it.orig_filename));
                }
            }
        }
        Ok(FeedbackRetryResult {
            repaired,
            failed,
            errors,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/* --------------------------------- AI ----------------------------------- */

fn remaining_ai_count(
    conn: &Connection,
    round_id: i64,
    root_id: i64,
    model_version: &str,
) -> Result<i64, String> {
    conn.query_row(
        "SELECT COUNT(*) FROM organize_items i
         JOIN assets a ON a.id = i.asset_id
         WHERE i.round_id = ?1 AND i.state = 'unprocessed'
           AND a.status = 'active' AND a.root_id = ?2 AND a.content_hash = i.content_hash
           AND (i.ai_json IS NULL OR i.ai_content_hash IS NULL
                OR i.ai_content_hash <> i.content_hash
                OR i.ai_model_version IS NULL OR i.ai_model_version <> ?3
                OR ((i.ai_json LIKE '%\"face\":false%' OR i.ai_json LIKE '%\"face\": false%')
                    AND i.ai_json NOT LIKE '%\"status\"%'))",
        rusqlite::params![round_id, root_id, model_version],
        |r| r.get(0),
    )
    .map_err(|e| e.to_string())
}

/// Remaining work covers both identify (`ai_pending`) and conservative
/// grouping (`cluster_pending`); the two sets are disjoint.
fn remaining_total_count(
    conn: &Connection,
    round_id: i64,
    root: &fileops::ActiveRoot,
    allow_unidentified: bool,
    model_version: &str,
) -> Result<i64, String> {
    let ai = if allow_unidentified {
        0
    } else {
        remaining_ai_count(conn, round_id, root.id, model_version)?
    };
    let round = load_round(conn, round_id)?;
    let items = load_full_items(conn, round_id)?;
    let snap = valid_organize_cluster_snapshot(conn, &round, root, &items, model_version);
    let backlog = cluster_backlog_items(
        &items,
        root.id,
        snap.as_ref(),
        allow_unidentified,
        model_version,
    )
    .len() as i64;
    Ok(ai + backlog)
}

struct ClusterStep {
    updated: bool,
    cancelled: bool,
    error: Option<String>,
}

/// Build the sidecar `incremental` payload from a validated previous snapshot:
/// previous group members + previous doubtful faces (with their current paths
/// and content-hash cache keys) so new batch items can join across batches.
fn build_incremental_payload(snapshot: &Value, items: &[FullItem]) -> Option<Value> {
    let mut ids: Vec<i64> = Vec::new();
    let mut seen: HashSet<i64> = HashSet::new();
    let mut groups: Vec<Value> = Vec::new();
    for g in snapshot
        .get("groups")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        let members: Vec<i64> = g
            .get("items")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_i64).collect())
            .unwrap_or_default();
        for id in &members {
            if seen.insert(*id) {
                ids.push(*id);
            }
        }
        groups.push(g);
    }
    let doubtful_ids: Vec<i64> = snapshot
        .get("doubtful")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(value_id).collect())
        .unwrap_or_default();
    for id in &doubtful_ids {
        if seen.insert(*id) {
            ids.push(*id);
        }
    }
    if ids.is_empty() {
        return None;
    }
    let by_asset: HashMap<i64, &FullItem> = items.iter().map(|it| (it.asset_id, it)).collect();
    let mut prev_items = Vec::new();
    for id in &ids {
        let Some(it) = by_asset.get(id) else {
            continue;
        };
        let Some(path) = it.a_path.as_deref() else {
            continue;
        };
        prev_items.push(json!({
            "id": it.asset_id,
            "path": path,
            "key": it.content_hash,
        }));
    }
    Some(json!({
        "items": prev_items,
        "groups": groups,
        "doubtful": doubtful_ids,
    }))
}

/// Run conservative grouping for `ids`, merge with the previous valid
/// cumulative snapshot and save a new `organize_cluster` run. Never overwrites
/// an earlier run: cancel, library switch, invalid snapshot or sidecar failure
/// simply leaves the previous valid row in place.
fn build_conservative_snapshot_step(
    st: &AppState,
    reporter: &JobReporter,
    round: &RoundRow,
    root: &fileops::ActiveRoot,
    ids: &[i64],
) -> Result<ClusterStep, String> {
    if ids.is_empty() {
        return Ok(ClusterStep {
            updated: false,
            cancelled: false,
            error: None,
        });
    }
    let model_version = ai_run_version(st);
    // Build the incremental hint from the validated previous snapshot so new
    // batch items can attach to existing groups across batches.
    let incremental = {
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        let items = load_full_items(&conn, round.id)?;
        let prev = valid_organize_cluster_snapshot(&conn, round, root, &items, &model_version);
        prev.as_ref().and_then(|snap| {
            let mut payload = build_incremental_payload(snap, &items)?;
            payload["new_ids"] = json!(ids);
            Some(payload)
        })
    };
    let total = ids.len() as u64;
    reporter.progress("group", 0, total, Some("相似面孔分组中…"));
    let cancel = || reporter.cancelled();
    let mut progress = |done: u64, total: u64| {
        reporter.progress("group", done, total, Some("相似面孔分组中…"));
    };
    let new_result = match ai::cluster_conservative_internal(
        st,
        ids,
        CLUSTER_MIN_SIZE,
        CLUSTER_MIN_SIMILARITY,
        CLUSTER_MAX_GROUP_SIZE,
        incremental,
        Some(&mut progress),
        Some(&cancel),
    ) {
        Ok(v) => v,
        Err(e) if e.contains("已取消") => {
            return Ok(ClusterStep {
                updated: false,
                cancelled: true,
                error: Some("已取消".into()),
            });
        }
        Err(e) => {
            return Ok(ClusterStep {
                updated: false,
                cancelled: false,
                error: Some(e),
            });
        }
    };
    let conn = st.db.lock().map_err(|e| e.to_string())?;
    if fileops::active_root_id(&conn) != Some(root.id) {
        return Err("图库已切换，本次分组结果已丢弃".into());
    }
    let round_now = load_round(&conn, round.id)?;
    if round_now.status != "active" {
        return Err("该整理轮次已结束，本次分组结果未保存".into());
    }
    let items = load_full_items(&conn, round.id)?;
    let previous_now = valid_organize_cluster_snapshot(&conn, round, root, &items, &model_version);
    let rebuilt = previous_now.is_none();
    let cumulative = new_result
        .get("incremental")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let merged = merge_cluster_snapshot(
        previous_now.as_ref(),
        &new_result,
        &items,
        root.id,
        cumulative,
    );
    save_organize_cluster_run(
        &conn,
        root.id,
        round.id,
        ids,
        rebuilt,
        &merged,
        &model_version,
    )?;
    Ok(ClusterStep {
        updated: true,
        cancelled: false,
        error: None,
    })
}

#[tauri::command]
pub async fn organize_run_ai(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    round_id: Option<i64>,
    batch_size: Option<u32>,
) -> Result<OrganizeAiResult, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let reporter = JobReporter::spawn(&st.jobs, "organize-ai");
        let job_id = reporter.id().to_string();
        let result: Result<OrganizeAiResult, String> = (|| {
            let ref_usable = ai::reference_usable(&st).unwrap_or(false);
            let model_version = ai_run_version(&st);
            let limit = batch_size.unwrap_or(100).clamp(1, 500) as usize;
            let has_unidentified = if !ref_usable {
                let conn = st.db.lock().map_err(|e| e.to_string())?;
                let (round, root) = resolve_active_round(&conn, round_id)?;
                remaining_ai_count(&conn, round.id, root.id, &model_version)? > 0
            } else {
                false
            };
            if !ref_usable && has_unidentified {
                // No usable reference library yet: skip known-person identification
                // and run conservative similar-face grouping directly on unnamed items.
                let (round, root, ids_to_cluster): (RoundRow, fileops::ActiveRoot, Vec<i64>) = {
                    let conn = st.db.lock().map_err(|e| e.to_string())?;
                    let (round, root) = resolve_active_round(&conn, round_id)?;
                    let items = load_full_items(&conn, round.id)?;
                    let snap = valid_organize_cluster_snapshot(&conn, &round, &root, &items, &model_version);
                    let mut backlog = cluster_backlog_items(&items, root.id, snap.as_ref(), true, &model_version);
                    backlog.truncate(limit);
                    (round, root, backlog)
                };
                let skip_reason = Some(
                    "未构建可用人物参照，本次已跳过已知人物识图、仅完成相似面孔分组；如需自动认人请前往「人物参照」构建"
                        .to_string(),
                );
                if ids_to_cluster.is_empty() {
                    reporter.finish_ok(Some("未构建人物参照，相似面孔分组已完成"));
                    return Ok(OrganizeAiResult {
                        processed: 0,
                        remaining: 0,
                        cancelled: false,
                        job_id,
                        cluster_updated: false,
                        cluster_error: None,
                        identify_skipped: true,
                        identify_skipped_reason: skip_reason,
                    });
                }
                let step = build_conservative_snapshot_step(
                    &st,
                    &reporter,
                    &round,
                    &root,
                    &ids_to_cluster,
                )?;
                let remaining = {
                    let conn = st.db.lock().map_err(|e| e.to_string())?;
                    remaining_total_count(&conn, round.id, &root, true, &model_version)?
                };
                if !step.cancelled {
                    if let Some(e) = &step.error {
                        return Err(format!("相似面孔分组失败：{e}"));
                    }
                }
                let processed = if step.updated { ids_to_cluster.len() } else { 0 };
                let msg = if step.cancelled {
                    "相似面孔分组已停止".to_string()
                } else {
                    format!("相似面孔分组批次：{} 张（剩余 {}）", processed, remaining)
                };
                if step.cancelled {
                    reporter.finish_cancelled();
                } else {
                    reporter.finish_ok(Some(&msg));
                }
                return Ok(OrganizeAiResult {
                    processed,
                    remaining,
                    cancelled: step.cancelled,
                    job_id,
                    cluster_updated: step.updated,
                    cluster_error: step.error,
                    identify_skipped: true,
                    identify_skipped_reason: skip_reason,
                });
            }

            let (round, root, batch): (RoundRow, fileops::ActiveRoot, Vec<(i64, i64, String)>) = {
                let conn = st.db.lock().map_err(|e| e.to_string())?;
                let (round, root) = resolve_active_round(&conn, round_id)?;
                let size = limit as i64;
                let mut stmt = conn
                    .prepare(
                        "SELECT i.id, i.asset_id, i.content_hash
                         FROM organize_items i
                         JOIN assets a ON a.id = i.asset_id
                         WHERE i.round_id = ?1 AND i.state = 'unprocessed'
                           AND a.status = 'active' AND a.root_id = ?2 AND a.folder = '未命名'
                           AND a.content_hash = i.content_hash
                           AND (i.ai_json IS NULL OR i.ai_content_hash IS NULL
                                OR i.ai_content_hash <> i.content_hash
                                OR i.ai_model_version IS NULL OR i.ai_model_version <> ?3
                                OR ((i.ai_json LIKE '%\"face\":false%' OR i.ai_json LIKE '%\"face\": false%')
                                    AND i.ai_json NOT LIKE '%\"status\"%'))
                         ORDER BY i.id LIMIT ?4",
                    )
                    .map_err(|e| e.to_string())?;
                let rows = stmt
                    .query_map(
                        rusqlite::params![round.id, root.id, model_version, size],
                        |r| {
                            Ok((
                                r.get::<_, i64>(0)?,
                                r.get::<_, i64>(1)?,
                                r.get::<_, String>(2)?,
                            ))
                        },
                    )
                    .map_err(|e| e.to_string())?
                    .filter_map(|r| r.ok())
                    .collect::<Vec<_>>();
                (round, root, rows)
            };

            // --- No identify work in this call. If the round is already
            // identified but lacks a valid conservative snapshot (e.g. an
            // existing round before this feature, or a previous grouping
            // failure), build it without re-running identify. ---
            if batch.is_empty() {
                let remaining_ai = {
                    let conn = st.db.lock().map_err(|e| e.to_string())?;
                    remaining_ai_count(&conn, round.id, root.id, &model_version)?
                };
                if remaining_ai > 0 {
                    return Err(
                        "仍有待识别图片但本批未能读取，请检查图片文件是否缺失或内容是否变化后重试"
                            .into(),
                    );
                }
                let ids_to_cluster = {
                    let conn = st.db.lock().map_err(|e| e.to_string())?;
                    let items = load_full_items(&conn, round.id)?;
                    let snap = valid_organize_cluster_snapshot(&conn, &round, &root, &items, &model_version);
                    cluster_backlog_items(&items, root.id, snap.as_ref(), false, &model_version)
                };
                let mut cluster_updated = false;
                let mut cluster_error = None;
                let mut cancelled = false;
                if !ids_to_cluster.is_empty() {
                    let step =
                        build_conservative_snapshot_step(&st, &reporter, &round, &root, &ids_to_cluster)?;
                    cluster_updated = step.updated;
                    cancelled = step.cancelled;
                    cluster_error = step.error;
                }
                let remaining = {
                    let conn = st.db.lock().map_err(|e| e.to_string())?;
                    remaining_total_count(&conn, round.id, &root, false, &model_version)?
                };
                if !cancelled {
                    if let Some(e) = &cluster_error {
                        return Err(format!("保守分组失败：{e}"));
                    }
                    if remaining > 0 {
                        return Err(
                            "保守分组后仍有待处理图片，但本批未产生进展；请检查图片文件后重试"
                                .into(),
                        );
                    }
                }
                reporter.finish_ok(Some(if cancelled {
                    "已取消"
                } else if cluster_updated {
                    "相似面孔分组已更新"
                } else {
                    "没有待处理的图片"
                }));
                return Ok(OrganizeAiResult {
                    processed: 0,
                    remaining,
                    cancelled,
                    job_id,
                    cluster_updated,
                    cluster_error,
                    identify_skipped: false,
                    identify_skipped_reason: None,
                });
            }

            let ids: Vec<i64> = batch.iter().map(|b| b.1).collect();
            let total = ids.len();
            let cancel = || reporter.cancelled();
            let mut progress = |done: u64, total: u64| {
                reporter.progress("identify", done, total, Some("AI 识图中…"));
            };
            reporter.progress("identify", 0, total as u64, Some("AI 识图中…"));
            let data = match identify_internal(&st, &ids, 5, Some(&mut progress), Some(&cancel)) {
                Ok(v) => v,
                Err(e) if e.contains("已取消") => {
                    reporter.finish_cancelled();
                    let remaining = {
                        let conn = st.db.lock().map_err(|e| e.to_string())?;
                        remaining_total_count(&conn, round.id, &root, false, &model_version).unwrap_or(0)
                    };
                    return Ok(OrganizeAiResult {
                        processed: 0,
                        remaining,
                        cancelled: true,
                        job_id,
                        cluster_updated: false,
                        cluster_error: None,
                        identify_skipped: false,
                        identify_skipped_reason: None,
                    });
                }
                Err(e) => return Err(e),
            };
            let results = data
                .get("results")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let by_id: HashMap<i64, Value> = results
                .into_iter()
                .filter_map(|r| {
                    let id = r.get("id").and_then(Value::as_i64)?;
                    Some((id, r))
                })
                .collect();
            let processed = {
                let conn = st.db.lock().map_err(|e| e.to_string())?;
                if fileops::active_root_id(&conn) != Some(root.id) {
                    return Err("图库已切换，本次 AI 结果已丢弃".into());
                }
                let mut processed = 0usize;
                for (item_id, asset_id, content_hash) in &batch {
                    let Some(one) = by_id.get(asset_id) else {
                        continue;
                    };
                    let n = conn
                        .execute(
                            "UPDATE organize_items
                             SET ai_json = ?1, ai_content_hash = ?2, ai_model_version = ?3,
                                 updated_at = strftime('%s','now')
                             WHERE id = ?4 AND content_hash = ?2 AND state = 'unprocessed'
                               AND EXISTS (SELECT 1 FROM assets a WHERE a.id = ?5
                                           AND a.status = 'active' AND a.root_id = ?6
                                           AND a.content_hash = ?2)",
                            rusqlite::params![
                                one.to_string(),
                                content_hash,
                                model_version,
                                item_id,
                                asset_id,
                                root.id
                            ],
                        )
                        .map_err(|e| e.to_string())?;
                    processed += n;
                }
                processed
            };
            if processed == 0 {
                let remaining = {
                    let conn = st.db.lock().map_err(|e| e.to_string())?;
                    remaining_total_count(&conn, round.id, &root, false, &model_version)?
                };
                if remaining > 0 {
                    return Err(
                        "本批识图未产生可用结果（图片可能已变化或缺失），请重试".into(),
                    );
                }
                reporter.finish_ok(Some("没有待处理的图片"));
                return Ok(OrganizeAiResult {
                    processed: 0,
                    remaining,
                    cancelled: false,
                    job_id,
                    cluster_updated: false,
                    cluster_error: None,
                    identify_skipped: false,
                    identify_skipped_reason: None,
                });
            }

            // --- Conservative grouping after the identify batch. Only the
            // uncovered fresh items are clustered; previous groups are kept
            // incrementally (no full-library recompute). ---
            let ids_to_cluster = {
                let conn = st.db.lock().map_err(|e| e.to_string())?;
                let items = load_full_items(&conn, round.id)?;
                let snap = valid_organize_cluster_snapshot(&conn, &round, &root, &items, &model_version);
                cluster_backlog_items(&items, root.id, snap.as_ref(), false, &model_version)
            };
            let mut cluster_updated = false;
            let mut cluster_error = None;
            let mut cancelled = false;
            if !ids_to_cluster.is_empty() {
                let step =
                    build_conservative_snapshot_step(&st, &reporter, &round, &root, &ids_to_cluster)?;
                cluster_updated = step.updated;
                cancelled = step.cancelled;
                cluster_error = step.error;
            }
            let remaining = {
                let conn = st.db.lock().map_err(|e| e.to_string())?;
                remaining_total_count(&conn, round.id, &root, false, &model_version)?
            };
            let msg = if cancelled {
                "AI 批次完成，分组已停止".to_string()
            } else if let Some(e) = &cluster_error {
                format!("AI 批次：{processed} 张，分组待重试：{e}")
            } else {
                format!("AI 识图批次：{} 张（剩余 {}）", processed, remaining)
            };
            reporter.finish_ok(Some(&msg));
            Ok(OrganizeAiResult {
                processed,
                remaining,
                cancelled,
                job_id,
                cluster_updated,
                cluster_error,
                identify_skipped: false,
                identify_skipped_reason: None,
            })
        })();
        if let Err(e) = &result {
            reporter.finish_err(e);
        }
        result
    })
    .await
    .map_err(|e| e.to_string())?
}

/* ------------------------------- _aim_public_docs ---------------------------------- */

fn ensure_library_key(conn: &Connection) -> Result<String, String> {
    let existing: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = 'library_key'",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    if let Some(k) = existing {
        if !k.trim().is_empty() {
            return Ok(k);
        }
    }
    let key = uuid::Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO settings (key, value) VALUES ('library_key', ?1)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [&key],
    )
    .map_err(|e| e.to_string())?;
    Ok(key)
}

fn build_docs(
    conn: &Connection,
    _root: &fileops::ActiveRoot,
    round: &RoundRow,
) -> Result<Value, String> {
    let library_key = ensure_library_key(conn)?;
    let items = load_full_items(conn, round.id)?;
    // Pending-name groups with locked members.
    let mut groups_out: Vec<Value> = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT id, label, target_char, status FROM organize_groups
                 WHERE round_id = ?1 ORDER BY id",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([round.id], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (gid, label, target, status) = row.map_err(|e| e.to_string())?;
            let members: Vec<Value> = items
                .iter()
                .filter(|it| it.group_id == Some(gid) && it.state == ST_PENDING)
                .map(|it| {
                    json!({
                        "rel_path": it.a_rel.clone().unwrap_or_else(|| it.orig_rel_path.clone()),
                        "content_hash": it.content_hash,
                        "locked": it.locked,
                    })
                })
                .collect();
            if members.is_empty() {
                continue;
            }
            groups_out.push(json!({
                "key": format!("g{gid}"),
                "label": label,
                "target_char": target,
                "status": status,
                "members": members,
            }));
        }
    }
    let deferred: Vec<Value> = items
        .iter()
        .filter(|it| it.state == ST_DEFERRED)
        .map(|it| {
            json!({
                "rel_path": it.a_rel.clone().unwrap_or_else(|| it.orig_rel_path.clone()),
                "content_hash": it.content_hash,
            })
        })
        .collect();
    let rejected: Vec<Value> = {
        let mut stmt = conn
            .prepare(
                "SELECT d.rel_path, d.content_hash, d.action, d.suggestion_char, d.suggestion_key,
                        a.rel_path
                 FROM organize_decisions d
                 LEFT JOIN assets a ON a.id = d.asset_id
                 WHERE d.round_id = ?1 AND d.action IN ('rejected', 'excluded', 'split')
                 ORDER BY d.id",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([round.id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in rows {
            let (rel, hash, action, sugg, key, asset_rel) = row.map_err(|e| e.to_string())?;
            let rel_path = if rel.trim().is_empty() {
                asset_rel.unwrap_or_default()
            } else {
                rel
            };
            if rel_path.is_empty() {
                continue;
            }
            out.push(json!({
                "rel_path": rel_path,
                "content_hash": hash,
                "action": action,
                "suggestion_char": sugg,
                "suggestion_key": key,
            }));
        }
        out
    };
    Ok(json!({
        "version": DOCS_VERSION,
        "library_key": library_key,
        "updated_at": chrono_secs(),
        "round": { "title": round.title, "created_at": round.created_at },
        "groups": groups_out,
        "deferred": deferred,
        "rejected": rejected,
    }))
}

fn chrono_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn docs_path(root: &fileops::ActiveRoot) -> PathBuf {
    root.path.join(DOCS_DIR).join(DOCS_FILE)
}

fn save_docs_best_effort(
    conn: &Connection,
    root: &fileops::ActiveRoot,
    round_id: i64,
) -> Result<(), String> {
    let round = load_round(conn, round_id)?;
    let res = (|| -> Result<(), String> {
        let docs = build_docs(conn, root, &round)?;
        let dir = root.path.join(DOCS_DIR);
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("无法创建 _aim_public_docs 目录：{e}"))?;
        let target = dir.join(DOCS_FILE);
        let tmp = dir.join(format!(".{DOCS_FILE}.tmp-{}", uuid::Uuid::new_v4()));
        std::fs::write(
            &tmp,
            serde_json::to_vec_pretty(&docs).map_err(|e| e.to_string())?,
        )
        .map_err(|e| format!("写入 _aim_public_docs 记录失败：{e}"))?;
        std::fs::rename(&tmp, &target).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("更新 _aim_public_docs 记录失败：{e}")
        })?;
        Ok(())
    })();
    match &res {
        Ok(()) => {
            let _ = conn.execute(
                "UPDATE organize_rounds SET docs_saved_at = strftime('%s','now'), docs_error = NULL WHERE id = ?1",
                [round_id],
            );
        }
        Err(e) => {
            let _ = conn.execute(
                "UPDATE organize_rounds SET docs_error = ?1 WHERE id = ?2",
                rusqlite::params![e, round_id],
            );
        }
    }
    res
}

#[tauri::command]
pub async fn organize_retry_docs(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
) -> Result<OrganizeState, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let reference = reference_fields(&st);
        let model_version = ai_run_version(&st);
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        let root = active_root(&conn)?;
        let round = ensure_round_exists(&conn, &root)?;
        save_docs_best_effort(&conn, &root, round.id)?;
        let round = load_round(&conn, round.id)?;
        compute_state(&conn, &round, &root, reference, &model_version)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Deserialize, Default)]
struct DocsFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    library_key: Option<String>,
    #[serde(default)]
    groups: Vec<DocsGroup>,
    #[serde(default)]
    deferred: Vec<DocsRef>,
    #[serde(default)]
    rejected: Vec<DocsRejected>,
}

#[derive(Deserialize, Default)]
struct DocsGroup {
    #[serde(default)]
    label: String,
    #[serde(default)]
    target_char: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    status: String,
    #[serde(default)]
    members: Vec<DocsMember>,
}

#[derive(Deserialize, Default)]
struct DocsMember {
    rel_path: String,
    content_hash: String,
    #[serde(default)]
    locked: Option<bool>,
}

#[derive(Deserialize, Default)]
struct DocsRef {
    rel_path: String,
    content_hash: String,
}

#[derive(Deserialize, Default)]
struct DocsRejected {
    rel_path: String,
    content_hash: String,
    #[serde(default)]
    action: String,
    #[serde(default)]
    suggestion_char: Option<String>,
    #[serde(default)]
    suggestion_key: Option<String>,
}

struct ResolveMaps {
    exact: HashMap<(String, String), i64>,
    by_hash: HashMap<String, Vec<i64>>,
    by_path: HashMap<String, Vec<String>>,
}

fn build_resolve_maps(conn: &Connection, root_id: i64) -> Result<ResolveMaps, String> {
    let mut exact = HashMap::new();
    let mut by_hash: HashMap<String, Vec<i64>> = HashMap::new();
    let mut by_path: HashMap<String, Vec<String>> = HashMap::new();
    let mut stmt = conn
        .prepare(
            "SELECT id, rel_path, content_hash FROM assets
             WHERE status = 'active' AND root_id = ?1 AND content_hash IS NOT NULL",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([root_id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    for row in rows {
        let (id, rel, hash) = row.map_err(|e| e.to_string())?;
        let rel_key = paths::normalize_rel(&rel).to_lowercase();
        exact.insert((rel_key.clone(), hash.clone()), id);
        by_hash.entry(hash.clone()).or_default().push(id);
        by_path.entry(rel_key).or_default().push(hash);
    }
    Ok(ResolveMaps {
        exact,
        by_hash,
        by_path,
    })
}

enum Resolved {
    Found(i64),
    Ambiguous(String),
    Unmatched(String),
}

fn resolve_doc_ref(maps: &ResolveMaps, rel_path: &str, content_hash: &str) -> Resolved {
    let rel_key = paths::normalize_rel(rel_path).to_lowercase();
    if let Some(id) = maps.exact.get(&(rel_key.clone(), content_hash.to_string())) {
        return Resolved::Found(*id);
    }
    if let Some(ids) = maps.by_hash.get(content_hash) {
        if ids.len() == 1 {
            return Resolved::Found(ids[0]);
        }
        if ids.len() > 1 {
            return Resolved::Ambiguous("存在多个相同内容的副本，无法确定对应图片".into());
        }
    }
    if let Some(hashes) = maps.by_path.get(&rel_key) {
        if !hashes.is_empty() && !hashes.iter().any(|h| h == content_hash) {
            return Resolved::Ambiguous("同名路径的文件内容已变化（同名换图）".into());
        }
    }
    Resolved::Unmatched("图库中未找到对应内容".into())
}

#[tauri::command]
pub async fn organize_restore_docs(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
) -> Result<OrganizeRestoreResult, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        let root = active_root(&conn)?;
        let path = docs_path(&root);
        let raw = std::fs::read_to_string(&path)
            .map_err(|_| "图库 _aim_public_docs 中没有整理决定记录".to_string())?;
        let docs: DocsFile = serde_json::from_str(&raw)
            .map_err(|e| format!("_aim_public_docs 整理记录格式无法识别：{e}"))?;
        if docs.version != DOCS_VERSION {
            return Err(format!(
                "_aim_public_docs 整理记录版本不受支持（版本 {}）",
                docs.version
            ));
        }
        let maps = build_resolve_maps(&conn, root.id)?;
        let total_refs = docs.groups.iter().map(|g| g.members.len()).sum::<usize>()
            + docs.deferred.len()
            + docs.rejected.len();
        let mut matched = 0usize;
        // Library identity check.
        let existing_key: Option<String> = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'library_key'",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?
            .filter(|k: &String| !k.trim().is_empty());
        let docs_key = docs
            .library_key
            .clone()
            .filter(|k: &String| !k.trim().is_empty());
        let keys_equal = match (&existing_key, &docs_key) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        };
        if let Some(dk) = &docs_key {
            if !keys_equal {
                // A freshly started (empty) round is not history; any recorded
                // decision or non-initial item state means this library
                // already carries organizing history.
                let has_history: i64 = conn
                    .query_row(
                        "SELECT CASE WHEN
                            (SELECT COUNT(*) FROM organize_decisions) > 0
                            OR (SELECT COUNT(*) FROM organize_items WHERE state <> 'unprocessed') > 0
                         THEN 1 ELSE 0 END",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                let mut matches = 0usize;
                for g in &docs.groups {
                    for m in &g.members {
                        if matches!(
                            resolve_doc_ref(&maps, &m.rel_path, &m.content_hash),
                            Resolved::Found(_)
                        ) {
                            matches += 1;
                        }
                    }
                }
                for r in &docs.deferred {
                    if matches!(
                        resolve_doc_ref(&maps, &r.rel_path, &r.content_hash),
                        Resolved::Found(_)
                    ) {
                        matches += 1;
                    }
                }
                for r in &docs.rejected {
                    if matches!(
                        resolve_doc_ref(&maps, &r.rel_path, &r.content_hash),
                        Resolved::Found(_)
                    ) {
                        matches += 1;
                    }
                }
                // A library key may be adopted into a fresh database only when
                // the recorded content actually matches this library's images
                // (a rebuilt/restored copy of the same library). Records from
                // another library — or a library with existing history — are
                // rejected outright.
                if has_history > 0 || total_refs == 0 || matches == 0 || matches * 2 < total_refs {
                    return Err(
                        "该 _aim_public_docs 记录属于其他图库或与当前图库内容不匹配，拒绝导入".into(),
                    );
                }
                conn.execute(
                    "INSERT INTO settings (key, value) VALUES ('library_key', ?1)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    [dk],
                )
                .map_err(|e| e.to_string())?;
            }
        } else if existing_key.is_none() {
            ensure_library_key(&conn)?;
        }

        let round = ensure_round_exists(&conn, &root)?;
        reconcile_round(&conn, &round, &root)?;
        let items = load_full_items(&conn, round.id)?;
        let item_by_asset: HashMap<i64, &FullItem> = items.iter().map(|it| (it.asset_id, it)).collect();
        let mut ambiguous: Vec<RestoreIssue> = Vec::new();
        let mut unmatched: Vec<RestoreIssue> = Vec::new();
        let resolve_for = |maps: &ResolveMaps,
                           source: &str,
                           rel_path: &str,
                           content_hash: &str,
                           ambiguous: &mut Vec<RestoreIssue>,
                           unmatched: &mut Vec<RestoreIssue>|
         -> Option<i64> {
            match resolve_doc_ref(maps, rel_path, content_hash) {
                Resolved::Found(id) => Some(id),
                Resolved::Ambiguous(reason) => {
                    ambiguous.push(RestoreIssue {
                        source: source.into(),
                        rel_path: rel_path.into(),
                        content_hash: content_hash.into(),
                        reason,
                    });
                    None
                }
                Resolved::Unmatched(reason) => {
                    unmatched.push(RestoreIssue {
                        source: source.into(),
                        rel_path: rel_path.into(),
                        content_hash: content_hash.into(),
                        reason,
                    });
                    None
                }
            }
        };

        let mut applied_groups = 0usize;
        let mut applied_members = 0usize;
        let mut applied_deferred = 0usize;
        let mut applied_rejected = 0usize;

        let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        // --- groups ---
        for g in &docs.groups {
            let target = g
                .target_char
                .clone()
                .filter(|t| paths::validate_person_name(t).is_ok());
            let mut members: Vec<(i64, &FullItem, bool)> = Vec::new();
            for m in &g.members {
                let Some(asset_id) =
                    resolve_for(&maps, "group", &m.rel_path, &m.content_hash, &mut ambiguous, &mut unmatched)
                else {
                    continue;
                };
                matched += 1;
                let Some(it) = item_by_asset.get(&asset_id).copied() else {
                    unmatched.push(RestoreIssue {
                        source: "group".into(),
                        rel_path: m.rel_path.clone(),
                        content_hash: m.content_hash.clone(),
                        reason: "图片不在本轮清单（未命名范围）中".into(),
                    });
                    continue;
                };
                if it.state != ST_UNPROCESSED {
                    continue;
                }
                if members.iter().any(|(id, _, _)| *id == asset_id) {
                    continue;
                }
                members.push((asset_id, it, m.locked.unwrap_or(true)));
            }
            if members.is_empty() {
                continue;
            }
            tx.execute(
                "INSERT INTO organize_groups (round_id, label, target_char, status, origin, created_at, updated_at)
                 VALUES (?1, ?2, ?3, 'open', 'restored', strftime('%s','now'), strftime('%s','now'))",
                rusqlite::params![round.id, g.label, target],
            )
            .map_err(|e| e.to_string())?;
            let gid = tx.last_insert_rowid();
            applied_groups += 1;
            for (_asset_id, it, keep_locked) in members {
                tx.execute(
                    "UPDATE organize_items SET state = 'pending_name', prev_state = 'unprocessed',
                            group_id = ?1, locked = ?3, reason = NULL, actual_rel_path = NULL,
                            updated_at = strftime('%s','now') WHERE id = ?2",
                    rusqlite::params![gid, it.id, keep_locked as i64],
                )
                .map_err(|e| e.to_string())?;
                tx.execute(
                    "INSERT INTO organize_decisions
                        (round_id, asset_id, content_hash, rel_path, action, suggestion_char,
                         chosen_char, suggestion_key, op_id, created_at)
                     VALUES (?1, ?2, ?3, ?4, 'pending_name', NULL, NULL, NULL, NULL, strftime('%s','now'))",
                    rusqlite::params![round.id, it.asset_id, it.content_hash, it.orig_rel_path],
                )
                .map_err(|e| e.to_string())?;
                applied_members += 1;
            }
        }
        // --- deferred ---
        for d in &docs.deferred {
            let Some(asset_id) =
                resolve_for(&maps, "deferred", &d.rel_path, &d.content_hash, &mut ambiguous, &mut unmatched)
            else {
                continue;
            };
            matched += 1;
            let Some(it) = item_by_asset.get(&asset_id).copied() else {
                unmatched.push(RestoreIssue {
                    source: "deferred".into(),
                    rel_path: d.rel_path.clone(),
                    content_hash: d.content_hash.clone(),
                    reason: "图片不在本轮清单（未命名范围）中".into(),
                });
                continue;
            };
            if it.state != ST_UNPROCESSED {
                continue;
            }
            tx.execute(
                "UPDATE organize_items SET state = 'deferred', prev_state = 'unprocessed',
                        prev_group_id = NULL, group_id = NULL, locked = 0, reason = NULL,
                        actual_rel_path = NULL, updated_at = strftime('%s','now') WHERE id = ?1",
                [it.id],
            )
            .map_err(|e| e.to_string())?;
            tx.execute(
                "INSERT INTO organize_decisions
                    (round_id, asset_id, content_hash, rel_path, action, suggestion_char,
                     chosen_char, suggestion_key, op_id, created_at)
                 VALUES (?1, ?2, ?3, ?4, 'deferred', NULL, NULL, NULL, NULL, strftime('%s','now'))",
                rusqlite::params![round.id, it.asset_id, it.content_hash, it.orig_rel_path],
            )
            .map_err(|e| e.to_string())?;
            applied_deferred += 1;
        }
        // --- rejected / excluded / split ---
        for r in &docs.rejected {
            let Some(asset_id) =
                resolve_for(&maps, "rejected", &r.rel_path, &r.content_hash, &mut ambiguous, &mut unmatched)
            else {
                continue;
            };
            matched += 1;
            let Some(it) = item_by_asset.get(&asset_id).copied() else {
                unmatched.push(RestoreIssue {
                    source: "rejected".into(),
                    rel_path: r.rel_path.clone(),
                    content_hash: r.content_hash.clone(),
                    reason: "图片不在本轮清单（未命名范围）中".into(),
                });
                continue;
            };
            let action = match r.action.as_str() {
                "excluded" => "excluded",
                "split" => "split",
                _ => "rejected",
            };
            let exists: i64 = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM organize_decisions
                     WHERE round_id = ?1 AND asset_id = ?2 AND content_hash = ?3
                       AND action = ?4 AND COALESCE(suggestion_key,'') = COALESCE(?5,'')
                       AND COALESCE(suggestion_char,'') = COALESCE(?6,''))",
                    rusqlite::params![
                        round.id,
                        it.asset_id,
                        it.content_hash,
                        action,
                        r.suggestion_key,
                        r.suggestion_char
                    ],
                    |rr| rr.get(0),
                )
                .unwrap_or(0);
            if exists > 0 {
                continue;
            }
            tx.execute(
                "INSERT INTO organize_decisions
                    (round_id, asset_id, content_hash, rel_path, action, suggestion_char,
                     chosen_char, suggestion_key, op_id, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, ?7, NULL, strftime('%s','now'))",
                rusqlite::params![
                    round.id,
                    it.asset_id,
                    it.content_hash,
                    it.orig_rel_path,
                    action,
                    r.suggestion_char,
                    r.suggestion_key
                ],
            )
            .map_err(|e| e.to_string())?;
            if action == "rejected" {
                let fb_exists: i64 = tx
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM ai_feedback
                         WHERE root_id = ?1 AND asset_id = ?2 AND content_hash = ?3
                           AND action = 'rejected'
                           AND COALESCE(suggested_char,'') = COALESCE(?4,''))",
                        rusqlite::params![
                            root.id,
                            it.asset_id,
                            it.content_hash,
                            r.suggestion_char
                        ],
                        |rr| rr.get(0),
                    )
                    .unwrap_or(0);
                if fb_exists == 0 {
                    let _ = feedback_insert(
                        &tx,
                        root.id,
                        it.asset_id,
                        &it.content_hash,
                        r.suggestion_char.as_deref(),
                        "",
                        "rejected",
                        None,
                    );
                }
            }
            applied_rejected += 1;
        }
        tx.commit().map_err(|e| e.to_string())?;
        let docs_error = save_docs_best_effort(&conn, &root, round.id).err();
        Ok(OrganizeRestoreResult {
            matched,
            applied_groups,
            applied_members,
            applied_deferred,
            applied_rejected,
            ambiguous,
            unmatched,
            docs_error,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}
