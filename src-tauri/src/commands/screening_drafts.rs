//! Single-scope screening draft & resume persistence (docs/22 V3-07).
//!
//! Strictly reuses migration 017 tables (`screening_drafts` + `screening_draft_items`):
//! - scoped by `(active_root_id, scope_key)` so libraries & characters never leak;
//! - optimistic concurrency via `expected_version` -> `VERSION_CONFLICT` prevents
//!   stale responses/saves from clobbering newer drafts;
//! - every item stores a 5-tuple identity snapshot (`asset_id`, `content_hash`,
//!   `rel_path`, `size`, `mtime`) so external deletes, renames, out-of-scope moves,
//!   and in-place content replacements are classified deterministically without
//!   ever mis-pointing to another image.

use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};
use tauri::State;

use crate::core::fileops;
use crate::AppState;

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub struct ScreeningDraftItemInput {
    pub asset_id: i64,
    #[serde(default)]
    pub content_hash: Option<String>,
    #[serde(default)]
    pub rel_path: String,
    #[serde(default)]
    pub filename: String,
    #[serde(default)]
    pub size: i64,
    #[serde(default)]
    pub mtime: i64,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct ScreeningDraftSaveInput {
    pub scope_key: String,
    pub character_name: String,
    pub filter_scope: String,
    #[serde(default)]
    pub expected_version: Option<i64>,
    #[serde(default)]
    pub current: Option<ScreeningDraftItemInput>,
    #[serde(default)]
    pub anchor_asset_id: Option<i64>,
    #[serde(default)]
    pub scroll_top: i64,
    #[serde(default)]
    pub loaded_count: i64,
    #[serde(default)]
    pub total_snapshot: i64,
    #[serde(default)]
    pub items: Vec<ScreeningDraftItemInput>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ScreeningDraftSaveResult {
    pub root_id: i64,
    pub scope_key: String,
    pub version: i64,
    pub saved_count: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ScreeningDraftIssue {
    pub asset_id: i64,
    pub filename: String,
    pub rel_path: String,
    pub kind: String,
    pub message: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ScreeningDraftLoadResult {
    pub root_id: i64,
    pub scope_key: String,
    pub found: bool,
    pub version: i64,
    pub valid_picked_ids: Vec<i64>,
    pub resolved_current_id: Option<i64>,
    pub resolved_current_index: Option<i64>,
    pub recommended_limit: i64,
    pub anchor_asset_id: Option<i64>,
    pub scroll_top: i64,
    pub updated_at: Option<i64>,
    pub issues: Vec<ScreeningDraftIssue>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ScreeningDraftSummaryDto {
    pub root_id: i64,
    pub scope_key: String,
    pub character_name: String,
    pub filter_scope: String,
    pub picked_count: i64,
    pub updated_at: i64,
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn valid_filter_scope(scope: &str) -> bool {
    matches!(scope, "all" | "favorite" | "rating4")
}

struct LiveAssetRow {
    root_id: i64,
    folder: String,
    rel_path: String,
    filename: String,
    content_hash: Option<String>,
    status: String,
    favorite: i64,
    rating: i64,
}

fn load_live_asset(conn: &Connection, asset_id: i64) -> rusqlite::Result<Option<LiveAssetRow>> {
    conn.query_row(
        "SELECT root_id, folder, rel_path, filename, content_hash, status, favorite, rating
         FROM assets WHERE id = ?1",
        [asset_id],
        |r| {
            Ok(LiveAssetRow {
                root_id: r.get(0)?,
                folder: r.get(1)?,
                rel_path: r.get(2)?,
                filename: r.get(3)?,
                content_hash: r.get(4)?,
                status: r.get(5)?,
                favorite: r.get(6)?,
                rating: r.get(7)?,
            })
        },
    )
    .optional()
}

fn matches_scope_filter(row: &LiveAssetRow, character_name: &str, filter_scope: &str) -> bool {
    if row.folder != character_name {
        return false;
    }
    match filter_scope {
        "favorite" => row.favorite == 1,
        "rating4" => row.rating >= 4,
        _ => true,
    }
}

enum Classified {
    Valid,
    Relocated(ScreeningDraftIssue),
    Excluded(ScreeningDraftIssue),
}

#[allow(clippy::too_many_arguments)]
fn classify_snapshot(
    conn: &Connection,
    root_id: i64,
    character_name: &str,
    filter_scope: &str,
    asset_id: i64,
    snap_hash: Option<&str>,
    snap_rel_path: &str,
    snap_filename: &str,
) -> rusqlite::Result<Classified> {
    let display_name = if !snap_filename.trim().is_empty() {
        snap_filename.to_string()
    } else if !snap_rel_path.trim().is_empty() {
        snap_rel_path
            .rsplit('/')
            .next()
            .unwrap_or(snap_rel_path)
            .to_string()
    } else {
        format!("#{asset_id}")
    };

    let Some(live) = load_live_asset(conn, asset_id)? else {
        return Ok(Classified::Excluded(ScreeningDraftIssue {
            asset_id,
            filename: display_name.clone(),
            rel_path: snap_rel_path.to_string(),
            kind: "missing".into(),
            message: format!("{display_name} 已缺失或被移除，已从本轮待确认草稿移出"),
        }));
    };

    if live.root_id != root_id || live.status != "active" {
        return Ok(Classified::Excluded(ScreeningDraftIssue {
            asset_id,
            filename: display_name.clone(),
            rel_path: snap_rel_path.to_string(),
            kind: "missing".into(),
            message: format!("{display_name} 已缺失或已移入回收站，已从本轮待确认草稿移出"),
        }));
    }

    if let Some(expected) = snap_hash.map(str::trim).filter(|s| !s.is_empty()) {
        if live.content_hash.as_deref() != Some(expected) {
            return Ok(Classified::Excluded(ScreeningDraftIssue {
                asset_id,
                filename: live.filename.clone(),
                rel_path: live.rel_path.clone(),
                kind: "content_changed".into(),
                message: format!(
                    "{} 原文件内容已被外部替换，已取消自动勾选以免错指，请重新确认",
                    live.filename
                ),
            }));
        }
    }

    if !matches_scope_filter(&live, character_name, filter_scope) {
        return Ok(Classified::Excluded(ScreeningDraftIssue {
            asset_id,
            filename: live.filename.clone(),
            rel_path: live.rel_path.clone(),
            kind: "moved_out_of_scope".into(),
            message: format!(
                "{} 已移出当前筛选范围（现位于「{}」），已从本轮待确认草稿移出",
                live.filename, live.folder
            ),
        }));
    }

    let norm_snap = snap_rel_path.replace('\\', "/");
    let norm_live = live.rel_path.replace('\\', "/");
    if !norm_snap.is_empty() && !norm_snap.eq_ignore_ascii_case(&norm_live) {
        return Ok(Classified::Relocated(ScreeningDraftIssue {
            asset_id,
            filename: live.filename.clone(),
            rel_path: live.rel_path.clone(),
            kind: "relocated".into(),
            message: format!(
                "{display_name} 已改名为 {}，已自动跟随保留勾选",
                live.filename
            ),
        }));
    }

    Ok(Classified::Valid)
}

/// Compute 0-based index of `asset_id` in the exact stable screening order:
/// `ORDER BY a.folder ASC, a.filename ASC, a.id ASC` (within the single character + scope).
fn index_in_scope(
    conn: &Connection,
    root_id: i64,
    character_name: &str,
    filter_scope: &str,
    asset_id: i64,
) -> rusqlite::Result<Option<i64>> {
    let Some(target_filename): Option<String> = conn
        .query_row(
            "SELECT filename FROM assets WHERE id = ?1 AND root_id = ?2 AND status = 'active' AND folder = ?3",
            params![asset_id, root_id, character_name],
            |r| r.get(0),
        )
        .optional()?
    else {
        return Ok(None);
    };

    let extra = match filter_scope {
        "favorite" => " AND favorite = 1",
        "rating4" => " AND rating >= 4",
        _ => "",
    };
    let sql = format!(
        "SELECT COUNT(*) FROM assets
         WHERE root_id = ?1 AND status = 'active' AND folder = ?2{extra}
           AND (filename < ?3 OR (filename = ?3 AND id < ?4))"
    );
    let idx: i64 = conn.query_row(
        &sql,
        params![root_id, character_name, target_filename, asset_id],
        |r| r.get(0),
    )?;
    Ok(Some(idx))
}

/// Save (upsert) a single-scope screening draft with optimistic concurrency
/// (`expected_version`). Never modifies `assets`, `asset_keeps`, or disk files.
#[tauri::command(async)]
pub fn screening_draft_save(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    input: ScreeningDraftSaveInput,
) -> Result<ScreeningDraftSaveResult, String> {
    let scope_key = input.scope_key.trim().to_string();
    let character_name = input.character_name.trim().to_string();
    let filter_scope = input.filter_scope.trim().to_string();
    if scope_key.is_empty() {
        return Err("scope_key 不能为空".into());
    }
    if character_name.is_empty() {
        return Err("character_name 不能为空".into());
    }
    if !valid_filter_scope(&filter_scope) {
        return Err(format!("不支持的筛选范围：{filter_scope}"));
    }

    let mut seen = HashSet::new();
    let mut deduped: Vec<ScreeningDraftItemInput> = Vec::with_capacity(input.items.len());
    for item in input.items {
        if seen.insert(item.asset_id) {
            deduped.push(item);
        }
    }

    let mut conn = state.db.lock().map_err(|e| e.to_string())?;
    let root_id = fileops::active_root_id(&conn).ok_or_else(|| "当前没有激活的图库".to_string())?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;

    let existing: Option<(i64, i64)> = tx
        .query_row(
            "SELECT id, version FROM screening_drafts WHERE root_id = ?1 AND scope_key = ?2",
            params![root_id, scope_key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;

    let now = unix_now();
    let cur_id = input.current.as_ref().map(|c| c.asset_id);
    let cur_hash = input
        .current
        .as_ref()
        .and_then(|c| c.content_hash.as_deref());
    let cur_rel = input.current.as_ref().map(|c| c.rel_path.as_str());
    let cur_file = input.current.as_ref().map(|c| c.filename.as_str());
    let scroll_top = input.scroll_top.max(0);
    let loaded_count = input.loaded_count.clamp(100, 1000);
    let total_snapshot = input.total_snapshot.max(0);

    let (draft_id, next_version) = match existing {
        Some((id, existing_ver)) => {
            if input.expected_version != Some(existing_ver) {
                return Err(format!(
                    "VERSION_CONFLICT: 草稿已被更新（当前版本 {existing_ver}），请刷新后再保存"
                ));
            }
            let nv = existing_ver + 1;
            tx.execute(
                "UPDATE screening_drafts
                 SET character_name = ?1,
                     filter_scope = ?2,
                     version = ?3,
                     current_asset_id = ?4,
                     current_content_hash = ?5,
                     current_rel_path = ?6,
                     current_filename = ?7,
                     anchor_asset_id = ?8,
                     scroll_top = ?9,
                     loaded_count = ?10,
                     total_snapshot = ?11,
                     updated_at = ?12
                 WHERE id = ?13",
                params![
                    character_name,
                    filter_scope,
                    nv,
                    cur_id,
                    cur_hash,
                    cur_rel,
                    cur_file,
                    input.anchor_asset_id,
                    scroll_top,
                    loaded_count,
                    total_snapshot,
                    now,
                    id
                ],
            )
            .map_err(|e| e.to_string())?;
            (id, nv)
        }
        None => {
            if let Some(exp) = input.expected_version {
                if exp > 0 {
                    return Err(
                        "VERSION_CONFLICT: 原草稿已清空或不存在，请刷新后再保存".to_string()
                    );
                }
            }
            tx.execute(
                "INSERT INTO screening_drafts
                    (root_id, scope_key, character_name, filter_scope, version,
                     current_asset_id, current_content_hash, current_rel_path, current_filename,
                     anchor_asset_id, scroll_top, loaded_count, total_snapshot, updated_at)
                 VALUES (?1, ?2, ?3, ?4, 1, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                params![
                    root_id,
                    scope_key,
                    character_name,
                    filter_scope,
                    cur_id,
                    cur_hash,
                    cur_rel,
                    cur_file,
                    input.anchor_asset_id,
                    scroll_top,
                    loaded_count,
                    total_snapshot,
                    now
                ],
            )
            .map_err(|e| e.to_string())?;
            (tx.last_insert_rowid(), 1i64)
        }
    };

    tx.execute(
        "DELETE FROM screening_draft_items WHERE draft_id = ?1",
        [draft_id],
    )
    .map_err(|e| e.to_string())?;

    {
        let mut stmt = tx
            .prepare(
                "INSERT INTO screening_draft_items
                    (draft_id, asset_id, seq, content_hash, rel_path, filename,
                     file_size, file_mtime, picked_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )
            .map_err(|e| e.to_string())?;
        for (idx, item) in deduped.iter().enumerate() {
            stmt.execute(params![
                draft_id,
                item.asset_id,
                idx as i64,
                item.content_hash,
                item.rel_path,
                item.filename,
                item.size,
                item.mtime,
                now
            ])
            .map_err(|e| e.to_string())?;
        }
    }

    tx.commit().map_err(|e| e.to_string())?;

    Ok(ScreeningDraftSaveResult {
        root_id,
        scope_key,
        version: next_version,
        saved_count: deduped.len() as i64,
        updated_at: now,
    })
}

/// Load & reconcile a single-scope screening draft against live `assets` rows
/// in the currently active library (read pool).
#[tauri::command(async)]
pub fn screening_draft_load(
    state: State<'_, AppState>,
    scope_key: String,
) -> Result<ScreeningDraftLoadResult, String> {
    let scope_key = scope_key.trim().to_string();
    state
        .readers
        .with(|conn| {
            let Some(root_id) = fileops::active_root_id(conn) else {
                return Ok(ScreeningDraftLoadResult {
                    root_id: 0,
                    scope_key: scope_key.clone(),
                    found: false,
                    version: 0,
                    valid_picked_ids: Vec::new(),
                    resolved_current_id: None,
                    resolved_current_index: None,
                    recommended_limit: 100,
                    anchor_asset_id: None,
                    scroll_top: 0,
                    updated_at: None,
                    issues: Vec::new(),
                });
            };

            let draft_row = conn
                .query_row(
                    "SELECT id, character_name, filter_scope, version,
                            current_asset_id, current_content_hash, current_rel_path, current_filename,
                            anchor_asset_id, scroll_top, loaded_count, updated_at
                     FROM screening_drafts
                     WHERE root_id = ?1 AND scope_key = ?2",
                    params![root_id, scope_key],
                    |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, i64>(3)?,
                            r.get::<_, Option<i64>>(4)?,
                            r.get::<_, Option<String>>(5)?,
                            r.get::<_, Option<String>>(6)?,
                            r.get::<_, Option<String>>(7)?,
                            r.get::<_, Option<i64>>(8)?,
                            r.get::<_, i64>(9)?,
                            r.get::<_, i64>(10)?,
                            r.get::<_, i64>(11)?,
                        ))
                    },
                )
                .optional()?;

            let Some((
                draft_id,
                character_name,
                filter_scope,
                version,
                cur_id,
                cur_hash,
                cur_rel,
                cur_file,
                anchor_id,
                scroll_top,
                loaded_count,
                updated_at,
            )) = draft_row
            else {
                return Ok(ScreeningDraftLoadResult {
                    root_id,
                    scope_key: scope_key.clone(),
                    found: false,
                    version: 0,
                    valid_picked_ids: Vec::new(),
                    resolved_current_id: None,
                    resolved_current_index: None,
                    recommended_limit: 100,
                    anchor_asset_id: None,
                    scroll_top: 0,
                    updated_at: None,
                    issues: Vec::new(),
                });
            };

            let mut item_stmt = conn.prepare(
                "SELECT asset_id, content_hash, rel_path, filename
                 FROM screening_draft_items
                 WHERE draft_id = ?1
                 ORDER BY seq ASC",
            )?;
            let item_rows = item_stmt
                .query_map([draft_id], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;

            let mut valid_picked_ids: Vec<i64> = Vec::new();
            let mut issues: Vec<ScreeningDraftIssue> = Vec::new();
            let mut seen_issue_assets: HashSet<i64> = HashSet::new();

            for (asset_id, snap_hash, snap_rel, snap_file) in item_rows {
                match classify_snapshot(
                    conn,
                    root_id,
                    &character_name,
                    &filter_scope,
                    asset_id,
                    snap_hash.as_deref(),
                    &snap_rel,
                    &snap_file,
                )? {
                    Classified::Valid => valid_picked_ids.push(asset_id),
                    Classified::Relocated(issue) => {
                        valid_picked_ids.push(asset_id);
                        seen_issue_assets.insert(asset_id);
                        issues.push(issue);
                    }
                    Classified::Excluded(issue) => {
                        seen_issue_assets.insert(asset_id);
                        issues.push(issue);
                    }
                }
            }

            let mut resolved_current_id: Option<i64> = None;
            if let Some(cid) = cur_id {
                match classify_snapshot(
                    conn,
                    root_id,
                    &character_name,
                    &filter_scope,
                    cid,
                    cur_hash.as_deref(),
                    cur_rel.as_deref().unwrap_or(""),
                    cur_file.as_deref().unwrap_or(""),
                )? {
                    Classified::Valid => resolved_current_id = Some(cid),
                    Classified::Relocated(issue) => {
                        resolved_current_id = Some(cid);
                        if seen_issue_assets.insert(cid) {
                            issues.push(issue);
                        }
                    }
                    Classified::Excluded(issue) => {
                        if seen_issue_assets.insert(cid) {
                            issues.push(issue);
                        }
                    }
                }
            }

            let resolved_current_index = match resolved_current_id {
                Some(cid) => index_in_scope(conn, root_id, &character_name, &filter_scope, cid)?,
                None => None,
            };

            let mut max_needed_index = resolved_current_index.unwrap_or(0);
            for &pid in &valid_picked_ids {
                if let Some(idx) = index_in_scope(conn, root_id, &character_name, &filter_scope, pid)? {
                    if idx > max_needed_index {
                        max_needed_index = idx;
                    }
                }
            }

            let page_rounded = ((max_needed_index + 1 + 99) / 100) * 100;
            let recommended_limit = page_rounded
                .max(loaded_count.clamp(100, 1000))
                .clamp(100, 1000);

            let resolved_anchor = match anchor_id {
                Some(aid) => {
                    if let Some(live) = load_live_asset(conn, aid)? {
                        if live.root_id == root_id
                            && live.status == "active"
                            && matches_scope_filter(&live, &character_name, &filter_scope)
                        {
                            Some(aid)
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                }
                None => None,
            };

            Ok(ScreeningDraftLoadResult {
                root_id,
                scope_key: scope_key.clone(),
                found: true,
                version,
                valid_picked_ids,
                resolved_current_id,
                resolved_current_index,
                recommended_limit,
                anchor_asset_id: resolved_anchor,
                scroll_top,
                updated_at: Some(updated_at),
                issues,
            })
        })
        .map_err(|e| e.to_string())
}

/// Clear a single-scope screening draft for the currently active library.
#[tauri::command(async)]
pub fn screening_draft_clear(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    scope_key: String,
) -> Result<bool, String> {
    let scope_key = scope_key.trim().to_string();
    if scope_key.is_empty() {
        return Ok(false);
    }
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    let Some(root_id) = fileops::active_root_id(&conn) else {
        return Ok(false);
    };
    let n = conn
        .execute(
            "DELETE FROM screening_drafts WHERE root_id = ?1 AND scope_key = ?2",
            params![root_id, scope_key],
        )
        .map_err(|e| e.to_string())?;
    Ok(n > 0)
}

/// Read-only list of saved screening drafts in the currently active library
/// (for showing "有未完续筛" indicators on character entry views).
#[tauri::command(async)]
pub fn screening_drafts_summary(
    state: State<'_, AppState>,
) -> Result<Vec<ScreeningDraftSummaryDto>, String> {
    state
        .readers
        .with(|conn| {
            let Some(root_id) = fileops::active_root_id(conn) else {
                return Ok(Vec::new());
            };
            let mut stmt = conn.prepare(
                "SELECT d.id, d.scope_key, d.character_name, d.filter_scope, d.updated_at,
                        (SELECT COUNT(*) FROM screening_draft_items i WHERE i.draft_id = d.id) AS picked_count
                 FROM screening_drafts d
                 WHERE d.root_id = ?1
                 ORDER BY d.updated_at DESC",
            )?;
            let mut out = Vec::new();
            let mut seen_chars: HashMap<String, bool> = HashMap::new();
            let rows = stmt.query_map([root_id], |r| {
                Ok(ScreeningDraftSummaryDto {
                    root_id,
                    scope_key: r.get(1)?,
                    character_name: r.get(2)?,
                    filter_scope: r.get(3)?,
                    updated_at: r.get(4)?,
                    picked_count: r.get(5)?,
                })
            })?;
            for row in rows {
                let item = row?;
                seen_chars.entry(item.scope_key.clone()).or_insert(true);
                out.push(item);
            }
            Ok(out)
        })
        .map_err(|e| e.to_string())
}
