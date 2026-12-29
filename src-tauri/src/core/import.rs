use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension};
use serde_json::json;
use walkdir::WalkDir;

use crate::core::fileops::{self, ConflictPolicy, FileMode, NewOp, PlannedMove};
use crate::core::paths::{self, UNNAMED_FOLDER};
use crate::core::{hash, names, scan};
use crate::error::{AppError, AppResult};

pub type ProgressFn<'a> = &'a (dyn Fn(usize, usize) + Sync);
pub type CancelFn<'a> = &'a (dyn Fn() -> bool + Sync);

#[derive(serde::Serialize, Debug, Clone)]
pub struct ImportFile {
    pub source: String,
    pub filename: String,
    pub size: i64,
    pub content_hash: String,
    pub duplicate: bool,
    pub target_folder: String,
}

#[derive(serde::Serialize)]
pub struct ImportPreview {
    pub total: usize,
    pub new: usize,
    pub duplicate: usize,
    pub files: Vec<ImportFile>,
}

#[derive(serde::Serialize)]
pub struct ImportResult {
    pub imported: usize,
    pub skipped_dup: usize,
    pub op_id: String,
    /// True when the user cancelled mid-run (some items may already be moved).
    #[serde(default)]
    pub cancelled: bool,
    /// Items that failed to move (file locked, vanished, ...).
    #[serde(default)]
    pub failed: usize,
}

struct ImportMeta {
    content_hash: String,
    size: i64,
    ext: String,
}

/// Normalize the import target: empty means the system `未命名` bucket,
/// anything else must be a valid person name (no traversal, no `_` prefix).
fn normalize_target(target_char: &str) -> AppResult<String> {
    let t = target_char.trim();
    if t.is_empty() || t == UNNAMED_FOLDER {
        Ok(UNNAMED_FOLDER.to_string())
    } else {
        paths::validate_person_name(t)
    }
}

/// Content hashes of all active library assets (loaded once so hashing a
/// large source folder never holds a read-pool connection).
pub fn active_hashes(conn: &Connection) -> AppResult<HashSet<String>> {
    let mut stmt =
        conn.prepare("SELECT DISTINCT content_hash FROM assets WHERE status = 'active' AND content_hash IS NOT NULL")?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    Ok(rows.filter_map(|r| r.ok()).collect())
}

/// Walk the source folder, hash every image and classify duplicates: active
/// assets already in the library OR an earlier file in the same batch.
fn collect_source_with(
    library_hashes: &HashSet<String>,
    source: &Path,
    progress: Option<ProgressFn<'_>>,
    cancel: Option<CancelFn<'_>>,
) -> AppResult<Vec<ImportFile>> {
    if !source.exists() {
        return Err(AppError::Other("源文件夹不存在".into()));
    }
    let paths: Vec<PathBuf> = WalkDir::new(source)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .map(|e| e.path().to_path_buf())
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .map(scan::is_image)
                .unwrap_or(false)
        })
        .collect();
    let total = paths.len();

    let mut files = Vec::with_capacity(total);
    let mut seen: HashSet<String> = HashSet::new();
    for (i, path) in paths.iter().enumerate() {
        if cancel.map(|c| c()).unwrap_or(false) {
            return Err(AppError::Other("导入已取消".into()));
        }
        let content_hash = hash::content_hash(path)?;
        let duplicate =
            library_hashes.contains(&content_hash) || !seen.insert(content_hash.clone());
        files.push(ImportFile {
            source: path.to_string_lossy().to_string(),
            filename: path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string(),
            size: std::fs::metadata(path).map(|m| m.len() as i64).unwrap_or(0),
            content_hash,
            duplicate,
            target_folder: String::new(),
        });
        if let Some(p) = progress {
            p(i + 1, total);
        }
    }
    files.sort_by(|a, b| a.source.cmp(&b.source));
    Ok(files)
}

/// Scan a source folder (read-only) and classify each image as new/duplicate.
/// The `files` list is capped at 100 for display; totals are complete.
pub fn preview(conn: &Connection, source: &Path, target_char: &str) -> AppResult<ImportPreview> {
    preview_with_progress(conn, source, target_char, None, None)
}

pub fn preview_with_progress(
    conn: &Connection,
    source: &Path,
    target_char: &str,
    progress: Option<ProgressFn<'_>>,
    cancel: Option<CancelFn<'_>>,
) -> AppResult<ImportPreview> {
    let hashes = active_hashes(conn)?;
    preview_with_hashes(&hashes, source, target_char, progress, cancel)
}

/// Preview using a pre-loaded set of active content hashes (lets the command
/// release its read-pool connection before walking/hashing the source).
pub fn preview_with_hashes(
    library_hashes: &HashSet<String>,
    source: &Path,
    target_char: &str,
    progress: Option<ProgressFn<'_>>,
    cancel: Option<CancelFn<'_>>,
) -> AppResult<ImportPreview> {
    let target = normalize_target(target_char)?;
    let mut files = collect_source_with(library_hashes, source, progress, cancel)?;
    for f in &mut files {
        f.target_folder = target.clone();
    }
    let total = files.len();
    let duplicate = files.iter().filter(|f| f.duplicate).count();
    let files: Vec<ImportFile> = files.into_iter().take(100).collect();
    Ok(ImportPreview {
        total,
        new: total - duplicate,
        duplicate,
        files,
    })
}

/// Import new images from `source` into `<root>/<target>/` via the fileops
/// engine. `copy` keeps the source files; otherwise they are moved. Never
/// overwrites an existing file.
pub fn run(
    conn: &Connection,
    root: &Path,
    source: &Path,
    target_char: &str,
    copy: bool,
) -> AppResult<ImportResult> {
    run_with_progress(conn, root, source, target_char, copy, None, None)
}

pub fn run_with_progress(
    conn: &Connection,
    root: &Path,
    source: &Path,
    target_char: &str,
    copy: bool,
    progress: Option<ProgressFn<'_>>,
    cancel: Option<CancelFn<'_>>,
) -> AppResult<ImportResult> {
    let library_hashes = active_hashes(conn)?;
    let (target, new_files, skipped_dup) =
        collect_new(&library_hashes, source, target_char, progress, cancel)?;
    run_collected(
        conn,
        root,
        &target,
        new_files,
        skipped_dup,
        copy,
        progress,
        cancel,
    )
}

/// Phase 1 (no DB connection needed): validate the target and hash the source
/// folder against the active library hashes. Returns the normalized target,
/// the new files to import, and how many duplicates were skipped.
pub fn collect_new(
    library_hashes: &HashSet<String>,
    source: &Path,
    target_char: &str,
    progress: Option<ProgressFn<'_>>,
    cancel: Option<CancelFn<'_>>,
) -> AppResult<(String, Vec<ImportFile>, usize)> {
    let target = normalize_target(target_char)?;
    let files = collect_source_with(library_hashes, source, progress, cancel)?;
    let skipped_dup = files.iter().filter(|f| f.duplicate).count();
    let new_files: Vec<ImportFile> = files.into_iter().filter(|f| !f.duplicate).collect();
    Ok((target, new_files, skipped_dup))
}

/// Phase 2 (writer held): allocate names, plan, and execute the import.
#[allow(clippy::too_many_arguments)]
pub fn run_collected(
    conn: &Connection,
    root: &Path,
    target: &str,
    new_files: Vec<ImportFile>,
    skipped_dup: usize,
    copy: bool,
    progress: Option<ProgressFn<'_>>,
    cancel: Option<CancelFn<'_>>,
) -> AppResult<ImportResult> {
    if new_files.is_empty() {
        return Ok(ImportResult {
            imported: 0,
            skipped_dup,
            op_id: String::new(),
            cancelled: false,
            failed: 0,
        });
    }
    let target = target.to_string();
    let root_id = root_id_of(conn)?;

    let mut next = if target == UNNAMED_FOLDER {
        names::max_seq_in_folder(conn, &target)? + 1
    } else {
        names::correct_next_seq(conn, &target)?
    };
    let mut alloc = names::NameAllocator::new(conn, root, &target);
    let mut plan: Vec<(ImportFile, String, PathBuf)> = Vec::with_capacity(new_files.len());
    let mut last_seq = 0i64;
    for f in new_files {
        let ext = Path::new(&f.source)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("jpg")
            .trim_start_matches('.')
            .to_lowercase();
        let (seq, filename) = alloc.allocate(&ext, next);
        next = seq + 1;
        last_seq = last_seq.max(seq);
        let after_path = paths::person_path(root, &target, &filename)?;
        plan.push((f, filename, after_path));
    }
    names::bump_next_seq(conn, &target, last_seq)?;

    let op_id = uuid::Uuid::new_v4().to_string();
    let mut metas: Vec<ImportMeta> = Vec::with_capacity(plan.len());
    let mut moves: Vec<PlannedMove> = Vec::with_capacity(plan.len());
    for (f, filename, after_path) in plan {
        let after_rel = format!("{}/{}", target, filename);
        let ext = Path::new(&f.source)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("jpg")
            .trim_start_matches('.')
            .to_lowercase();
        let content_hash = f.content_hash.clone();
        metas.push(ImportMeta {
            content_hash: content_hash.clone(),
            size: f.size,
            ext,
        });
        moves.push(PlannedMove {
            asset_id: 0,
            before_path: PathBuf::from(&f.source),
            after_path,
            before_rel: String::new(),
            after_rel,
            before_folder: String::new(),
            after_folder: target.clone(),
            before_filename: f.filename,
            after_filename: filename,
            content_hash: Some(content_hash),
        });
    }

    let mut hook = |conn: &Connection, seq: i64, m: &PlannedMove| -> AppResult<i64> {
        let meta = &metas[seq as usize];
        let (w, h) = scan::sniff_dimensions(&m.after_path);
        let mtime = std::fs::metadata(&m.after_path)
            .ok()
            .and_then(|md| md.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_nanos().min(i64::MAX as u128) as i64)
            .unwrap_or(0);
        conn.execute(
            "INSERT INTO assets
                (root_id, rel_path, path, folder, filename, ext, size, mtime,
                 width, height, content_hash, status, added_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'active', strftime('%s','now'))",
            rusqlite::params![
                root_id,
                m.after_rel,
                m.after_path.to_string_lossy(),
                m.after_folder,
                m.after_filename,
                meta.ext,
                meta.size,
                mtime,
                w as i64,
                h as i64,
                meta.content_hash,
            ],
        )?;
        Ok(conn.last_insert_rowid())
    };

    let count = moves.len();
    let op = NewOp {
        op_id: op_id.clone(),
        kind: fileops::KIND_IMPORT.to_string(),
        summary: format!("导入 {count} 张到 {target}"),
        params: json!({ "target": target, "root": root.to_string_lossy() }),
        mode: if copy { FileMode::Copy } else { FileMode::Move },
        root: root.to_path_buf(),
        moves,
    };
    let outcome = fileops::run_op_with(conn, op, Some(&mut hook), progress, cancel)?;
    if outcome.cancelled {
        if outcome.moved == 0 {
            return Err(AppError::Other("导入已取消".into()));
        }
        return Ok(ImportResult {
            imported: outcome.moved,
            skipped_dup,
            op_id: outcome.op_id,
            cancelled: true,
            failed: outcome.failed,
        });
    }
    if outcome.moved == 0 {
        return Err(AppError::Other(if outcome.errors.is_empty() {
            "导入失败：所有项目均被跳过".into()
        } else {
            outcome.errors.join("；")
        }));
    }

    Ok(ImportResult {
        imported: outcome.moved,
        skipped_dup,
        op_id: outcome.op_id,
        cancelled: false,
        failed: outcome.failed + outcome.skipped,
    })
}

/// Undo an import through the engine: copy mode removes the imported copies,
/// move mode moves files back (cross-volume safe); asset rows are removed.
pub fn undo(conn: &Connection, op_id: &str) -> AppResult<usize> {
    let kind: Option<String> = conn
        .query_row("SELECT kind FROM ops WHERE id = ?1", [op_id], |r| r.get(0))
        .optional()?;
    match kind.as_deref() {
        Some(fileops::KIND_IMPORT) => {}
        Some(_) => return Err(AppError::Other("该操作不是导入，无法撤销".into())),
        None => return Err(AppError::Other("操作不存在".into())),
    }
    let outcome = fileops::undo_op(conn, op_id, ConflictPolicy::Reject)?;
    if !outcome.conflicts.is_empty() || !outcome.errors.is_empty() {
        let mut all = outcome.conflicts.clone();
        all.extend(outcome.errors.iter().cloned());
        return Err(AppError::Other(format!("撤销未完成：{}", all.join("；"))));
    }
    if outcome.missing > 0 {
        return Err(AppError::Other(format!(
            "撤销未完成：已撤销 {} 张，{} 张文件缺失",
            outcome.reverted, outcome.missing
        )));
    }
    Ok(outcome.reverted)
}

fn root_id_of(conn: &Connection) -> AppResult<i64> {
    conn.query_row(
        "SELECT id FROM roots WHERE enabled = 1 ORDER BY id ASC LIMIT 1",
        [],
        |r| r.get(0),
    )
    .map_err(|e| AppError::Other(format!("图库根目录未初始化: {e}")))
}
