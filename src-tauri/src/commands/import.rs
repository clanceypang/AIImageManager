use std::path::PathBuf;

use rusqlite::Connection;
use tauri::State;

use crate::core::import;
use crate::core::jobs::JobReporter;
use crate::AppState;

/// Dry-run: scan a source folder and classify images as new/duplicate.
/// Runs on the read pool with progress events (id `import-preview`).
#[tauri::command]
pub async fn import_preview(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    source: String,
    target_char: Option<String>,
) -> Result<import::ImportPreview, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let reporter = JobReporter::spawn(&st.jobs, "import-preview");
        let progress = |done: usize, total: usize| {
            reporter.progress("hash", done as u64, total as u64, Some("校验源文件…"));
        };
        let cancel = || reporter.cancelled();
        // Borrow a read connection only for the short hash-set query, never
        // while walking/hashing the source folder.
        let result = st
            .readers
            .with(import::active_hashes)
            .map_err(|e| e.to_string())
            .and_then(|hashes| {
                import::preview_with_hashes(
                    &hashes,
                    &PathBuf::from(&source),
                    target_char.as_deref().unwrap_or(""),
                    Some(&progress),
                    Some(&cancel),
                )
                .map_err(|e| e.to_string())
            });
        match &result {
            Ok(p) => reporter.finish_ok(Some(&format!(
                "预览：{} 新增 / {} 重复",
                p.new, p.duplicate
            ))),
            Err(e) if e.contains("已取消") => reporter.finish_cancelled(),
            Err(e) => reporter.finish_err(e),
        }
        result
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Import new images from a source folder into the library via fileops.
/// Hashing the source happens before taking the writer lock so ratings /
/// favorites / search stay responsive while a large folder is scanned.
#[tauri::command]
pub async fn import_run(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    source: String,
    target_char: Option<String>,
    copy: Option<bool>,
) -> Result<import::ImportResult, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        if !std::path::Path::new(&source).exists() {
            return Err("导入来源不存在".into());
        }
        if crate::access::legacy(std::path::Path::new(&source)) {
            return Err(crate::access::READ_ONLY.to_string());
        }
        let reporter = JobReporter::spawn(&st.jobs, "import-run");
        let progress = |done: usize, total: usize| {
            reporter.progress("move", done as u64, total as u64, Some("导入中…"));
        };
        let cancel = || reporter.cancelled();
        let result = (|| -> Result<import::ImportResult, String> {
            let hashes = st
                .readers
                .with(import::active_hashes)
                .map_err(|e| e.to_string())?;
            let (target, new_files, skipped_dup) = import::collect_new(
                &hashes,
                &PathBuf::from(&source),
                target_char.as_deref().unwrap_or(""),
                Some(&progress),
                Some(&cancel),
            )
            .map_err(|e| e.to_string())?;
            if new_files.is_empty() {
                return Ok(import::ImportResult {
                    imported: 0,
                    skipped_dup,
                    op_id: String::new(),
                    cancelled: false,
                    failed: 0,
                });
            }
            let conn = st.db.lock().map_err(|e| e.to_string())?;
            let root = PathBuf::from(get_root_path(&conn)?);
            import::run_collected(
                &conn,
                &root,
                &target,
                new_files,
                skipped_dup,
                copy.unwrap_or(false),
                Some(&progress),
                Some(&cancel),
            )
            .map_err(|e| e.to_string())
        })();
        match &result {
            Ok(r) if r.cancelled => reporter.finish_cancelled(),
            Ok(r) => {
                let msg = if r.failed > 0 {
                    format!("导入 {} 张（{} 项未导入）", r.imported, r.failed)
                } else {
                    format!("导入 {} 张", r.imported)
                };
                reporter.finish_ok(Some(&msg))
            }
            Err(e) if e.contains("已取消") => reporter.finish_cancelled(),
            Err(e) => reporter.finish_err(e),
        }
        result
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Undo an import (move back or delete copies, remove asset rows).
#[tauri::command]
pub async fn import_undo(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    op_id: String,
) -> Result<usize, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        import::undo(&conn, &op_id).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

fn get_root_path(conn: &Connection) -> Result<String, String> {
    conn.query_row(
        "SELECT path FROM roots WHERE enabled = 1 ORDER BY id ASC LIMIT 1",
        [],
        |r| r.get(0),
    )
    .map_err(|e| format!("图库根目录未初始化: {e}"))
}
