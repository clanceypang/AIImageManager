use std::collections::{HashMap, HashSet};
use std::path::Path;

use rusqlite::{Connection, OptionalExtension};
use tauri::State;

use crate::core::jobs::JobReporter;
use crate::core::{dup, fileops};
use crate::error::AppError;
use crate::AppState;

type PhashCache = Vec<(i64, u64, Option<String>)>;

#[derive(serde::Serialize)]
pub struct DupDetectResult {
    pub run_id: i64,
    pub kind: String,
    pub group_count: usize,
    pub asset_count: usize,
}

/// Run duplicate detection (`exact` or `near`), persist the result together
/// with a per-member snapshot (content hash, folder, rel path), and return a
/// summary. Runs on a blocking thread with `job://progress` (id
/// `dups-detect`) and cancellation.
#[tauri::command]
pub async fn dups_detect(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    kind: String,
    threshold: Option<i64>,
) -> Result<DupDetectResult, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || dups_detect_sync(&st, &kind, threshold))
        .await
        .map_err(|e| e.to_string())?
}

fn dups_detect_sync(
    state: &AppState,
    kind: &str,
    threshold: Option<i64>,
) -> Result<DupDetectResult, String> {
    let reporter = JobReporter::spawn(&state.jobs, "dups-detect");
    let progress = |done: usize, total: usize| {
        reporter.progress("hash", done as u64, total as u64, Some("计算 pHash…"));
    };
    let cancel = || reporter.cancelled();

    let result = (|| -> Result<DupDetectResult, String> {
        let root_id = state
            .readers
            .with(|conn| Ok(fileops::active_root_id(conn)))
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "当前没有激活的图库".to_string())?;
        let thr = (threshold.unwrap_or(6)).clamp(0, 64) as u32;
        // Heavy work (pHash decoding / pairwise comparison) runs WITHOUT the
        // writer lock: snapshot via the read pool, compute, then take the
        // writer briefly to persist the run and the guarded pHash cache.
        let (groups, cache): (Vec<dup::DupGroup>, PhashCache) = match kind {
            "exact" => (
                state
                    .readers
                    .with(dup::find_exact)
                    .map_err(|e| e.to_string())?,
                Vec::new(),
            ),
            "near" => {
                let inputs = state
                    .readers
                    .with(dup::load_near_inputs)
                    .map_err(|e| e.to_string())?;
                let computed = dup::compute_near(inputs, thr, Some(&progress), Some(&cancel))
                    .map_err(|e| e.to_string())?;
                (computed.groups, computed.cache)
            }
            other => return Err(format!("未知的查重类型: {other}")),
        };

        let conn = state.db.lock().map_err(|e| e.to_string())?;
        // If the active library switched while detection was running, discard
        // the stale result instead of writing it into the other library.
        let now_root = fileops::active_root_id(&conn);
        if now_root != Some(root_id) {
            return Err("图库已切换，本次查重结果已丢弃，请重新检测".into());
        }
        // Current rows snapshot for identity validation at commit time.
        let mut current: HashMap<i64, (String, String, Option<String>, String)> = HashMap::new();
        {
            let mut stmt = conn
                .prepare("SELECT id, folder, rel_path, content_hash, status FROM assets WHERE root_id = ?1")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([root_id], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        (
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, Option<String>>(3)?,
                            r.get::<_, String>(4)?,
                        ),
                    ))
                })
                .map_err(|e| e.to_string())?;
            for row in rows.flatten() {
                current.insert(row.0, row.1);
            }
        }

        let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        for (id, h, content_hash) in &cache {
            tx.execute(
                "UPDATE assets SET p_hash = ?1
                 WHERE id = ?2 AND status = 'active' AND content_hash IS ?3 AND root_id = ?4",
                rusqlite::params![*h as i64, *id, content_hash, root_id],
            )
            .map_err(|e| e.to_string())?;
        }

        // Build the validated membership first so stats match what is stored.
        let mut persisted: Vec<(&dup::DupGroup, Vec<&dup::DupAsset>)> = Vec::new();
        for group in &groups {
            let valid: Vec<&dup::DupAsset> = group
                .assets
                .iter()
                .filter(|a| match current.get(&a.asset_id) {
                    Some((folder, rel, hash, status)) => {
                        status == "active"
                            && *folder == a.folder
                            && *rel == a.rel_path
                            && *hash == a.content_hash
                    }
                    None => false,
                })
                .collect();
            if valid.len() >= 2 {
                persisted.push((group, valid));
            }
        }
        let group_count = persisted.len();
        let asset_count: usize = persisted.iter().map(|(_, v)| v.len()).sum();

        tx.execute(
            "INSERT INTO dup_runs (kind, params_json, stats_json, created_at, root_id)
             VALUES (?1, ?2, ?3, strftime('%s', 'now'), ?4)",
            rusqlite::params![
                kind,
                format!("{{\"threshold\":{}}}", threshold.unwrap_or(6)),
                format!("{{\"groups\":{},\"assets\":{}}}", group_count, asset_count),
                root_id
            ],
        )
        .map_err(|e| e.to_string())?;
        let run_id: i64 = tx.last_insert_rowid();

        for (group, valid) in &persisted {
            let keeper = valid
                .iter()
                .max_by_key(|a| (a.width * a.height, a.asset_id))
                .map(|a| a.asset_id);
            tx.execute(
                "INSERT INTO dup_groups (run_id, keeper_asset_id, ignored, kind, threshold)
                 VALUES (?1, ?2, 0, ?3, ?4)",
                rusqlite::params![run_id, keeper, kind, threshold.unwrap_or(6)],
            )
            .map_err(|e| e.to_string())?;
            let gid = tx.last_insert_rowid();
            for a in valid {
                tx.execute(
                    "INSERT OR IGNORE INTO dup_items
                        (group_id, asset_id, distance_bits, content_hash, folder, rel_path)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    rusqlite::params![
                        gid,
                        a.asset_id,
                        a.distance_bits,
                        a.content_hash,
                        a.folder,
                        a.rel_path
                    ],
                )
                .map_err(|e| e.to_string())?;
            }
            let _ = group;
        }
        tx.commit().map_err(|e| e.to_string())?;

        Ok(DupDetectResult {
            run_id,
            kind: kind.to_string(),
            group_count,
            asset_count,
        })
    })();

    match &result {
        Ok(r) => reporter.finish_ok(Some(&format!(
            "查重完成：{} 组 / {} 张",
            r.group_count, r.asset_count
        ))),
        Err(e) if e.contains("已取消") => reporter.finish_cancelled(),
        Err(e) => reporter.finish_err(e),
    }
    result
}

#[derive(serde::Serialize)]
pub struct DupRunDto {
    pub id: i64,
    pub kind: String,
    pub threshold: i64,
    pub created_at: i64,
}

#[derive(serde::Serialize)]
pub struct DupsListResult {
    pub run: Option<DupRunDto>,
    pub groups: Vec<dup::DupGroup>,
}

#[derive(Debug, Clone)]
struct GroupMember {
    asset_id: i64,
    filename: String,
    folder: String,
    width: i64,
    height: i64,
    size: i64,
    content_hash: Option<String>,
    rel_path: String,
    path: String,
    distance_bits: Option<i64>,
    snap_hash: Option<String>,
    snap_folder: Option<String>,
    snap_rel_path: Option<String>,
}

/// List the groups of the most recent duplicate run for the active library,
/// with run metadata and staleness flags. Groups whose current members no
/// longer match the detection snapshot are kept visible but flagged `stale`
/// so the UI can ask for re-detection; processing refuses them.
#[tauri::command(async)]
pub fn dups_list(state: State<'_, AppState>) -> Result<DupsListResult, String> {
    state
        .readers
        .with(|conn| {
            let root_id = fileops::active_root_id(conn)
                .ok_or_else(|| AppError::Other("当前没有激活的图库".into()))?;
            let run: Option<(i64, String, String, i64)> = conn
                .query_row(
                    "SELECT id, kind, params_json, created_at FROM dup_runs
                     WHERE root_id = ?1 ORDER BY id DESC LIMIT 1",
                    [root_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .ok();
            let Some((run_id, kind, params_json, created_at)) = run else {
                return Ok(DupsListResult {
                    run: None,
                    groups: Vec::new(),
                });
            };
            let threshold = serde_json::from_str::<serde_json::Value>(&params_json)
                .ok()
                .and_then(|v| v.get("threshold").and_then(|t| t.as_i64()))
                .unwrap_or(6);

            let group_rows: Vec<(i64, Option<i64>)> = {
                let mut stmt = conn.prepare(
                    "SELECT id, keeper_asset_id FROM dup_groups
                     WHERE run_id = ?1 AND ignored = 0 ORDER BY id",
                )?;
                let rows = stmt.query_map([run_id], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, Option<i64>>(1)?))
                })?;
                rows.filter_map(|r| r.ok()).collect()
            };

            let mut out = Vec::new();
            for (gid, keeper) in group_rows {
                let members = load_group_members(conn, gid, root_id).map_err(AppError::Other)?;
                if members.len() < 2 {
                    continue;
                }
                let mut stale_reason: Option<String> = None;
                for mb in &members {
                    match (&mb.snap_hash, &mb.snap_folder, &mb.snap_rel_path) {
                        (Some(sh), Some(sf), Some(sr)) => {
                            if mb.content_hash.as_deref() != Some(sh.as_str()) {
                                stale_reason.get_or_insert_with(|| {
                                    format!("{} 的内容已变化，请重新检测", mb.filename)
                                });
                            } else if *sf != mb.folder || *sr != mb.rel_path {
                                stale_reason.get_or_insert_with(|| {
                                    format!("{} 的位置已变化，请重新检测", mb.filename)
                                });
                            } else if !Path::new(&mb.path).exists() {
                                stale_reason.get_or_insert_with(|| {
                                    format!("{} 的文件缺失，请重新检测", mb.filename)
                                });
                            }
                        }
                        _ => {
                            stale_reason
                                .get_or_insert_with(|| "旧查重结果缺少内容快照，请重新检测".into());
                        }
                    }
                }
                let mut assets: Vec<dup::DupAsset> = members
                    .iter()
                    .map(|mb| dup::DupAsset {
                        asset_id: mb.asset_id,
                        filename: mb.filename.clone(),
                        folder: mb.folder.clone(),
                        width: mb.width,
                        height: mb.height,
                        size: mb.size,
                        content_hash: mb.content_hash.clone(),
                        distance_bits: mb.distance_bits,
                        is_keeper: keeper == Some(mb.asset_id),
                        rel_path: mb.rel_path.clone(),
                    })
                    .collect();
                let keeper = effective_keeper(&mut assets, keeper);
                out.push(dup::DupGroup {
                    id: gid,
                    run_id,
                    keeper_asset_id: keeper,
                    assets,
                    stale: stale_reason.is_some(),
                    stale_reason,
                });
            }
            Ok(DupsListResult {
                run: Some(DupRunDto {
                    id: run_id,
                    kind,
                    threshold,
                    created_at,
                }),
                groups: out,
            })
        })
        .map_err(|e| e.to_string())
}

#[derive(Debug, Clone)]
struct GroupInfo {
    run_id: i64,
    run_kind: String,
    group_kind: String,
    root_id: Option<i64>,
}

fn load_group_info(conn: &Connection, group_id: i64) -> Result<Option<GroupInfo>, String> {
    let row: Option<(i64, String, String, Option<i64>)> = conn
        .query_row(
            "SELECT g.run_id, r.kind, COALESCE(g.kind, r.kind), r.root_id
             FROM dup_groups g JOIN dup_runs r ON r.id = g.run_id
             WHERE g.id = ?1",
            [group_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    Ok(
        row.map(|(run_id, run_kind, group_kind, root_id)| GroupInfo {
            run_id,
            run_kind,
            group_kind,
            root_id,
        }),
    )
}

fn require_group_in_active_root(
    conn: &Connection,
    group_id: i64,
) -> Result<(GroupInfo, i64), String> {
    let info = load_group_info(conn, group_id)?.ok_or_else(|| "重复组不存在".to_string())?;
    let root = fileops::active_root_id(conn).ok_or_else(|| "当前没有激活的图库".to_string())?;
    if info.root_id != Some(root) {
        return Err("该重复组属于其他图库，当前图库无法操作".into());
    }
    Ok((info, root))
}

/// Ignore / un-ignore a duplicate group so it stops appearing in the list.
#[tauri::command(async)]
pub fn dups_set_ignored(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    group_id: i64,
    ignored: bool,
) -> Result<(), String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    require_group_in_active_root(&conn, group_id)?;
    let n = conn
        .execute(
            "UPDATE dup_groups SET ignored = ?1 WHERE id = ?2",
            rusqlite::params![if ignored { 1 } else { 0 }, group_id],
        )
        .map_err(|e| e.to_string())?;
    if n == 0 {
        return Err("重复组不存在".into());
    }
    Ok(())
}

/// Set which asset in a group is the keeper (the one kept on processing).
/// The asset must actually belong to the group and be active in this library.
#[tauri::command(async)]
pub fn dups_set_keeper(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    group_id: i64,
    asset_id: i64,
) -> Result<(), String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    let (_, root) = require_group_in_active_root(&conn, group_id)?;
    let ok: i64 = conn
        .query_row(
            "SELECT EXISTS(
                SELECT 1 FROM dup_items d JOIN assets a ON a.id = d.asset_id
                WHERE d.group_id = ?1 AND d.asset_id = ?2 AND a.status = 'active'
                  AND a.root_id = ?3
             )",
            rusqlite::params![group_id, asset_id, root],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if ok == 0 {
        return Err("该图片不属于此重复组或已不在当前图库中".into());
    }
    conn.execute(
        "UPDATE dup_groups SET keeper_asset_id = ?1 WHERE id = ?2",
        rusqlite::params![asset_id, group_id],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

#[derive(serde::Serialize)]
pub struct DupProcessResult {
    pub op_id: String,
    pub recycled: usize,
    pub skipped: usize,
    #[serde(default)]
    pub messages: Vec<String>,
}

/// Move every non-keeper asset in the given exact-duplicate groups into
/// `_aim_public_trash` via the unified fileops engine (journaled, undoable).
///
/// Safety rules (docs/10 P0.2/P0.4):
/// - only exact duplicates inside ONE confirmed person directory may be
///   cleaned automatically; cross-person identical content is kept twice for
///   the user to decide; near-duplicates are review-only;
/// - the group must belong to the active library's latest detection run and
///   every member must still match its snapshot (content hash, folder,
///   relative path, live bytes) — stale groups are refused with "请重新检测";
/// - members carrying unique annotations (rating/tags/favorites/cover/
///   feedback/organizing decisions) are never auto-cleaned.
#[tauri::command]
pub async fn dups_process(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    group_ids: Vec<i64>,
) -> Result<DupProcessResult, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        let root = fileops::active_root(&conn)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "当前没有激活的图库".to_string())?;
        let latest_run: Option<i64> = conn
            .query_row(
                "SELECT id FROM dup_runs WHERE root_id = ?1 ORDER BY id DESC LIMIT 1",
                [root.id],
                |r| r.get(0),
            )
            .ok();
        let Some(latest_run) = latest_run else {
            return Err("尚未进行查重，请先检测".into());
        };

        let mut asset_ids: Vec<i64> = Vec::new();
        let mut skipped = 0usize;
        let mut messages: Vec<String> = Vec::new();
        let mut seen_groups: HashSet<i64> = HashSet::new();

        for gid in group_ids {
            if !seen_groups.insert(gid) {
                continue;
            }
            let info = load_group_info(&conn, gid)?.ok_or_else(|| "重复组不存在".to_string())?;
            if info.root_id != Some(root.id) {
                return Err("该重复组属于其他图库，当前图库无法处理".into());
            }
            if info.run_id != latest_run {
                return Err("查重结果已过期，请重新检测".into());
            }
            if info.group_kind == "near" || info.run_kind == "near" {
                return Err("相似图仅供复核，禁止按相似度自动清理；请人工逐张处理".into());
            }
            let keeper: Option<i64> = conn
                .query_row(
                    "SELECT keeper_asset_id FROM dup_groups WHERE id = ?1",
                    [gid],
                    |r| r.get(0),
                )
                .ok()
                .flatten();
            let members = load_group_members(&conn, gid, root.id)?;
            if members.len() < 2 {
                continue;
            }
            // --- validate every member against the detection snapshot ---
            for mb in &members {
                let Some(snap_hash) = mb.snap_hash.as_deref() else {
                    return Err(format!(
                        "查重结果已过期（{} 缺少快照），请重新检测",
                        mb.filename
                    ));
                };
                if mb.content_hash.as_deref() != Some(snap_hash) {
                    return Err(format!(
                        "查重结果已过期（{} 内容已变化），请重新检测",
                        mb.filename
                    ));
                }
                if mb.snap_folder.as_deref() != Some(mb.folder.as_str())
                    || mb.snap_rel_path.as_deref() != Some(mb.rel_path.as_str())
                {
                    return Err(format!(
                        "查重结果已过期（{} 的位置已变化），请重新检测",
                        mb.filename
                    ));
                }
                if !Path::new(&mb.path).exists() {
                    return Err(format!(
                        "查重结果已过期（{} 文件缺失），请重新检测",
                        mb.filename
                    ));
                }
                if let Err(reason) = fileops::verify_file_content(Path::new(&mb.path), snap_hash) {
                    return Err(format!(
                        "查重结果已过期（{}：{reason}），请重新检测",
                        mb.filename
                    ));
                }
            }
            // --- cross-person identical content: keep both, user decides ---
            let folders: HashSet<&str> = members.iter().map(|m| m.folder.as_str()).collect();
            if folders.len() > 1 {
                skipped += members.len().saturating_sub(1);
                messages.push(format!(
                    "组内图片分布在多个目录（{}），内容相同但保留两份，请人工裁决",
                    folders.into_iter().collect::<Vec<_>>().join("、")
                ));
                continue;
            }
            let folder = members[0].folder.as_str();
            if folder.is_empty() || folder == "未命名" || folder.starts_with('_') {
                skipped += members.len().saturating_sub(1);
                messages.push("非人物目录（未命名）中的完全重复不自动清理，请人工裁决".to_string());
                continue;
            }
            let mut assets: Vec<dup::DupAsset> = members
                .iter()
                .map(|mb| dup::DupAsset {
                    asset_id: mb.asset_id,
                    filename: mb.filename.clone(),
                    folder: mb.folder.clone(),
                    width: mb.width,
                    height: mb.height,
                    size: mb.size,
                    content_hash: mb.content_hash.clone(),
                    distance_bits: mb.distance_bits,
                    is_keeper: keeper == Some(mb.asset_id),
                    rel_path: mb.rel_path.clone(),
                })
                .collect();
            effective_keeper(&mut assets, keeper);
            let non_keepers: Vec<&dup::DupAsset> = assets.iter().filter(|a| !a.is_keeper).collect();
            if non_keepers.is_empty() {
                continue;
            }
            // --- unique annotations on a removable copy block auto-cleanup ---
            let mut annotated = false;
            for a in &non_keepers {
                if let Some(ann) = fileops::asset_unique_annotation_reason(&conn, a.asset_id) {
                    annotated = true;
                    messages.push(format!(
                        "{} 带有独有标注（{ann}），该组未自动清理，请人工裁决",
                        a.filename
                    ));
                }
            }
            if annotated {
                skipped += non_keepers.len();
                continue;
            }
            // Keeper is verified above and by construction excluded from the
            // delete set; every non-keeper was verified live just now.
            for a in &non_keepers {
                asset_ids.push(a.asset_id);
            }
        }

        if asset_ids.is_empty() {
            return Ok(DupProcessResult {
                op_id: String::new(),
                recycled: 0,
                skipped,
                messages,
            });
        }

        let outcome = fileops::recycle_assets(&conn, &root.path, &asset_ids, "dup")
            .map_err(|e| e.to_string())?;
        skipped += outcome.skipped + outcome.failed;
        messages.extend(outcome.errors.iter().cloned());
        if outcome.moved == 0 && !outcome.errors.is_empty() {
            return Err(outcome.errors.join("；"));
        }
        Ok(DupProcessResult {
            op_id: outcome.op_id,
            recycled: outcome.moved,
            skipped,
            messages,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Resolve the effective keeper for display/processing: the stored keeper
/// when it is still an active member, otherwise the largest remaining image.
fn effective_keeper(assets: &mut [dup::DupAsset], keeper: Option<i64>) -> Option<i64> {
    if assets.iter().any(|a| a.is_keeper) {
        return keeper;
    }
    let best = assets
        .iter()
        .max_by_key(|a| (a.width * a.height, a.asset_id))
        .map(|a| a.asset_id)?;
    for a in assets.iter_mut() {
        a.is_keeper = a.asset_id == best;
    }
    Some(best)
}

fn load_group_members(
    conn: &Connection,
    group_id: i64,
    root_id: i64,
) -> Result<Vec<GroupMember>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT a.id, a.filename, a.folder, a.width, a.height, a.size, a.content_hash,
                    a.rel_path, a.path, d.distance_bits, d.content_hash, d.folder, d.rel_path
             FROM dup_items d
             JOIN assets a ON a.id = d.asset_id
             WHERE d.group_id = ?1 AND a.status = 'active' AND a.root_id = ?2
             ORDER BY a.filename",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(rusqlite::params![group_id, root_id], |r| {
            Ok(GroupMember {
                asset_id: r.get(0)?,
                filename: r.get(1)?,
                folder: r.get(2)?,
                width: r.get(3)?,
                height: r.get(4)?,
                size: r.get(5)?,
                content_hash: r.get(6)?,
                rel_path: r.get(7)?,
                path: r.get(8)?,
                distance_bits: r.get(9)?,
                snap_hash: r.get(10)?,
                snap_folder: r.get(11)?,
                snap_rel_path: r.get(12)?,
            })
        })
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| e.to_string())?);
    }
    Ok(out)
}
