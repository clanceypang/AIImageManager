use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Value};
use tauri::State;

use crate::core::fileops::{self, ConflictPolicy, FileMode, NewOp, PlannedMove};
use crate::core::{names, paths};
use crate::AppState;

/// (id, path, rel_path, filename, ext)
type AssetRow = (i64, String, String, String, String);

#[derive(serde::Serialize)]
pub struct CharacterDto {
    pub name: String,
    pub count: i64,
    pub display_name: String,
    pub source: String,
    pub author: String,
    pub rating: i64,
    pub note: String,
    pub cover_hash: Option<String>,
    pub favorite_count: i64,
}

#[derive(serde::Serialize)]
pub struct CharacterList {
    pub characters: Vec<CharacterDto>,
    pub unnamed: i64,
}

#[derive(serde::Serialize, serde::Deserialize, Clone)]
struct CharacterSnapshot {
    name: String,
    display_name: String,
    next_seq: i64,
    sort_order: i64,
    created_at: i64,
    updated_at: i64,
    source: String,
    author: String,
    rating: i64,
    note: String,
    cover_asset_id: Option<i64>,
}

const ACTIVE_ROOT_SQL: &str =
    "COALESCE((SELECT id FROM roots WHERE enabled = 1 ORDER BY id ASC LIMIT 1), -1)";

const CHAR_SELECT: &str = "SELECT a.folder AS name, COUNT(*) AS count,
        COALESCE(c.display_name, '') AS display_name,
        COALESCE(c.source, '') AS source,
        COALESCE(c.author, '') AS author,
        COALESCE(c.rating, 1) AS rating,
        COALESCE(c.note, '') AS note,
        COALESCE(
            (SELECT content_hash FROM assets
             WHERE id = c.cover_asset_id AND status = 'active' AND folder = a.folder
               AND root_id = a.root_id),
            (SELECT content_hash FROM assets
             WHERE folder = a.folder AND content_hash IS NOT NULL AND status = 'active'
               AND root_id = a.root_id
             ORDER BY filename LIMIT 1)
        ) AS cover_hash,
        (SELECT COUNT(*) FROM assets
         WHERE folder = a.folder AND favorite = 1 AND status = 'active'
           AND root_id = a.root_id) AS favorite_count
     FROM assets a
     LEFT JOIN characters c ON c.name = a.folder AND c.root_id = a.root_id";

/* ---------------- list / detail / metadata ---------------- */

#[tauri::command(async)]
pub fn characters_list(state: State<'_, AppState>) -> Result<CharacterList, String> {
    state
        .readers
        .with(|conn| {
            // Folders with active images plus empty characters (newly created
            // or whose images were all recycled) so every real character row
            // is visible and selectable.
            let sql = format!(
                "SELECT * FROM (
                    {CHAR_SELECT}
                    WHERE a.status = 'active' AND a.folder <> ?1 AND substr(a.folder, 1, 1) <> '_'
                      AND a.root_id = {ACTIVE_ROOT_SQL}
                    GROUP BY a.folder
                    UNION ALL
                    SELECT c.name, 0, c.display_name, COALESCE(c.source, ''),
                           COALESCE(c.author, ''), COALESCE(c.rating, 1), COALESCE(c.note, ''),
                           NULL, 0
                    FROM characters c
                    WHERE c.name <> ?1 AND substr(c.name, 1, 1) <> '_'
                      AND c.root_id = {ACTIVE_ROOT_SQL}
                      AND NOT EXISTS (
                          SELECT 1 FROM assets a WHERE a.folder = c.name AND a.status = 'active'
                            AND a.root_id = {ACTIVE_ROOT_SQL}
                      )
                 ) ORDER BY count DESC, name ASC"
            );
            let mut characters = query(conn, &sql, [paths::UNNAMED_FOLDER])?;
            // A zero-image character row is only a live character if its
            // folder still exists: characters whose images were all recycled
            // (folder removed) stay hidden until restored/undeleted.
            let root = PathBuf::from(get_root_path(conn).map_err(crate::error::AppError::Other)?);
            characters.retain(|c| c.count > 0 || root.join(&c.name).exists());
            let unnamed: i64 = conn
                .query_row(
                    &format!("SELECT COUNT(*) FROM assets WHERE status = 'active' AND folder = ?1 AND root_id = {ACTIVE_ROOT_SQL}"),
                    [paths::UNNAMED_FOLDER],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            Ok(CharacterList {
                characters,
                unnamed,
            })
        })
        .map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn characters_detail(
    state: State<'_, AppState>,
    name: String,
) -> Result<Option<CharacterDto>, String> {
    state
        .readers
        .with(|conn| {
            let sql = format!(
                "{CHAR_SELECT} WHERE a.status = 'active' AND a.folder = ?1 AND a.root_id = {ACTIVE_ROOT_SQL} GROUP BY a.folder"
            );
            let mut list = query(conn, &sql, [&name])?;
            if let Some(dto) = list.pop() {
                return Ok(Some(dto));
            }
            // Empty character: return its metadata row (count 0) so the
            // detail view works before the first image is assigned.
            let row = conn
                .query_row(
                    &format!("SELECT c.name, c.display_name, COALESCE(c.source, ''), COALESCE(c.author, ''),
                            COALESCE(c.rating, 1), COALESCE(c.note, '')
                     FROM characters c WHERE c.name = ?1 AND c.root_id = {ACTIVE_ROOT_SQL}"),
                    [&name],
                    |r| {
                        Ok(CharacterDto {
                            name: r.get(0)?,
                            count: 0,
                            display_name: r.get(1)?,
                            source: r.get(2)?,
                            author: r.get(3)?,
                            rating: r.get(4)?,
                            note: r.get(5)?,
                            cover_hash: None,
                            favorite_count: 0,
                        })
                    },
                )
                .optional()?;
            Ok(row)
        })
        .map_err(|e| e.to_string())
}

#[tauri::command(async)]
#[allow(clippy::too_many_arguments)]
pub fn characters_update(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    name: String,
    source: String,
    author: String,
    rating: i64,
    note: String,
    display_name: Option<String>,
) -> Result<(), String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    let name = paths::validate_character_target(&name).map_err(|e| e.to_string())?;
    let display = display_name.map(|d| d.trim().to_string());
    if let Some(d) = &display {
        if d.chars().count() > 100 {
            return Err("显示名过长（最多 100 个字符）".into());
        }
    }
    upsert_meta(
        &conn,
        &name,
        &source,
        &author,
        rating,
        &note,
        display.as_deref(),
    )?;
    names::correct_next_seq(&conn, &name).map_err(|e| e.to_string())?;
    Ok(())
}

/// Create a new empty character folder (validated name, single root).
#[tauri::command]
pub async fn characters_create(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    name: String,
) -> Result<String, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let name = paths::validate_person_name(&name).map_err(|e| e.to_string())?;
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        let root = PathBuf::from(get_root_path(&conn)?);
        let dir = root.join(&name);
        paths::ensure_inside_root(&root, &dir).map_err(|e| e.to_string())?;
        let active: i64 = conn
            .query_row(
                &format!("SELECT COUNT(*) FROM assets WHERE folder = ?1 AND status = 'active' AND root_id = {ACTIVE_ROOT_SQL}"),
                [&name],
                |r| r.get(0),
            )
            .unwrap_or(0);
        if active > 0 {
            return Err("该人物已存在".into());
        }
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        names::ensure_character(&conn, &name).map_err(|e| e.to_string())?;
        names::correct_next_seq(&conn, &name).map_err(|e| e.to_string())?;
        Ok(name)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Delete a character by moving all its active images into the recycle bin
/// (undoable through the normal undo / recycle restore path; the character's
/// metadata row is preserved for restore).
#[tauri::command]
pub async fn characters_delete(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    name: String,
) -> Result<String, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let name = paths::validate_person_name(&name).map_err(|e| e.to_string())?;
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        let root = PathBuf::from(get_root_path(&conn)?);
        let ids: Vec<i64> = {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT id FROM assets WHERE folder = ?1 AND status = 'active' AND root_id = {ACTIVE_ROOT_SQL} ORDER BY filename"
                ))
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([&name], |r| r.get::<_, i64>(0))
                .map_err(|e| e.to_string())?;
            rows.filter_map(|r| r.ok()).collect()
        };
        if ids.is_empty() {
            // Empty character: remove its folder (if empty) and metadata row
            // directly; nothing to put in the recycle bin / undo journal.
            let dir = root.join(&name);
            let root_id = names::scope_root_id(&conn);
            let has_row: i64 = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM characters WHERE root_id = ?1 AND name = ?2)",
                    rusqlite::params![root_id, &name],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            let has_dir = dir.is_dir();
            if has_row == 0 && !has_dir {
                return Err("该人物没有可删除的图片".into());
            }
            if has_dir {
                let _ = std::fs::remove_dir(&dir);
            }
            conn.execute(
                "DELETE FROM characters WHERE root_id = ?1 AND name = ?2",
                rusqlite::params![root_id, &name],
            )
            .map_err(|e| e.to_string())?;
            return Ok(String::new());
        }
        let outcome = fileops::recycle_assets(&conn, &root, &ids, "character_delete")
            .map_err(|e| e.to_string())?;
        if outcome.moved == 0 && !outcome.errors.is_empty() {
            return Err(outcome.errors.join("；"));
        }
        // Remove the now-empty folder so the character disappears from lists;
        // undo/trash-restore recreates it when files move back.
        let _ = std::fs::remove_dir(root.join(&name));
        Ok(outcome.op_id)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command(async)]
pub fn characters_set_cover(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    name: String,
    asset_id: i64,
) -> Result<(), String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    let name = paths::validate_character_target(&name).map_err(|e| e.to_string())?;
    let folder: Option<String> = conn
        .query_row(
            &format!("SELECT folder FROM assets WHERE id = ?1 AND status = 'active' AND root_id = {ACTIVE_ROOT_SQL}"),
            [asset_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    if folder.as_deref() != Some(name.as_str()) {
        return Err("封面图片不属于该人物".into());
    }
    let root_id = names::scope_root_id(&conn);
    conn.execute(
        "INSERT INTO characters (root_id, name, cover_asset_id, created_at, updated_at)
         VALUES (?1, ?2, ?3, strftime('%s', 'now'), strftime('%s', 'now'))
         ON CONFLICT(root_id, name) DO UPDATE SET
            cover_asset_id = excluded.cover_asset_id,
            updated_at = strftime('%s', 'now')",
        rusqlite::params![root_id, name, asset_id],
    )
    .map_err(|e| e.to_string())?;
    names::correct_next_seq(&conn, &name).map_err(|e| e.to_string())?;
    Ok(())
}

/* ---------------- rename / merge / undo / redo ---------------- */

#[tauri::command]
pub async fn characters_rename(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    old_name: String,
    new_name: String,
) -> Result<String, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        let root = PathBuf::from(get_root_path(&conn)?);
        rename_character(&conn, &root, &old_name, &new_name)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn characters_merge(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    from: String,
    to: String,
) -> Result<String, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        let root = PathBuf::from(get_root_path(&conn)?);
        merge_character(&conn, &root, &from, &to)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn characters_undo(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    op_id: String,
) -> Result<usize, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let conn = st.db.lock().map_err(|e| e.to_string())?;
        undo_character(&conn, &op_id)
    })
    .await
    .map_err(|e| e.to_string())?
}

/* ---------------- rename / merge helpers ---------------- */

#[derive(Debug, Clone)]
struct CharOpInfo {
    status: String,
    params: Value,
    created_at: i64,
}

fn load_char_op_info(conn: &Connection, op_id: &str) -> Result<CharOpInfo, String> {
    let row: Option<(String, String, i64)> = conn
        .query_row(
            "SELECT status, params_json, created_at FROM ops WHERE id = ?1",
            [op_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let (status, params_json, created_at) = row.ok_or_else(|| "操作不存在".to_string())?;
    Ok(CharOpInfo {
        status,
        params: serde_json::from_str(&params_json).unwrap_or(Value::Null),
        created_at,
    })
}

struct OpItemBrief {
    asset_id: Option<i64>,
    before_path: String,
    after_path: String,
}

fn op_item_briefs(conn: &Connection, op_id: &str) -> Result<Vec<OpItemBrief>, String> {
    let mut stmt = conn
        .prepare("SELECT asset_id, before_path, after_path FROM op_items WHERE op_id = ?1")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([op_id], |r| {
            Ok(OpItemBrief {
                asset_id: r.get(0)?,
                before_path: r.get(1)?,
                after_path: r.get(2)?,
            })
        })
        .map_err(|e| e.to_string())?;
    Ok(rows.filter_map(|r| r.ok()).collect())
}

fn dir_created_secs(dir: &Path) -> Option<i64> {
    let md = std::fs::metadata(dir).ok()?;
    let created = md.created().ok()?;
    created
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs() as i64)
}

/// True when `dir` contains an image file whose path is not in `allowed`
/// (i.e., content that does not belong to the original operation).
fn dir_has_extra_images(dir: &Path, allowed: &HashSet<String>) -> bool {
    if !dir.is_dir() {
        return false;
    }
    walkdir::WalkDir::new(dir)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .any(|e| {
            let ext = e
                .path()
                .extension()
                .and_then(|x| x.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            crate::core::scan::is_image(&ext)
                && !allowed.contains(&paths::path_key(&e.path().to_string_lossy()))
        })
}

fn active_assets_outside_op(conn: &Connection, folder: &str, op_ids: &HashSet<i64>) -> bool {
    let mut stmt =
        match conn.prepare("SELECT id FROM assets WHERE folder = ?1 AND status = 'active'") {
            Ok(s) => s,
            Err(_) => return false,
        };
    let Ok(rows) = stmt.query_map([folder], |r| r.get::<_, i64>(0)) else {
        return false;
    };
    let ids: Vec<i64> = rows.filter_map(|r| r.ok()).collect();
    ids.into_iter().any(|id| !op_ids.contains(&id))
}

/// Distinguish the original folder/metadata residual of a partially completed
/// or failed-metadata rename/merge from a same-name folder newly created by
/// the user afterwards. Returns the conflict reason when external.
fn source_name_external(
    conn: &Connection,
    info: &CharOpInfo,
    name: &str,
    dir: &Path,
    snapshot: Option<&Value>,
    items: &[OpItemBrief],
) -> Option<String> {
    let op_ids: HashSet<i64> = items.iter().filter_map(|i| i.asset_id).collect();
    if active_assets_outside_op(conn, name, &op_ids) {
        return Some("该人物目录中存在本操作之外的新图片".into());
    }
    let snap_created = snapshot.and_then(|v| v.get("created_at").and_then(Value::as_i64));
    let root_id = names::scope_root_id(conn);
    let row_created: Option<i64> = conn
        .query_row(
            "SELECT created_at FROM characters WHERE root_id = ?1 AND name = ?2",
            rusqlite::params![root_id, name],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten();
    if let Some(rc) = row_created {
        match info.status.as_str() {
            "done" => {
                // A completed rename/merge moved or deleted the row (a failed
                // metadata step marks the op failed instead of done), so any
                // row with this name now is an external re-creation.
                return Some("原人物资料已被重新创建".into());
            }
            "partial" => {
                if let Some(sc) = snap_created {
                    if sc != rc {
                        return Some("原人物资料已被重新创建".into());
                    }
                } else if rc > info.created_at + 5 {
                    return Some("原人物资料已被重新创建".into());
                }
            }
            _ => {}
        }
    }
    if dir.exists() {
        let allowed: HashSet<String> = items
            .iter()
            .flat_map(|i| {
                [
                    paths::path_key(&i.before_path),
                    paths::path_key(&i.after_path),
                ]
            })
            .collect();
        if dir_has_extra_images(dir, &allowed) {
            return Some("同名目录中有后来新增的图片".into());
        }
        if info.status == "done" {
            // Forward removes the emptied directory. An existing empty
            // directory (or one with unowned images, caught above) was made
            // externally; a directory retaining only pre-existing non-image
            // files is the original residual.
            let has_any_file = walkdir::WalkDir::new(dir)
                .into_iter()
                .filter_map(|e| e.ok())
                .any(|e| e.file_type().is_file());
            if !has_any_file {
                return Some("同名目录是在操作之后新建的".into());
            }
        } else if let Some(c) = dir_created_secs(dir) {
            if c > info.created_at + 5 {
                return Some("同名目录是在操作之后新建的".into());
            }
        }
    }
    None
}

fn mark_op_failed(conn: &Connection, op_id: &str, msg: &str) {
    let _ = conn.execute(
        "UPDATE ops SET status = 'failed', error = ?1 WHERE id = ?2",
        rusqlite::params![msg, op_id],
    );
}

/* ---------------- rename / merge ---------------- */

/// Core rename: move+rename every asset file through the fileops engine, then
/// rename the character row and update smart-collection folder rules.
/// Character metadata is snapshotted in `ops.params_json` for undo/redo.
/// An empty character (folder/row without active images) is renamed with a
/// zero-item journal entry so the action is still undoable from history.
pub fn rename_character(
    conn: &Connection,
    root: &Path,
    old_name: &str,
    new_name: &str,
) -> Result<String, String> {
    let old_name = old_name.trim();
    let new_name = paths::validate_person_name(new_name).map_err(|e| e.to_string())?;
    if old_name.is_empty() || paths::is_reserved_name(old_name) || paths::is_unnamed(old_name) {
        return Err("该人物不可重命名".into());
    }
    if new_name == old_name {
        return Err("新旧名称相同".into());
    }
    let new_dir = root.join(&new_name);
    paths::ensure_inside_root(root, &new_dir).map_err(|e| e.to_string())?;
    if new_dir.exists() {
        return Err("目标人物文件夹已存在".into());
    }
    let assets = assets_of(conn, old_name)?;
    let old_row = character_snapshot(conn, old_name)?;
    let old_dir = root.join(old_name);
    if assets.is_empty() && old_row.is_none() && !old_dir.exists() {
        return Err("该人物没有可改名的图片".into());
    }
    let collections = collections_for_rename(conn, old_name, &new_name)?;
    let op_id = uuid::Uuid::new_v4().to_string();
    let params = json!({
        "old_name": old_name,
        "new_name": new_name,
        "old_row": old_row.clone(),
        "collections": collections.clone(),
    });

    if assets.is_empty() {
        // Metadata/folder-only rename: no file moves, but still journaled so
        // history undo works.
        let op = NewOp {
            op_id: op_id.clone(),
            kind: fileops::KIND_RENAME_CHAR.to_string(),
            summary: format!("重命名 {} → {}", old_name, new_name),
            params,
            mode: FileMode::Move,
            root: root.to_path_buf(),
            moves: Vec::new(),
        };
        let outcome = fileops::run_op(conn, op, None).map_err(|e| e.to_string())?;
        if outcome.status != fileops::S_DONE {
            return Err(format!("重命名未完全完成：{}", outcome.status));
        }
        if old_dir.exists() {
            if let Err(e) = std::fs::rename(&old_dir, &new_dir) {
                let msg = format!("重命名文件夹失败：{e}");
                mark_op_failed(conn, &op_id, &msg);
                return Err(msg);
            }
        } else if let Err(e) = std::fs::create_dir_all(&new_dir) {
            let msg = format!("创建人物文件夹失败：{e}");
            mark_op_failed(conn, &op_id, &msg);
            return Err(msg);
        }
    } else {
        // Do not create the new character row before the rename: it would collide
        // with the rename UPDATE. Sequence start comes from existing asset rows.
        let mut next = names::max_seq_in_folder(conn, &new_name).map_err(|e| e.to_string())? + 1;
        let mut alloc = names::NameAllocator::new(conn, root, &new_name);
        let mut moves = Vec::with_capacity(assets.len());
        for (id, path, rel, filename, ext) in &assets {
            let start = names::parse_seq(filename).unwrap_or(next);
            let (seq, after_filename) = alloc.allocate(ext, start);
            next = seq + 1;
            let after_rel = format!("{}/{}", new_name, after_filename);
            let after_path =
                paths::person_path(root, &new_name, &after_filename).map_err(|e| e.to_string())?;
            moves.push(PlannedMove {
                asset_id: *id,
                before_path: PathBuf::from(path),
                after_path,
                before_rel: paths::normalize_rel(rel),
                after_rel,
                before_folder: old_name.to_string(),
                after_folder: new_name.clone(),
                before_filename: filename.clone(),
                after_filename,
                content_hash: fileops::plan_content_hash(Path::new(path)),
            });
        }
        let op = NewOp {
            op_id: op_id.clone(),
            kind: fileops::KIND_RENAME_CHAR.to_string(),
            summary: format!("重命名 {} → {}", old_name, new_name),
            params,
            mode: FileMode::Move,
            root: root.to_path_buf(),
            moves,
        };
        let outcome = fileops::run_op(conn, op, None).map_err(|e| e.to_string())?;
        if outcome.status != fileops::S_DONE {
            let detail = if outcome.errors.is_empty() {
                outcome.status.clone()
            } else {
                outcome.errors.join("；")
            };
            return Err(format!("重命名未完全完成：{detail}"));
        }
    }

    // Rename the character row (remove a stale metadata row at the new name).
    let meta_res: Result<(), String> = (|| {
        let root_id = names::scope_root_id(conn);
        conn.execute(
            "DELETE FROM characters WHERE root_id = ?1 AND name = ?2",
            rusqlite::params![root_id, &new_name],
        )
        .map_err(|e| e.to_string())?;
        if old_row.is_some() {
            conn.execute(
                "UPDATE characters SET name = ?1, updated_at = strftime('%s','now')
                 WHERE root_id = ?2 AND name = ?3",
                rusqlite::params![new_name, root_id, old_name],
            )
            .map_err(|e| e.to_string())?;
        } else {
            names::ensure_character(conn, &new_name).map_err(|e| e.to_string())?;
        }
        apply_collection_rules(conn, &collections, "after")?;
        names::correct_next_seq(conn, &new_name).map_err(|e| e.to_string())?;
        Ok(())
    })();
    if let Err(e) = meta_res {
        mark_op_failed(conn, &op_id, &compat_error(&e));
        return Err(e);
    }
    let _ = std::fs::remove_dir(root.join(old_name));
    Ok(op_id)
}

fn compat_error(e: &str) -> String {
    format!("重命名收尾失败：{e}")
}

/// Core merge: move every image of `from` into `to` through the fileops
/// engine, then remove the source character row. Metadata is snapshotted for
/// undo/redo. Empty source characters (metadata/folder only) are removed with
/// a zero-item journal entry.
pub fn merge_character(
    conn: &Connection,
    root: &Path,
    from: &str,
    to: &str,
) -> Result<String, String> {
    let from = from.trim();
    let to = paths::validate_person_name(to).map_err(|e| e.to_string())?;
    if from == to.as_str() {
        return Err("不能合并到自身".into());
    }
    if paths::is_reserved_name(from) || paths::is_unnamed(from) {
        return Err("该人物不可合并".into());
    }
    let to_dir = root.join(&to);
    if !to_dir.exists() {
        return Err("目标人物不存在".into());
    }
    let assets = assets_of(conn, from)?;
    let from_row = character_snapshot(conn, from)?;
    let from_dir = root.join(from);
    if assets.is_empty() && from_row.is_none() && !from_dir.exists() {
        return Err("源人物不存在或没有图片".into());
    }
    let collections = collections_for_rename(conn, from, &to)?;
    let op_id = uuid::Uuid::new_v4().to_string();
    let params = json!({
        "from": from,
        "to": to,
        "from_row": from_row.clone(),
        "collections": collections.clone(),
    });

    if assets.is_empty() {
        let op = NewOp {
            op_id: op_id.clone(),
            kind: fileops::KIND_MERGE_CHAR.to_string(),
            summary: format!("合并 {} → {}", from, to),
            params,
            mode: FileMode::Move,
            root: root.to_path_buf(),
            moves: Vec::new(),
        };
        let outcome = fileops::run_op(conn, op, None).map_err(|e| e.to_string())?;
        if outcome.status != fileops::S_DONE {
            return Err(format!("合并未完全完成：{}", outcome.status));
        }
    } else {
        names::correct_next_seq(conn, &to).map_err(|e| e.to_string())?;
        let mut next = names::current_next_seq(conn, &to).map_err(|e| e.to_string())?;
        let mut alloc = names::NameAllocator::new(conn, root, &to);
        let mut moves = Vec::with_capacity(assets.len());
        for (id, path, rel, filename, ext) in &assets {
            let (seq, after_filename) = alloc.allocate(ext, next);
            next = seq + 1;
            let after_rel = format!("{}/{}", to, after_filename);
            let after_path =
                paths::person_path(root, &to, &after_filename).map_err(|e| e.to_string())?;
            moves.push(PlannedMove {
                asset_id: *id,
                before_path: PathBuf::from(path),
                after_path,
                before_rel: paths::normalize_rel(rel),
                after_rel,
                before_folder: from.to_string(),
                after_folder: to.clone(),
                before_filename: filename.clone(),
                after_filename,
                content_hash: fileops::plan_content_hash(Path::new(path)),
            });
        }
        names::bump_next_seq(conn, &to, next - 1).map_err(|e| e.to_string())?;
        let op = NewOp {
            op_id: op_id.clone(),
            kind: fileops::KIND_MERGE_CHAR.to_string(),
            summary: format!("合并 {} → {}", from, to),
            params,
            mode: FileMode::Move,
            root: root.to_path_buf(),
            moves,
        };
        let outcome = fileops::run_op(conn, op, None).map_err(|e| e.to_string())?;
        if outcome.status != fileops::S_DONE {
            let detail = if outcome.errors.is_empty() {
                outcome.status.clone()
            } else {
                outcome.errors.join("；")
            };
            return Err(format!("合并未完全完成：{detail}"));
        }
    }

    let meta_res: Result<(), String> = (|| {
        let root_id = names::scope_root_id(conn);
        conn.execute(
            "DELETE FROM characters WHERE root_id = ?1 AND name = ?2",
            rusqlite::params![root_id, from],
        )
        .map_err(|e| e.to_string())?;
        apply_collection_rules(conn, &collections, "after")?;
        names::correct_next_seq(conn, &to).map_err(|e| e.to_string())?;
        Ok(())
    })();
    if let Err(e) = meta_res {
        mark_op_failed(conn, &op_id, &format!("合并收尾失败：{e}"));
        return Err(e);
    }
    let _ = std::fs::remove_dir(root.join(from));
    Ok(op_id)
}

/// Undo a rename/merge: engine restores files/assets, then this restores the
/// character row snapshot, smart-collection rules and (for empty characters)
/// the folder itself. A same-name folder that was genuinely re-created after
/// the operation is a conflict; the original folder residual of a partially
/// failed operation is allowed to receive the reverted files.
pub fn undo_character(conn: &Connection, op_id: &str) -> Result<usize, String> {
    fileops::assert_can_undo(conn, op_id).map_err(|e| e.to_string())?;
    let (kind, _status, _params) = load_character_op(conn, op_id)?;
    if !matches!(
        kind.as_str(),
        fileops::KIND_RENAME_CHAR | fileops::KIND_MERGE_CHAR
    ) {
        return Err("该操作不支持人物撤销".into());
    }
    let info = load_char_op_info(conn, op_id)?;
    let root = PathBuf::from(get_root_path(conn)?);
    let items = op_item_briefs(conn, op_id)?;

    match kind.as_str() {
        fileops::KIND_RENAME_CHAR => {
            let old_name = info.params["old_name"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .to_string();
            let new_name = info.params["new_name"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .to_string();
            if old_name.is_empty() || new_name.is_empty() {
                return Err("操作缺少人物名称快照".into());
            }
            let snapshot = info.params.get("old_row").filter(|v| !v.is_null());
            if let Some(reason) = source_name_external(
                conn,
                &info,
                &old_name,
                &root.join(&old_name),
                snapshot,
                &items,
            ) {
                return Err(format!(
                    "撤销冲突：原人物名称「{old_name}」已被重新创建（{reason}），请先处理该人物"
                ));
            }
            // Zero-item (empty character) rename: the whole folder moves back;
            // never move files added after the operation.
            if items.is_empty() {
                let new_dir = root.join(&new_name);
                if dir_has_extra_images(&new_dir, &HashSet::new()) {
                    return Err(format!(
                        "撤销冲突：新人物目录「{new_name}」中有后来新增的图片，不能整目录回退"
                    ));
                }
            }
        }
        fileops::KIND_MERGE_CHAR => {
            let from = info.params["from"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .to_string();
            if from.is_empty() {
                return Err("操作缺少人物名称快照".into());
            }
            let snapshot = info.params.get("from_row").filter(|v| !v.is_null());
            if let Some(reason) =
                source_name_external(conn, &info, &from, &root.join(&from), snapshot, &items)
            {
                return Err(format!(
                    "撤销冲突：源人物名称「{from}」已被重新创建（{reason}），请先处理该人物"
                ));
            }
        }
        _ => {}
    }

    let outcome =
        fileops::undo_op(conn, op_id, ConflictPolicy::Reject).map_err(|e| e.to_string())?;
    if !outcome.conflicts.is_empty() || !outcome.errors.is_empty() {
        let mut all = outcome.conflicts.clone();
        all.extend(outcome.errors.iter().cloned());
        return Err(format!("撤销未完成：{}", all.join("；")));
    }
    if outcome.missing > 0 {
        return Err(format!(
            "撤销未完成：已撤销 {} 个，{} 个文件缺失",
            outcome.reverted, outcome.missing
        ));
    }

    match kind.as_str() {
        fileops::KIND_RENAME_CHAR => {
            let old_name = info.params["old_name"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let new_name = info.params["new_name"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let old_dir = root.join(&old_name);
            let new_dir = root.join(&new_name);
            if items.is_empty() && !old_dir.exists() {
                if new_dir.exists() {
                    std::fs::rename(&new_dir, &old_dir)
                        .map_err(|e| format!("恢复文件夹失败：{e}"))?;
                } else {
                    std::fs::create_dir_all(&old_dir).map_err(|e| e.to_string())?;
                }
            } else if !old_dir.exists() {
                std::fs::create_dir_all(&old_dir).map_err(|e| e.to_string())?;
            }
            // Keep the new_name character only when external active assets
            // remain in that folder.
            let remaining_new: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM assets WHERE folder = ?1 AND status = 'active'",
                    [&new_name],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            let root_id = names::scope_root_id(conn);
            if remaining_new == 0 {
                conn.execute(
                    "DELETE FROM characters WHERE root_id = ?1 AND name = ?2",
                    rusqlite::params![root_id, &new_name],
                )
                .map_err(|e| e.to_string())?;
            } else {
                names::ensure_character(conn, &new_name).map_err(|e| e.to_string())?;
            }
            conn.execute(
                "DELETE FROM characters WHERE root_id = ?1 AND name = ?2",
                rusqlite::params![root_id, &old_name],
            )
            .map_err(|e| e.to_string())?;
            if let Some(v) = info.params.get("old_row") {
                if !v.is_null() {
                    let snap: CharacterSnapshot =
                        serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
                    insert_snapshot(conn, &snap, &old_name)?;
                }
            }
            if let Some(arr) = info.params.get("collections").and_then(Value::as_array) {
                apply_collection_rules(conn, arr, "before")?;
            }
            names::correct_next_seq(conn, &old_name).map_err(|e| e.to_string())?;
            let _ = std::fs::remove_dir(&new_dir);
        }
        fileops::KIND_MERGE_CHAR => {
            let from = info.params["from"].as_str().unwrap_or_default().to_string();
            let to = info.params["to"].as_str().unwrap_or_default().to_string();
            if from.is_empty() || to.is_empty() {
                return Err("操作缺少人物名称快照".into());
            }
            let from_dir = root.join(&from);
            if !from_dir.exists() {
                std::fs::create_dir_all(&from_dir).map_err(|e| e.to_string())?;
            }
            let root_id = names::scope_root_id(conn);
            conn.execute(
                "DELETE FROM characters WHERE root_id = ?1 AND name = ?2",
                rusqlite::params![root_id, &from],
            )
            .map_err(|e| e.to_string())?;
            if let Some(v) = info.params.get("from_row") {
                if !v.is_null() {
                    let snap: CharacterSnapshot =
                        serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
                    insert_snapshot(conn, &snap, &from)?;
                }
            }
            if let Some(arr) = info.params.get("collections").and_then(Value::as_array) {
                apply_collection_rules(conn, arr, "before")?;
            }
            names::correct_next_seq(conn, &from).map_err(|e| e.to_string())?;
            names::correct_next_seq(conn, &to).map_err(|e| e.to_string())?;
            // Never remove the pre-existing merge target directory (`to`): it
            // may have been an empty character before the merge and must
            // survive undo so redo can run again.
        }
        _ => {}
    }
    Ok(outcome.reverted)
}

/// Redo an undone rename/merge: engine re-applies files/assets, then this
/// re-applies the character row, collection rules and (for empty characters)
/// the folder rename. Refuses before touching files if the target name is
/// occupied.
pub fn redo_character(conn: &Connection, op_id: &str) -> Result<usize, String> {
    fileops::assert_can_redo(conn, op_id).map_err(|e| e.to_string())?;
    let (kind, _status, _params) = load_character_op(conn, op_id)?;
    if !matches!(
        kind.as_str(),
        fileops::KIND_RENAME_CHAR | fileops::KIND_MERGE_CHAR
    ) {
        return Err("该操作不支持人物重做".into());
    }
    let info = load_char_op_info(conn, op_id)?;
    let root = PathBuf::from(get_root_path(conn)?);
    let items = op_item_briefs(conn, op_id)?;
    match kind.as_str() {
        fileops::KIND_RENAME_CHAR => {
            let old_name = info.params["old_name"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .to_string();
            let new_name = info.params["new_name"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .to_string();
            if old_name.is_empty() || new_name.is_empty() {
                return Err("操作缺少人物名称快照".into());
            }
            if root.join(&new_name).exists() {
                return Err(format!("重做冲突：目标人物名称「{new_name}」已被占用"));
            }
            let root_id = names::scope_root_id(conn);
            let has_source: i64 = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM characters WHERE root_id = ?1 AND name = ?2)",
                    rusqlite::params![root_id, &old_name],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            if !root.join(&old_name).exists() && has_source == 0 {
                return Err(format!("重做失败：源人物「{old_name}」不存在"));
            }
            if items.is_empty() && dir_has_extra_images(&root.join(&old_name), &HashSet::new()) {
                return Err(format!(
                    "重做冲突：源人物目录「{old_name}」中有不属于该操作的文件"
                ));
            }
        }
        fileops::KIND_MERGE_CHAR => {
            let from = info.params["from"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .to_string();
            let to = info.params["to"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .to_string();
            if from.is_empty() || to.is_empty() {
                return Err("操作缺少人物名称快照".into());
            }
            if !root.join(&to).exists() {
                return Err("重做失败：目标人物文件夹不存在".into());
            }
            let root_id = names::scope_root_id(conn);
            let has_source: i64 = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM characters WHERE root_id = ?1 AND name = ?2)",
                    rusqlite::params![root_id, &from],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            if !root.join(&from).exists() && has_source == 0 {
                return Err(format!("重做失败：源人物「{from}」不存在"));
            }
        }
        _ => {}
    }

    let count = fileops::redo_op(conn, op_id).map_err(|e| e.to_string())?;
    match kind.as_str() {
        fileops::KIND_RENAME_CHAR => {
            let old_name = info.params["old_name"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let new_name = info.params["new_name"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let old_dir = root.join(&old_name);
            let new_dir = root.join(&new_name);
            if items.is_empty() {
                if old_dir.exists() && !new_dir.exists() {
                    std::fs::rename(&old_dir, &new_dir)
                        .map_err(|e| format!("重命名文件夹失败：{e}"))?;
                } else if !new_dir.exists() {
                    std::fs::create_dir_all(&new_dir).map_err(|e| e.to_string())?;
                }
            } else if !new_dir.exists() {
                std::fs::create_dir_all(&new_dir).map_err(|e| e.to_string())?;
            }
            let remaining_old: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM assets WHERE folder = ?1 AND status = 'active'",
                    [&old_name],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            let root_id = names::scope_root_id(conn);
            conn.execute(
                "DELETE FROM characters WHERE root_id = ?1 AND name IN (?2, ?3)",
                rusqlite::params![root_id, old_name, new_name],
            )
            .map_err(|e| e.to_string())?;
            if remaining_old > 0 {
                // External assets were added under the old name after undo:
                // keep a character row for them, but never move them along.
                names::ensure_character(conn, &old_name).map_err(|e| e.to_string())?;
            }
            if let Some(v) = info.params.get("old_row") {
                if !v.is_null() {
                    let snap: CharacterSnapshot =
                        serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
                    insert_snapshot(conn, &snap, &new_name)?;
                } else {
                    names::ensure_character(conn, &new_name).map_err(|e| e.to_string())?;
                }
            } else {
                names::ensure_character(conn, &new_name).map_err(|e| e.to_string())?;
            }
            if let Some(arr) = info.params.get("collections").and_then(Value::as_array) {
                apply_collection_rules(conn, arr, "after")?;
            }
            names::correct_next_seq(conn, &new_name).map_err(|e| e.to_string())?;
            let _ = std::fs::remove_dir(&old_dir);
        }
        fileops::KIND_MERGE_CHAR => {
            let from = info.params["from"].as_str().unwrap_or_default().to_string();
            let to = info.params["to"].as_str().unwrap_or_default().to_string();
            let from_dir = root.join(&from);
            let remaining_from: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM assets WHERE folder = ?1 AND status = 'active'",
                    [&from],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            if remaining_from == 0 {
                let root_id = names::scope_root_id(conn);
                conn.execute(
                    "DELETE FROM characters WHERE root_id = ?1 AND name = ?2",
                    rusqlite::params![root_id, &from],
                )
                .map_err(|e| e.to_string())?;
            } else {
                names::ensure_character(conn, &from).map_err(|e| e.to_string())?;
            }
            if let Some(arr) = info.params.get("collections").and_then(Value::as_array) {
                apply_collection_rules(conn, arr, "after")?;
            }
            names::correct_next_seq(conn, &to).map_err(|e| e.to_string())?;
            let _ = std::fs::remove_dir(&from_dir);
        }
        _ => {}
    }
    Ok(count)
}

/* ---------------- snapshot / collection helpers ---------------- */

fn load_character_op(conn: &Connection, op_id: &str) -> Result<(String, String, Value), String> {
    let row: Option<(String, String, String)> = conn
        .query_row(
            "SELECT kind, status, params_json FROM ops WHERE id = ?1",
            [op_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let (kind, status, params_json) = row.ok_or_else(|| "操作不存在".to_string())?;
    let params: Value = serde_json::from_str(&params_json).unwrap_or(Value::Null);
    Ok((kind, status, params))
}

fn character_snapshot(conn: &Connection, name: &str) -> Result<Option<Value>, String> {
    let root_id = names::scope_root_id(conn);
    let row = conn
        .query_row(
            "SELECT name, display_name, next_seq, sort_order, created_at, updated_at,
                    source, author, rating, note, cover_asset_id
             FROM characters WHERE root_id = ?1 AND name = ?2",
            rusqlite::params![root_id, name],
            |r| {
                Ok(CharacterSnapshot {
                    name: r.get(0)?,
                    display_name: r.get(1)?,
                    next_seq: r.get(2)?,
                    sort_order: r.get(3)?,
                    created_at: r.get(4)?,
                    updated_at: r.get(5)?,
                    source: r.get(6)?,
                    author: r.get(7)?,
                    rating: r.get(8)?,
                    note: r.get(9)?,
                    cover_asset_id: r.get(10)?,
                })
            },
        )
        .optional()
        .map_err(|e| e.to_string())?;
    Ok(row.map(|s| serde_json::to_value(s).expect("snapshot serializes")))
}

fn insert_snapshot(
    conn: &Connection,
    snap: &CharacterSnapshot,
    new_name: &str,
) -> Result<(), String> {
    let root_id = names::scope_root_id(conn);
    conn.execute(
        "INSERT INTO characters
            (root_id, name, display_name, next_seq, sort_order, created_at, updated_at,
             source, author, rating, note, cover_asset_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, strftime('%s','now'), ?7, ?8, ?9, ?10, ?11)
         ON CONFLICT(root_id, name) DO UPDATE SET
            display_name = excluded.display_name,
            next_seq = excluded.next_seq,
            sort_order = excluded.sort_order,
            created_at = excluded.created_at,
            updated_at = strftime('%s','now'),
            source = excluded.source,
            author = excluded.author,
            rating = excluded.rating,
            note = excluded.note,
            cover_asset_id = excluded.cover_asset_id",
        rusqlite::params![
            root_id,
            new_name,
            snap.display_name,
            snap.next_seq,
            snap.sort_order,
            snap.created_at,
            snap.source,
            snap.author,
            snap.rating,
            snap.note,
            snap.cover_asset_id,
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn parsed_folder(rules_json: &str) -> Option<String> {
    serde_json::from_str::<Value>(rules_json)
        .ok()
        .and_then(|v| v.get("folder").and_then(Value::as_str).map(str::to_string))
}

/// Replace the `folder` rule only when it equals `old`, preserving every
/// other field (and later edits) of the rule object. Returns (changed, json).
fn replace_folder_in_rules(rules_json: &str, old: &str, new: &str) -> (bool, String) {
    match serde_json::from_str::<Value>(rules_json) {
        Ok(Value::Object(mut obj)) => {
            if obj.get("folder").and_then(Value::as_str) == Some(old) {
                obj.insert("folder".to_string(), json!(new));
                (true, Value::Object(obj).to_string())
            } else {
                (false, rules_json.to_string())
            }
        }
        _ => (false, rules_json.to_string()),
    }
}

/// Collect smart collections whose parsed `folder` rule equals `old`, with
/// before/after rule snapshots for the journal.
fn collections_for_rename(conn: &Connection, old: &str, new: &str) -> Result<Vec<Value>, String> {
    let mut stmt = conn
        .prepare("SELECT id, rules_json FROM collections ORDER BY id")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        let (id, rules_json) = row.map_err(|e| e.to_string())?;
        let (changed, after) = replace_folder_in_rules(&rules_json, old, new);
        if changed {
            out.push(json!({
                "id": id,
                "before": rules_json,
                "after": after,
            }));
        }
    }
    Ok(out)
}

/// Apply the folder-rule part of a rename/merge to smart collections.
/// `field` is `"after"` (redo/forward) or `"before"` (undo). Only the folder
/// field of the *current* rules is rewritten when it still points at the
/// expected name, so later edits to the collection's other fields (and
/// edits that changed its folder) are preserved instead of being clobbered
/// by an old whole-blob snapshot.
fn apply_collection_rules(
    conn: &Connection,
    collections: &[Value],
    field: &str,
) -> Result<(), String> {
    let (cur_key, target_key) = if field == "after" {
        ("before", "after")
    } else {
        ("after", "before")
    };
    for c in collections {
        let id = c["id"].as_i64().unwrap_or(0);
        let cur_rules = c[cur_key].as_str().unwrap_or("");
        let tgt_rules = c[target_key].as_str().unwrap_or("");
        let (Some(from), Some(to)) = (parsed_folder(cur_rules), parsed_folder(tgt_rules)) else {
            continue;
        };
        if from == to || id == 0 {
            continue;
        }
        let current: Option<String> = conn
            .query_row(
                "SELECT rules_json FROM collections WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let Some(current) = current else { continue };
        let (changed, next) = replace_folder_in_rules(&current, &from, &to);
        if changed {
            conn.execute(
                "UPDATE collections SET rules_json = ?1 WHERE id = ?2",
                rusqlite::params![next, id],
            )
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/* ---------------- helpers ---------------- */

fn upsert_meta(
    conn: &Connection,
    name: &str,
    source: &str,
    author: &str,
    rating: i64,
    note: &str,
    display_name: Option<&str>,
) -> Result<(), String> {
    let root = names::scope_root_id(conn);
    conn.execute(
        "INSERT INTO characters (root_id, name, source, author, rating, note, display_name, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, COALESCE(?7, ''), strftime('%s', 'now'), strftime('%s', 'now'))
         ON CONFLICT(root_id, name) DO UPDATE SET
            source = excluded.source,
            author = excluded.author,
            rating = excluded.rating,
            note = excluded.note,
            display_name = COALESCE(?7, characters.display_name),
            updated_at = strftime('%s', 'now')",
        rusqlite::params![root, name, source, author, rating.clamp(0, 5), note, display_name],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn assets_of(conn: &Connection, folder: &str) -> Result<Vec<AssetRow>, String> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT id, path, rel_path, filename, ext FROM assets
             WHERE folder = ?1 AND status = 'active' AND root_id = {ACTIVE_ROOT_SQL} ORDER BY filename"
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([folder], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .map_err(|e| e.to_string())?;
    Ok(rows.filter_map(|r| r.ok()).collect())
}

fn get_root_path(conn: &Connection) -> Result<String, String> {
    conn.query_row(
        "SELECT path FROM roots WHERE enabled = 1 ORDER BY id ASC LIMIT 1",
        [],
        |r| r.get(0),
    )
    .map_err(|e| format!("图库根目录未初始化: {e}"))
}

fn query<P: rusqlite::Params>(
    conn: &Connection,
    sql: &str,
    params: P,
) -> rusqlite::Result<Vec<CharacterDto>> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map(params, |r| {
        Ok(CharacterDto {
            name: r.get(0)?,
            count: r.get(1)?,
            display_name: r.get(2)?,
            source: r.get(3)?,
            author: r.get(4)?,
            rating: r.get(5)?,
            note: r.get(6)?,
            cover_hash: r.get(7)?,
            favorite_count: r.get(8)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}
