use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::OptionalExtension;
use tauri::State;
use walkdir::WalkDir;

use crate::AppState;

#[derive(serde::Serialize)]
pub struct SetupState {
    pub has_root: bool,
    pub read_only: bool,
    pub library_root: Option<String>,
    pub active_root_id: Option<i64>,
}

/// First-run detection: is a library root already configured?
#[tauri::command(async)]
pub fn setup_state(state: State<'_, AppState>) -> Result<SetupState, String> {
    state
        .readers
        .with(|conn| {
            let root: Option<(i64, String)> = conn
                .query_row(
                    "SELECT id, path FROM roots WHERE enabled = 1 ORDER BY id ASC LIMIT 1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            Ok(SetupState {
                has_root: root.is_some(),
                read_only: root
                    .as_ref()
                    .is_some_and(|(_, p)| crate::access::legacy(Path::new(p))),
                library_root: root.as_ref().map(|(_, path)| path.clone()),
                active_root_id: root.map(|(id, _)| id),
            })
        })
        .map_err(|e| e.to_string())
}

#[derive(serde::Serialize)]
pub struct SystemInfo {
    pub version: String,
    pub data_dir: String,
    pub db_path: String,
    pub db_size: i64,
    pub asset_count: i64,
    pub thumb_count: i64,
    pub thumb_size: i64,
}

/// Request cooperative cancellation of a background job by id (e.g. `scan`,
/// `import-run`, `dups-detect`). Returns true when the flag was recorded.
#[tauri::command(async)]
pub fn job_cancel(state: State<'_, AppState>, id: String) -> bool {
    state.jobs.cancel(&id);
    true
}

#[tauri::command]
pub async fn system_info(state: State<'_, AppState>) -> Result<SystemInfo, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let data_dir = data_dir(&st)?;
        let db_path = data_dir.join("app.db");
        let db_size = db_files_size(&db_path);
        let asset_count: i64 = st
            .readers
            .with(|conn| {
                Ok(conn.query_row(
                    "SELECT COUNT(*) FROM assets WHERE status = 'active'
                       AND root_id = COALESCE((SELECT id FROM roots WHERE enabled = 1 ORDER BY id ASC LIMIT 1), -1)",
                    [],
                    |r| r.get(0),
                )?)
            })
            .map_err(|e| e.to_string())?;
        let (thumb_count, thumb_size) = dir_stats(&st.thumb_dir);

        Ok(SystemInfo {
            version: env!("CARGO_PKG_VERSION").to_string(),
            data_dir: data_dir.to_string_lossy().to_string(),
            db_path: db_path.to_string_lossy().to_string(),
            db_size,
            asset_count,
            thumb_count,
            thumb_size,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Delete every cached thumbnail (they regenerate on demand). Returns the
/// bytes actually freed; delete errors are logged, not silently counted.
#[tauri::command]
pub async fn cache_clear(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
) -> Result<i64, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut freed = 0i64;
        let mut dirs: Vec<PathBuf> = Vec::new();
        for entry in WalkDir::new(&st.thumb_dir)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            if entry.file_type().is_file() {
                let len = entry.metadata().map(|m| m.len() as i64).unwrap_or(0);
                match std::fs::remove_file(entry.path()) {
                    Ok(()) => freed += len,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => eprintln!("[cache_clear] {}: {e}", entry.path().display()),
                }
            } else if entry.file_type().is_dir() && entry.path() != st.thumb_dir {
                dirs.push(entry.path().to_path_buf());
            }
        }
        dirs.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
        for d in dirs {
            let _ = std::fs::remove_dir(d);
        }
        Ok(freed)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Copy the database to `<data_dir>/backup/app-<ms>.db` via VACUUM INTO and
/// keep the latest 5 backups.
#[tauri::command]
pub async fn db_backup(
    _access: crate::access::Permit,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let data_dir = data_dir(&st)?;
        let backup_dir = data_dir.join("backup");
        std::fs::create_dir_all(&backup_dir).map_err(|e| e.to_string())?;
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let mut target = backup_dir.join(format!("app-{ts}.db"));
        let mut bump = 1u128;
        while target.exists() {
            target = backup_dir.join(format!("app-{ts}-{bump}.db"));
            bump += 1;
        }
        {
            let conn = st.db.lock().map_err(|e| e.to_string())?;
            conn.execute("VACUUM INTO ?1", [target.to_string_lossy().to_string()])
                .map_err(|e| e.to_string())?;
        }
        // Keep only the latest 5 backups.
        if let Ok(read) = std::fs::read_dir(&backup_dir) {
            let mut files: Vec<PathBuf> = read
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .map(|n| n.starts_with("app-") && n.ends_with(".db"))
                        .unwrap_or(false)
                })
                .collect();
            files.sort();
            while files.len() > 5 {
                let old = files.remove(0);
                let _ = std::fs::remove_file(old);
            }
        }
        Ok(target.to_string_lossy().to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

fn data_dir(state: &AppState) -> Result<PathBuf, String> {
    state
        .thumb_dir
        .parent()
        .map(PathBuf::from)
        .ok_or_else(|| "数据目录不可用".to_string())
}

fn db_files_size(db_path: &Path) -> i64 {
    let main = std::fs::metadata(db_path)
        .map(|m| m.len() as i64)
        .unwrap_or(0);
    let wal = std::fs::metadata(db_path.with_extension("db-wal"))
        .map(|m| m.len() as i64)
        .unwrap_or(0);
    let shm = std::fs::metadata(db_path.with_extension("db-shm"))
        .map(|m| m.len() as i64)
        .unwrap_or(0);
    main + wal + shm
}

fn dir_stats(dir: &Path) -> (i64, i64) {
    let mut count = 0i64;
    let mut size = 0i64;
    for entry in WalkDir::new(dir).into_iter().filter_map(|e| e.ok()) {
        if entry.file_type().is_file() {
            count += 1;
            size += entry.metadata().map(|m| m.len() as i64).unwrap_or(0);
        }
    }
    (count, size)
}
