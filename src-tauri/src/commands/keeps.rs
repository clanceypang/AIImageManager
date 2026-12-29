//! Ordinary keep ("普通保留") persistence commands (docs/22 V3-05 / V3-06).
//!
//! Strictly decoupled from `assets.favorite` (D2):
//! - confirming keeps writes only to `keep_batches` + `asset_keeps` and NEVER
//!   sets `assets.favorite` or touches original files on disk;
//! - favoriting an asset calls `upsert_keep_in_tx` inside the same transaction
//!   so favorited images automatically gain keep protection;
//! - unfavoriting NEVER revokes `asset_keeps`;
//! - explicit `keeps_revoke` soft-revokes `asset_keeps` (`status = 'revoked'`)
//!   without touching `assets.favorite` or files on disk.

use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, OptionalExtension, Transaction};
use tauri::State;

use crate::core::fileops;
use crate::AppState;

#[derive(Debug, Clone, serde::Deserialize)]
pub struct KeepAssetInput {
    pub asset_id: i64,
    #[serde(default)]
    pub expected_hash: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct KeepRejectedItem {
    pub asset_id: i64,
    pub reason: String,
    pub message: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct KeepConfirmResult {
    pub root_id: i64,
    pub batch_id: String,
    pub requested: i64,
    pub effective_total: i64,
    pub newly_kept: i64,
    pub already_kept: i64,
    pub rejected: Vec<KeepRejectedItem>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct KeepRevokeResult {
    pub root_id: i64,
    pub requested: i64,
    pub revoked: i64,
    pub still_favorited_ids: Vec<i64>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct KeepSummaryDto {
    pub root_id: i64,
    pub active_kept_count: i64,
    pub active_favorite_count: i64,
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub(crate) struct AssetSnapshotRow {
    pub root_id: i64,
    pub status: String,
    pub content_hash: Option<String>,
    pub rel_path: String,
    pub size: i64,
    pub mtime: i64,
}

fn load_asset_snapshot(
    tx: &Transaction<'_>,
    asset_id: i64,
) -> Result<Option<AssetSnapshotRow>, String> {
    tx.query_row(
        "SELECT root_id, status, content_hash, rel_path, size, mtime FROM assets WHERE id = ?1",
        [asset_id],
        |r| {
            Ok(AssetSnapshotRow {
                root_id: r.get(0)?,
                status: r.get(1)?,
                content_hash: r.get(2)?,
                rel_path: r.get(3)?,
                size: r.get(4)?,
                mtime: r.get(5)?,
            })
        },
    )
    .optional()
    .map_err(|e| e.to_string())
}

/// Upsert one active `asset_keeps` row inside an existing write transaction.
/// Returns `Ok(true)` if the asset transitioned into active keep (`newly_kept`),
/// or `Ok(false)` if it was already actively kept (`already_kept`).
pub(crate) fn upsert_keep_in_tx(
    tx: &Transaction<'_>,
    root_id: i64,
    asset_id: i64,
    source: &str,
    batch_id: Option<&str>,
    snap: &AssetSnapshotRow,
    now: i64,
) -> Result<bool, String> {
    let existing: Option<(String, String, i64)> = tx
        .query_row(
            "SELECT status, source, kept_at FROM asset_keeps WHERE root_id = ?1 AND asset_id = ?2",
            params![root_id, asset_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;

    match existing {
        Some((status, existing_source, existing_kept_at)) if status == "active" => {
            // Preserve existing 'screening' source when favoriting an already-kept image.
            let next_source = if source == "favorite" && existing_source == "screening" {
                "screening"
            } else {
                source
            };
            let next_batch = batch_id.map(str::to_string);
            tx.execute(
                "UPDATE asset_keeps
                 SET source = ?1,
                     content_hash = ?2,
                     rel_path = ?3,
                     file_size = ?4,
                     file_mtime = ?5,
                     last_batch_id = COALESCE(?6, last_batch_id),
                     kept_at = ?7,
                     revoked_at = NULL,
                     updated_at = ?8
                 WHERE root_id = ?9 AND asset_id = ?10",
                params![
                    next_source,
                    snap.content_hash,
                    snap.rel_path,
                    snap.size,
                    snap.mtime,
                    next_batch,
                    existing_kept_at,
                    now,
                    root_id,
                    asset_id
                ],
            )
            .map_err(|e| e.to_string())?;
            Ok(false)
        }
        Some(_) => {
            tx.execute(
                "UPDATE asset_keeps
                 SET status = 'active',
                     source = ?1,
                     content_hash = ?2,
                     rel_path = ?3,
                     file_size = ?4,
                     file_mtime = ?5,
                     last_batch_id = ?6,
                     kept_at = ?7,
                     revoked_at = NULL,
                     updated_at = ?7
                 WHERE root_id = ?8 AND asset_id = ?9",
                params![
                    source,
                    snap.content_hash,
                    snap.rel_path,
                    snap.size,
                    snap.mtime,
                    batch_id,
                    now,
                    root_id,
                    asset_id
                ],
            )
            .map_err(|e| e.to_string())?;
            Ok(true)
        }
        None => {
            tx.execute(
                "INSERT INTO asset_keeps
                    (root_id, asset_id, status, source, content_hash, rel_path,
                     file_size, file_mtime, last_batch_id, kept_at, revoked_at, updated_at)
                 VALUES (?1, ?2, 'active', ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL, ?9)",
                params![
                    root_id,
                    asset_id,
                    source,
                    snap.content_hash,
                    snap.rel_path,
                    snap.size,
                    snap.mtime,
                    batch_id,
                    now
                ],
            )
            .map_err(|e| e.to_string())?;
            Ok(true)
        }
    }
}

/// Ensure keep protection exists for an asset that was just favorited inside
/// an existing write transaction.
pub(crate) fn ensure_keep_for_favorite_in_tx(
    tx: &Transaction<'_>,
    root_id: i64,
    asset_id: i64,
    now: i64,
) -> Result<(), String> {
    let snap =
        load_asset_snapshot(tx, asset_id)?.ok_or_else(|| format!("图片不存在（id={asset_id}）"))?;
    if snap.root_id != root_id {
        return Err(format!("图片不在当前图库中（id={asset_id}）"));
    }
    let _ = upsert_keep_in_tx(tx, root_id, asset_id, "favorite", None, &snap, now)?;
    Ok(())
}

/// Confirm the reviewed screening draft as ordinary keeps (`asset_keeps`).
/// Idempotent across duplicate IDs, repeated confirmations, and matching
/// `client_request_id`. Never modifies `assets.favorite` or files on disk.
#[tauri::command(async)]
pub fn keeps_confirm(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    items: Vec<KeepAssetInput>,
    scope_key: Option<String>,
    client_request_id: Option<String>,
) -> Result<KeepConfirmResult, String> {
    let mut seen = HashSet::new();
    let mut deduped: Vec<KeepAssetInput> = Vec::with_capacity(items.len());
    for item in items {
        if seen.insert(item.asset_id) {
            deduped.push(item);
        }
    }
    if deduped.is_empty() {
        return Err("请至少选择 1 张图片后再确认保留".into());
    }

    let req_key = client_request_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let scope_val = scope_key.unwrap_or_default();

    let mut conn = state.db.lock().map_err(|e| e.to_string())?;
    let root_id = fileops::active_root_id(&conn).ok_or_else(|| "当前没有激活的图库".to_string())?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;

    if let Some(ref key) = req_key {
        if let Some((batch_id, requested, newly_kept, already_kept)) = tx
            .query_row(
                "SELECT id, requested_count, newly_kept_count, already_kept_count
                 FROM keep_batches
                 WHERE root_id = ?1 AND client_request_id = ?2",
                params![root_id, key],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| e.to_string())?
        {
            return Ok(KeepConfirmResult {
                root_id,
                batch_id,
                requested,
                effective_total: newly_kept + already_kept,
                newly_kept,
                already_kept,
                rejected: Vec::new(),
            });
        }
    }

    let mut snapshots: Vec<(i64, AssetSnapshotRow)> = Vec::with_capacity(deduped.len());
    let mut rejected: Vec<KeepRejectedItem> = Vec::new();
    for item in &deduped {
        match load_asset_snapshot(&tx, item.asset_id)? {
            None => rejected.push(KeepRejectedItem {
                asset_id: item.asset_id,
                reason: "not_found".into(),
                message: "图片不存在".into(),
            }),
            Some(snap) if snap.root_id != root_id => rejected.push(KeepRejectedItem {
                asset_id: item.asset_id,
                reason: "wrong_library".into(),
                message: "图片不在当前激活图库中".into(),
            }),
            Some(snap) if snap.status != "active" => rejected.push(KeepRejectedItem {
                asset_id: item.asset_id,
                reason: "inactive".into(),
                message: "图片当前不可用（已缺失或已移入回收站）".into(),
            }),
            Some(snap) => {
                if let Some(exp) = item
                    .expected_hash
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if snap.content_hash.as_deref() != Some(exp) {
                        rejected.push(KeepRejectedItem {
                            asset_id: item.asset_id,
                            reason: "content_changed".into(),
                            message: "原文件内容已变化，请刷新复核后再确认".into(),
                        });
                        continue;
                    }
                }
                snapshots.push((item.asset_id, snap));
            }
        }
    }

    if !rejected.is_empty() {
        // Atomic rollback: zero half-writes when any item is invalid or changed.
        return Ok(KeepConfirmResult {
            root_id,
            batch_id: String::new(),
            requested: deduped.len() as i64,
            effective_total: 0,
            newly_kept: 0,
            already_kept: 0,
            rejected,
        });
    }

    let now = unix_now();
    let batch_id = uuid::Uuid::new_v4().to_string();
    let requested = snapshots.len() as i64;
    tx.execute(
        "INSERT INTO keep_batches
            (id, root_id, source, scope_key, client_request_id,
             requested_count, newly_kept_count, already_kept_count, created_at)
         VALUES (?1, ?2, 'screening', ?3, ?4, ?5, 0, 0, ?6)",
        params![batch_id, root_id, scope_val, req_key, requested, now],
    )
    .map_err(|e| e.to_string())?;

    let mut newly_kept = 0i64;
    let mut already_kept = 0i64;
    for (asset_id, snap) in &snapshots {
        if upsert_keep_in_tx(
            &tx,
            root_id,
            *asset_id,
            "screening",
            Some(&batch_id),
            snap,
            now,
        )? {
            newly_kept += 1;
        } else {
            already_kept += 1;
        }
    }

    tx.execute(
        "UPDATE keep_batches SET newly_kept_count = ?1, already_kept_count = ?2 WHERE id = ?3",
        params![newly_kept, already_kept, batch_id],
    )
    .map_err(|e| e.to_string())?;

    tx.commit().map_err(|e| e.to_string())?;

    Ok(KeepConfirmResult {
        root_id,
        batch_id,
        requested,
        effective_total: newly_kept + already_kept,
        newly_kept,
        already_kept,
        rejected: Vec::new(),
    })
}

/// Explicitly revoke ordinary keep (`status = 'revoked'`).
/// Never deletes/moves files and never alters `assets.favorite`.
#[tauri::command(async)]
pub fn keeps_revoke(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    asset_ids: Vec<i64>,
) -> Result<KeepRevokeResult, String> {
    let mut seen = HashSet::new();
    let mut deduped: Vec<i64> = Vec::with_capacity(asset_ids.len());
    for id in asset_ids {
        if seen.insert(id) {
            deduped.push(id);
        }
    }
    if deduped.is_empty() {
        return Err("请至少选择 1 张图片".into());
    }

    let mut conn = state.db.lock().map_err(|e| e.to_string())?;
    let root_id = fileops::active_root_id(&conn).ok_or_else(|| "当前没有激活的图库".to_string())?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;

    let mut still_favorited_ids: Vec<i64> = Vec::new();
    for id in &deduped {
        let row: Option<(i64, i64)> = tx
            .query_row(
                "SELECT root_id, favorite FROM assets WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        match row {
            Some((r_id, fav)) if r_id == root_id => {
                if fav != 0 {
                    still_favorited_ids.push(*id);
                }
            }
            _ => {
                return Err(format!("图片不存在或不在当前图库中（id={id}）"));
            }
        }
    }

    let now = unix_now();
    let mut revoked = 0i64;
    {
        let mut stmt = tx
            .prepare(
                "UPDATE asset_keeps
                 SET status = 'revoked', revoked_at = ?1, updated_at = ?1
                 WHERE root_id = ?2 AND asset_id = ?3 AND status = 'active'",
            )
            .map_err(|e| e.to_string())?;
        for id in &deduped {
            let n = stmt
                .execute(params![now, root_id, id])
                .map_err(|e| e.to_string())?;
            revoked += n as i64;
        }
    }

    tx.commit().map_err(|e| e.to_string())?;

    Ok(KeepRevokeResult {
        root_id,
        requested: deduped.len() as i64,
        revoked,
        still_favorited_ids,
    })
}

/// Active library counts of ordinary keeps and favorites (read pool).
#[tauri::command(async)]
pub fn keeps_summary(state: State<'_, AppState>) -> Result<KeepSummaryDto, String> {
    state
        .readers
        .with(|conn| {
            let Some(root_id) = fileops::active_root_id(conn) else {
                return Ok(KeepSummaryDto {
                    root_id: 0,
                    active_kept_count: 0,
                    active_favorite_count: 0,
                });
            };
            let active_kept_count: i64 = conn.query_row(
                "SELECT COUNT(*)
                 FROM asset_keeps k
                 JOIN assets a ON a.id = k.asset_id AND a.root_id = k.root_id
                 WHERE k.root_id = ?1 AND k.status = 'active' AND a.status = 'active'",
                [root_id],
                |r| r.get(0),
            )?;
            let active_favorite_count: i64 = conn.query_row(
                "SELECT COUNT(*)
                 FROM assets
                 WHERE root_id = ?1 AND status = 'active' AND favorite = 1",
                [root_id],
                |r| r.get(0),
            )?;
            Ok(KeepSummaryDto {
                root_id,
                active_kept_count,
                active_favorite_count,
            })
        })
        .map_err(|e| e.to_string())
}
