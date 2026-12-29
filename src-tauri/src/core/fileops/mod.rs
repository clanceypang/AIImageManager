//! Unified file-operation engine (docs/10 hardened).
//!
//! Safety model:
//! - every operation is journaled (ops + op_items) with the owning library
//!   (`root_id`) and the plan-time content identity (`content_hash`) before any
//!   file is touched;
//! - every item persists its intent (`running` / `undoing` / `redoing`) in
//!   SQLite before the file action, then verifies the live bytes and the index
//!   row afterwards;
//! - file actions never overwrite: moves use hard-link placement (same
//!   volume) or an exclusive rename-to-quarantine + verified copy fallback;
//!   deletes first rename the target to a unique quarantine name and verify the
//!   quarantined bytes before removing them;
//! - undo/redo are strictly ordered per library (latest step only), never
//!   cross a library boundary, and only revert items that still match the
//!   recorded content + index row;
//! - automated cleanup of a copy / exact duplicate additionally requires an
//!   independent, readable, byte-identical copy that is kept (not in the
//!   delete set) and no unique annotations on the removed asset;
//! - startup recovery reconciles interrupted forward/undo/redo operations
//!   idempotently from on-disk facts and never deletes the last copy.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Value};

use crate::core::names::{self, NameAllocator};
use crate::core::{hash, paths};
use crate::error::{AppError, AppResult};

pub const KIND_ASSIGN: &str = "assign";
pub const KIND_RECYCLE: &str = "recycle";
pub const KIND_IMPORT: &str = "import";
pub const KIND_RENAME_CHAR: &str = "rename_char";
pub const KIND_MERGE_CHAR: &str = "merge_char";

pub const R_PENDING: &str = "pending";
pub const R_RUNNING: &str = "running";
pub const R_DONE: &str = "done";
pub const R_CONFLICT: &str = "conflict";
pub const R_FAILED: &str = "failed";
pub const R_MISSING: &str = "missing";
pub const R_REVERTED: &str = "reverted";
pub const R_UNDONE: &str = "undone";
pub const R_SKIPPED: &str = "skipped";
pub const R_CANCELLED: &str = "cancelled";
pub const R_UNDOING: &str = "undoing";
pub const R_UNDO_CONFLICT: &str = "undo_conflict";
pub const R_REDOING: &str = "redoing";
pub const R_PURGED: &str = "purged";

pub const S_PLANNED: &str = "planned";
pub const S_RUNNING: &str = "running";
pub const S_DONE: &str = "done";
pub const S_PARTIAL: &str = "partial";
pub const S_FAILED: &str = "failed";
pub const S_UNDONE: &str = "undone";
pub const S_UNDOING: &str = "undoing";
pub const S_REDOING: &str = "redoing";
pub const S_CANCELLED: &str = "cancelled";

/// One planned file move within an operation. Pure data — no I/O.
#[derive(Debug, Clone)]
pub struct PlannedMove {
    pub asset_id: i64,
    pub before_path: PathBuf,
    pub after_path: PathBuf,
    pub before_rel: String,
    pub after_rel: String,
    pub before_folder: String,
    pub after_folder: String,
    pub before_filename: String,
    pub after_filename: String,
    /// Plan-time BLAKE3 content identity of the file at `before_path`.
    pub content_hash: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileMode {
    Move,
    Copy,
}

impl FileMode {
    fn as_str(self) -> &'static str {
        match self {
            FileMode::Move => "move",
            FileMode::Copy => "copy",
        }
    }
}

#[derive(Debug, Clone)]
pub struct NewOp {
    pub op_id: String,
    pub kind: String,
    pub summary: String,
    pub params: Value,
    pub mode: FileMode,
    pub root: PathBuf,
    pub moves: Vec<PlannedMove>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct OpOutcome {
    pub op_id: String,
    pub status: String,
    pub moved: usize,
    pub skipped: usize,
    pub failed: usize,
    pub skipped_names: Vec<String>,
    pub errors: Vec<String>,
    /// True when execution stopped early because `cancel` returned true.
    pub cancelled: bool,
    /// Asset ids of items that actually moved / were skipped / failed
    /// (0 is omitted: import items have no pre-existing asset id).
    pub moved_ids: Vec<i64>,
    pub skipped_ids: Vec<i64>,
    pub failed_ids: Vec<i64>,
    /// Per-item failure/conflict detail for UI and tests.
    pub item_errors: Vec<ItemError>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ItemError {
    pub asset_id: i64,
    pub filename: String,
    pub result: String,
    pub error: String,
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct UndoOutcome {
    pub reverted: usize,
    pub missing: usize,
    pub conflicts: Vec<String>,
    pub errors: Vec<String>,
    /// Per-item conflict/unresolved detail (for UI + acceptance evidence).
    pub items: Vec<ItemFailure>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ItemFailure {
    pub seq: i64,
    pub asset_id: Option<i64>,
    pub filename: String,
    pub result: String,
    pub reason: String,
    pub actual_path: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictPolicy {
    /// Move back to the original location; occupied location is a conflict.
    Reject,
    /// Restore conflicting files with a `_restored` suffix (recycle restore).
    SuffixRestored,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct OpLogDto {
    pub id: String,
    pub kind: String,
    pub summary: String,
    pub status: String,
    pub created_at: i64,
    pub finished_at: Option<i64>,
    pub undone_at: Option<i64>,
    pub error: Option<String>,
    pub item_count: i64,
    pub done_count: i64,
    /// Monotonic sequence assigned when the op was undone (redo stack order).
    pub undo_seq: Option<i64>,
    pub root_id: Option<i64>,
    /// True for legacy rows whose library ownership could not be proven.
    pub root_unconfirmed: bool,
    /// True when a newer successful write invalidated this redo branch.
    pub redo_invalidated: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct OpItemDto {
    pub seq: i64,
    pub asset_id: Option<i64>,
    pub before_path: String,
    pub after_path: String,
    pub before_filename: String,
    pub after_filename: String,
    pub content_hash: Option<String>,
    pub result: String,
    pub error: Option<String>,
    pub actual_path: Option<String>,
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct RecoveryReport {
    pub recovered: usize,
    pub messages: Vec<String>,
}

/* ------------------------------ fs helpers ------------------------------ */

/// List the unique `_restored` filename used when a restored target exists.
pub fn unique_restored_name(before: &Path) -> String {
    let stem = before
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("restored");
    let ext = before.extension().and_then(|e| e.to_str()).unwrap_or("");
    let dir = before.parent();
    for k in 0..1000 {
        let name = if k == 0 {
            format!("{stem}_restored.{ext}")
        } else {
            format!("{stem}_restored{k}.{ext}")
        };
        let exists = dir.map(|d| d.join(&name).exists()).unwrap_or(false);
        if !exists {
            return name;
        }
    }
    format!("{stem}_restored_{}.{ext}", uuid::Uuid::new_v4())
}

fn hash_opt(path: &Path) -> Option<String> {
    hash::content_hash(path).ok()
}

/// Debug-build-only crash-injection point for the subprocess kill tests
/// (A09). Does nothing unless `AIMP_TEST_PAUSE_POINT` equals `point`;
/// when it does, writes the marker file and sleeps until the parent kills
/// this process. Compiled out entirely in release builds.
#[cfg(debug_assertions)]
fn test_pause(point: &str) {
    if let Ok(want) = std::env::var("AIMP_TEST_PAUSE_POINT") {
        if want == point {
            if let Ok(marker) = std::env::var("AIMP_TEST_PAUSE_MARKER") {
                let _ = std::fs::write(marker, point);
            }
            loop {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
    }
}

#[cfg(not(debug_assertions))]
fn test_pause(_point: &str) {}

/// Live BLAKE3 content check. Returns `Err(reason)` when the file is missing,
/// unreadable or its bytes differ from `expected`.
pub fn verify_live_hash(path: &Path, expected: &str) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("文件不存在：{}", path.display()));
    }
    match hash::content_hash(path) {
        Ok(h) if h == expected => Ok(()),
        Ok(_) => Err(format!("文件内容已变化：{}", path.display())),
        Err(e) => Err(format!("文件不可读：{}（{e}）", path.display())),
    }
}

#[cfg(windows)]
fn file_identity(path: &Path) -> Option<(u32, u64)> {
    // `MetadataExt::file_index` is still unstable; query the Win32 handle
    // information directly via kernel32 (stable FFI, no extra dependency).
    use std::os::windows::ffi::OsStrExt;
    #[repr(C)]
    #[derive(Default)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    #[repr(C)]
    #[derive(Default)]
    struct ByHandleFileInformation {
        file_attributes: u32,
        creation_time: FileTime,
        last_access_time: FileTime,
        last_write_time: FileTime,
        volume_serial_number: u32,
        file_size_high: u32,
        file_size_low: u32,
        number_of_links: u32,
        file_index_high: u32,
        file_index_low: u32,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn CreateFileW(
            file_name: *const u16,
            desired_access: u32,
            share_mode: u32,
            security_attributes: *mut core::ffi::c_void,
            creation_disposition: u32,
            flags_and_attributes: u32,
            template_file: isize,
        ) -> isize;
        fn GetFileInformationByHandle(file: isize, info: *mut ByHandleFileInformation) -> i32;
        fn CloseHandle(object: isize) -> i32;
    }
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    wide.push(0);
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            0,   // desired access: metadata only
            0x7, // share read | write | delete
            std::ptr::null_mut(),
            3,           // OPEN_EXISTING
            0x0200_0000, // FILE_FLAG_BACKUP_SEMANTICS (also allows directories)
            0,
        )
    };
    if handle == -1 || handle == 0 {
        return None;
    }
    let mut info = ByHandleFileInformation::default();
    let ok = unsafe { GetFileInformationByHandle(handle, &mut info) };
    unsafe {
        CloseHandle(handle);
    }
    if ok == 0 {
        return None;
    }
    let index = ((info.file_index_high as u64) << 32) | info.file_index_low as u64;
    Some((info.volume_serial_number, index))
}

#[cfg(not(windows))]
fn file_identity(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let md = std::fs::metadata(path).ok()?;
    Some((md.dev(), md.ino()))
}

/// True when both paths refer to the same underlying file (same inode/file
/// index), not merely identical bytes.
pub fn same_file(a: &Path, b: &Path) -> bool {
    match (file_identity(a), file_identity(b)) {
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

fn unique_quarantine_path(path: &Path) -> PathBuf {
    let parent = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("file");
    for _ in 0..8 {
        let candidate = parent.join(format!(
            ".{name}.aiimage-q-{}",
            &uuid::Uuid::new_v4().to_string()[..12]
        ));
        if !candidate.exists() {
            return candidate;
        }
    }
    parent.join(format!(".{name}.aiimage-q-{}", uuid::Uuid::new_v4()))
}

/// Move `src` to a unique hidden quarantine name in the same directory. The
/// rename is atomic on NTFS, so whatever was at `src` at that instant is now
/// exclusively ours at the returned path (no one can swap it underneath us).
fn quarantine_rename(src: &Path) -> std::io::Result<PathBuf> {
    let q = unique_quarantine_path(src);
    std::fs::rename(src, &q)?;
    Ok(q)
}

/// Restore a quarantined file to its original path (never overwriting an
/// occupant). If the original path was re-occupied, the quarantined file is
/// preserved where it is and the error reports both paths.
fn unquarantine(q: &Path, original: &Path) -> Result<(), String> {
    if !q.exists() {
        return Ok(());
    }
    if original.exists() {
        return Err(format!(
            "原位置已被占用，文件保留在隔离位置：{}",
            q.display()
        ));
    }
    match std::fs::rename(q, original) {
        Ok(()) => Ok(()),
        Err(e) => Err(format!(
            "恢复文件位置失败（{e}），文件保留在隔离位置：{}",
            q.display()
        )),
    }
}

/// Delete `path` only after confirming its live bytes equal `expected_hash`.
/// The file is first renamed to a quarantine name (atomic), then hashed; a
/// mismatch restores it and reports a conflict. Returns the deleted bytes'
/// hash (same as `expected_hash`) on success.
pub fn verified_remove(path: &Path, expected_hash: &str) -> Result<(), String> {
    let q = match quarantine_rename(path) {
        Ok(q) => q,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!("文件不存在：{}", path.display()));
        }
        Err(e) => return Err(format!("无法锁定待删除文件（{e}）：{}", path.display())),
    };
    match hash::content_hash(&q) {
        Ok(h) if h == expected_hash => match std::fs::remove_file(&q) {
            Ok(()) => Ok(()),
            Err(e) => {
                // Put the verified file back; never leave an unindexed copy
                // silently behind when we could not delete it.
                let restore = unquarantine(&q, path);
                Err(match restore {
                    Ok(()) => format!("删除文件失败：{e}"),
                    Err(r) => format!("删除文件失败（{e}）；{r}"),
                })
            }
        },
        Ok(_) => {
            let restore = unquarantine(&q, path);
            Err(match restore {
                Ok(()) => "目标文件内容已变化，已取消删除并恢复原文件".to_string(),
                Err(r) => format!("目标文件内容已变化；{r}"),
            })
        }
        Err(e) => {
            let restore = unquarantine(&q, path);
            Err(match restore {
                Ok(()) => format!("目标文件不可读（{e}），已取消删除"),
                Err(r) => format!("目标文件不可读（{e}）；{r}"),
            })
        }
    }
}

/// Copy `src` to `dst` via a temp file, verifying both size and (when given)
/// the BLAKE3 content hash of the copied bytes before atomic placement.
pub fn copy_verified(src: &Path, dst: &Path, expected_hash: Option<&str>) -> AppResult<()> {
    if !src.exists() {
        return Err(AppError::Other(format!("源文件不存在：{}", src.display())));
    }
    if dst.exists() {
        return Err(AppError::Other(format!("目标已存在：{}", dst.display())));
    }
    let parent = dst
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    std::fs::create_dir_all(&parent)?;
    let file_name = dst.file_name().and_then(|s| s.to_str()).unwrap_or("file");
    let tmp = parent.join(format!(".{file_name}.tmp-{}", uuid::Uuid::new_v4()));
    let result = (|| -> AppResult<()> {
        std::fs::copy(src, &tmp)?;
        let src_len = std::fs::metadata(src).map(|m| m.len()).unwrap_or(0);
        let tmp_len = std::fs::metadata(&tmp)?.len();
        if src_len != tmp_len {
            return Err(AppError::Other(format!(
                "复制校验失败：{} 字节 != {} 字节",
                tmp_len, src_len
            )));
        }
        if let Some(expected) = expected_hash {
            let got = hash::content_hash(&tmp)?;
            if got != expected {
                return Err(AppError::Other(
                    "源文件内容已变化（复制校验不一致），已取消".into(),
                ));
            }
        }
        // Atomic no-overwrite placement: hard_link fails with AlreadyExists
        // even if a competing process created `dst` after our check.
        match std::fs::hard_link(&tmp, dst) {
            Ok(()) => {
                let _ = std::fs::remove_file(&tmp);
                Ok(())
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                Err(AppError::Other(format!("目标已存在：{}", dst.display())))
            }
            Err(_) => {
                if dst.exists() {
                    return Err(AppError::Other(format!("目标已存在：{}", dst.display())));
                }
                std::fs::rename(&tmp, dst)?;
                Ok(())
            }
        }
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Move `src` to `dst` without overwriting, verifying identity so a
/// same-name replacement before/during the move can never move the wrong file
/// or delete the wrong source link.
///
/// Same-volume path: hard_link(src, dst) → hash(dst) must equal expected →
/// same_file(src, dst) must hold → unlink src. The link pins the exact inode
/// we verified, so a swap after linking is detected without touching the new
/// file at `src`.
///
/// Fallback (cross-volume / no hard links): rename src to an exclusive
/// quarantine name, hash it, copy it to dst (verified bytes), then unlink the
/// quarantined source; failures restore the original name where possible.
pub fn verified_move(
    src: &Path,
    dst: &Path,
    expected_hash: Option<&str>,
    allow_cross_volume: bool,
) -> AppResult<()> {
    if !src.exists() {
        return Err(AppError::Other(format!("源文件不存在：{}", src.display())));
    }
    if dst.exists() {
        return Err(AppError::Other(format!("目标已存在：{}", dst.display())));
    }
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent)?;
    }

    // Fast path: hard link + verify + unlink source.
    match std::fs::hard_link(src, dst) {
        Ok(()) => {
            let verified = match expected_hash {
                Some(expected) => hash::content_hash(dst)
                    .map(|h| h == expected)
                    .unwrap_or(false),
                None => true,
            };
            if !verified {
                // The source was swapped before we linked it (or is
                // unreadable): drop our new link only.
                let _ = std::fs::remove_file(dst);
                return Err(AppError::Other(
                    "源文件内容已变化（移动前校验失败），已取消".into(),
                ));
            }
            if !same_file(src, dst) {
                // Source path was replaced between link and check: the link we
                // created points to the verified original bytes; remove that
                // link and leave whatever now sits at `src` untouched.
                let _ = std::fs::remove_file(dst);
                return Err(AppError::Other(
                    "源路径在移动过程中被替换，已取消移动".into(),
                ));
            }
            match std::fs::remove_file(src) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    // Undo our link; the original source is still in place.
                    let _ = std::fs::remove_file(dst);
                    return Err(AppError::Io(e));
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(AppError::Other(format!("目标已存在：{}", dst.display())));
        }
        Err(_) => {}
    }

    if !allow_cross_volume {
        return Err(AppError::Other(format!(
            "无法移动（不支持硬链接且禁止跨卷回退）：{}",
            src.display()
        )));
    }

    // Fallback: exclusive quarantine rename → verify → verified copy → unlink.
    let q = quarantine_rename(src).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            AppError::Other(format!("源文件不存在：{}", src.display()))
        } else {
            AppError::Io(e)
        }
    })?;
    if let Some(expected) = expected_hash {
        match hash::content_hash(&q) {
            Ok(h) if h == expected => {}
            Ok(_) => {
                let _ = unquarantine(&q, src);
                return Err(AppError::Other(
                    "源文件内容已变化（移动校验失败），已取消".into(),
                ));
            }
            Err(e) => {
                let _ = unquarantine(&q, src);
                return Err(AppError::Other(format!("源文件不可读：{e}")));
            }
        }
    }
    if let Err(e) = copy_verified(&q, dst, expected_hash) {
        let _ = unquarantine(&q, src);
        return Err(e);
    }
    // Verify placed bytes once more (hard-link placement means the temp copy
    // was hashed already, but a rename fallback path is re-checked here).
    if let Some(expected) = expected_hash {
        let placed = hash::content_hash(dst).ok().as_deref() == Some(expected);
        if !placed {
            let _ = std::fs::remove_file(dst);
            let _ = unquarantine(&q, src);
            return Err(AppError::Other("目标文件校验失败，已取消移动".into()));
        }
    }
    match std::fs::remove_file(&q) {
        Ok(()) => Ok(()),
        Err(e) => {
            // Put the destination back to a single source of truth: remove the
            // copy, restore the source name.
            let _ = std::fs::remove_file(dst);
            let restore = unquarantine(&q, src);
            Err(match restore {
                Ok(()) => AppError::Io(e),
                Err(r) => AppError::Other(format!("移动失败（{e}）；{r}")),
            })
        }
    }
}

/* --------------------------- library / root helpers ---------------------- */

#[derive(Debug, Clone)]
pub struct ActiveRoot {
    pub id: i64,
    pub path: PathBuf,
}

/// The single enabled library root (single-root mode). `None` before setup.
pub fn active_root(conn: &Connection) -> AppResult<Option<ActiveRoot>> {
    conn.query_row(
        "SELECT id, path FROM roots WHERE enabled = 1 ORDER BY id ASC LIMIT 1",
        [],
        |r| {
            Ok(ActiveRoot {
                id: r.get(0)?,
                path: PathBuf::from(r.get::<_, String>(1)?),
            })
        },
    )
    .optional()
    .map_err(Into::into)
}

pub fn active_root_id(conn: &Connection) -> Option<i64> {
    active_root(conn).ok().flatten().map(|r| r.id)
}

fn root_id_for_path(conn: &Connection, root: &Path) -> Option<i64> {
    let key = paths::path_key(&root.to_string_lossy());
    let mut stmt = conn
        .prepare("SELECT id, path FROM roots ORDER BY id")
        .ok()?;
    let rows: Vec<(i64, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .ok()?
        .filter_map(|r| r.ok())
        .collect();
    rows.into_iter()
        .find(|(_, p)| paths::path_key(p) == key)
        .map(|(id, _)| id)
        .or_else(|| active_root_id(conn))
}

/* --------------------------- asset DB helpers --------------------------- */

#[derive(Debug, Clone)]
struct AssetRow {
    id: i64,
    root_id: i64,
    rel_path: String,
    path: String,
    folder: String,
    filename: String,
    content_hash: Option<String>,
    status: String,
}

fn load_asset_row(conn: &Connection, id: i64) -> AppResult<Option<AssetRow>> {
    conn.query_row(
        "SELECT id, root_id, rel_path, path, folder, filename, content_hash, status
         FROM assets WHERE id = ?1",
        [id],
        |r| {
            Ok(AssetRow {
                id: r.get(0)?,
                root_id: r.get(1)?,
                rel_path: r.get(2)?,
                path: r.get(3)?,
                folder: r.get(4)?,
                filename: r.get(5)?,
                content_hash: r.get(6)?,
                status: r.get(7)?,
            })
        },
    )
    .optional()
    .map_err(Into::into)
}

fn row_matches_after(row: &AssetRow, m: &PlannedMove, expected: &str, deleted: bool) -> bool {
    let path_ok = paths::same_path(&row.path, &m.after_path.to_string_lossy());
    let rel_ok = paths::path_key(&row.rel_path) == paths::path_key(&m.after_rel);
    let folder_ok = row.folder == m.after_folder;
    let name_ok = row.filename == m.after_filename;
    let hash_ok = row.content_hash.as_deref() == Some(expected);
    let status_ok = if deleted {
        row.status == "deleted"
    } else {
        row.status == "active"
    };
    path_ok && rel_ok && folder_ok && name_ok && hash_ok && status_ok
}

fn row_matches_before(row: &AssetRow, m: &PlannedMove, expected: &str) -> bool {
    let path_ok = paths::same_path(&row.path, &m.before_path.to_string_lossy());
    let rel_ok = paths::path_key(&row.rel_path) == paths::path_key(&m.before_rel);
    let folder_ok = row.folder == m.before_folder;
    let name_ok = row.filename == m.before_filename;
    let hash_ok = row.content_hash.as_deref() == Some(expected);
    path_ok && rel_ok && folder_ok && name_ok && hash_ok && row.status == "active"
}

fn update_asset_after(conn: &Connection, m: &PlannedMove, deleted: bool) -> AppResult<()> {
    let n = if deleted {
        conn.execute(
            "UPDATE assets SET path = ?1, rel_path = ?2, folder = ?3, filename = ?4,
                    status = 'deleted'
             WHERE id = ?5",
            rusqlite::params![
                m.after_path.to_string_lossy(),
                m.after_rel,
                m.after_folder,
                m.after_filename,
                m.asset_id
            ],
        )?
    } else {
        conn.execute(
            "UPDATE assets SET path = ?1, rel_path = ?2, folder = ?3, filename = ?4,
                    status = 'active'
             WHERE id = ?5",
            rusqlite::params![
                m.after_path.to_string_lossy(),
                m.after_rel,
                m.after_folder,
                m.after_filename,
                m.asset_id
            ],
        )?
    };
    if n != 1 {
        return Err(AppError::Other(format!(
            "索引更新影响行数异常（{n} != 1），资产 id={}",
            m.asset_id
        )));
    }
    Ok(())
}

fn update_asset_before(conn: &Connection, m: &PlannedMove) -> AppResult<()> {
    let n = conn.execute(
        "UPDATE assets SET path = ?1, rel_path = ?2, folder = ?3, filename = ?4,
                status = 'active'
         WHERE id = ?5",
        rusqlite::params![
            m.before_path.to_string_lossy(),
            m.before_rel,
            m.before_folder,
            m.before_filename,
            m.asset_id
        ],
    )?;
    if n != 1 {
        return Err(AppError::Other(format!(
            "索引回退影响行数异常（{n} != 1），资产 id={}",
            m.asset_id
        )));
    }
    Ok(())
}

fn update_asset_restored(
    conn: &Connection,
    m: &PlannedMove,
    target: &Path,
    rel: &str,
    filename: &str,
) -> AppResult<()> {
    let n = conn.execute(
        "UPDATE assets SET path = ?1, rel_path = ?2, folder = ?3, filename = ?4,
                status = 'active'
         WHERE id = ?5",
        rusqlite::params![
            target.to_string_lossy(),
            rel,
            m.before_folder,
            filename,
            m.asset_id
        ],
    )?;
    if n != 1 {
        return Err(AppError::Other(format!(
            "索引恢复影响行数异常（{n} != 1），资产 id={}",
            m.asset_id
        )));
    }
    Ok(())
}

fn update_item_before(
    conn: &Connection,
    op_id: &str,
    seq: i64,
    target: &Path,
    rel: &str,
    filename: &str,
) -> AppResult<()> {
    let n = conn.execute(
        "UPDATE op_items SET before_path = ?1, before_rel = ?2, before_filename = ?3
         WHERE op_id = ?4 AND seq = ?5",
        rusqlite::params![target.to_string_lossy(), rel, filename, op_id, seq],
    )?;
    if n != 1 {
        return Err(AppError::Other("操作日志更新失败（明细缺失）".into()));
    }
    Ok(())
}

/// Delete the asset row created by an import. Strives for exact identity:
/// only the recorded asset id is deleted and the row must still match the
/// imported path/rel/content hash; a mismatch or abnormal row count aborts.
fn delete_import_asset_exact(
    conn: &Connection,
    asset_id: Option<i64>,
    m: &PlannedMove,
    expected: &str,
) -> AppResult<()> {
    let Some(id) = asset_id else {
        return Err(AppError::Other("导入项缺少资产 ID，拒绝按路径删除".into()));
    };
    let Some(row) = load_asset_row(conn, id)? else {
        return Err(AppError::Other(format!(
            "导入资产行不存在（id={id}），拒绝继续"
        )));
    };
    let path_ok = paths::same_path(&row.path, &m.after_path.to_string_lossy());
    let rel_ok = paths::path_key(&row.rel_path) == paths::path_key(&m.after_rel);
    let hash_ok = row.content_hash.as_deref() == Some(expected);
    if !(path_ok && rel_ok && hash_ok) {
        return Err(AppError::Other(format!(
            "导入资产行与日志不一致（id={id}），拒绝删除"
        )));
    }
    let n = conn.execute("DELETE FROM assets WHERE id = ?1", [id])?;
    if n != 1 {
        return Err(AppError::Other(format!(
            "删除导入资产行影响行数异常（{n} != 1）"
        )));
    }
    Ok(())
}

fn delete_asset_row_exact(
    conn: &Connection,
    id: i64,
    m: &PlannedMove,
    expected: &str,
) -> AppResult<()> {
    let Some(row) = load_asset_row(conn, id)? else {
        return Err(AppError::Other(format!("资产行不存在（id={id}）")));
    };
    if !row_matches_after(&row, m, expected, false) {
        return Err(AppError::Other(format!(
            "资产行与撤销记录不一致（id={id}），拒绝删除"
        )));
    }
    let n = conn.execute("DELETE FROM assets WHERE id = ?1", [id])?;
    if n != 1 {
        return Err(AppError::Other(format!(
            "删除资产行影响行数异常（{n} != 1）"
        )));
    }
    Ok(())
}

/// Human-readable summary of unique annotations on an asset (rating,
/// favorites, tags, collections, character cover, AI feedback, organizing
/// decisions). Present ⇒ automated copy cleanup must refuse.
/// Public annotation check shared with duplicate processing.
pub fn asset_unique_annotation_reason(conn: &Connection, asset_id: i64) -> Option<String> {
    asset_unique_annotations(conn, asset_id)
}

/// Public live content check shared with duplicate processing.
pub fn verify_file_content(path: &Path, expected_hash: &str) -> Result<(), String> {
    verify_live_hash(path, expected_hash)
}

fn asset_unique_annotations(conn: &Connection, asset_id: i64) -> Option<String> {
    let mut reasons: Vec<&str> = Vec::new();
    if let Ok(Some((rating, favorite))) = conn
        .query_row(
            "SELECT rating, favorite FROM assets WHERE id = ?1",
            [asset_id],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()
    {
        if rating != 0 {
            reasons.push("评分");
        }
        if favorite != 0 {
            reasons.push("收藏");
        }
    }
    let has = |sql: &str| -> bool {
        conn.query_row(sql, [asset_id], |r| r.get::<_, i64>(0))
            .map(|n| n > 0)
            .unwrap_or(false)
    };
    if has("SELECT EXISTS(SELECT 1 FROM asset_tags WHERE asset_id = ?1)") {
        reasons.push("标签");
    }
    if has("SELECT EXISTS(SELECT 1 FROM asset_keeps WHERE asset_id = ?1 AND status = 'active')") {
        reasons.push("普通保留");
    }
    if has("SELECT EXISTS(SELECT 1 FROM collection_assets WHERE asset_id = ?1)") {
        reasons.push("收藏集");
    }
    if has("SELECT EXISTS(SELECT 1 FROM characters WHERE cover_asset_id = ?1)") {
        reasons.push("人物封面");
    }
    if has("SELECT EXISTS(SELECT 1 FROM ai_feedback WHERE asset_id = ?1)") {
        reasons.push("AI 反馈");
    }
    if has(
        "SELECT EXISTS(SELECT 1 FROM organize_decisions WHERE asset_id = ?1)
         OR EXISTS(SELECT 1 FROM organize_items WHERE asset_id = ?1 AND (state <> 'unprocessed' OR locked = 1))",
    ) {
        reasons.push("整理决定");
    }
    if reasons.is_empty() {
        None
    } else {
        Some(reasons.join("、"))
    }
}

/// Find an independent, readable, byte-identical copy that will be kept (not
/// in the delete set). Returns the verified keeper path or the reasons every
/// candidate failed.
fn find_kept_copy(
    conn: &Connection,
    op_root_id: Option<i64>,
    expected_hash: &str,
    target: &Path,
    source_candidate: Option<&Path>,
    exclude_paths: &HashSet<String>,
    exclude_asset_ids: &HashSet<i64>,
) -> Result<PathBuf, Vec<String>> {
    let mut reasons: Vec<String> = Vec::new();
    let target_key = paths::path_key(&target.to_string_lossy());
    let mut checked: HashSet<String> = HashSet::new();

    let mut check = |path: &Path, kind: &str| -> Option<PathBuf> {
        let key = paths::path_key(&path.to_string_lossy());
        if key == target_key {
            return None;
        }
        if !checked.insert(key.clone()) {
            return None;
        }
        if exclude_paths.contains(&key) {
            reasons.push(format!("{kind}在本批待删集合中"));
            return None;
        }
        if !path.exists() {
            reasons.push(format!("{kind}不存在"));
            return None;
        }
        match hash::content_hash(path) {
            Ok(h) if h == expected_hash => Some(path.to_path_buf()),
            Ok(_) => {
                reasons.push(format!("{kind}内容已变化"));
                None
            }
            Err(e) => {
                reasons.push(format!("{kind}不可读（{e}）"));
                None
            }
        }
    };

    if let Some(src) = source_candidate {
        if let Some(found) = check(src, "原文件/源文件") {
            return Ok(found);
        }
    }

    // Other active assets in the same library with identical indexed content.
    let rows: Vec<(i64, String)> = {
        let mut stmt = conn
            .prepare(
                "SELECT id, path FROM assets
                 WHERE status = 'active' AND content_hash = ?1
                   AND (?2 IS NULL OR root_id = ?2)
                 ORDER BY id LIMIT 64",
            )
            .ok();
        match stmt.as_mut() {
            Some(s) => s
                .query_map(rusqlite::params![expected_hash, op_root_id], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
                })
                .map(|rows| rows.filter_map(|r| r.ok()).collect())
                .unwrap_or_default(),
            None => Vec::new(),
        }
    };
    for (id, path) in rows {
        if exclude_asset_ids.contains(&id) {
            continue;
        }
        if let Some(found) = check(Path::new(&path), &format!("图库副本#{id}")) {
            return Ok(found);
        }
    }
    if reasons.is_empty() {
        reasons.push("未找到独立可读的相同内容副本".to_string());
    }
    Err(reasons)
}

fn current_root_id(conn: &Connection) -> Option<i64> {
    active_root_id(conn)
}

/* ------------------------------ journal -------------------------------- */

fn validate_plan(op: &NewOp) -> AppResult<()> {
    if op.moves.is_empty() && !matches!(op.kind.as_str(), KIND_RENAME_CHAR | KIND_MERGE_CHAR) {
        return Err(AppError::Other("没有可执行的操作明细".into()));
    }
    let mut seen: HashSet<String> = HashSet::new();
    for m in &op.moves {
        paths::ensure_inside_root(&op.root, &m.after_path)?;
        let key = m.after_path.to_string_lossy().to_ascii_lowercase();
        if !seen.insert(key) {
            return Err(AppError::Other(format!(
                "计划中存在重复目标：{}",
                m.after_filename
            )));
        }
        if m.before_path == m.after_path {
            return Err(AppError::Other("源与目标相同".into()));
        }
        if paths::normalize_rel(&m.after_rel).is_empty() {
            return Err(AppError::Other("目标相对路径为空".into()));
        }
    }
    Ok(())
}

fn insert_journal(conn: &Connection, op: &NewOp) -> AppResult<()> {
    let mut params = match &op.params {
        Value::Object(_) => op.params.clone(),
        _ => json!({}),
    };
    if let Value::Object(map) = &mut params {
        map.insert("mode".into(), Value::String(op.mode.as_str().into()));
        if !map.contains_key("root") {
            map.insert(
                "root".into(),
                Value::String(op.root.to_string_lossy().to_string()),
            );
        }
    }
    let root_id = root_id_for_path(conn, &op.root);
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "INSERT INTO ops (id, kind, summary, status, params_json, created_at, root_id)
         VALUES (?1, ?2, ?3, ?4, ?5, strftime('%s', 'now'), ?6)",
        rusqlite::params![
            op.op_id,
            op.kind,
            op.summary,
            S_RUNNING,
            params.to_string(),
            root_id
        ],
    )?;
    for (seq, m) in op.moves.iter().enumerate() {
        tx.execute(
            "INSERT INTO op_items
                (op_id, seq, asset_id, before_path, after_path, before_rel, after_rel,
                 before_folder, after_folder, before_filename, after_filename, result,
                 content_hash)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'pending', ?12)",
            rusqlite::params![
                op.op_id,
                seq as i64,
                m.asset_id,
                m.before_path.to_string_lossy(),
                m.after_path.to_string_lossy(),
                paths::normalize_rel(&m.before_rel),
                paths::normalize_rel(&m.after_rel),
                m.before_folder,
                m.after_folder,
                m.before_filename,
                m.after_filename,
                m.content_hash,
            ],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// Per-item hook used by import to insert a new asset row and return its id.
/// Runs inside the same transaction that marks the item `done`.
pub type ImportHook<'a> = &'a mut dyn FnMut(&Connection, i64, &PlannedMove) -> AppResult<i64>;

fn mark_item(
    conn: &Connection,
    op_id: &str,
    seq: i64,
    result: &str,
    error: Option<&str>,
) -> AppResult<()> {
    conn.execute(
        "UPDATE op_items SET result = ?1, error = ?2 WHERE op_id = ?3 AND seq = ?4",
        rusqlite::params![result, error, op_id, seq],
    )?;
    Ok(())
}

/// Any successful write in a library discards the old redo branch there.
fn invalidate_redo_branch(conn: &Connection, root_id: Option<i64>) {
    if let Some(rid) = root_id {
        let _ = conn.execute(
            "UPDATE ops SET redo_invalidated = 1
             WHERE root_id = ?1 AND status = 'undone' AND redo_invalidated = 0",
            [rid],
        );
    }
}

/* ------------------------------- execute ------------------------------- */

enum ItemOutcome {
    Done,
    Skipped(String),
    Failed(String),
    /// File moved but the index could not be finalized and the file rollback
    /// also failed — the item is preserved as a visible conflict.
    Conflict(String),
}

/// Record the forward item result and index update atomically. Verifies the
/// resulting row inside the transaction before committing.
fn finalize_done(
    conn: &Connection,
    op: &NewOp,
    seq: i64,
    m: &PlannedMove,
    import_hook: &mut Option<ImportHook<'_>>,
) -> AppResult<()> {
    let expected = m
        .content_hash
        .as_deref()
        .ok_or_else(|| AppError::Other("缺少内容标识，拒绝写入索引".into()))?;
    let tx = conn.unchecked_transaction()?;
    if op.kind == KIND_IMPORT {
        let asset_id = if let Some(hook) = import_hook.as_deref_mut() {
            hook(&tx, seq, m)?
        } else {
            // Import without a hook (legacy callers) must still record the
            // existing row id; never fabricate one.
            return Err(AppError::Other("导入缺少索引写入钩子".into()));
        };
        tx.execute(
            "UPDATE op_items SET asset_id = ?1, result = 'done', error = NULL
             WHERE op_id = ?2 AND seq = ?3",
            rusqlite::params![asset_id, op.op_id, seq],
        )?;
        let row = load_asset_row(&tx, asset_id)?
            .ok_or_else(|| AppError::Other("导入索引行写入后不可见".into()))?;
        if !row_matches_after(&row, m, expected, false) {
            return Err(AppError::Other("导入索引行校验失败".into()));
        }
    } else {
        let deleted = op.kind == KIND_RECYCLE;
        update_asset_after(&tx, m, deleted)?;
        let row = load_asset_row(&tx, m.asset_id)?
            .ok_or_else(|| AppError::Other("索引行写入后不可见".into()))?;
        if !row_matches_after(&row, m, expected, deleted) {
            return Err(AppError::Other("索引行校验失败".into()));
        }
        tx.execute(
            "UPDATE op_items SET result = 'done', error = NULL WHERE op_id = ?1 AND seq = ?2",
            rusqlite::params![op.op_id, seq],
        )?;
    }
    if !m.after_path.exists() {
        return Err(AppError::Other("目标文件写入后不可见".into()));
    }
    tx.commit()?;
    Ok(())
}

/// Best-effort rollback of a file action whose index update failed, so the
/// item can be reported as cleanly failed (no file at after_path, no row
/// pointing at it). All steps verify live content.
fn rollback_finalize(conn: &Connection, op: &NewOp, m: &PlannedMove) -> AppResult<()> {
    let expected = m
        .content_hash
        .as_deref()
        .ok_or_else(|| AppError::Other("缺少内容标识".into()))?;
    match op.mode {
        FileMode::Copy => {
            if m.after_path.exists() {
                verified_remove(&m.after_path, expected).map_err(AppError::Other)?;
            }
        }
        FileMode::Move => {
            if m.after_path.exists() && !m.before_path.exists() {
                verify_live_hash(&m.after_path, expected).map_err(AppError::Other)?;
                verified_move(&m.after_path, &m.before_path, Some(expected), true)?;
            }
            if op.kind != KIND_IMPORT {
                // The failed transaction left the row untouched at its
                // before-state; only repair it if it actually moved forward.
                let at_before = load_asset_row(conn, m.asset_id)?
                    .map(|r| row_matches_before(&r, m, expected))
                    .unwrap_or(false);
                if m.before_path.exists() && !at_before {
                    update_asset_before(conn, m)?;
                }
            }
        }
    }
    Ok(())
}

fn execute_one(
    conn: &Connection,
    op: &NewOp,
    seq: i64,
    m: &PlannedMove,
    import_hook: &mut Option<ImportHook<'_>>,
) -> ItemOutcome {
    let before_exists = m.before_path.exists();
    let after_exists = m.after_path.exists();
    match (before_exists, after_exists) {
        (false, true) => {
            ItemOutcome::Failed("源文件不存在（目标位置已有文件，未覆盖也未接管索引）".into())
        }
        (false, false) => ItemOutcome::Failed("源文件不存在".into()),
        (true, true) => ItemOutcome::Skipped("目标已存在，未覆盖".into()),
        (true, false) => {
            let Some(expected) = m.content_hash.as_deref() else {
                return ItemOutcome::Failed("计划缺少内容标识，拒绝移动".into());
            };
            // Persist the intent before touching disk; recovery uses it.
            if let Err(e) = mark_item(conn, &op.op_id, seq, R_RUNNING, None) {
                return ItemOutcome::Failed(format!("无法记录操作意图：{e}"));
            }
            test_pause("forward_after_intent");
            if let Err(reason) = verify_live_hash(&m.before_path, expected) {
                return ItemOutcome::Failed(reason);
            }
            let res = match op.mode {
                FileMode::Move => {
                    verified_move(&m.before_path, &m.after_path, Some(expected), true)
                }
                FileMode::Copy => copy_verified(&m.before_path, &m.after_path, Some(expected)),
            };
            match res {
                Ok(()) => {
                    test_pause("forward_after_file");
                    match finalize_done(conn, op, seq, m, import_hook) {
                        Ok(()) => {
                            test_pause("forward_after_index");
                            ItemOutcome::Done
                        }
                        Err(e) => match rollback_finalize(conn, op, m) {
                            Ok(()) => ItemOutcome::Failed(format!("索引更新失败，已回滚文件：{e}")),
                            Err(rb) => ItemOutcome::Conflict(format!(
                            "文件已处理但索引更新失败（{e}），且回滚失败（{rb}）；文件保留于 {}",
                            m.after_path.display()
                        )),
                        },
                    }
                }
                Err(e) => ItemOutcome::Failed(e.to_string()),
            }
        }
    }
}

pub type ProgressFn<'a> = &'a (dyn Fn(usize, usize) + Sync);
pub type CancelFn<'a> = &'a (dyn Fn() -> bool + Sync);

/// Journal and execute an operation. The journal is committed before any file
/// is touched; each item records its own intent and result.
pub fn run_op(
    conn: &Connection,
    op: NewOp,
    import_hook: Option<ImportHook<'_>>,
) -> AppResult<OpOutcome> {
    run_op_with(conn, op, import_hook, None, None)
}

/// Same as [`run_op`], with cooperative progress + cancellation. Cancellation
/// stops before the next item; unexecuted items are marked `cancelled`, and
/// the operation ends `partial` (some moved) or `cancelled` (none moved).
pub fn run_op_with(
    conn: &Connection,
    op: NewOp,
    mut import_hook: Option<ImportHook<'_>>,
    progress: Option<ProgressFn<'_>>,
    cancel: Option<CancelFn<'_>>,
) -> AppResult<OpOutcome> {
    validate_plan(&op)?;
    insert_journal(conn, &op)?;
    let total = op.moves.len();

    let mut moved = 0usize;
    let mut skipped = 0usize;
    let mut failed = 0usize;
    let mut skipped_names = Vec::new();
    let mut errors = Vec::new();
    let mut item_errors: Vec<ItemError> = Vec::new();
    let mut cancelled = false;
    let mut moved_ids = Vec::new();
    let mut skipped_ids = Vec::new();
    let mut failed_ids = Vec::new();

    for (seq, m) in op.moves.iter().enumerate() {
        if cancel.map(|c| c()).unwrap_or(false) {
            cancelled = true;
            break;
        }
        let seq_i = seq as i64;
        match execute_one(conn, &op, seq_i, m, &mut import_hook) {
            ItemOutcome::Done => {
                moved += 1;
                if m.asset_id > 0 {
                    moved_ids.push(m.asset_id);
                }
            }
            ItemOutcome::Skipped(msg) => {
                skipped += 1;
                skipped_names.push(m.before_filename.clone());
                if m.asset_id > 0 {
                    skipped_ids.push(m.asset_id);
                }
                let _ = mark_item(conn, &op.op_id, seq_i, R_CONFLICT, Some(&msg));
                errors.push(format!("{}：{msg}", m.before_filename));
                item_errors.push(ItemError {
                    asset_id: m.asset_id,
                    filename: m.before_filename.clone(),
                    result: R_CONFLICT.into(),
                    error: msg,
                });
            }
            ItemOutcome::Failed(msg) => {
                failed += 1;
                if m.asset_id > 0 {
                    failed_ids.push(m.asset_id);
                }
                let _ = mark_item(conn, &op.op_id, seq_i, R_FAILED, Some(&msg));
                errors.push(format!("{}：{msg}", m.before_filename));
                item_errors.push(ItemError {
                    asset_id: m.asset_id,
                    filename: m.before_filename.clone(),
                    result: R_FAILED.into(),
                    error: msg,
                });
            }
            ItemOutcome::Conflict(msg) => {
                failed += 1;
                if m.asset_id > 0 {
                    failed_ids.push(m.asset_id);
                }
                let _ = mark_item(conn, &op.op_id, seq_i, R_CONFLICT, Some(&msg));
                errors.push(format!("{}：{msg}", m.before_filename));
                item_errors.push(ItemError {
                    asset_id: m.asset_id,
                    filename: m.before_filename.clone(),
                    result: R_CONFLICT.into(),
                    error: msg,
                });
            }
        }
        if let Some(p) = progress {
            p(moved + skipped + failed, total);
        }
    }
    if cancelled {
        // Unstarted items are explicitly ended as cancelled — never left
        // `pending`, which used to block history finalization forever.
        let _ = conn.execute(
            "UPDATE op_items SET result = ?1, error = '已取消，未执行'
             WHERE op_id = ?2 AND result = ?3",
            rusqlite::params![R_CANCELLED, op.op_id, R_PENDING],
        );
        errors.push("已取消，剩余项未执行".into());
    }

    let status = if cancelled {
        if moved == 0 {
            S_CANCELLED
        } else {
            S_PARTIAL
        }
    } else if failed == 0 && skipped == 0 {
        S_DONE
    } else if moved == 0 {
        S_FAILED
    } else {
        S_PARTIAL
    };
    let err_text = if errors.is_empty() {
        None
    } else {
        Some(errors.join("；"))
    };
    conn.execute(
        "UPDATE ops SET status = ?1, finished_at = strftime('%s', 'now'), error = ?2
         WHERE id = ?3",
        rusqlite::params![status, err_text, op.op_id],
    )?;
    if status == S_DONE || moved > 0 {
        let rid: Option<i64> = conn
            .query_row("SELECT root_id FROM ops WHERE id = ?1", [&op.op_id], |r| {
                r.get(0)
            })
            .optional()?
            .flatten();
        invalidate_redo_branch(conn, rid);
    }

    Ok(OpOutcome {
        op_id: op.op_id.clone(),
        status: status.to_string(),
        moved,
        skipped,
        failed,
        skipped_names,
        errors,
        cancelled,
        moved_ids,
        skipped_ids,
        failed_ids,
        item_errors,
    })
}

/* --------------------------- ordering / loading -------------------------- */

#[derive(Debug, Clone)]
struct OpFull {
    id: String,
    kind: String,
    status: String,
    params: Value,
    root_id: Option<i64>,
    redo_invalidated: bool,
}

fn load_op_full(conn: &Connection, op_id: &str) -> AppResult<OpFull> {
    let row: Option<(String, String, String, String, Option<i64>, i64)> = conn
        .query_row(
            "SELECT id, kind, status, params_json, root_id, redo_invalidated
             FROM ops WHERE id = ?1",
            [op_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .optional()?;
    let (id, kind, status, params_json, root_id, redo_inv) =
        row.ok_or_else(|| AppError::Other("操作不存在".into()))?;
    Ok(OpFull {
        id,
        kind,
        status,
        params: serde_json::from_str(&params_json).unwrap_or(Value::Null),
        root_id,
        redo_invalidated: redo_inv != 0,
    })
}

#[derive(Debug, Clone)]
struct OpItemRow {
    seq: i64,
    asset_id: Option<i64>,
    m: PlannedMove,
    result: String,
    error: Option<String>,
}

fn load_items(conn: &Connection, op_id: &str) -> AppResult<Vec<OpItemRow>> {
    let mut stmt = conn.prepare(
        "SELECT seq, asset_id, before_path, after_path, before_rel, after_rel,
                before_folder, after_folder, before_filename, after_filename, result,
                error, content_hash
         FROM op_items WHERE op_id = ?1 ORDER BY seq ASC",
    )?;
    let rows = stmt.query_map([op_id], |r| {
        let asset_id: Option<i64> = r.get(1)?;
        Ok(OpItemRow {
            seq: r.get(0)?,
            asset_id,
            m: PlannedMove {
                asset_id: asset_id.unwrap_or(0),
                before_path: PathBuf::from(r.get::<_, String>(2)?),
                after_path: PathBuf::from(r.get::<_, String>(3)?),
                before_rel: r.get(4)?,
                after_rel: r.get(5)?,
                before_folder: r.get(6)?,
                after_folder: r.get(7)?,
                before_filename: r.get(8)?,
                after_filename: r.get(9)?,
                content_hash: r.get(12)?,
            },
            result: r.get(10)?,
            error: r.get(11)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn op_mode(kind: &str, params: &Value) -> FileMode {
    if kind == KIND_IMPORT && params.get("mode").and_then(Value::as_str) == Some("copy") {
        FileMode::Copy
    } else {
        FileMode::Move
    }
}

fn blocking_in_progress(conn: &Connection, root_id: i64) -> Option<(String, String)> {
    conn.query_row(
        "SELECT id, status FROM ops
         WHERE root_id = ?1 AND status IN ('planned', 'running', 'undoing', 'redoing')
         ORDER BY rowid DESC LIMIT 1",
        [root_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
    .ok()
    .flatten()
}

fn has_partial_redo(conn: &Connection, root_id: i64) -> bool {
    conn.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM ops o JOIN op_items i ON i.op_id = o.id
            WHERE o.root_id = ?1 AND o.status = 'undone' AND i.result = 'done'
         )",
        [root_id],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n > 0)
    .unwrap_or(false)
}

/// The newest undoable (`done`/`partial`) op of the active library.
pub fn latest_undoable_op(conn: &Connection) -> AppResult<Option<(String, String)>> {
    let Some(root) = current_root_id(conn) else {
        return Ok(None);
    };
    Ok(conn
        .query_row(
            "SELECT id, summary FROM ops
             WHERE root_id = ?1 AND status IN ('done', 'partial')
             ORDER BY rowid DESC LIMIT 1",
            [root],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}

/// The newest redoable undone op (latest undo_seq; regardless of kind so an
/// import at the top of the redo stack is reported as unsupported, never
/// skipped).
fn latest_undone_op(conn: &Connection, root_id: i64) -> Option<(String, String, Option<i64>)> {
    conn.query_row(
        "SELECT id, kind, undo_seq FROM ops
         WHERE root_id = ?1 AND status = 'undone' AND redo_invalidated = 0
         ORDER BY COALESCE(undo_seq, -1) DESC, rowid DESC LIMIT 1",
        [root_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
    .optional()
    .ok()
    .flatten()
}

pub fn latest_redoable_op(conn: &Connection) -> AppResult<Option<(String, String)>> {
    let Some(root) = current_root_id(conn) else {
        return Ok(None);
    };
    Ok(latest_undone_op(conn, root).map(|(id, _kind, _seq)| {
        let summary: String = conn
            .query_row("SELECT summary FROM ops WHERE id = ?1", [&id], |r| r.get(0))
            .unwrap_or_default();
        (id, summary)
    }))
}

fn validate_op_in_library(op: &OpFull, current_root: i64) -> Result<(), String> {
    match op.root_id {
        None => Err("该旧操作无法确认所属图库，仅供查看，不能撤销或重做".to_string()),
        Some(rid) if rid != current_root => {
            Err("该操作属于其他图库，当前图库无法操作它".to_string())
        }
        Some(_) => Ok(()),
    }
}

/// Shared guard for every undo entry point (ops_undo, import_undo,
/// characters_undo, trash_restore, latest shortcuts).
pub fn validate_undo_order(conn: &Connection, op_id: &str) -> AppResult<OpFull2> {
    let op = load_op_full(conn, op_id)?;
    let current =
        current_root_id(conn).ok_or_else(|| AppError::Other("当前没有激活的图库".into()))?;
    validate_op_in_library(&op, current).map_err(AppError::Other)?;
    if op.status == S_UNDONE {
        return Err(AppError::Other("该操作已经撤销".into()));
    }
    if matches!(
        op.status.as_str(),
        S_RUNNING | S_PLANNED | S_UNDOING | S_REDOING
    ) {
        return Err(AppError::Other("该操作尚未完成，无法撤销".into()));
    }
    if op.status != S_DONE && op.status != S_PARTIAL {
        return Err(AppError::Other("该操作尚未完成，无法撤销".into()));
    }
    if let Some((id, status)) = blocking_in_progress(conn, current) {
        if id != op.id {
            return Err(AppError::Other(format!(
                "图库中存在未完成的操作（{id}：{status}），请先恢复后再撤销"
            )));
        }
    }
    if has_partial_redo(conn, current) {
        return Err(AppError::Other(
            "存在未完成的重做，请先重试重做后再撤销".into(),
        ));
    }
    let latest: Option<(String, String)> = conn
        .query_row(
            "SELECT id, summary FROM ops
             WHERE root_id = ?1 AND status IN ('done', 'partial')
             ORDER BY rowid DESC LIMIT 1",
            [current],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    match latest {
        None => Err(AppError::Other("没有可撤销的操作".into())),
        Some((lid, _)) if lid != op_id => {
            let summary: String = conn
                .query_row("SELECT summary FROM ops WHERE id = ?1", [&lid], |r| {
                    r.get(0)
                })
                .unwrap_or_default();
            Err(AppError::Other(format!(
                "只能按顺序撤销最近一步操作（最近一步：{summary}）"
            )))
        }
        Some(_) => Ok(OpFull2 {
            kind: op.kind,
            status: op.status,
            params: op.params,
            root_id: op.root_id,
        }),
    }
}

/// Minimal operation metadata returned to callers after order validation.
#[derive(Debug, Clone)]
pub struct OpFull2 {
    pub kind: String,
    pub status: String,
    pub params: Value,
    pub root_id: Option<i64>,
}

/// Public guard: may this operation be undone right now? (latest step of the
/// active library, not cross-library, not invalidated).
pub fn assert_can_undo(conn: &Connection, op_id: &str) -> AppResult<()> {
    validate_undo_order(conn, op_id).map(|_| ())
}

/// Public guard: may this operation be redone right now?
pub fn assert_can_redo(conn: &Connection, op_id: &str) -> AppResult<()> {
    validate_redo_order(conn, op_id).map(|_| ())
}

fn validate_redo_order(conn: &Connection, op_id: &str) -> AppResult<OpFull> {
    let op = load_op_full(conn, op_id)?;
    let current =
        current_root_id(conn).ok_or_else(|| AppError::Other("当前没有激活的图库".into()))?;
    validate_op_in_library(&op, current).map_err(AppError::Other)?;
    if op.status != S_UNDONE {
        return Err(AppError::Other("只有已撤销的操作可以重做".into()));
    }
    if op.redo_invalidated {
        return Err(AppError::Other(
            "该操作已被之后的新修改取代，无法重做".into(),
        ));
    }
    if let Some((id, status)) = blocking_in_progress(conn, current) {
        if id != op.id {
            return Err(AppError::Other(format!(
                "图库中存在未完成的操作（{id}：{status}），请先恢复"
            )));
        }
    }
    let latest = latest_undone_op(conn, current);
    let Some((lid, _kind, lseq)) = latest else {
        return Err(AppError::Other("没有可重做的操作".into()));
    };
    if lid != op_id {
        return Err(AppError::Other("只能按撤销的逆序重做最近撤销的一步".into()));
    }
    if lseq.is_none() {
        return Err(AppError::Other("该旧操作无法确认撤销顺序，仅供查看".into()));
    }
    if op.kind == KIND_IMPORT {
        return Err(AppError::Other("导入操作暂不支持重做".into()));
    }
    Ok(op)
}

/* ------------------------------ undo ------------------------------- */

enum StepOutcome {
    Done,
    Conflict(String),
    Missing(String),
    Error(String),
}

struct UndoContext<'a> {
    op: &'a OpFull,
    kind: &'a str,
    mode: FileMode,
    policy: ConflictPolicy,
    /// Paths and asset ids of copy items scheduled for deletion in this undo;
    /// a keeper copy must never be one of them.
    delete_paths: HashSet<String>,
    delete_asset_ids: HashSet<i64>,
}

fn collect_copy_delete_set(items: &[OpItemRow], mode: FileMode) -> (HashSet<String>, HashSet<i64>) {
    let mut paths_set = HashSet::new();
    let mut ids = HashSet::new();
    if mode != FileMode::Copy {
        return (paths_set, ids);
    }
    for it in items {
        if matches!(
            it.result.as_str(),
            R_DONE | R_UNDO_CONFLICT | R_MISSING | R_UNDOING | R_RUNNING
        ) {
            paths_set.insert(paths::path_key(&it.m.after_path.to_string_lossy()));
            if let Some(id) = it.asset_id {
                ids.insert(id);
            }
        }
    }
    (paths_set, ids)
}

/// Undo a single item (both for manual undo and undo crash recovery).
fn undo_one(conn: &Connection, ctx: &UndoContext<'_>, item: &OpItemRow) -> StepOutcome {
    let m = &item.m;
    let op_id = &ctx.op.id;
    let Some(expected) = m.content_hash.clone() else {
        return StepOutcome::Conflict("缺少内容标识，无法验证文件身份".into());
    };

    if ctx.kind == KIND_IMPORT && ctx.mode == FileMode::Copy {
        return undo_copy_import_item(conn, ctx, item, &expected);
    }

    // ----- move kinds (import-move / assign / recycle / rename / merge) -----
    // 1) Identity checks: live bytes at after_path and matching index row.
    if !m.after_path.exists() {
        if m.before_path.exists() {
            // Already back at the source (crash between file move and row
            // update, or a previous interrupted attempt): reconcile bookkeeping.
            if verify_live_hash(&m.before_path, &expected).is_ok() {
                match ctx.kind {
                    KIND_IMPORT => {
                        if let Some(id) = item.asset_id {
                            match load_asset_row(conn, id) {
                                Ok(Some(row)) => {
                                    if row_matches_after(&row, m, &expected, false)
                                        && delete_asset_row_exact(conn, id, m, &expected).is_ok()
                                    {
                                        return StepOutcome::Done;
                                    }
                                }
                                Ok(None) => return StepOutcome::Done,
                                Err(_) => {}
                            }
                        }
                        return StepOutcome::Conflict(
                            "文件已回到原位置，但导入索引行无法确认".into(),
                        );
                    }
                    _ => {
                        if let Ok(Some(row)) = load_asset_row(conn, m.asset_id) {
                            if row_matches_before(&row, m, &expected) {
                                return StepOutcome::Done;
                            }
                            if row_matches_after(&row, m, &expected, ctx.kind == KIND_RECYCLE)
                                && update_asset_before(conn, m).is_ok()
                            {
                                return StepOutcome::Done;
                            }
                        }
                        return StepOutcome::Conflict("文件已回到原位置，但索引行无法确认".into());
                    }
                }
            }
        }
        return StepOutcome::Missing(format!("待撤销文件缺失：{}", m.after_filename));
    }

    if let Err(reason) = verify_live_hash(&m.after_path, &expected) {
        return StepOutcome::Conflict(format!("{}（{}）", reason, m.after_filename));
    }

    // Row must still describe the after-state we recorded.
    match ctx.kind {
        KIND_IMPORT => {
            let Some(id) = item.asset_id else {
                return StepOutcome::Conflict("导入项缺少资产 ID，无法撤销".into());
            };
            let Ok(Some(row)) = load_asset_row(conn, id) else {
                return StepOutcome::Conflict("导入资产行不存在，无法安全撤销".into());
            };
            if !row_matches_after(&row, m, &expected, false) {
                return StepOutcome::Conflict("导入资产行已变化，拒绝撤销".into());
            }
        }
        KIND_RECYCLE => {
            let Ok(Some(row)) = load_asset_row(conn, m.asset_id) else {
                return StepOutcome::Conflict("回收索引行不存在，无法撤销".into());
            };
            if !row_matches_after(&row, m, &expected, true) {
                return StepOutcome::Conflict("回收索引行已变化，拒绝撤销".into());
            }
        }
        _ => {
            let Ok(Some(row)) = load_asset_row(conn, m.asset_id) else {
                return StepOutcome::Conflict("索引行不存在，无法撤销".into());
            };
            if !row_matches_after(&row, m, &expected, false) {
                return StepOutcome::Conflict("索引行已变化，拒绝撤销".into());
            }
        }
    }

    // 2) Choose target (original location or _restored suffix).
    let mut filename = m.before_filename.clone();
    let mut target = m.before_path.clone();
    let mut rel = m.before_rel.clone();
    if target.exists() {
        match ctx.policy {
            ConflictPolicy::Reject => {
                return StepOutcome::Conflict(format!("原位置已被占用：{}", m.before_filename));
            }
            ConflictPolicy::SuffixRestored => {
                filename = unique_restored_name(&m.before_path);
                target = m.before_path.with_file_name(&filename);
                rel = rel_with_filename(&m.before_rel, &filename);
            }
        }
    }

    // 3) Move back with live identity verification.
    if let Err(e) = verified_move(&m.after_path, &target, Some(&expected), true) {
        let msg = e.to_string();
        if msg.contains("目标已存在") {
            return StepOutcome::Conflict(format!("原位置已被占用：{}", m.before_filename));
        }
        return StepOutcome::Error(format!("{}：{msg}", m.before_filename));
    }

    test_pause("undo_between_file_and_index");
    // 4) Update index + journal; roll the file back on DB failure.
    let db_res: AppResult<()> = (|| {
        if ctx.kind == KIND_IMPORT {
            delete_import_asset_exact(conn, item.asset_id, m, &expected)?;
            update_item_before(conn, op_id, item.seq, &target, &rel, &filename)?;
        } else if filename != m.before_filename {
            update_asset_restored(conn, m, &target, &rel, &filename)?;
            update_item_before(conn, op_id, item.seq, &target, &rel, &filename)?;
        } else {
            update_asset_before(conn, m)?;
        }
        // Verify the resulting index state.
        if ctx.kind != KIND_IMPORT {
            let row = load_asset_row(conn, m.asset_id)?
                .ok_or_else(|| AppError::Other("索引行撤销后消失".into()))?;
            let path_ok = paths::same_path(&row.path, &target.to_string_lossy());
            let rel_ok = paths::path_key(&row.rel_path) == paths::path_key(&rel);
            let name_ok = row.filename == filename;
            let hash_ok = row.content_hash.as_deref() == Some(expected.as_str());
            if !(path_ok && rel_ok && name_ok && hash_ok && row.status == "active") {
                return Err(AppError::Other("索引行撤销后校验不一致".into()));
            }
        }
        Ok(())
    })();
    if let Err(e) = db_res {
        let rolled = verified_move(&target, &m.after_path, Some(&expected), true);
        return match rolled {
            Ok(()) => StepOutcome::Error(format!(
                "{} 索引更新失败，文件已退回：{e}",
                m.before_filename
            )),
            Err(rb) => StepOutcome::Conflict(format!(
                "{} 索引更新失败（{e}），且文件回退失败（{rb}）；文件位于 {}",
                m.before_filename,
                target.display()
            )),
        };
    }
    StepOutcome::Done
}

fn undo_copy_import_item(
    conn: &Connection,
    ctx: &UndoContext<'_>,
    item: &OpItemRow,
    expected: &str,
) -> StepOutcome {
    let m = &item.m;
    if !m.after_path.exists() {
        // Copy already gone: reconcile the index row if it still matches.
        if let Some(id) = item.asset_id {
            if let Ok(Some(row)) = load_asset_row(conn, id) {
                if row_matches_after(&row, m, expected, false) {
                    if delete_asset_row_exact(conn, id, m, expected).is_ok() {
                        return StepOutcome::Done;
                    }
                    return StepOutcome::Conflict("副本已删除，但索引行清理失败".into());
                }
                return StepOutcome::Conflict("副本已消失，但索引行已变化".into());
            }
        }
        return StepOutcome::Done;
    }
    if let Err(reason) = verify_live_hash(&m.after_path, expected) {
        return StepOutcome::Conflict(format!("{}（{}）", reason, m.after_filename));
    }
    // The index row (if present) must still describe our imported copy.
    let row_opt = match item.asset_id {
        Some(id) => match load_asset_row(conn, id) {
            Ok(row) => row,
            Err(e) => return StepOutcome::Error(format!("读取索引失败：{e}")),
        },
        None => None,
    };
    if let Some(row) = &row_opt {
        if !row_matches_after(row, m, expected, false) {
            return StepOutcome::Conflict("导入资产行已变化，拒绝删除副本".into());
        }
    }
    // 1) unique annotations block automated cleanup.
    let ann_id = if m.asset_id > 0 {
        m.asset_id
    } else {
        item.asset_id.unwrap_or(0)
    };
    if let Some(ann) = asset_unique_annotations(conn, ann_id) {
        return StepOutcome::Conflict(format!(
            "该副本带有独有标注（{ann}），不能自动清理；已保留文件与索引"
        ));
    }
    // 2) an independent, readable, byte-identical copy must remain kept.
    let kept = find_kept_copy(
        conn,
        ctx.op.root_id,
        expected,
        &m.after_path,
        Some(&m.before_path),
        &ctx.delete_paths,
        &ctx.delete_asset_ids,
    );
    if let Err(reasons) = kept {
        return StepOutcome::Conflict(format!(
            "源已不可用且未找到可确认保留的相同副本（{}）；已保留文件与索引",
            reasons.join("；")
        ));
    }
    // 3) quarantine → verify → delete row → remove quarantined bytes.
    let q = match quarantine_rename(&m.after_path) {
        Ok(q) => q,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return StepOutcome::Missing(format!("导入副本缺失：{}", m.after_filename));
        }
        Err(e) => return StepOutcome::Error(format!("无法锁定副本（{e}）：{}", m.after_filename)),
    };
    match hash::content_hash(&q) {
        Ok(h) if h == expected => {}
        Ok(_) => {
            let _ = unquarantine(&q, &m.after_path);
            return StepOutcome::Conflict("副本在撤销瞬间被替换，已恢复原状".into());
        }
        Err(e) => {
            let _ = unquarantine(&q, &m.after_path);
            return StepOutcome::Error(format!("副本不可读（{e}），已恢复原状"));
        }
    }
    if let Some(row) = &row_opt {
        let tx = match conn.unchecked_transaction() {
            Ok(tx) => tx,
            Err(e) => {
                let _ = unquarantine(&q, &m.after_path);
                return StepOutcome::Error(format!("开启事务失败：{e}"));
            }
        };
        let deleted = tx.execute(
            "DELETE FROM assets WHERE id = ?1 AND root_id = ?2 AND path = ?3 AND rel_path = ?4
               AND content_hash = ?5",
            rusqlite::params![row.id, row.root_id, row.path, row.rel_path, expected],
        );
        match deleted {
            Ok(1) => {
                if let Err(e) = tx.commit() {
                    let _ = unquarantine(&q, &m.after_path);
                    return StepOutcome::Error(format!("提交索引删除失败：{e}"));
                }
            }
            Ok(n) => {
                drop(tx);
                let _ = unquarantine(&q, &m.after_path);
                return StepOutcome::Conflict(format!("删除索引行影响行数异常（{n}）"));
            }
            Err(e) => {
                drop(tx);
                let _ = unquarantine(&q, &m.after_path);
                return StepOutcome::Error(format!("删除索引行失败：{e}"));
            }
        }
    }
    match std::fs::remove_file(&q) {
        Ok(()) => StepOutcome::Done,
        Err(e) => StepOutcome::Conflict(format!(
            "副本已从索引移除但文件清理失败（{e}），数据保留在 {}",
            q.display()
        )),
    }
}

fn rel_with_filename(before_rel: &str, filename: &str) -> String {
    match paths::normalize_rel(before_rel).rsplit_once('/') {
        Some((dir, _)) if !dir.is_empty() => format!("{dir}/{filename}"),
        _ => filename.to_string(),
    }
}

/// Undo a completed (or partially completed) operation.
///
/// Strict per-library ordering is validated first (latest step only). Items
/// whose file/row no longer matches the recorded identity are kept as visible
/// conflicts; resolved items are reverted; retrying processes only the
/// remaining unresolved items.
pub fn undo_op(conn: &Connection, op_id: &str, policy: ConflictPolicy) -> AppResult<UndoOutcome> {
    let meta = validate_undo_order(conn, op_id)?;
    let op = load_op_full(conn, op_id)?;
    if meta.kind != op.kind || meta.root_id != op.root_id {
        return Err(AppError::Other("操作状态在撤销开始前发生变化".into()));
    }
    let mode = op_mode(&op.kind, &op.params);
    let mut items = load_items(conn, op_id)?;

    let is_candidate = |r: &str| matches!(r, R_DONE | R_UNDO_CONFLICT | R_MISSING | R_UNDOING);
    let candidates: Vec<i64> = items
        .iter()
        .filter(|i| is_candidate(&i.result))
        .map(|i| i.seq)
        .collect();

    if candidates.is_empty() {
        // Nothing left to revert; finalize only when nothing unresolved remains.
        let unresolved = count_unresolved_undo(conn, op_id)?;
        if unresolved > 0 {
            let err = format!("仍有 {unresolved} 项未能撤销（缺失/冲突/失败），请处理后再试");
            conn.execute(
                "UPDATE ops SET status = ?1, error = ?2 WHERE id = ?3",
                rusqlite::params![S_PARTIAL, err, op_id],
            )?;
            return Err(AppError::Other(err));
        }
        finalize_undone(conn, op_id)?;
        return Ok(UndoOutcome::default());
    }

    // Persist the undoing state before touching any file.
    conn.execute(
        "UPDATE ops SET status = ?1, error = NULL WHERE id = ?2",
        rusqlite::params![S_UNDOING, op_id],
    )?;

    let (delete_paths, delete_asset_ids) = collect_copy_delete_set(&items, mode);
    let ctx = UndoContext {
        op: &op,
        kind: &op.kind,
        mode,
        policy,
        delete_paths,
        delete_asset_ids,
    };

    let mut outcome = UndoOutcome::default();
    for seq in candidates.iter().rev().copied() {
        let Some(item) = items.iter().find(|i| i.seq == seq) else {
            continue;
        };
        if item.result == R_UNDOING && item.m.content_hash.is_none() {
            let msg = "缺少内容标识，无法恢复撤销意图".to_string();
            let _ = mark_item(conn, op_id, seq, R_UNDO_CONFLICT, Some(&msg));
            outcome
                .conflicts
                .push(format!("{}：{msg}", item.m.before_filename));
            outcome.items.push(ItemFailure {
                seq,
                asset_id: item.asset_id,
                filename: item.m.before_filename.clone(),
                result: R_UNDO_CONFLICT.into(),
                reason: msg,
                actual_path: Some(item.m.after_path.to_string_lossy().to_string()),
            });
            continue;
        }
        let _ = mark_item(conn, op_id, seq, R_UNDOING, None);
        test_pause("undo_after_intent");
        let step = undo_one(conn, &ctx, item);
        match step {
            StepOutcome::Done => {
                test_pause("undo_after_file_index");
                let _ = mark_item(conn, op_id, seq, R_UNDONE, None);
                test_pause("undo_after_index");
                outcome.reverted += 1;
            }
            StepOutcome::Conflict(msg) => {
                let result = if msg.starts_with("待撤销文件缺失") {
                    R_MISSING
                } else {
                    R_UNDO_CONFLICT
                };
                let _ = mark_item(conn, op_id, seq, result, Some(&msg));
                if result == R_MISSING {
                    outcome.missing += 1;
                } else {
                    outcome
                        .conflicts
                        .push(format!("{}：{msg}", item.m.before_filename));
                }
                outcome.items.push(ItemFailure {
                    seq,
                    asset_id: item.asset_id,
                    filename: item.m.before_filename.clone(),
                    result: result.into(),
                    reason: msg,
                    actual_path: Some(item.m.after_path.to_string_lossy().to_string()),
                });
            }
            StepOutcome::Missing(msg) => {
                let _ = mark_item(conn, op_id, seq, R_MISSING, Some(&msg));
                outcome.missing += 1;
                outcome.items.push(ItemFailure {
                    seq,
                    asset_id: item.asset_id,
                    filename: item.m.before_filename.clone(),
                    result: R_MISSING.into(),
                    reason: msg,
                    actual_path: Some(item.m.after_path.to_string_lossy().to_string()),
                });
            }
            StepOutcome::Error(msg) => {
                let _ = mark_item(conn, op_id, seq, R_UNDO_CONFLICT, Some(&msg));
                outcome
                    .errors
                    .push(format!("{}：{msg}", item.m.before_filename));
                outcome.items.push(ItemFailure {
                    seq,
                    asset_id: item.asset_id,
                    filename: item.m.before_filename.clone(),
                    result: R_UNDO_CONFLICT.into(),
                    reason: msg,
                    actual_path: Some(item.m.after_path.to_string_lossy().to_string()),
                });
            }
        }
        // Refresh cached row state for later delete-set decisions.
        if let Some(it) = items.iter_mut().find(|i| i.seq == seq) {
            if let Some(state) = conn
                .query_row(
                    "SELECT result FROM op_items WHERE op_id = ?1 AND seq = ?2",
                    rusqlite::params![op_id, seq],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
            {
                it.result = state;
            }
        }
    }

    let unresolved = count_unresolved_undo(conn, op_id)?;
    let ok = outcome.conflicts.is_empty()
        && outcome.errors.is_empty()
        && outcome.missing == 0
        && unresolved == 0;
    if ok {
        finalize_undone(conn, op_id)?;
    } else {
        let err = format!(
            "撤销未完全成功（未解决项未能撤销）：本次已撤销 {}，缺失 {}，冲突 {}，错误 {}（{}）",
            outcome.reverted,
            outcome.missing,
            outcome.conflicts.len(),
            outcome.errors.len(),
            outcome
                .conflicts
                .iter()
                .chain(outcome.errors.iter())
                .cloned()
                .collect::<Vec<_>>()
                .join("；")
        );
        conn.execute(
            "UPDATE ops SET status = ?1, error = ?2 WHERE id = ?3",
            rusqlite::params![S_PARTIAL, err, op_id],
        )?;
    }
    Ok(outcome)
}

fn count_unresolved_undo(conn: &Connection, op_id: &str) -> AppResult<i64> {
    Ok(conn.query_row(
        "SELECT COUNT(*) FROM op_items
         WHERE op_id = ?1
           AND result IN ('pending', 'running', 'done', 'undoing', 'undo_conflict',
                          'missing', 'redoing')",
        [op_id],
        |r| r.get(0),
    )?)
}

fn finalize_undone(conn: &Connection, op_id: &str) -> AppResult<()> {
    // undo_seq is monotonic within the library's undone stack.
    let root: Option<i64> = conn
        .query_row("SELECT root_id FROM ops WHERE id = ?1", [op_id], |r| {
            r.get(0)
        })
        .optional()?
        .flatten();
    let next_seq: i64 = conn.query_row(
        "SELECT COALESCE(MAX(undo_seq), 0) + 1 FROM ops WHERE (?1 IS NULL OR root_id = ?1)",
        [root],
        |r| r.get(0),
    )?;
    conn.execute(
        "UPDATE ops SET status = ?1, undone_at = strftime('%s', 'now'),
                undo_seq = ?2, error = NULL
         WHERE id = ?3",
        rusqlite::params![S_UNDONE, next_seq, op_id],
    )?;
    Ok(())
}

/* ------------------------------ redo ------------------------------- */

fn redo_one(conn: &Connection, kind: &str, item: &OpItemRow) -> Result<(), String> {
    let m = &item.m;
    let Some(expected) = m.content_hash.clone() else {
        return Err("缺少内容标识，无法验证文件身份".into());
    };
    if !m.before_path.exists() {
        return Err(format!("重做失败：源文件不存在 {}", m.before_filename));
    }
    if m.after_path.exists() {
        return Err(format!("重做失败：目标已存在 {}", m.after_filename));
    }
    verify_live_hash(&m.before_path, &expected)?;
    // Index row must be in the before-state.
    let row = load_asset_row(conn, m.asset_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "重做失败：索引行不存在".to_string())?;
    if !row_matches_before(&row, m, &expected) {
        return Err("重做失败：索引行已变化，拒绝重做".to_string());
    }
    verified_move(&m.before_path, &m.after_path, Some(&expected), true)
        .map_err(|e| e.to_string())?;
    test_pause("redo_between_file_and_index");
    let deleted = kind == KIND_RECYCLE;
    if let Err(e) = update_asset_after(conn, m, deleted) {
        let rolled = verified_move(&m.after_path, &m.before_path, Some(&expected), true);
        return Err(match rolled {
            Ok(()) => format!("{} 索引更新失败，文件已退回：{e}", m.after_filename),
            Err(rb) => format!(
                "{} 索引更新失败（{e}），且文件回退失败（{rb}）",
                m.after_filename
            ),
        });
    }
    let check = load_asset_row(conn, m.asset_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "重做后索引行消失".to_string())?;
    if !row_matches_after(&check, m, &expected, deleted) {
        return Err("重做后索引行校验不一致".into());
    }
    Ok(())
}

/// Re-apply an undone operation (assign / recycle / rename / merge; import is
/// not redoable). Strictly ordered per library and verified item by item.
pub fn redo_op(conn: &Connection, op_id: &str) -> AppResult<usize> {
    let op = validate_redo_order(conn, op_id)?;
    let items = load_items(conn, op_id)?;
    let candidates: Vec<&OpItemRow> = items.iter().filter(|i| i.result == R_UNDONE).collect();
    if candidates.is_empty() {
        if items.is_empty() {
            // Metadata-only op (empty character rename/merge).
            conn.execute(
                "UPDATE ops SET status = ?1, undone_at = NULL, undo_seq = NULL,
                        finished_at = strftime('%s', 'now'), error = NULL
                 WHERE id = ?2",
                rusqlite::params![S_DONE, op_id],
            )?;
            return Ok(0);
        }
        // A previous partial redo may have left only done items plus failed
        // forward items; finalize when nothing remains undone.
        let remaining: i64 = conn.query_row(
            "SELECT COUNT(*) FROM op_items WHERE op_id = ?1 AND result = 'undone'",
            [op_id],
            |r| r.get(0),
        )?;
        if remaining == 0 {
            conn.execute(
                "UPDATE ops SET status = ?1, undone_at = NULL, undo_seq = NULL,
                        finished_at = strftime('%s', 'now'), error = NULL
                 WHERE id = ?2",
                rusqlite::params![S_DONE, op_id],
            )?;
            return Ok(0);
        }
        return Err(AppError::Other("没有可重做的明细".into()));
    }

    conn.execute(
        "UPDATE ops SET status = ?1, error = NULL WHERE id = ?2",
        rusqlite::params![S_REDOING, op_id],
    )?;
    let mut done = 0usize;
    let mut first_err: Option<String> = None;
    for item in &candidates {
        let _ = mark_item(conn, op_id, item.seq, R_REDOING, None);
        test_pause("redo_after_intent");
        match redo_one(conn, &op.kind, item) {
            Ok(()) => {
                test_pause("redo_after_file_index");
                let _ = mark_item(conn, op_id, item.seq, R_DONE, None);
                test_pause("redo_after_index");
                done += 1;
            }
            Err(msg) => {
                // Leave the item `undone` so a retry re-attempts only this
                // and later items; successful items stay done (retry-safe).
                let _ = mark_item(conn, op_id, item.seq, R_UNDONE, Some(&msg));
                first_err = Some(format!("{}：{msg}", item.m.before_filename));
                break;
            }
        }
    }
    let remaining: i64 = conn.query_row(
        "SELECT COUNT(*) FROM op_items WHERE op_id = ?1 AND result IN ('undone', 'redoing')",
        [op_id],
        |r| r.get(0),
    )?;
    if let Some(err) = first_err {
        let msg = format!("重做未完成（已重做 {done} 项）：{err}");
        conn.execute(
            "UPDATE ops SET status = ?1, error = ?2 WHERE id = ?3",
            rusqlite::params![S_UNDONE, msg, op_id],
        )?;
        return Err(AppError::Other(msg));
    }
    if remaining > 0 {
        let msg = format!("重做未完成：仍有 {remaining} 项未重做");
        conn.execute(
            "UPDATE ops SET status = ?1, error = ?2 WHERE id = ?3",
            rusqlite::params![S_UNDONE, msg, op_id],
        )?;
        return Err(AppError::Other(msg));
    }
    conn.execute(
        "UPDATE ops SET status = ?1, undone_at = NULL, undo_seq = NULL,
                finished_at = strftime('%s', 'now'), error = NULL
         WHERE id = ?2",
        rusqlite::params![S_DONE, op_id],
    )?;
    Ok(done)
}

/* ------------------------------ recovery ------------------------------- */

fn op_items_count(conn: &Connection, op_id: &str, result: &str) -> i64 {
    conn.query_row(
        "SELECT COUNT(*) FROM op_items WHERE op_id = ?1 AND result = ?2",
        rusqlite::params![op_id, result],
        |r| r.get(0),
    )
    .unwrap_or(0)
}

/// Startup recovery: reconcile every interrupted forward / undo / redo
/// operation from on-disk facts. Idempotent: after the first pass no
/// transient item state remains, so a second call performs no file actions.
pub fn recover_all(conn: &Connection) -> RecoveryReport {
    let mut report = RecoveryReport::default();
    let pending: Vec<(String, String)> = {
        let Ok(mut stmt) = conn.prepare(
            "SELECT id, status FROM ops
             WHERE status IN ('planned', 'running', 'undoing', 'redoing')
             ORDER BY rowid ASC",
        ) else {
            return report;
        };
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)));
        match rows {
            Ok(rows) => rows.filter_map(|r| r.ok()).collect(),
            Err(_) => return report,
        }
    };
    for (op_id, status) in pending {
        let root: Option<String> = conn
            .query_row(
                "SELECT path FROM roots WHERE id = (SELECT root_id FROM ops WHERE id=?1)",
                [&op_id],
                |r| r.get(0),
            )
            .ok();
        if root
            .as_ref()
            .is_some_and(|p| crate::access::legacy(Path::new(p)))
        {
            report.messages.push(crate::access::READ_ONLY.into());
            continue;
        }
        let res = match status.as_str() {
            S_UNDOING => recover_undoing(conn, &op_id),
            S_REDOING => recover_redoing(conn, &op_id),
            _ => recover_forward(conn, &op_id),
        };
        match res {
            Ok(msg) => {
                report.recovered += 1;
                report.messages.push(msg);
            }
            Err(e) => {
                let msg = format!("恢复 {op_id} 失败：{e}");
                // Never leave transient states behind: fall back to partial.
                let _ = conn.execute(
                    "UPDATE ops SET status = ?1, error = ?2 WHERE id = ?3",
                    rusqlite::params![S_PARTIAL, msg, op_id],
                );
                let _ = conn.execute(
                    "UPDATE op_items SET result = 'undo_conflict', error = COALESCE(error, '恢复失败，待人工处理')
                     WHERE op_id = ?1 AND result IN ('pending', 'running', 'undoing', 'redoing')",
                    [&op_id],
                );
                report.messages.push(msg);
            }
        }
    }
    report
}

fn recover_forward(conn: &Connection, op_id: &str) -> AppResult<String> {
    let op = load_op_full(conn, op_id)?;
    let mode = op_mode(&op.kind, &op.params);
    let items = load_items(conn, op_id)?;
    let is_copy_import = op.kind == KIND_IMPORT && mode == FileMode::Copy;
    let (delete_paths, delete_asset_ids) = {
        let mut p = HashSet::new();
        let mut ids = HashSet::new();
        if is_copy_import {
            for it in &items {
                if matches!(it.result.as_str(), R_DONE | R_RUNNING | R_UNDOING) {
                    p.insert(paths::path_key(&it.m.after_path.to_string_lossy()));
                    if let Some(id) = it.asset_id {
                        ids.insert(id);
                    }
                }
            }
        }
        (p, ids)
    };

    let mut reverted = 0usize;
    let mut executed = 0usize;
    let mut conflicts = 0usize;
    let mut errors: Vec<String> = Vec::new();
    let mut messages: Vec<String> = Vec::new();

    for item in items.iter().rev() {
        let m = &item.m;
        // Forward-conflict/failed/skipped/cancelled items never touched disk.
        if matches!(
            item.result.as_str(),
            R_CONFLICT | R_FAILED | R_SKIPPED | R_CANCELLED | R_UNDONE | R_REVERTED | R_PURGED
        ) {
            continue;
        }
        let legacy = m.content_hash.is_none();
        // Pending items written by this build's intent-first protocol were
        // never started. Legacy pending items must be inspected on disk.
        if item.result == R_PENDING && !legacy {
            let _ = mark_item(conn, op_id, item.seq, R_CANCELLED, Some("中断前未执行"));
            continue;
        }
        let expected_opt = m.content_hash.clone();
        if item.result == R_PENDING && legacy {
            // Conservative legacy handling: never guess ownership.
            if m.after_path.exists() {
                let _ = mark_item(
                    conn,
                    op_id,
                    item.seq,
                    R_UNDO_CONFLICT,
                    Some("旧记录缺少内容标识，保留现场待人工处理"),
                );
                conflicts += 1;
            } else {
                let _ = mark_item(conn, op_id, item.seq, R_CANCELLED, Some("中断前未执行"));
            }
            continue;
        }

        // Executed (running/done/undoing) item → roll back to before-state.
        executed += 1;
        let Some(expected) = expected_opt else {
            let _ = mark_item(
                conn,
                op_id,
                item.seq,
                R_UNDO_CONFLICT,
                Some("旧记录缺少内容标识，保留现场待人工处理"),
            );
            conflicts += 1;
            continue;
        };

        if is_copy_import {
            // ---- copy import rollback (protect the last copy) ----
            let row_opt = match item.asset_id {
                Some(id) => load_asset_row(conn, id)?,
                None => None,
            };
            if let Some(row) = &row_opt {
                if !row_matches_after(row, m, &expected, false) {
                    let msg = "导入索引行与日志不一致，保留现场".to_string();
                    let _ = mark_item(conn, op_id, item.seq, R_UNDO_CONFLICT, Some(&msg));
                    conflicts += 1;
                    continue;
                }
            } else if item.asset_id.is_some() {
                // Asset id recorded but row gone — treat as already rolled back
                // if the copy is gone too.
            }
            if !m.after_path.exists() {
                if let Some(row) = &row_opt {
                    if let Err(e) = delete_asset_row_exact(conn, row.id, m, &expected) {
                        errors.push(format!("{}：{e}", m.after_filename));
                        let _ =
                            mark_item(conn, op_id, item.seq, R_UNDO_CONFLICT, Some(&e.to_string()));
                        continue;
                    }
                }
                let _ = mark_item(conn, op_id, item.seq, R_REVERTED, None);
                reverted += 1;
                continue;
            }
            if let Err(reason) = verify_live_hash(&m.after_path, &expected) {
                let msg = format!("{reason}（{}）；保留现场", m.after_filename);
                let _ = mark_item(conn, op_id, item.seq, R_UNDO_CONFLICT, Some(&msg));
                conflicts += 1;
                continue;
            }
            let ann_id = if m.asset_id > 0 {
                m.asset_id
            } else {
                item.asset_id.unwrap_or(0)
            };
            if let Some(ann) = asset_unique_annotations(conn, ann_id) {
                let msg = format!("副本带有独有标注（{ann}），保留文件与索引");
                let _ = mark_item(conn, op_id, item.seq, R_UNDO_CONFLICT, Some(&msg));
                conflicts += 1;
                continue;
            }
            match find_kept_copy(
                conn,
                op.root_id,
                &expected,
                &m.after_path,
                Some(&m.before_path),
                &delete_paths,
                &delete_asset_ids,
            ) {
                Ok(_) => {}
                Err(reasons) => {
                    let msg = format!(
                        "源已不可用且未找到可确认保留的相同副本（{}）；保留文件与索引",
                        reasons.join("；")
                    );
                    let _ = mark_item(conn, op_id, item.seq, R_UNDO_CONFLICT, Some(&msg));
                    conflicts += 1;
                    continue;
                }
            }
            let q = match quarantine_rename(&m.after_path) {
                Ok(q) => q,
                Err(e) => {
                    let msg = format!("无法锁定副本（{e}）");
                    let _ = mark_item(conn, op_id, item.seq, R_UNDO_CONFLICT, Some(&msg));
                    conflicts += 1;
                    continue;
                }
            };
            match hash::content_hash(&q) {
                Ok(h) if h == expected => {}
                Ok(_) => {
                    let _ = unquarantine(&q, &m.after_path);
                    let msg = "副本在恢复瞬间被替换，已恢复原状".to_string();
                    let _ = mark_item(conn, op_id, item.seq, R_UNDO_CONFLICT, Some(&msg));
                    conflicts += 1;
                    continue;
                }
                Err(e) => {
                    let _ = unquarantine(&q, &m.after_path);
                    let msg = format!("副本不可读（{e}），已恢复原状");
                    let _ = mark_item(conn, op_id, item.seq, R_UNDO_CONFLICT, Some(&msg));
                    conflicts += 1;
                    continue;
                }
            }
            if let Some(row) = row_opt {
                match conn.execute("DELETE FROM assets WHERE id = ?1", [row.id]) {
                    Ok(1) => {}
                    Ok(n) => {
                        let _ = unquarantine(&q, &m.after_path);
                        let msg = format!("删除索引行影响行数异常（{n}）");
                        let _ = mark_item(conn, op_id, item.seq, R_UNDO_CONFLICT, Some(&msg));
                        conflicts += 1;
                        continue;
                    }
                    Err(e) => {
                        let _ = unquarantine(&q, &m.after_path);
                        let msg = format!("删除索引行失败：{e}");
                        let _ = mark_item(conn, op_id, item.seq, R_UNDO_CONFLICT, Some(&msg));
                        conflicts += 1;
                        continue;
                    }
                }
            }
            match std::fs::remove_file(&q) {
                Ok(()) => {
                    let _ = mark_item(conn, op_id, item.seq, R_REVERTED, None);
                    reverted += 1;
                }
                Err(e) => {
                    let msg = format!(
                        "索引已清理但文件删除失败（{e}），数据保留在 {}",
                        q.display()
                    );
                    let _ = mark_item(conn, op_id, item.seq, R_UNDO_CONFLICT, Some(&msg));
                    conflicts += 1;
                }
            }
            continue;
        }

        // ---- move kinds rollback ----
        let before = m.before_path.exists();
        let after = m.after_path.exists();
        if !after && !before {
            let _ = mark_item(conn, op_id, item.seq, R_MISSING, Some("文件已缺失"));
            errors.push(format!("{}：文件已缺失", m.before_filename));
            continue;
        }
        if before && !after {
            // Already at the source: reconcile the index row (补记).
            if verify_live_hash(&m.before_path, &expected).is_err() {
                let msg = "原位置文件内容与记录不一致，保留现场".to_string();
                let _ = mark_item(conn, op_id, item.seq, R_UNDO_CONFLICT, Some(&msg));
                conflicts += 1;
                continue;
            }
            match reconcile_row_before(conn, &op.kind, item, m, &expected) {
                Ok(()) => {
                    let _ = mark_item(conn, op_id, item.seq, R_REVERTED, None);
                    reverted += 1;
                }
                Err(msg) => {
                    let _ = mark_item(conn, op_id, item.seq, R_UNDO_CONFLICT, Some(&msg));
                    conflicts += 1;
                }
            }
            continue;
        }
        if before && after {
            // Both exist: only safe when both are the recorded bytes (copy
            // fallback interrupted before source deletion) — drop the copy.
            let before_ok = verify_live_hash(&m.before_path, &expected).is_ok();
            let after_ok = verify_live_hash(&m.after_path, &expected).is_ok();
            if before_ok && after_ok {
                match reconcile_row_before(conn, &op.kind, item, m, &expected) {
                    Ok(()) => {}
                    Err(msg) => {
                        let _ = mark_item(conn, op_id, item.seq, R_UNDO_CONFLICT, Some(&msg));
                        conflicts += 1;
                        continue;
                    }
                }
                match verified_remove(&m.after_path, &expected) {
                    Ok(()) => {
                        let _ = mark_item(conn, op_id, item.seq, R_REVERTED, None);
                        reverted += 1;
                    }
                    Err(e) => {
                        let _ = mark_item(conn, op_id, item.seq, R_UNDO_CONFLICT, Some(&e));
                        conflicts += 1;
                    }
                }
            } else {
                let msg = "恢复冲突：原位置与目标位置均存在且内容不一致，保留两份".to_string();
                let _ = mark_item(conn, op_id, item.seq, R_UNDO_CONFLICT, Some(&msg));
                conflicts += 1;
            }
            continue;
        }
        // Only after exists → move back after verifying bytes + row.
        if let Err(reason) = verify_live_hash(&m.after_path, &expected) {
            let msg = format!("{reason}；保留现场");
            let _ = mark_item(conn, op_id, item.seq, R_UNDO_CONFLICT, Some(&msg));
            conflicts += 1;
            continue;
        }
        // Row identity before touching the file (import rows may be absent if
        // the crash happened before the hook transaction; that is fine).
        if op.kind == KIND_IMPORT {
            if let Some(id) = item.asset_id {
                if let Some(row) = load_asset_row(conn, id)? {
                    if !row_matches_after(&row, m, &expected, false) {
                        let msg = "导入索引行与日志不一致，保留现场".to_string();
                        let _ = mark_item(conn, op_id, item.seq, R_UNDO_CONFLICT, Some(&msg));
                        conflicts += 1;
                        continue;
                    }
                }
            }
        } else if let Some(row) = load_asset_row(conn, m.asset_id)? {
            if !row_matches_after(&row, m, &expected, op.kind == KIND_RECYCLE) {
                // Row may still be at before (crash before index update) or
                // already at after. Mismatch either way → keep visible.
                if !row_matches_before(&row, m, &expected) {
                    let msg = "索引行与日志不一致，保留现场".to_string();
                    let _ = mark_item(conn, op_id, item.seq, R_UNDO_CONFLICT, Some(&msg));
                    conflicts += 1;
                    continue;
                }
            }
        } else {
            let msg = "索引行不存在，保留现场".to_string();
            let _ = mark_item(conn, op_id, item.seq, R_UNDO_CONFLICT, Some(&msg));
            conflicts += 1;
            continue;
        }
        if let Err(e) = verified_move(&m.after_path, &m.before_path, Some(&expected), true) {
            let msg = format!("{e}");
            let _ = mark_item(conn, op_id, item.seq, R_UNDO_CONFLICT, Some(&msg));
            conflicts += 1;
            continue;
        }
        match reconcile_row_before(conn, &op.kind, item, m, &expected) {
            Ok(()) => {
                let _ = mark_item(conn, op_id, item.seq, R_REVERTED, None);
                reverted += 1;
            }
            Err(msg) => {
                let rolled = verified_move(&m.before_path, &m.after_path, Some(&expected), true);
                let final_msg = match rolled {
                    Ok(()) => format!("索引回退失败，文件已恢复原位：{msg}"),
                    Err(rb) => format!("索引回退失败（{msg}），文件回退亦失败（{rb}）"),
                };
                let _ = mark_item(conn, op_id, item.seq, R_UNDO_CONFLICT, Some(&final_msg));
                errors.push(format!("{}：{final_msg}", m.before_filename));
            }
        }
    }

    let ok = conflicts == 0 && errors.is_empty();
    let status = if !ok {
        S_PARTIAL
    } else if executed == 0 {
        if op_items_count(conn, op_id, R_CANCELLED) > 0 {
            S_CANCELLED
        } else {
            S_UNDONE
        }
    } else {
        S_UNDONE
    };
    let err_text = if ok {
        None
    } else {
        let mut all = vec![format!(
            "启动恢复回滚未完成：冲突 {conflicts}，错误 {}",
            errors.len()
        )];
        all.extend(errors);
        Some(all.join("；"))
    };
    if status == S_UNDONE {
        finalize_undone(conn, op_id)?;
        conn.execute(
            "UPDATE ops SET error = ?1 WHERE id = ?2",
            rusqlite::params![err_text, op_id],
        )?;
    } else {
        conn.execute(
            "UPDATE ops SET status = ?1, error = ?2 WHERE id = ?3",
            rusqlite::params![status, err_text, op_id],
        )?;
    }
    let msg = format!("{op_id} ({}) 回滚 {reverted} 项 → {status}", op.kind);
    messages.push(msg.clone());
    Ok(msg)
}

/// Bring the index row to the before-state for an import-move (delete row) or
/// a move kind (update row back), verifying row identity.
fn reconcile_row_before(
    conn: &Connection,
    kind: &str,
    item: &OpItemRow,
    m: &PlannedMove,
    expected: &str,
) -> Result<(), String> {
    if kind == KIND_IMPORT {
        match item.asset_id {
            Some(id) => match load_asset_row(conn, id).map_err(|e| e.to_string())? {
                Some(row) => {
                    if row_matches_after(&row, m, expected, false) {
                        delete_asset_row_exact(conn, id, m, expected).map_err(|e| e.to_string())
                    } else {
                        Err("导入索引行已变化".into())
                    }
                }
                None => Ok(()),
            },
            None => Ok(()),
        }
    } else {
        let Some(row) = load_asset_row(conn, m.asset_id).map_err(|e| e.to_string())? else {
            return Err("索引行不存在".into());
        };
        if row_matches_before(&row, m, expected) {
            return Ok(());
        }
        if !row_matches_after(&row, m, expected, kind == KIND_RECYCLE) {
            return Err("索引行已变化".into());
        }
        update_asset_before(conn, m).map_err(|e| e.to_string())?;
        let check = load_asset_row(conn, m.asset_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "索引行消失".to_string())?;
        if row_matches_before(&check, m, expected) {
            Ok(())
        } else {
            Err("索引行回退后校验不一致".into())
        }
    }
}

fn recover_undoing(conn: &Connection, op_id: &str) -> AppResult<String> {
    let op = load_op_full(conn, op_id)?;
    let mode = op_mode(&op.kind, &op.params);
    let policy = if op.kind == KIND_RECYCLE {
        ConflictPolicy::SuffixRestored
    } else {
        ConflictPolicy::Reject
    };
    let items = load_items(conn, op_id)?;
    let (delete_paths, delete_asset_ids) = collect_copy_delete_set(&items, mode);
    let ctx = UndoContext {
        op: &op,
        kind: &op.kind,
        mode,
        policy,
        delete_paths,
        delete_asset_ids,
    };
    let mut reverted = 0usize;
    let mut conflicts = 0usize;
    let mut errors: Vec<String> = Vec::new();
    for item in items.iter().rev() {
        if !matches!(
            item.result.as_str(),
            R_DONE | R_UNDOING | R_UNDO_CONFLICT | R_MISSING
        ) {
            continue;
        }
        // Already fully reverted by a prior attempt?
        if item.result == R_UNDO_CONFLICT || item.result == R_MISSING {
            // Re-evaluate from disk facts using the same safe path.
        }
        let step = undo_one(conn, &ctx, item);
        match step {
            StepOutcome::Done => {
                let _ = mark_item(conn, op_id, item.seq, R_UNDONE, None);
                reverted += 1;
            }
            StepOutcome::Conflict(msg) | StepOutcome::Missing(msg) => {
                let result = if msg.starts_with("待撤销文件缺失") {
                    R_MISSING
                } else {
                    R_UNDO_CONFLICT
                };
                let _ = mark_item(conn, op_id, item.seq, result, Some(&msg));
                conflicts += 1;
            }
            StepOutcome::Error(msg) => {
                let _ = mark_item(conn, op_id, item.seq, R_UNDO_CONFLICT, Some(&msg));
                errors.push(msg);
            }
        }
    }
    let unresolved = count_unresolved_undo(conn, op_id)?;
    let ok = conflicts == 0 && errors.is_empty() && unresolved == 0;
    if ok {
        finalize_undone(conn, op_id)?;
        Ok(format!(
            "{op_id} ({}) 续做撤销 {reverted} 项 → {S_UNDONE}",
            op.kind
        ))
    } else {
        let err = format!(
            "启动恢复撤销未完成：冲突 {conflicts}，错误 {}，未解决 {unresolved}",
            errors.len()
        );
        conn.execute(
            "UPDATE ops SET status = ?1, error = ?2 WHERE id = ?3",
            rusqlite::params![S_PARTIAL, err, op_id],
        )?;
        Ok(format!(
            "{op_id} ({}) 续做撤销 {reverted} 项 → {S_PARTIAL}",
            op.kind
        ))
    }
}

fn recover_redoing(conn: &Connection, op_id: &str) -> AppResult<String> {
    let op = load_op_full(conn, op_id)?;
    let items = load_items(conn, op_id)?;
    let mut done = 0usize;
    let mut errs: Vec<String> = Vec::new();
    for item in &items {
        if !matches!(item.result.as_str(), R_UNDONE | R_REDOING) {
            continue;
        }
        let Some(expected) = item.m.content_hash.clone() else {
            errs.push(format!("{}：缺少内容标识", item.m.before_filename));
            let _ = mark_item(conn, op_id, item.seq, R_UNDONE, Some("缺少内容标识"));
            continue;
        };
        // 补记: file + row already at after-state.
        let at_after = item.m.after_path.exists()
            && verify_live_hash(&item.m.after_path, &expected).is_ok()
            && load_asset_row(conn, item.m.asset_id)
                .ok()
                .flatten()
                .map(|r| row_matches_after(&r, &item.m, &expected, op.kind == KIND_RECYCLE))
                .unwrap_or(false);
        if at_after {
            let _ = mark_item(conn, op_id, item.seq, R_DONE, None);
            done += 1;
            continue;
        }
        // Crash between the file move and the index update: the file is
        // already at after (verified bytes) while the row is still at before
        // -> finish the bookmark (补记) instead of moving again.
        let file_after_row_before = item.m.after_path.exists()
            && !item.m.before_path.exists()
            && verify_live_hash(&item.m.after_path, &expected).is_ok()
            && load_asset_row(conn, item.m.asset_id)
                .ok()
                .flatten()
                .map(|r| row_matches_before(&r, &item.m, &expected))
                .unwrap_or(false);
        if file_after_row_before {
            match update_asset_after(conn, &item.m, op.kind == KIND_RECYCLE) {
                Ok(()) => {
                    let _ = mark_item(conn, op_id, item.seq, R_DONE, None);
                    done += 1;
                    continue;
                }
                Err(e) => {
                    errs.push(format!("{}：补记索引失败：{e}", item.m.before_filename));
                    let _ = mark_item(conn, op_id, item.seq, R_UNDONE, Some(&e.to_string()));
                    continue;
                }
            }
        }
        match redo_one(conn, &op.kind, item) {
            Ok(()) => {
                let _ = mark_item(conn, op_id, item.seq, R_DONE, None);
                done += 1;
            }
            Err(msg) => {
                let _ = mark_item(conn, op_id, item.seq, R_UNDONE, Some(&msg));
                errs.push(format!("{}：{msg}", item.m.before_filename));
            }
        }
    }
    let remaining = op_items_count(conn, op_id, R_UNDONE) + op_items_count(conn, op_id, R_REDOING);
    if errs.is_empty() && remaining == 0 {
        conn.execute(
            "UPDATE ops SET status = ?1, undone_at = NULL, undo_seq = NULL,
                    finished_at = strftime('%s', 'now'), error = NULL
             WHERE id = ?2",
            rusqlite::params![S_DONE, op_id],
        )?;
        Ok(format!(
            "{op_id} ({}) 续做重做 {done} 项 → {S_DONE}",
            op.kind
        ))
    } else {
        let msg = format!(
            "启动恢复重做未完成（已补做 {done} 项）：{}",
            errs.join("；")
        );
        conn.execute(
            "UPDATE ops SET status = ?1, error = ?2 WHERE id = ?3",
            rusqlite::params![S_UNDONE, msg, op_id],
        )?;
        Ok(format!(
            "{op_id} ({}) 续做重做 {done} 项 → {S_UNDONE}",
            op.kind
        ))
    }
}

/* ------------------------------ listing ------------------------------- */

/// Recent operations for the history panel (newest first), scoped to the
/// active library. Legacy rows with unproven ownership are included read-only
/// (flagged `root_unconfirmed`).
pub fn list_ops(conn: &Connection, limit: i64) -> AppResult<Vec<OpLogDto>> {
    let limit = limit.clamp(1, 500);
    let current = current_root_id(conn);
    let mut stmt = conn.prepare(
        "SELECT o.id, o.kind, o.summary, o.status, o.created_at, o.finished_at, o.undone_at,
                o.error,
                (SELECT COUNT(*) FROM op_items WHERE op_id = o.id),
                (SELECT COUNT(*) FROM op_items WHERE op_id = o.id AND result = 'done'),
                o.undo_seq, o.root_id, o.redo_invalidated
         FROM ops o
         WHERE (?1 IS NOT NULL AND o.root_id = ?1) OR o.root_id IS NULL
         ORDER BY o.rowid DESC LIMIT ?2",
    )?;
    let rows = stmt.query_map(rusqlite::params![current, limit], |r| {
        let root_id: Option<i64> = r.get(11)?;
        Ok(OpLogDto {
            id: r.get(0)?,
            kind: r.get(1)?,
            summary: r.get(2)?,
            status: r.get(3)?,
            created_at: r.get(4)?,
            finished_at: r.get(5)?,
            undone_at: r.get(6)?,
            error: r.get(7)?,
            item_count: r.get(8)?,
            done_count: r.get(9)?,
            undo_seq: r.get(10)?,
            root_unconfirmed: root_id.is_none(),
            root_id,
            redo_invalidated: r.get::<_, i64>(12)? != 0,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// Per-item detail for one operation (history/conflict inspection).
pub fn list_op_items(conn: &Connection, op_id: &str) -> AppResult<Vec<OpItemDto>> {
    let op = load_op_full(conn, op_id)?;
    let current = current_root_id(conn);
    match op.root_id {
        Some(rid) if Some(rid) == current => {}
        None => return Err(AppError::Other("该旧记录无法确认所属图库，仅供查看".into())),
        Some(_) => return Err(AppError::Other("该操作属于其他图库".into())),
    }
    let items = load_items(conn, op_id)?;
    Ok(items
        .into_iter()
        .map(|i| {
            let actual = if i.m.after_path.exists() {
                Some(i.m.after_path.to_string_lossy().to_string())
            } else if i.m.before_path.exists() {
                Some(i.m.before_path.to_string_lossy().to_string())
            } else {
                None
            };
            OpItemDto {
                seq: i.seq,
                asset_id: i.asset_id,
                before_path: i.m.before_path.to_string_lossy().to_string(),
                after_path: i.m.after_path.to_string_lossy().to_string(),
                before_filename: i.m.before_filename,
                after_filename: i.m.after_filename,
                content_hash: i.m.content_hash,
                result: i.result,
                error: i.error,
                actual_path: actual,
            }
        })
        .collect())
}

pub fn op_kind_status(conn: &Connection, op_id: &str) -> AppResult<Option<(String, String)>> {
    Ok(conn
        .query_row("SELECT kind, status FROM ops WHERE id = ?1", [op_id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()?)
}

/* -------------------------- assign / recycle ---------------------------- */

/// Plan assigning assets to a character: validate the target name and allocate
/// collision-free sequence numbers. Pure computation (reads files only to
/// record content identity) — no disk writes.
pub fn plan_assign(
    conn: &Connection,
    root: &Path,
    asset_ids: &[i64],
    target_char: &str,
) -> AppResult<Vec<PlannedMove>> {
    let target = paths::validate_person_name(target_char)?;
    if asset_ids.is_empty() {
        return Ok(Vec::new());
    }
    names::correct_next_seq(conn, &target)?;
    let mut next = names::current_next_seq(conn, &target)?;
    let mut alloc = NameAllocator::new(conn, root, &target);
    let mut last_seq = 0i64;

    let mut seen_ids: HashSet<i64> = HashSet::new();
    let unique_ids: Vec<i64> = asset_ids
        .iter()
        .copied()
        .filter(|id| seen_ids.insert(*id))
        .collect();
    let root_id = current_root_id(conn);
    let mut moves = Vec::with_capacity(unique_ids.len());
    for id in unique_ids {
        let (path, rel, folder, filename, ext) = asset_fields(conn, id, root_id)?;
        let (seq, after_filename) = alloc.allocate(&ext, next);
        next = seq + 1;
        last_seq = last_seq.max(seq);
        let after_rel = format!("{target}/{after_filename}");
        let after_path = paths::person_path(root, &target, &after_filename)?;
        let content_hash = hash_opt(Path::new(&path));
        moves.push(PlannedMove {
            asset_id: id,
            before_path: PathBuf::from(&path),
            after_path,
            before_rel: paths::normalize_rel(&rel),
            after_rel,
            before_folder: folder,
            after_folder: target.clone(),
            before_filename: filename,
            after_filename,
            content_hash,
        });
    }
    names::bump_next_seq(conn, &target, last_seq)?;
    Ok(moves)
}

fn asset_fields(
    conn: &Connection,
    id: i64,
    root_id: Option<i64>,
) -> AppResult<(String, String, String, String, String)> {
    let row = conn
        .query_row(
            "SELECT path, rel_path, folder, filename, ext FROM assets
             WHERE id = ?1 AND status = 'active' AND (?2 IS NULL OR root_id = ?2)",
            rusqlite::params![id, root_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    row.ok_or_else(|| AppError::Other(format!("图片不存在或不在当前图库中（id={id}）")))
}

/// Service entry: plan + journal + execute an assign operation.
pub fn assign_assets(
    conn: &Connection,
    root: &Path,
    asset_ids: &[i64],
    target_char: &str,
) -> AppResult<OpOutcome> {
    let moves = plan_assign(conn, root, asset_ids, target_char)?;
    if moves.is_empty() {
        return Err(AppError::Other("没有可指派的图片".into()));
    }
    let target = moves[0].after_folder.clone();
    let op = NewOp {
        op_id: uuid::Uuid::new_v4().to_string(),
        kind: KIND_ASSIGN.to_string(),
        summary: format!("指派 {} 张到 {}", moves.len(), target),
        params: json!({ "target": target, "root": root.to_string_lossy() }),
        mode: FileMode::Move,
        root: root.to_path_buf(),
        moves,
    };
    run_op(conn, op, None)
}

/// Service entry: move active assets into `_aim_public_trash/<op_id>/`.
pub fn recycle_assets(
    conn: &Connection,
    root: &Path,
    asset_ids: &[i64],
    source: &str,
) -> AppResult<OpOutcome> {
    let op_id = uuid::Uuid::new_v4().to_string();
    let trash_dir = root.join(paths::TRASH_DIR).join(&op_id);
    let root_id = current_root_id(conn);
    let mut seen: HashSet<i64> = HashSet::new();
    let mut moves = Vec::new();
    for id in asset_ids {
        if !seen.insert(*id) {
            continue;
        }
        let row = conn.query_row(
            "SELECT path, rel_path, folder, filename FROM assets
             WHERE id = ?1 AND status = 'active' AND (?2 IS NULL OR root_id = ?2)",
            rusqlite::params![id, root_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            },
        );
        let Ok((path, rel, folder, filename)) = row else {
            continue;
        };
        let after_filename = format!("{id}_{filename}");
        let after_path = trash_dir.join(&after_filename);
        let after_rel = format!("{}/{op_id}/{after_filename}", paths::TRASH_DIR);
        let content_hash = hash_opt(Path::new(&path));
        moves.push(PlannedMove {
            asset_id: *id,
            before_path: PathBuf::from(path),
            after_path,
            before_rel: paths::normalize_rel(&rel),
            after_rel: paths::normalize_rel(&after_rel),
            before_folder: folder,
            after_folder: paths::TRASH_DIR.to_string(),
            before_filename: filename,
            after_filename,
            content_hash,
        });
    }
    if moves.is_empty() {
        return Err(AppError::Other("没有可回收的图片".into()));
    }
    let op = NewOp {
        op_id,
        kind: KIND_RECYCLE.to_string(),
        summary: format!("回收 {} 张图片", moves.len()),
        params: json!({ "source": source, "root": root.to_string_lossy() }),
        mode: FileMode::Move,
        root: root.to_path_buf(),
        moves,
    };
    run_op(conn, op, None)
}

/// Read the content hash of a file for planning (None when missing/unreadable;
/// the item then fails cleanly at execution without touching anything).
pub fn plan_content_hash(path: &Path) -> Option<String> {
    hash_opt(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restored_name_adds_suffix_on_conflict() {
        let dir = std::env::temp_dir().join(format!("aiimage-restored-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let before = dir.join("a_001.jpg");
        assert_eq!(unique_restored_name(&before), "a_001_restored.jpg");
        std::fs::write(dir.join("a_001_restored.jpg"), b"x").unwrap();
        assert_eq!(unique_restored_name(&before), "a_001_restored1.jpg");
        std::fs::write(dir.join("a_001_restored1.jpg"), b"y").unwrap();
        assert_eq!(unique_restored_name(&before), "a_001_restored2.jpg");
        let _ = std::fs::remove_dir_all(dir);
    }
}
