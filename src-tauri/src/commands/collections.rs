use std::collections::HashSet;

use rusqlite::OptionalExtension;
use tauri::State;

use crate::commands::library::AssetListResult;
use crate::core::fileops::active_root_id;
use crate::core::search::{self as asset_search, AssetQuery};
use crate::AppState;

/// Smart-collection rules (all conditions are ANDed).
#[derive(serde::Deserialize, serde::Serialize, Default, Clone)]
pub struct CollectionRules {
    #[serde(default)]
    pub folder: Option<String>,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub min_rating: Option<i64>,
    #[serde(default)]
    pub favorite: Option<bool>,
    #[serde(default)]
    pub search: Option<String>,
}

#[derive(serde::Serialize)]
pub struct CollectionDto {
    pub id: i64,
    pub name: String,
    pub kind: String,
    pub rules_json: String,
    /// Total active assets matching this collection in the active library.
    pub count: i64,
    /// Active favorited (`favorite = 1`) assets matching this collection in the active library.
    pub favorite_count: i64,
}

/// List all collections (manual and smart) with their active-library counts (read pool).
#[tauri::command(async)]
pub fn collections_list(state: State<'_, AppState>) -> Result<Vec<CollectionDto>, String> {
    state
        .readers
        .with(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, name, kind, COALESCE(rules_json, '') \
                 FROM collections \
                 ORDER BY CASE kind WHEN 'manual' THEN 0 ELSE 1 END, name ASC, id ASC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })?;
            let mut out = Vec::new();
            for row in rows {
                let (id, name, kind, rules_json) = row?;
                let q_all = AssetQuery {
                    collection_id: Some(id),
                    limit: 1,
                    offset: 0,
                    ..Default::default()
                };
                let (_, count) = asset_search::query_assets(conn, &q_all)?;
                let q_fav = AssetQuery {
                    collection_id: Some(id),
                    favorite: Some(true),
                    limit: 1,
                    offset: 0,
                    ..Default::default()
                };
                let (_, favorite_count) = asset_search::query_assets(conn, &q_fav)?;
                out.push(CollectionDto {
                    id,
                    name,
                    kind,
                    rules_json,
                    count,
                    favorite_count,
                });
            }
            Ok(out)
        })
        .map_err(|e| e.to_string())
}

/// Create (or update) a smart collection. Returns its id.
/// Never overwrites an existing manual collection with the same name.
#[tauri::command(async)]
pub fn collections_create(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    name: String,
    rules_json: String,
) -> Result<i64, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("集合名称不能为空".into());
    }
    let _: CollectionRules =
        serde_json::from_str(&rules_json).map_err(|_| "集合规则格式不正确".to_string())?;

    let conn = state.db.lock().map_err(|e| e.to_string())?;
    let existing: Option<(i64, String)> = conn
        .query_row(
            "SELECT id, kind FROM collections WHERE name = ?1",
            [name],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    if let Some((id, kind)) = existing {
        if kind != "smart" {
            return Err(format!("已存在同名手动收藏集「{name}」，请更换规则集名称"));
        }
        conn.execute(
            "UPDATE collections SET rules_json = ?1 WHERE id = ?2",
            rusqlite::params![rules_json, id],
        )
        .map_err(|e| e.to_string())?;
        return Ok(id);
    }
    conn.execute(
        "INSERT INTO collections (name, kind, rules_json, created_at)
         VALUES (?1, 'smart', ?2, strftime('%s', 'now'))",
        rusqlite::params![name, rules_json],
    )
    .map_err(|e| e.to_string())?;
    let id: i64 = conn
        .query_row("SELECT id FROM collections WHERE name = ?1", [name], |r| {
            r.get(0)
        })
        .map_err(|e| e.to_string())?;
    Ok(id)
}

/// Create a manual collection (`kind = 'manual'`). Rejects blank names and
/// any name collision with an existing smart or manual collection (V3-19).
#[tauri::command(async)]
pub fn collections_create_manual(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    name: String,
) -> Result<i64, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("收藏集名称不能为空".into());
    }
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    let existing: Option<(i64, String)> = conn
        .query_row(
            "SELECT id, kind FROM collections WHERE name = ?1",
            [name],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    if let Some((_, kind)) = existing {
        if kind == "smart" {
            return Err(format!(
                "已存在同名智能集合「{name}」，请更换手动收藏集名称"
            ));
        }
        return Err(format!("已存在同名手动收藏集「{name}」"));
    }
    conn.execute(
        "INSERT INTO collections (name, kind, rules_json, created_at)
         VALUES (?1, 'manual', NULL, strftime('%s', 'now'))",
        [name],
    )
    .map_err(|e| e.to_string())?;
    Ok(conn.last_insert_rowid())
}

/// Rename a manual collection (`kind = 'manual'`). Rejects smart collections
/// and any name collision with an existing smart or manual collection.
#[tauri::command(async)]
pub fn collections_rename_manual(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    collection_id: i64,
    new_name: String,
) -> Result<(), String> {
    let new_name = new_name.trim();
    if new_name.is_empty() {
        return Err("收藏集名称不能为空".into());
    }
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    let current: Option<(String, String)> = conn
        .query_row(
            "SELECT name, kind FROM collections WHERE id = ?1",
            [collection_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let Some((old_name, kind)) = current else {
        return Err("收藏集不存在".into());
    };
    if kind != "manual" {
        return Err("仅支持重命名手动收藏集".into());
    }
    if old_name == new_name {
        return Ok(());
    }
    let conflict: Option<(i64, String)> = conn
        .query_row(
            "SELECT id, kind FROM collections WHERE name = ?1 AND id <> ?2",
            rusqlite::params![new_name, collection_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    if let Some((_, ckind)) = conflict {
        if ckind == "smart" {
            return Err(format!("已存在同名智能集合「{new_name}」，请更换名称"));
        }
        return Err(format!("已存在同名手动收藏集「{new_name}」"));
    }
    conn.execute(
        "UPDATE collections SET name = ?1 WHERE id = ?2 AND kind = 'manual'",
        rusqlite::params![new_name, collection_id],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Delete a collection and its membership rows only (never touches disk files,
/// `assets.favorite`, or `asset_keeps`).
#[tauri::command(async)]
pub fn collections_delete(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    id: i64,
) -> Result<(), String> {
    let mut conn = state.db.lock().map_err(|e| e.to_string())?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "DELETE FROM collection_assets WHERE collection_id = ?1",
        [id],
    )
    .map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM collections WHERE id = ?1", [id])
        .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(())
}

/// Idempotently add active assets from the current library to a manual collection.
/// Allows the same asset to belong to multiple manual collections.
#[tauri::command(async)]
pub fn collections_manual_add_assets(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    collection_id: i64,
    asset_ids: Vec<i64>,
) -> Result<i64, String> {
    let mut conn = state.db.lock().map_err(|e| e.to_string())?;
    let root_id = active_root_id(&conn).ok_or_else(|| "当前没有激活的图库".to_string())?;
    let kind: Option<String> = conn
        .query_row(
            "SELECT kind FROM collections WHERE id = ?1",
            [collection_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    match kind.as_deref() {
        Some("manual") => {}
        Some(_) => return Err("只能向手动收藏集添加图片".into()),
        None => return Err("收藏集不存在".into()),
    }

    let mut unique_ids = Vec::new();
    let mut seen = HashSet::new();
    for id in asset_ids {
        if seen.insert(id) {
            unique_ids.push(id);
        }
    }
    if unique_ids.is_empty() {
        return Ok(0);
    }

    let tx = conn.transaction().map_err(|e| e.to_string())?;
    {
        let mut check = tx
            .prepare("SELECT 1 FROM assets WHERE id = ?1 AND status = 'active' AND root_id = ?2")
            .map_err(|e| e.to_string())?;
        for id in &unique_ids {
            let ok: Option<i64> = check
                .query_row(rusqlite::params![id, root_id], |r| r.get(0))
                .optional()
                .map_err(|e| e.to_string())?;
            if ok.is_none() {
                return Err("包含不属于当前图库或已移除的图片，已取消操作".into());
            }
        }
    }
    let mut inserted = 0_i64;
    {
        let mut ins = tx
            .prepare(
                "INSERT OR IGNORE INTO collection_assets (collection_id, asset_id) VALUES (?1, ?2)",
            )
            .map_err(|e| e.to_string())?;
        for id in &unique_ids {
            inserted += ins
                .execute(rusqlite::params![collection_id, id])
                .map_err(|e| e.to_string())? as i64;
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(inserted)
}

/// Remove assets from a specific manual collection only. Never affects other
/// manual collections, `assets.favorite`, `asset_keeps`, or disk files.
#[tauri::command(async)]
pub fn collections_manual_remove_assets(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    collection_id: i64,
    asset_ids: Vec<i64>,
) -> Result<i64, String> {
    let mut conn = state.db.lock().map_err(|e| e.to_string())?;
    let kind: Option<String> = conn
        .query_row(
            "SELECT kind FROM collections WHERE id = ?1",
            [collection_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    match kind.as_deref() {
        Some("manual") => {}
        Some(_) => return Err("只能从手动收藏集移出图片".into()),
        None => return Err("收藏集不存在".into()),
    }

    let mut unique_ids = Vec::new();
    let mut seen = HashSet::new();
    for id in asset_ids {
        if seen.insert(id) {
            unique_ids.push(id);
        }
    }
    if unique_ids.is_empty() {
        return Ok(0);
    }

    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let mut removed = 0_i64;
    {
        let mut del = tx
            .prepare("DELETE FROM collection_assets WHERE collection_id = ?1 AND asset_id = ?2")
            .map_err(|e| e.to_string())?;
        for id in &unique_ids {
            removed += del
                .execute(rusqlite::params![collection_id, id])
                .map_err(|e| e.to_string())? as i64;
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(removed)
}

/// Read-only list of manual collection IDs that contain `asset_id` in the active library.
#[tauri::command(async)]
pub fn collections_for_asset(
    state: State<'_, AppState>,
    asset_id: i64,
) -> Result<Vec<i64>, String> {
    state
        .readers
        .with(|conn| {
            let mut stmt = conn.prepare(
                "SELECT ca.collection_id \
                 FROM collection_assets ca \
                 JOIN collections c ON c.id = ca.collection_id \
                 JOIN assets a ON a.id = ca.asset_id \
                 WHERE ca.asset_id = ?1 \
                   AND c.kind = 'manual' \
                   AND a.status = 'active' \
                   AND a.root_id = COALESCE((SELECT id FROM roots WHERE enabled = 1 ORDER BY id ASC LIMIT 1), -1) \
                 ORDER BY c.name ASC, c.id ASC",
            )?;
            let ids = stmt
                .query_map([asset_id], |r| r.get::<_, i64>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(ids)
        })
        .map_err(|e| e.to_string())
}

/// Return the assets matching a collection (manual or smart), paginated and
/// filtered by `status = 'active'` and active library root.
#[tauri::command(async)]
pub fn collections_assets(
    state: State<'_, AppState>,
    id: i64,
    limit: Option<i64>,
    offset: Option<i64>,
) -> Result<AssetListResult, String> {
    let q = AssetQuery {
        collection_id: Some(id),
        limit: limit.unwrap_or(200),
        offset: offset.unwrap_or(0),
        ..Default::default()
    };
    let (items, total) = state
        .readers
        .with(|conn| asset_search::query_assets(conn, &q))
        .map_err(|e| e.to_string())?;
    Ok(AssetListResult { items, total })
}
