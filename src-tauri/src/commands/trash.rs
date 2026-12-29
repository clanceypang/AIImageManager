use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension};
use tauri::State;

use crate::core::fileops::{self, ConflictPolicy};
use crate::core::paths;
use crate::core::preview::{self, PreviewOverviewDto, PreviewRegionDto};
use crate::AppState;

#[derive(serde::Serialize)]
pub struct TrashItemDto {
    pub asset_id: Option<i64>,
    /// Position of this item inside its batch (`op_items.seq`); together with
    /// `op_id` it is the stable key for the read-only preview commands.
    pub seq: i64,
    pub filename: String,
    pub original_folder: String,
    pub original_path: String,
    pub trash_path: String,
    pub size: i64,
    pub content_hash: Option<String>,
}

#[derive(serde::Serialize)]
pub struct TrashBatchDto {
    pub op_id: String,
    pub created_at: i64,
    pub count: usize,
    pub total_size: i64,
    pub items: Vec<TrashItemDto>,
}

/// Move the given assets into `_aim_public_trash/<op_id>/` through the unified engine.
#[tauri::command]
pub async fn trash_assets(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    asset_ids: Vec<i64>,
) -> Result<String, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        let root = PathBuf::from(get_root_path(&conn)?);
        move_to_trash(&conn, &root, &asset_ids)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// List recycle-bin batches (derived from the ops journal), scoped to the
/// active library by the journaled `root_id`.
#[tauri::command(async)]
pub fn trash_list(state: State<'_, AppState>) -> Result<Vec<TrashBatchDto>, String> {
    state
        .readers
        .with(|conn| {
            let Some(root_id) = fileops::active_root_id(conn) else {
                return Ok(Vec::new());
            };
            let mut stmt = conn.prepare(
                "SELECT o.id, o.created_at, i.asset_id, i.seq, i.before_filename,
                        i.before_folder, i.before_path, i.after_path, COALESCE(a.size, 0),
                        a.content_hash
                 FROM ops o
                 JOIN op_items i ON i.op_id = o.id AND i.result = 'done'
                 LEFT JOIN assets a ON a.id = i.asset_id
                 WHERE o.kind = 'recycle' AND o.status IN ('done', 'partial')
                   AND o.root_id = ?1
                 ORDER BY o.created_at DESC, o.rowid DESC, i.seq ASC",
            )?;
            let rows = stmt.query_map([root_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    TrashItemDto {
                        asset_id: r.get(2)?,
                        seq: r.get(3)?,
                        filename: r.get(4)?,
                        original_folder: r.get(5)?,
                        original_path: r.get(6)?,
                        trash_path: r.get(7)?,
                        size: r.get(8)?,
                        content_hash: r.get(9)?,
                    },
                ))
            })?;

            let mut batches: Vec<TrashBatchDto> = Vec::new();
            for row in rows {
                let (op_id, created_at, item) = row?;
                if batches.last().map(|b| b.op_id != op_id).unwrap_or(true) {
                    batches.push(TrashBatchDto {
                        op_id: op_id.clone(),
                        created_at,
                        count: 0,
                        total_size: 0,
                        items: Vec::new(),
                    });
                }
                if let Some(batch) = batches.last_mut() {
                    batch.count += 1;
                    batch.total_size += item.size;
                    batch.items.push(item);
                }
            }
            Ok(batches)
        })
        .map_err(|e| e.to_string())
}

/* ---------------- read-only trash preview ---------------- */

struct TrashPreviewSource {
    asset_id: i64,
    path: PathBuf,
    #[allow(dead_code)]
    content_hash: String,
}

struct TrashPreviewFailure {
    message: String,
}

impl TrashPreviewFailure {
    fn unavailable(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

struct TrashPreviewRow {
    kind: String,
    op_status: String,
    op_root_id: Option<i64>,
    item_result: String,
    item_asset_id: Option<i64>,
    after_path: String,
    after_rel: String,
    op_hash: Option<String>,
    asset_id: Option<i64>,
    asset_root_id: Option<i64>,
    asset_status: Option<String>,
    asset_path: Option<String>,
    asset_rel_path: Option<String>,
    asset_hash: Option<String>,
}

/// Resolve a recycle-bin preview request strictly through the active
/// library's recycle journal and verify the real file identity before any
/// decoding. Never derives a path from `original_path` or from the frontend.
fn resolve_trash_preview(
    conn: &Connection,
    op_id: &str,
    seq: i64,
) -> Result<TrashPreviewSource, TrashPreviewFailure> {
    let root = fileops::active_root(conn)
        .map_err(|e| TrashPreviewFailure::unavailable(format!("读取当前图库失败：{e}")))?
        .ok_or_else(|| TrashPreviewFailure::unavailable("当前没有激活的图库"))?;

    let row = conn
        .query_row(
            "SELECT o.kind, o.status, o.root_id,
                    i.result, i.asset_id, i.after_path, i.after_rel, i.content_hash,
                    a.id, a.root_id, a.status, a.path, a.rel_path, a.content_hash
             FROM ops o
             JOIN op_items i ON i.op_id = o.id AND i.seq = ?2
             LEFT JOIN assets a ON a.id = i.asset_id
             WHERE o.id = ?1",
            rusqlite::params![op_id, seq],
            |r| {
                Ok(TrashPreviewRow {
                    kind: r.get(0)?,
                    op_status: r.get(1)?,
                    op_root_id: r.get(2)?,
                    item_result: r.get(3)?,
                    item_asset_id: r.get(4)?,
                    after_path: r.get(5)?,
                    after_rel: r.get(6)?,
                    op_hash: r.get(7)?,
                    asset_id: r.get(8)?,
                    asset_root_id: r.get(9)?,
                    asset_status: r.get(10)?,
                    asset_path: r.get(11)?,
                    asset_rel_path: r.get(12)?,
                    asset_hash: r.get(13)?,
                })
            },
        )
        .optional()
        .map_err(|e| TrashPreviewFailure::unavailable(format!("读取回收记录失败：{e}")))?;

    let Some(row) = row else {
        return Err(TrashPreviewFailure::unavailable(
            "回收批次或条目已不存在（可能已恢复或彻底删除）",
        ));
    };
    if row.kind != fileops::KIND_RECYCLE {
        return Err(TrashPreviewFailure::unavailable("该记录不是回收站批次"));
    }
    if !matches!(row.op_status.as_str(), "done" | "partial") {
        return Err(TrashPreviewFailure::unavailable("回收批次当前状态不可预览"));
    }
    if row.op_root_id != Some(root.id) {
        return Err(TrashPreviewFailure::unavailable(
            "该回收记录不属于当前图库，无法预览",
        ));
    }
    if row.item_result != "done" {
        return Err(TrashPreviewFailure::unavailable(
            "回收条目未完成移入回收站，无法预览",
        ));
    }

    // Asset index row must exist and agree with the journal entry.
    let Some(asset_id) = row.asset_id else {
        return Err(TrashPreviewFailure::unavailable(
            "回收站条目的索引记录已缺失，无法验证文件身份",
        ));
    };
    if row.item_asset_id != Some(asset_id) {
        return Err(TrashPreviewFailure::unavailable("回收记录与索引条目不一致"));
    }
    if row.asset_root_id != Some(root.id) {
        return Err(TrashPreviewFailure::unavailable(
            "回收站条目的索引记录不属于当前图库",
        ));
    }
    if row.asset_status.as_deref() != Some("deleted") {
        return Err(TrashPreviewFailure::unavailable(
            "回收站条目的索引状态不是已移入回收站",
        ));
    }
    let Some(asset_path) = row.asset_path else {
        return Err(TrashPreviewFailure::unavailable("回收站条目的索引路径缺失"));
    };
    let Some(asset_rel_path) = row.asset_rel_path else {
        return Err(TrashPreviewFailure::unavailable(
            "回收站条目的索引相对路径缺失",
        ));
    };
    if !paths::same_path(&asset_path, &row.after_path)
        || paths::path_key(&asset_rel_path) != paths::path_key(&row.after_rel)
    {
        return Err(TrashPreviewFailure::unavailable(
            "索引记录与回收记录路径不一致，拒绝预览",
        ));
    }

    // `after_path` must stay inside the active library's `_aim_public_trash` directory
    // and its relative path must recompute to the journaled after_rel.
    let trash_root = root.path.join(paths::TRASH_DIR);
    let after_path_buf = PathBuf::from(&row.after_path);
    if paths::ensure_inside_root(&trash_root, &after_path_buf).is_err() {
        return Err(TrashPreviewFailure::unavailable(
            "回收记录路径不在当前图库回收站目录内",
        ));
    }
    let root_str = root.path.to_string_lossy();
    let Some(recomputed_rel) = paths::rel_under(&root_str, &row.after_path) else {
        return Err(TrashPreviewFailure::unavailable(
            "回收记录路径无法映射到当前图库",
        ));
    };
    if paths::path_key(&recomputed_rel) != paths::path_key(&row.after_rel) {
        return Err(TrashPreviewFailure::unavailable(
            "回收记录相对路径与绝对路径不一致",
        ));
    }

    // Expected content hash: journal and index must agree when both exist.
    let op_hash = row.op_hash.filter(|h| !h.is_empty());
    let asset_hash = row.asset_hash.filter(|h| !h.is_empty());
    let expected = match (&op_hash, &asset_hash) {
        (Some(a), Some(b)) if a != b => {
            return Err(TrashPreviewFailure::unavailable(
                "回收记录与索引的内容标识不一致，无法验证文件身份",
            ));
        }
        (Some(a), _) => a.clone(),
        (None, Some(b)) => b.clone(),
        (None, None) => {
            return Err(TrashPreviewFailure::unavailable(
                "回收记录缺少内容标识，无法验证文件身份",
            ));
        }
    };

    // Verify the actual recycle-bin file (never the original location).
    let meta = match std::fs::metadata(&after_path_buf) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(TrashPreviewFailure::unavailable(
                "回收站文件已不存在（可能已被移走）",
            ));
        }
        Err(e) => {
            return Err(TrashPreviewFailure::unavailable(format!(
                "无法读取回收站文件信息：{e}"
            )));
        }
    };
    if !meta.is_file() {
        return Err(TrashPreviewFailure::unavailable("回收站路径不是有效文件"));
    }
    let actual = crate::core::hash::content_hash(&after_path_buf)
        .map_err(|e| TrashPreviewFailure::unavailable(format!("读取回收站文件失败：{e}")))?;
    if actual != expected {
        return Err(TrashPreviewFailure::unavailable(
            "回收站文件内容已被替换或损坏，拒绝预览",
        ));
    }

    Ok(TrashPreviewSource {
        asset_id,
        path: after_path_buf,
        content_hash: expected,
    })
}

fn trash_unavailable_overview(message: &str) -> PreviewOverviewDto {
    PreviewOverviewDto {
        asset_id: 0,
        status: preview::STATUS_UNAVAILABLE.to_string(),
        message: Some(message.to_string()),
        mime: None,
        data: None,
        width: 0,
        height: 0,
        source_width: 0,
        source_height: 0,
        full_detail_available: false,
        full_detail_reason: Some(message.to_string()),
    }
}

fn trash_unavailable_region(message: &str) -> PreviewRegionDto {
    PreviewRegionDto {
        asset_id: 0,
        status: preview::STATUS_UNAVAILABLE.to_string(),
        message: Some(message.to_string()),
        mime: None,
        data: None,
        x: 0,
        y: 0,
        width: 0,
        height: 0,
        output_width: 0,
        output_height: 0,
        source_width: 0,
        source_height: 0,
        scale: 0.0,
    }
}

/// Read-only fit-to-window overview of one recycle-bin item. The file path is
/// resolved from the active library's recycle journal and its content hash is
/// verified against the real file before decoding; any failure returns a
/// structured `unavailable` DTO and never falls back to the original path.
#[tauri::command]
pub async fn trash_preview_overview(
    state: State<'_, AppState>,
    op_id: String,
    seq: i64,
    request_token: Option<String>,
) -> Result<PreviewOverviewDto, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let resolved = st
            .readers
            .with(|conn| Ok(resolve_trash_preview(conn, &op_id, seq)))
            .map_err(|e| e.to_string())?;
        match resolved {
            Ok(src) => Ok(preview::overview_for_path_with(
                &src.path,
                src.asset_id,
                request_token.as_deref(),
            )),
            Err(fail) => Ok(trash_unavailable_overview(&fail.message)),
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Read-only original-pixel detail for a verified recycle-bin item. Same
/// identity checks as `trash_preview_overview`; cancellation semantics match
/// the regular preview commands.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn trash_preview_region(
    state: State<'_, AppState>,
    op_id: String,
    seq: i64,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    request_token: Option<String>,
) -> Result<PreviewRegionDto, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let resolved = st
            .readers
            .with(|conn| Ok(resolve_trash_preview(conn, &op_id, seq)))
            .map_err(|e| e.to_string())?;
        match resolved {
            Ok(src) => Ok(preview::region_for_path_with(
                &src.path,
                src.asset_id,
                x,
                y,
                width,
                height,
                request_token.as_deref(),
            )),
            Err(fail) => Ok(trash_unavailable_region(&fail.message)),
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Restore a batch to its original paths (conflicts get a `_restored` suffix).
/// Restore follows the same strict latest-step ordering as undo.
#[tauri::command]
pub async fn trash_restore(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    op_id: String,
) -> Result<usize, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        restore_batch(&conn, &op_id)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Permanently delete one batch (files + asset rows + journal).
#[tauri::command]
pub async fn trash_purge(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    op_id: String,
) -> Result<usize, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        purge_batch(&conn, &op_id)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Permanently delete every batch of the active library.
#[tauri::command]
pub async fn trash_empty(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
) -> Result<usize, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        let current_root =
            fileops::active_root_id(&conn).ok_or_else(|| "当前没有激活的图库".to_string())?;
        let ids: Vec<String> = {
            let mut stmt = conn
                .prepare(
                    "SELECT id FROM ops
                     WHERE kind = 'recycle' AND status IN ('done', 'partial')
                       AND root_id = ?1",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([current_root], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            rows.filter_map(|r| r.ok()).collect()
        };
        let mut total = 0;
        for id in ids {
            total += purge_batch(&conn, &id)?;
        }
        Ok(total)
    })
    .await
    .map_err(|e| e.to_string())?
}

/* ---------------- core ---------------- */

pub fn move_to_trash(conn: &Connection, root: &Path, asset_ids: &[i64]) -> Result<String, String> {
    let outcome =
        fileops::recycle_assets(conn, root, asset_ids, "trash").map_err(|e| e.to_string())?;
    if outcome.moved == 0 && !outcome.errors.is_empty() {
        return Err(outcome.errors.join("；"));
    }
    Ok(outcome.op_id)
}

pub fn restore_batch(conn: &Connection, op_id: &str) -> Result<usize, String> {
    require_recycle_kind(conn, op_id, "恢复")?;
    let outcome =
        fileops::undo_op(conn, op_id, ConflictPolicy::SuffixRestored).map_err(|e| e.to_string())?;
    if !outcome.conflicts.is_empty() || !outcome.errors.is_empty() {
        let mut all = outcome.conflicts.clone();
        all.extend(outcome.errors.iter().cloned());
        return Err(format!("恢复未完成：{}", all.join("；")));
    }
    if outcome.missing > 0 {
        return Err(format!(
            "恢复未完成：已恢复 {} 张，{} 张文件缺失",
            outcome.reverted, outcome.missing
        ));
    }
    Ok(outcome.reverted)
}

pub fn purge_batch(conn: &Connection, op_id: &str) -> Result<usize, String> {
    require_recycle_kind(conn, op_id, "彻底删除")?;
    let status: String = conn
        .query_row("SELECT status FROM ops WHERE id = ?1", [op_id], |r| {
            r.get(0)
        })
        .map_err(|e| e.to_string())?;
    if status != "done" && status != "partial" {
        return Err("该批次当前状态不可彻底删除（请先完成或撤销）".into());
    }
    let current_root = fileops::active_root(conn)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "当前没有激活的图库".to_string())?;
    let trash_root = current_root.path.join(paths::TRASH_DIR);

    // Only items that actually moved into the trash hold files and asset rows
    // owned by this batch; failed items of a partial batch stay untouched.
    // Already-purged items of a retried batch are marked result='purged'.
    struct PurgeItem {
        seq: i64,
        asset_id: Option<i64>,
        path: PathBuf,
        expected: Option<String>,
    }
    let items: Vec<PurgeItem> = {
        let mut stmt = conn
            .prepare(
                "SELECT seq, asset_id, after_path, after_rel, folder, filename, content_hash
                 FROM (
                    SELECT i.seq AS seq, i.asset_id AS asset_id, i.after_path AS after_path,
                           i.after_rel AS after_rel, i.after_folder AS folder,
                           i.after_filename AS filename, i.content_hash AS content_hash
                    FROM op_items i WHERE i.op_id = ?1 AND i.result = 'done' ORDER BY i.seq
                 )",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([op_id], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, Option<String>>(6)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in rows {
            let (seq, asset_id, after_path, after_rel, folder, filename, op_hash) =
                row.map_err(|e| e.to_string())?;
            let path = PathBuf::from(&after_path);
            paths::ensure_inside_root(&trash_root, &path).map_err(|e| e.to_string())?;
            // Identity: recorded content hash, or the asset row's hash when
            // the journal predates content hashes.
            let row_info = match asset_id {
                Some(id) => conn
                    .query_row(
                        "SELECT path, rel_path, folder, filename, content_hash, status
                         FROM assets WHERE id = ?1 AND root_id = ?2",
                        rusqlite::params![id, current_root.id],
                        |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, String>(2)?,
                                r.get::<_, String>(3)?,
                                r.get::<_, Option<String>>(4)?,
                                r.get::<_, String>(5)?,
                            ))
                        },
                    )
                    .optional()
                    .map_err(|e| e.to_string())?,
                None => None,
            };
            let expected = op_hash.or_else(|| row_info.as_ref().and_then(|r| r.4.clone()));
            let Some(expected) = expected else {
                return Err(format!(
                    "批次项缺少内容标识，拒绝永久删除（{}）",
                    path.display()
                ));
            };
            match &row_info {
                Some((rpath, rrel, rfolder, rfilename, rhash, rstatus)) => {
                    let path_ok = paths::same_path(rpath, &after_path);
                    let rel_ok = paths::path_key(rrel) == paths::path_key(&after_rel);
                    let meta_ok = *rfolder == folder
                        && *rfilename == filename
                        && rhash.as_deref() == Some(expected.as_str())
                        && *rstatus == "deleted";
                    if !(path_ok && rel_ok && meta_ok) {
                        return Err(format!(
                            "索引行与回收批次记录不一致，拒绝永久删除（{}）",
                            path.display()
                        ));
                    }
                }
                None => {
                    return Err(format!("资产行缺失，拒绝永久删除（{}）", path.display()));
                }
            }
            out.push(PurgeItem {
                seq,
                asset_id,
                path,
                expected: Some(expected),
            });
        }
        out
    };

    // Phase 2: verified removal (quarantine → hash check → delete). A locked
    // or swapped file is skipped and reported; nothing is force-deleted.
    let mut removed: Vec<(i64, Option<i64>, PathBuf)> = Vec::new();
    let mut failures: Vec<String> = Vec::new();
    for item in items {
        match &item.expected {
            Some(expected) => match fileops::verified_remove(&item.path, expected) {
                Ok(()) => removed.push((item.seq, item.asset_id, item.path)),
                Err(e) if e.contains("文件不存在") => {
                    // Already gone; clean the stale row/journal entry.
                    removed.push((item.seq, item.asset_id, item.path));
                }
                Err(e) => failures.push(format!("{}：{e}", item.path.display())),
            },
            None => failures.push(format!("{}：缺少内容标识", item.path.display())),
        }
    }

    // Phase 3: one transaction removes rows for the files that are gone and
    // finalizes the batch only if nothing failed.
    let mut dirs: BTreeSet<PathBuf> = BTreeSet::new();
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    for (seq, asset_id, path) in &removed {
        if let Some(id) = asset_id {
            tx.execute(
                "UPDATE characters SET cover_asset_id = NULL WHERE cover_asset_id = ?1",
                [id],
            )
            .map_err(|e| e.to_string())?;
            let n = tx
                .execute("DELETE FROM assets WHERE id = ?1", [id])
                .map_err(|e| e.to_string())?;
            if n != 1 {
                return Err(format!("删除资产行影响行数异常（{n} != 1）"));
            }
        }
        tx.execute(
            "UPDATE op_items SET result = 'purged' WHERE op_id = ?1 AND seq = ?2",
            rusqlite::params![op_id, seq],
        )
        .map_err(|e| e.to_string())?;
        if let Some(parent) = path.parent() {
            dirs.insert(parent.to_path_buf());
        }
    }
    let remaining: i64 = tx
        .query_row(
            "SELECT COUNT(*) FROM op_items WHERE op_id = ?1 AND result = 'done'",
            [op_id],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if failures.is_empty() && remaining == 0 {
        tx.execute("DELETE FROM ops WHERE id = ?1", [op_id])
            .map_err(|e| e.to_string())?;
    } else {
        let err = format!(
            "部分文件无法删除（{} 项失败，剩余 {} 项），已删除其余项，可重试：{}",
            failures.len(),
            remaining,
            failures.join("；")
        );
        tx.execute(
            "UPDATE ops SET error = ?1 WHERE id = ?2",
            rusqlite::params![err, op_id],
        )
        .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())?;

    // Remove batch directories, deepest first, then try the shared root if empty.
    let mut sorted: Vec<PathBuf> = dirs.into_iter().collect();
    sorted.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
    for dir in sorted {
        let _ = std::fs::remove_dir(&dir);
        if dir.parent().map(|p| p == trash_root).unwrap_or(false) {
            let _ = std::fs::remove_dir(&trash_root);
        }
    }
    if failures.is_empty() {
        Ok(removed.len())
    } else {
        Err(format!(
            "部分文件无法删除（{} 项失败），其余 {} 项已删除，可重试：{}",
            failures.len(),
            removed.len(),
            failures.join("；")
        ))
    }
}

/// Validate that the op is a recycle op of the ACTIVE library (cross-library
/// IDs are refused for restore, purge and empty alike).
fn require_recycle_kind(conn: &Connection, op_id: &str, action: &str) -> Result<(), String> {
    let row: Option<(String, String, Option<i64>)> = conn
        .query_row(
            "SELECT kind, status, root_id FROM ops WHERE id = ?1",
            [op_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let (kind, status, root_id) = row.ok_or_else(|| "该批次不存在".to_string())?;
    if kind != fileops::KIND_RECYCLE || status == "undone" {
        return Err(format!("该操作不是有效的回收站批次，无法{action}"));
    }
    if matches!(
        status.as_str(),
        "planned" | "running" | "undoing" | "redoing"
    ) {
        return Err(format!("该批次尚未完成，无法{action}"));
    }
    let current = fileops::active_root_id(conn).ok_or_else(|| "当前没有激活的图库".to_string())?;
    match root_id {
        Some(rid) if rid == current => Ok(()),
        Some(_) => Err(format!("该批次属于其他图库，请先切换回原图库再{action}")),
        None => Err(format!("该旧批次无法确认所属图库，仅供查看，无法{action}")),
    }
}

fn get_root_path(conn: &Connection) -> Result<String, String> {
    conn.query_row(
        "SELECT path FROM roots WHERE enabled = 1 ORDER BY id ASC LIMIT 1",
        [],
        |r| r.get(0),
    )
    .map_err(|e| format!("图库根目录未初始化: {e}"))
}
