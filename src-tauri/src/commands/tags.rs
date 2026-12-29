use tauri::State;

use crate::AppState;

#[derive(serde::Serialize)]
pub struct TagDto {
    pub name: String,
    pub count: i64,
}

/// All tags with their active-asset counts (for the left rail + tag editor).
#[tauri::command(async)]
pub fn tags_list(state: State<'_, AppState>) -> Result<Vec<TagDto>, String> {
    state
        .readers
        .with(|conn| {
            let mut stmt = conn.prepare(
                "SELECT t.name, COUNT(a.id)
                 FROM tags t
                 LEFT JOIN asset_tags at ON at.tag_id = t.id
                 LEFT JOIN assets a ON a.id = at.asset_id AND a.status = 'active'
                    AND a.root_id = COALESCE((SELECT id FROM roots WHERE enabled = 1 ORDER BY id ASC LIMIT 1), -1)
                 GROUP BY t.id
                 HAVING COUNT(a.id) > 0
                 ORDER BY t.name",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(TagDto {
                    name: r.get(0)?,
                    count: r.get(1)?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .map_err(|e| e.to_string())
}

/// Tags attached to one asset.
fn ensure_asset_in_active_library(
    conn: &rusqlite::Connection,
    asset_id: i64,
) -> Result<(), String> {
    let root = crate::core::fileops::active_root_id(conn)
        .ok_or_else(|| "当前没有激活的图库".to_string())?;
    let ok: i64 = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM assets WHERE id = ?1 AND root_id = ?2)",
            rusqlite::params![asset_id, root],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if ok == 0 {
        return Err("图片不存在或不在当前图库中".into());
    }
    Ok(())
}

#[tauri::command(async)]
pub fn asset_tags_get(state: State<'_, AppState>, asset_id: i64) -> Result<Vec<String>, String> {
    state
        .readers
        .with(|conn| {
            let root = crate::core::fileops::active_root_id(conn)
                .ok_or_else(|| crate::error::AppError::Other("当前没有激活的图库".into()))?;
            let ok: i64 = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM assets WHERE id = ?1 AND root_id = ?2)",
                rusqlite::params![asset_id, root],
                |r| r.get(0),
            )?;
            if ok == 0 {
                return Err(crate::error::AppError::Other(
                    "图片不存在或不在当前图库中".into(),
                ));
            }
            let mut stmt = conn.prepare(
                "SELECT t.name FROM tags t
                 JOIN asset_tags at ON at.tag_id = t.id
                 WHERE at.asset_id = ?1
                 ORDER BY t.name",
            )?;
            let rows = stmt.query_map([asset_id], |r| r.get::<_, String>(0))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .map_err(|e| e.to_string())
}

/// Replace the tag set of one asset atomically (creates missing tags, drops
/// orphan tags in the same transaction).
#[tauri::command(async)]
pub fn asset_tags_set(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    asset_id: i64,
    tags: Vec<String>,
) -> Result<(), String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    ensure_asset_in_active_library(&conn, asset_id)?;
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM asset_tags WHERE asset_id = ?1", [asset_id])
        .map_err(|e| e.to_string())?;

    for raw in &tags {
        let name = raw.trim();
        if name.is_empty() {
            continue;
        }
        tx.execute(
            "INSERT INTO tags (name, created_at) VALUES (?1, strftime('%s', 'now'))
             ON CONFLICT(name) DO NOTHING",
            [name],
        )
        .map_err(|e| e.to_string())?;
        let tag_id: i64 = tx
            .query_row("SELECT id FROM tags WHERE name = ?1", [name], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT OR IGNORE INTO asset_tags (asset_id, tag_id) VALUES (?1, ?2)",
            rusqlite::params![asset_id, tag_id],
        )
        .map_err(|e| e.to_string())?;
    }

    // Drop tags that no longer reference any asset.
    tx.execute(
        "DELETE FROM tags WHERE id NOT IN (SELECT DISTINCT tag_id FROM asset_tags)",
        [],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(())
}
