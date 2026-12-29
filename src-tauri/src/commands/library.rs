use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension};
use tauri::State;

use crate::core::jobs::JobReporter;
use crate::core::scan;
use crate::core::search::{self as asset_search, AssetDto, AssetQuery};
use crate::AppState;

#[derive(serde::Serialize)]
pub struct AssetListResult {
    pub items: Vec<AssetDto>,
    pub total: i64,
}

#[derive(serde::Serialize)]
pub struct FolderDto {
    pub name: String,
    pub count: i64,
}

/// Register (or refresh) a library root and scan it. Runs on a blocking
/// thread pool with progress events (`job://progress`, id `scan`) and
/// cooperative cancellation; journal/recovery-safe DB updates are batched in
/// one transaction. Readers (gallery, thumbnails) keep working meanwhile.
#[tauri::command]
pub async fn scan_library(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    root: String,
) -> Result<scan::ScanStats, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || scan_library_sync(&st, &root))
        .await
        .map_err(|e| e.to_string())?
}

/// Serialize scan invocations (each still keeps the DB lock only briefly).
static SCAN_GUARD: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn scan_library_sync(state: &AppState, root: &str) -> Result<scan::ScanStats, String> {
    let root_path = PathBuf::from(root);
    if !root_path.exists() {
        return Err("图库根目录不存在".into());
    }
    if !root_path.is_dir() {
        return Err("图库根目录不是文件夹".into());
    }
    let reporter = JobReporter::spawn(&state.jobs, "scan");
    let progress = |p: scan::ScanProgress| {
        let msg = match p.phase {
            "walk" => "遍历文件…",
            "hash" => "计算哈希与尺寸…",
            "index" => "写入索引…",
            _ => "完成",
        };
        reporter.progress(p.phase, p.done as u64, p.total as u64, Some(msg));
    };
    let cancel = || reporter.cancelled();
    let result = (|| -> Result<scan::ScanStats, String> {
        let _scan_guard = SCAN_GUARD.lock().unwrap_or_else(|e| e.into_inner());
        let canonical = root_path.canonicalize().map_err(|e| e.to_string())?;
        // Register (do NOT switch yet), then walk + hash with NO DB lock held
        // so rating/favorite/assign commands stay responsive. The active root
        // only switches in the same transaction that commits the scan, so a
        // failed/cancelled scan keeps the previous library context intact.
        let root_id = {
            let conn = state.db.lock().map_err(|e| e.to_string())?;
            register_root(&conn, &canonical).map_err(|e| e.to_string())?
        };
        let existing = state
            .readers
            .with(|conn| scan::load_existing(conn, root_id))
            .map_err(|e| e.to_string())?;
        let prepared = scan::prepare_scan(existing, &canonical, Some(&progress), Some(&cancel))
            .map_err(|e| e.to_string())?;
        let conn = state.db.lock().map_err(|e| e.to_string())?;
        let stats = scan::apply_scan_activate(&conn, root_id, prepared, Some(&progress))
            .map_err(|e| e.to_string())?;
        // Fold the WAL back into the main DB after a bulk write so a copy of
        // app.db alone is complete and the -wal cannot grow unboundedly.
        crate::core::db::checkpoint_truncate(&conn);
        Ok(stats)
    })();
    match &result {
        Ok(stats) => {
            let msg = format!(
                "扫描 {} 张（新增 {}，认领 {}，缺失 {}，未变 {}）",
                stats.count, stats.inserted, stats.claimed, stats.missing, stats.unchanged
            );
            reporter.finish_ok(Some(&msg));
        }
        Err(e) => {
            if e.contains("已取消") {
                reporter.finish_cancelled();
            } else {
                reporter.finish_err(e);
            }
        }
    }
    result
}

/// List active assets with optional folder/tag/search/favorite/collection/
/// rating filters, paginated. `total` is the filtered count before
/// limit/offset. Reads use the read pool (does not wait on a long writer).
#[tauri::command(async)]
#[allow(clippy::too_many_arguments)]
pub fn assets_list(
    state: State<'_, AppState>,
    folder: Option<String>,
    tag: Option<String>,
    search: Option<String>,
    favorite: Option<bool>,
    kept: Option<bool>,
    collection_id: Option<i64>,
    min_rating: Option<i64>,
    limit: Option<i64>,
    offset: Option<i64>,
) -> Result<AssetListResult, String> {
    let q = AssetQuery {
        folder,
        tag,
        search,
        favorite,
        kept,
        collection_id,
        min_rating,
        limit: limit.unwrap_or(200),
        offset: offset.unwrap_or(0),
    };
    let (items, total) = state
        .readers
        .with(|conn| asset_search::query_assets(conn, &q))
        .map_err(|e| e.to_string())?;
    Ok(AssetListResult { items, total })
}

/// Distinct first-level folders with their active asset counts (left rail).
/// Reserved `_` directories are never exposed as folders.
#[tauri::command(async)]
pub fn folders_list(state: State<'_, AppState>) -> Result<Vec<FolderDto>, String> {
    state
        .readers
        .with(|conn| {
            let mut stmt = conn.prepare(
                "SELECT folder, COUNT(*) AS c FROM assets
                 WHERE status = 'active' AND substr(folder, 1, 1) <> '_'
                   AND root_id = COALESCE((SELECT id FROM roots WHERE enabled = 1 ORDER BY id ASC LIMIT 1), -1)
                 GROUP BY folder ORDER BY folder ASC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(FolderDto {
                    name: r.get(0)?,
                    count: r.get(1)?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .map_err(|e| e.to_string())
}

/// Register a root without activating it. Activation happens atomically in
/// the scan-commit transaction so a failed scan preserves the old context.
fn register_root(conn: &Connection, root: &Path) -> crate::error::AppResult<i64> {
    let canonical = root.canonicalize()?;
    let path = canonical.to_string_lossy().to_string();
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "INSERT INTO roots (path, label, enabled, created_at)
         VALUES (?1, '', 0, strftime('%s', 'now'))
         ON CONFLICT(path) DO NOTHING",
        [&path],
    )?;
    let id: i64 = tx.query_row("SELECT id FROM roots WHERE path = ?1", [&path], |r| {
        r.get(0)
    })?;
    tx.commit()?;
    Ok(id)
}

fn require_assets_in_active_library(conn: &Connection, ids: &[i64]) -> Result<(), String> {
    let root = crate::core::fileops::active_root_id(conn)
        .ok_or_else(|| "当前没有激活的图库".to_string())?;
    let mut seen = std::collections::HashSet::new();
    for id in ids {
        if !seen.insert(*id) {
            continue;
        }
        let ok: i64 = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM assets WHERE id = ?1 AND root_id = ?2)",
                rusqlite::params![id, root],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if ok == 0 {
            return Err(format!("图片不存在或不在当前图库中（id={id}）"));
        }
    }
    Ok(())
}

/// Set a 0–5 star rating for an asset.
#[tauri::command(async)]
pub fn assets_set_rating(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    asset_id: i64,
    rating: i64,
) -> Result<(), String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    require_assets_in_active_library(&conn, &[asset_id])?;
    conn.execute(
        "UPDATE assets SET rating = ?1 WHERE id = ?2",
        rusqlite::params![rating.clamp(0, 5), asset_id],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Toggle an asset's favorite flag; returns the new value (0/1).
/// D2 rule: favoriting (0 -> 1) guarantees ordinary keep protection in the same
/// transaction; unfavoriting (1 -> 0) NEVER revokes ordinary keep protection.
#[tauri::command(async)]
pub fn assets_toggle_favorite(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    asset_id: i64,
) -> Result<i64, String> {
    let mut conn = state.db.lock().map_err(|e| e.to_string())?;
    let root_id = crate::core::fileops::active_root_id(&conn)
        .ok_or_else(|| "当前没有激活的图库".to_string())?;
    require_assets_in_active_library(&conn, &[asset_id])?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "UPDATE assets SET favorite = CASE favorite WHEN 0 THEN 1 ELSE 0 END WHERE id = ?1",
        [asset_id],
    )
    .map_err(|e| e.to_string())?;
    let fav: i64 = tx
        .query_row(
            "SELECT favorite FROM assets WHERE id = ?1",
            [asset_id],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if fav == 1 {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        crate::commands::keeps::ensure_keep_for_favorite_in_tx(&tx, root_id, asset_id, now)?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(fav)
}

/// Set a 0–5 star rating for many assets in one transaction (one IPC instead
/// of one round-trip per selected image).
#[tauri::command(async)]
pub fn assets_set_rating_many(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    asset_ids: Vec<i64>,
    rating: i64,
) -> Result<(), String> {
    let rating = rating.clamp(0, 5);
    let mut conn = state.db.lock().map_err(|e| e.to_string())?;
    require_assets_in_active_library(&conn, &asset_ids)?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    {
        let mut stmt = tx
            .prepare("UPDATE assets SET rating = ?1 WHERE id = ?2")
            .map_err(|e| e.to_string())?;
        for id in &asset_ids {
            stmt.execute(rusqlite::params![rating, id])
                .map_err(|e| e.to_string())?;
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(())
}

/// Mark many assets as favorite in one transaction and guarantee ordinary keep
/// protection for each favorited asset (D2).
#[tauri::command(async)]
pub fn assets_set_favorite_many(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
    asset_ids: Vec<i64>,
) -> Result<(), String> {
    let mut conn = state.db.lock().map_err(|e| e.to_string())?;
    let root_id = crate::core::fileops::active_root_id(&conn)
        .ok_or_else(|| "当前没有激活的图库".to_string())?;
    require_assets_in_active_library(&conn, &asset_ids)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let mut seen = std::collections::HashSet::new();
    for id in &asset_ids {
        if !seen.insert(*id) {
            continue;
        }
        tx.execute("UPDATE assets SET favorite = 1 WHERE id = ?1", [id])
            .map_err(|e| e.to_string())?;
        crate::commands::keeps::ensure_keep_for_favorite_in_tx(&tx, root_id, *id, now)?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(())
}

/// Reveal a file in Windows Explorer (selects it in its folder).
/// Stored paths are canonicalized (`\\?\C:\...`), which Explorer's command
/// line does not accept, so strip the verbatim prefix and quote the path.
#[tauri::command(async)]
pub fn reveal_in_explorer(_access: crate::access::Permit, path: String) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        if !Path::new(&path).exists() {
            return Err("要定位的路径不存在".to_string());
        }
        let plain = if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
            format!(r"\\{rest}")
        } else if let Some(rest) = path.strip_prefix(r"\\?\") {
            rest.to_string()
        } else {
            path.clone()
        };
        std::process::Command::new("explorer")
            .raw_arg(format!("/select,\"{plain}\""))
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(not(windows))]
    let _ = path;
    Ok(())
}

#[tauri::command(async)]
pub fn reveal_asset(
    _access: crate::access::Permit,
    asset_id: i64,
    hash: String,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let path = state
        .readers
        .with(|conn| {
            conn.query_row(
                "SELECT a.path
                 FROM assets AS a
                 WHERE a.id = ?1
                   AND a.status = 'active'
                   AND a.content_hash = ?2
                   AND a.root_id = (
                       SELECT r.id
                       FROM roots AS r
                       WHERE r.enabled = 1
                       ORDER BY r.id ASC
                       LIMIT 1
                   )",
                rusqlite::params![asset_id, hash],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(Into::into)
        })
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "未找到匹配的当前激活原图".to_string())?;
    let metadata = std::fs::metadata(Path::new(&path)).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            "原图文件不存在".to_string()
        } else {
            format!("无法读取原图文件信息：{e}")
        }
    })?;
    if !metadata.is_file() {
        return Err("原图路径不是文件".to_string());
    }
    reveal_in_explorer(_access, path)
}
