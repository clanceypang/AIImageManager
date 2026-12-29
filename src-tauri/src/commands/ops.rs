use std::path::PathBuf;

use rusqlite::Connection;
use tauri::State;

use crate::commands::characters;
use crate::core::fileops::{self, ConflictPolicy, OpItemDto, OpLogDto, UndoOutcome};
use crate::core::names;
use crate::AppState;

#[derive(serde::Serialize)]
pub struct OpsActionResult {
    pub op_id: String,
    pub kind: String,
    pub summary: String,
    pub reverted: usize,
}

#[derive(serde::Serialize)]
pub struct AssignResult {
    pub op_id: String,
    pub moved: usize,
    pub skipped: Vec<String>,
    /// Human-readable failure messages for items that could not be moved.
    pub failed: Vec<String>,
    /// Per-item asset ids so callers (AI feedback) only record decisions for
    /// images that were actually moved.
    pub moved_ids: Vec<i64>,
    pub skipped_ids: Vec<i64>,
    pub failed_ids: Vec<i64>,
}

#[derive(serde::Serialize)]
pub struct CharDto {
    pub cover_hash: Option<String>,
    pub name: String,
    pub count: i64,
}

/// Assign selected assets to a character folder through the unified fileops
/// engine (journal committed before any rename; never overwrites).
#[tauri::command]
pub async fn ops_assign(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    asset_ids: Vec<i64>,
    target_char: String,
) -> Result<AssignResult, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        let root = PathBuf::from(get_root_path(&conn)?);
        let outcome = fileops::assign_assets(&conn, &root, &asset_ids, &target_char)
            .map_err(|e| e.to_string())?;
        if outcome.moved == 0 {
            return Err(if outcome.errors.is_empty() {
                "指派失败：没有图片被移动".into()
            } else {
                outcome.errors.join("；")
            });
        }
        Ok(AssignResult {
            op_id: outcome.op_id,
            moved: outcome.moved,
            skipped: outcome.skipped_names,
            failed: if outcome.failed > 0 {
                outcome.errors.clone()
            } else {
                Vec::new()
            },
            moved_ids: outcome.moved_ids,
            skipped_ids: outcome.skipped_ids,
            failed_ids: outcome.failed_ids,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

fn outcome_to_count(o: UndoOutcome) -> Result<usize, String> {
    if !o.conflicts.is_empty() || !o.errors.is_empty() {
        let mut all = o.conflicts.clone();
        all.extend(o.errors.iter().cloned());
        return Err(format!("撤销未完成：{}", all.join("；")));
    }
    if o.missing > 0 {
        return Err(format!(
            "撤销未完成：已撤销 {} 个，{} 个文件缺失",
            o.reverted, o.missing
        ));
    }
    Ok(o.reverted)
}

/// Undo an operation, dispatching by kind.
pub fn dispatch_undo(conn: &Connection, op_id: &str) -> Result<usize, String> {
    let kind_status = fileops::op_kind_status(conn, op_id).map_err(|e| e.to_string())?;
    let (kind, _status) = kind_status.ok_or_else(|| "操作不存在".to_string())?;
    match kind.as_str() {
        fileops::KIND_ASSIGN | fileops::KIND_IMPORT => {
            fileops::undo_op(conn, op_id, ConflictPolicy::Reject)
                .map_err(|e| e.to_string())
                .and_then(outcome_to_count)
        }
        fileops::KIND_RECYCLE => fileops::undo_op(conn, op_id, ConflictPolicy::SuffixRestored)
            .map_err(|e| e.to_string())
            .and_then(outcome_to_count),
        fileops::KIND_RENAME_CHAR | fileops::KIND_MERGE_CHAR => {
            characters::undo_character(conn, op_id)
        }
        other => Err(format!("未知的操作类型：{other}")),
    }
}

/// Undo an operation by its id (dispatches to the kind-specific undo path).
#[tauri::command]
pub async fn ops_undo(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    op_id: String,
) -> Result<usize, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        dispatch_undo(&conn, &op_id)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Redo an undone operation. Import is not redoable (undo removes the rows).
#[tauri::command]
pub async fn ops_redo(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    op_id: String,
) -> Result<usize, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        redo_dispatch(&conn, &op_id)
    })
    .await
    .map_err(|e| e.to_string())?
}

fn redo_dispatch(conn: &Connection, op_id: &str) -> Result<usize, String> {
    // Order/ownership validation happens inside fileops::redo_op and
    // characters::redo_character so every entry point shares the same guard.
    let kind_status = fileops::op_kind_status(conn, op_id).map_err(|e| e.to_string())?;
    let (kind, _status) = kind_status.ok_or_else(|| "操作不存在".to_string())?;
    match kind.as_str() {
        fileops::KIND_ASSIGN | fileops::KIND_RECYCLE => {
            fileops::redo_op(conn, op_id).map_err(|e| e.to_string())
        }
        fileops::KIND_RENAME_CHAR | fileops::KIND_MERGE_CHAR => {
            characters::redo_character(conn, op_id)
        }
        fileops::KIND_IMPORT => Err("导入操作暂不支持重做".into()),
        other => Err(format!("未知的操作类型：{other}")),
    }
}

fn op_summary(conn: &Connection, op_id: &str) -> (String, String) {
    conn.query_row(
        "SELECT kind, summary FROM ops WHERE id = ?1",
        [op_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .unwrap_or_else(|_| (String::new(), String::new()))
}

/// Undo the newest undoable step of the active library. The backend picks and
/// validates the step in the same protected call — never a 500-row UI scan.
#[tauri::command]
pub async fn ops_undo_latest(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
) -> Result<OpsActionResult, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        let (op_id, _summary) = fileops::latest_undoable_op(&conn)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "没有可撤销的操作".to_string())?;
        let reverted = dispatch_undo(&conn, &op_id)?;
        let (kind, summary) = op_summary(&conn, &op_id);
        Ok(OpsActionResult {
            op_id,
            kind,
            summary,
            reverted,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Redo the most recently undone step (strict reverse undo order).
#[tauri::command]
pub async fn ops_redo_latest(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
) -> Result<OpsActionResult, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        let (op_id, _summary) = fileops::latest_redoable_op(&conn)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "没有可重做的操作".to_string())?;
        let reverted = redo_dispatch(&conn, &op_id)?;
        let (kind, summary) = op_summary(&conn, &op_id);
        Ok(OpsActionResult {
            op_id,
            kind,
            summary,
            reverted,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Recent operation history, newest first (active library + read-only legacy
/// rows whose ownership could not be proven).
#[tauri::command(async)]
pub fn ops_list(state: State<'_, AppState>, limit: Option<i64>) -> Result<Vec<OpLogDto>, String> {
    state
        .readers
        .with(|conn| fileops::list_ops(conn, limit.unwrap_or(50)))
        .map_err(|e| e.to_string())
}

/// Per-item detail of one operation (conflict inspection / retry entry).
#[tauri::command(async)]
pub fn ops_op_items(state: State<'_, AppState>, op_id: String) -> Result<Vec<OpItemDto>, String> {
    state
        .readers
        .with(|conn| fileops::list_op_items(conn, &op_id))
        .map_err(|e| e.to_string())
}

/// List character folders (from active assets) with asset counts.
#[tauri::command(async)]
pub fn chars_list(state: State<'_, AppState>) -> Result<Vec<CharDto>, String> {
    let rows = state
        .readers
        .with(names::list_char_options)
        .map_err(|e| e.to_string())?;
    Ok(rows
        .into_iter()
        .map(|(name, count, cover_hash)| CharDto {
            name,
            count,
            cover_hash,
        })
        .collect())
}

fn get_root_path(conn: &Connection) -> Result<String, String> {
    conn.query_row(
        "SELECT path FROM roots WHERE enabled = 1 ORDER BY id ASC LIMIT 1",
        [],
        |r| r.get(0),
    )
    .map_err(|e| format!("图库根目录未初始化: {e}"))
}
