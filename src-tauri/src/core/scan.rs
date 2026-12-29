use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use rayon::prelude::*;
use rusqlite::{Connection, OptionalExtension};
use walkdir::WalkDir;

use crate::core::paths::{is_reserved_name, normalize_rel, rel_from_root, UNNAMED_FOLDER};
use crate::core::{hash, names};
use crate::error::{AppError, AppResult};

/// Image extensions we index. Match is case-insensitive.
pub const IMAGE_EXTS: &[&str] = &["jpg", "jpeg", "png", "gif", "bmp", "webp"];

pub fn is_image(ext: &str) -> bool {
    IMAGE_EXTS.iter().any(|e| e.eq_ignore_ascii_case(ext))
}

/// Metadata captured for one image during a scan.
#[derive(Debug, Clone)]
pub struct ScannedAsset {
    pub rel_path: String,
    pub path: String,
    pub folder: String,
    pub filename: String,
    pub ext: String,
    pub size: i64,
    pub mtime: i64,
    pub width: i64,
    pub height: i64,
    pub content_hash: String,
}

#[derive(Debug, serde::Serialize)]
pub struct ScanStats {
    pub count: usize,
    /// New rows created (file not seen before).
    pub inserted: usize,
    /// Missing assets re-claimed by content hash after an external move.
    pub claimed: usize,
    /// Assets whose files are gone (marked `status = 'missing'`).
    pub missing: usize,
    /// Active files whose size+mtime were unchanged (skipped hashing).
    pub unchanged: usize,
    /// True when this scan switched the active library root.
    #[serde(default)]
    pub switched: bool,
}

#[derive(Debug, Clone, Copy, serde::Serialize)]
pub struct ScanProgress {
    pub phase: &'static str,
    pub done: usize,
    pub total: usize,
}

pub type ScanProgressFn<'a> = &'a (dyn Fn(ScanProgress) + Sync);
pub type CancelFn<'a> = &'a (dyn Fn() -> bool + Sync);

/// Existing asset row snapshot used by the two-phase scan (loaded through a
/// short-lived read connection, so hashing never holds the write lock).
#[derive(Debug, Clone)]
pub struct ExistingRow {
    pub id: i64,
    pub rel_path: String,
    pub folder: String,
    pub size: i64,
    pub mtime: i64,
    pub width: i64,
    pub height: i64,
    pub content_hash: Option<String>,
    pub status: String,
}

/// File modification time in nanoseconds since the Unix epoch. Seconds
/// resolution (the old format) made same-size, same-second rewrites look
/// unchanged and skipped re-hashing.
fn mtime_nanos(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

/// Databases written by older builds stored whole seconds (< 1e12). Accept
/// them once so an upgrade does not force re-hashing the entire library; the
/// matching rows are upgraded to nanoseconds in the same scan transaction.
fn legacy_seconds_match(stored: i64, nanos: i64) -> bool {
    stored > 0 && stored < 1_000_000_000_000 && stored == nanos / 1_000_000_000
}

fn mtime_matches(stored: i64, nanos: i64) -> bool {
    stored == nanos || legacy_seconds_match(stored, nanos)
}

struct Candidate {
    path: PathBuf,
    rel_path: String,
    folder: String,
    filename: String,
    ext: String,
    size: i64,
    mtime: i64,
}

/// Walk `root`, collect image assets, and upsert them into the `assets` table.
/// Filesystem is the source of truth; the DB holds index + metadata (ADR-003).
///
/// Top-level entries starting with `_` are reserved and never scanned
/// (`_aim_public_trash`, `_aim_public_import`, v1 special folders such as `_疑似重复` / `_隔离区`).
pub fn scan_root(conn: &Connection, root_id: i64, root: &Path) -> AppResult<ScanStats> {
    scan_root_with(conn, root_id, root, None, None)
}

/// Output of the CPU/IO-heavy scan phase (walk + hash + dimension probe),
/// independent of any DB lock. Applied by [`apply_scan`] in one transaction.
pub struct PreparedScan {
    existing_ids: HashMap<String, i64>,
    /// Full snapshot of the root's rows at prepare time, used to detect and
    /// respect concurrent modifications (assign/import/delete) at commit.
    snapshot: HashMap<i64, ExistingRow>,
    assets: Vec<ScannedAsset>,
    mtime_upgrades: Vec<(i64, i64)>,
    discovered: HashSet<String>,
    unchanged: usize,
    total_todo: usize,
}

/// Snapshot the root's existing rows (fast; use a read connection).
pub fn load_existing(conn: &Connection, root_id: i64) -> AppResult<Vec<ExistingRow>> {
    let mut stmt = conn.prepare(
        "SELECT id, rel_path, folder, size, mtime, width, height, content_hash, status
         FROM assets WHERE root_id = ?1",
    )?;
    let rows = stmt.query_map([root_id], |r| {
        Ok(ExistingRow {
            id: r.get(0)?,
            rel_path: r.get(1)?,
            folder: r.get(2)?,
            size: r.get(3)?,
            mtime: r.get(4)?,
            width: r.get(5)?,
            height: r.get(6)?,
            content_hash: r.get(7)?,
            status: r.get(8)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// Incremental scan, phase 1: walk the root, classify against `existing`
/// (keyed case-insensitively for Windows), and hash new/changed files in
/// parallel chunks. Pure filesystem/CPU work — no DB connection needed.
pub fn prepare_scan(
    existing_rows: Vec<ExistingRow>,
    root: &Path,
    progress: Option<ScanProgressFn<'_>>,
    cancel: Option<CancelFn<'_>>,
) -> AppResult<PreparedScan> {
    let root = root.canonicalize()?;
    let report = |phase: &'static str, done: usize, total: usize| {
        if let Some(p) = progress {
            p(ScanProgress { phase, done, total });
        }
    };
    let cancelled = || cancel.map(|c| c()).unwrap_or(false);

    let files: Vec<PathBuf> = WalkDir::new(&root)
        .into_iter()
        .filter_entry(|e| {
            if e.depth() == 1 {
                let name = e.file_name().to_string_lossy();
                if is_reserved_name(&name) {
                    return false;
                }
            }
            true
        })
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .map(|e| e.path().to_path_buf())
        .collect();
    report("walk", files.len(), files.len());
    if cancelled() {
        return Err(AppError::Other("扫描已取消".into()));
    }

    // Existing rows for this root, keyed by case-folded rel_path (Windows
    // paths are case-insensitive; a case-only rename must update the row,
    // not create a duplicate).
    let snapshot: HashMap<i64, ExistingRow> =
        existing_rows.iter().map(|ex| (ex.id, ex.clone())).collect();
    let existing: HashMap<String, ExistingRow> = existing_rows
        .into_iter()
        .map(|ex| (normalize_rel(&ex.rel_path).to_lowercase(), ex))
        .collect();
    let existing_ids: HashMap<String, i64> = existing
        .iter()
        .map(|(key, ex)| (key.clone(), ex.id))
        .collect();

    let mut unchanged = 0usize;
    let mut reused: Vec<ScannedAsset> = Vec::new();
    let mut todo: Vec<Candidate> = Vec::new();
    let mut mtime_upgrades: Vec<(i64, i64)> = Vec::new();
    let mut discovered: HashSet<String> = HashSet::new();

    for path in &files {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase();
        if !is_image(&ext) {
            continue;
        }
        let Ok(rel_path) = rel_from_root(&root, path) else {
            continue;
        };
        let rel_key = rel_path.to_lowercase();
        discovered.insert(rel_key.clone());
        let Ok(meta) = std::fs::metadata(path) else {
            continue;
        };
        let size = meta.len() as i64;
        let mtime = mtime_nanos(&meta);
        let (folder, filename) = derive_folder_and_name(&root, path, &rel_path);
        if let Some(ex) = existing.get(&rel_key) {
            if ex.status == "active"
                && ex.size == size
                && mtime_matches(ex.mtime, mtime)
                && ex.content_hash.is_some()
                && ex.rel_path == rel_path
                && ex.folder == folder
            {
                if ex.mtime != mtime {
                    mtime_upgrades.push((ex.id, mtime));
                }
                unchanged += 1;
                continue;
            }
            if ex.size == size && mtime_matches(ex.mtime, mtime) {
                if let Some(hash) = &ex.content_hash {
                    // Missing/changed status (or case-only rename) with
                    // identical metadata: reuse the stored dimensions + hash
                    // without re-decoding, but update the path casing.
                    reused.push(ScannedAsset {
                        rel_path: rel_path.clone(),
                        path: path.to_string_lossy().to_string(),
                        folder,
                        filename,
                        ext,
                        size,
                        mtime,
                        width: ex.width,
                        height: ex.height,
                        content_hash: hash.clone(),
                    });
                    continue;
                }
            }
        }
        todo.push(Candidate {
            path: path.clone(),
            rel_path,
            folder,
            filename,
            ext,
            size,
            mtime,
        });
    }

    let mut assets = reused;
    let total_todo = todo.len();
    let done = std::sync::atomic::AtomicUsize::new(0);
    for chunk in todo.chunks(64) {
        if cancelled() {
            return Err(AppError::Other("扫描已取消".into()));
        }
        let mut part: Vec<ScannedAsset> = chunk
            .par_iter()
            .filter_map(|c| build_asset_from(c).ok())
            .collect();
        assets.append(&mut part);
        let d = done.fetch_add(chunk.len(), std::sync::atomic::Ordering::Relaxed) + chunk.len();
        report("hash", d.min(total_todo), total_todo);
    }
    if cancelled() {
        return Err(AppError::Other("扫描已取消".into()));
    }
    Ok(PreparedScan {
        existing_ids,
        snapshot,
        assets,
        mtime_upgrades,
        discovered,
        unchanged,
        total_todo,
    })
}

struct CurrentScanRow {
    id: i64,
    rel_path: String,
    path: String,
    folder: String,
    content_hash: Option<String>,
    status: String,
}

/// Incremental scan, phase 2: apply the prepared result. One transaction for
/// missing marking + upserts + character sync (holds the writer only briefly).
///
/// Concurrency: the commit re-reads the current rows of the root and only
/// applies observations whose snapshot row is unchanged. Files moved/assigned
/// or imported while the walk was running are neither overwritten nor marked
/// missing (their new state is respected; the next scan picks up details).
pub fn apply_scan(
    conn: &Connection,
    root_id: i64,
    prepared: PreparedScan,
    progress: Option<ScanProgressFn<'_>>,
) -> AppResult<ScanStats> {
    apply_scan_inner(conn, root_id, prepared, progress, false)
}

/// Same as [`apply_scan`], and atomically switches the active library root to
/// `root_id` (the caller keeps the previous root active when the scan fails).
pub fn apply_scan_activate(
    conn: &Connection,
    root_id: i64,
    prepared: PreparedScan,
    progress: Option<ScanProgressFn<'_>>,
) -> AppResult<ScanStats> {
    apply_scan_inner(conn, root_id, prepared, progress, true)
}

fn apply_scan_inner(
    conn: &Connection,
    root_id: i64,
    prepared: PreparedScan,
    progress: Option<ScanProgressFn<'_>>,
    activate: bool,
) -> AppResult<ScanStats> {
    let PreparedScan {
        existing_ids,
        snapshot,
        assets,
        mtime_upgrades,
        discovered,
        unchanged,
        total_todo,
    } = prepared;
    if let Some(p) = progress {
        p(ScanProgress {
            phase: "index",
            done: total_todo,
            total: total_todo,
        });
    }

    let tx = conn.unchecked_transaction()?;
    let prev_active: Option<i64> = tx
        .query_row(
            "SELECT id FROM roots WHERE enabled = 1 ORDER BY id ASC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .optional()?;

    // Current rows of this root at commit time.
    let mut current: HashMap<i64, CurrentScanRow> = HashMap::new();
    {
        let mut stmt = tx.prepare(
            "SELECT id, rel_path, path, folder, content_hash, status
             FROM assets WHERE root_id = ?1",
        )?;
        let rows = stmt.query_map([root_id], |r| {
            Ok(CurrentScanRow {
                id: r.get(0)?,
                rel_path: r.get(1)?,
                path: r.get(2)?,
                folder: r.get(3)?,
                content_hash: r.get(4)?,
                status: r.get(5)?,
            })
        })?;
        for row in rows {
            let row = row?;
            current.insert(row.id, row);
        }
    }

    // Mark missing only rows that still match the snapshot exactly (same
    // rel_path/folder/status). Rows created or modified concurrently (e.g. an
    // assignment during the walk) are left untouched.
    let mut missing = 0usize;
    let mut missing_ids: Vec<i64> = Vec::new();
    for row in current.values() {
        if row.status != "active" {
            continue;
        }
        let rel_key = normalize_rel(&row.rel_path).to_lowercase();
        if discovered.contains(&rel_key) {
            continue;
        }
        let Some(snap) = snapshot.get(&row.id) else {
            continue;
        };
        let unchanged_since_snapshot = normalize_rel(&snap.rel_path)
            == normalize_rel(&row.rel_path)
            && snap.folder == row.folder
            && snap.status == row.status
            && snap.content_hash == row.content_hash;
        if !unchanged_since_snapshot {
            continue;
        }
        missing_ids.push(row.id);
    }
    for id in missing_ids {
        tx.execute("UPDATE assets SET status = 'missing' WHERE id = ?1", [id])?;
        if let Some(row) = current.get_mut(&id) {
            row.status = "missing".to_string();
        }
        missing += 1;
    }

    for (id, nanos) in &mtime_upgrades {
        // Only upgrade a legacy-seconds row whose snapshot is still current.
        let Some(snap) = snapshot.get(id) else {
            continue;
        };
        let Some(cur) = current.get(id) else {
            continue;
        };
        if cur.rel_path == snap.rel_path && cur.status == "active" && snap.mtime != *nanos {
            tx.execute(
                "UPDATE assets SET mtime = ?1 WHERE id = ?2 AND mtime = ?3",
                rusqlite::params![nanos, id, snap.mtime],
            )?;
        }
    }

    let mut inserted = 0usize;
    let mut claimed = 0usize;
    let mut applied = 0usize;
    {
        let mut update = tx.prepare(
            "UPDATE assets SET rel_path = ?1, path = ?2, folder = ?3, filename = ?4,
                    ext = ?5, size = ?6, mtime = ?7, width = ?8, height = ?9,
                    content_hash = ?10, status = 'active',
                    p_hash = CASE WHEN content_hash = ?10 THEN p_hash ELSE NULL END
             WHERE id = ?11",
        )?;
        let mut insert = tx.prepare(
            "INSERT INTO assets
                (root_id, rel_path, path, folder, filename, ext, size, mtime,
                 width, height, content_hash, status, added_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'active',
                     strftime('%s', 'now'))",
        )?;
        let mut claim_update = tx.prepare(
            "UPDATE assets SET rel_path = ?1, path = ?2, folder = ?3, filename = ?4,
                    ext = ?5, size = ?6, mtime = ?7, width = ?8, height = ?9,
                    content_hash = ?10, status = 'active',
                    p_hash = CASE WHEN content_hash = ?10 THEN p_hash ELSE NULL END
             WHERE id = ?11 AND status = 'missing' AND content_hash IS ?10",
        )?;

        for a in &assets {
            // Observation freshness: the file on disk must still match what
            // the prepare phase saw (size + nanosecond mtime).
            let file_fresh = std::fs::metadata(&a.path)
                .map(|md| md.len() as i64 == a.size && mtime_matches(a.mtime, mtime_nanos(&md)))
                .unwrap_or(false);
            if !file_fresh {
                continue;
            }
            let rel_key = normalize_rel(&a.rel_path).to_lowercase();
            let snap_id = existing_ids
                .get(&rel_key)
                .copied()
                .filter(|id| snapshot.contains_key(id));
            let mut handled = false;
            if let Some(id) = snap_id {
                let Some(cur) = current.get(&id) else {
                    continue;
                };
                let snap = &snapshot[&id];
                let unchanged_since_snapshot = normalize_rel(&cur.rel_path)
                    == normalize_rel(&snap.rel_path)
                    && cur.folder == snap.folder
                    && cur.status == snap.status
                    && cur.content_hash == snap.content_hash;
                if !unchanged_since_snapshot {
                    // Concurrently moved/assigned/updated — skip stale entry.
                    continue;
                }
                update.execute(rusqlite::params![
                    a.rel_path,
                    a.path,
                    a.folder,
                    a.filename,
                    a.ext,
                    a.size,
                    a.mtime,
                    a.width,
                    a.height,
                    a.content_hash,
                    id,
                ])?;
                if let Some(row) = current.get_mut(&id) {
                    row.rel_path = a.rel_path.clone();
                    row.path = a.path.clone();
                    row.folder = a.folder.clone();
                    row.content_hash = Some(a.content_hash.clone());
                    row.status = "active".into();
                }
                applied += 1;
                handled = true;
            }
            if handled {
                continue;
            }
            // New file: do not clobber a row that appeared concurrently for
            // the same relative path.
            if current
                .values()
                .any(|r| normalize_rel(&r.rel_path).to_lowercase() == rel_key)
            {
                continue;
            }
            // Claim a missing row by content hash only when the match is
            // unambiguous (exactly one missing row has this content).
            let candidates: Vec<i64> = current
                .values()
                .filter(|r| {
                    r.status == "missing"
                        && r.content_hash.as_deref() == Some(a.content_hash.as_str())
                })
                .map(|r| r.id)
                .collect();
            if candidates.len() == 1 {
                let id = candidates[0];
                let n = claim_update.execute(rusqlite::params![
                    a.rel_path,
                    a.path,
                    a.folder,
                    a.filename,
                    a.ext,
                    a.size,
                    a.mtime,
                    a.width,
                    a.height,
                    a.content_hash,
                    id,
                ])?;
                if n == 1 {
                    claimed += 1;
                    applied += 1;
                    if let Some(row) = current.get_mut(&id) {
                        row.rel_path = a.rel_path.clone();
                        row.path = a.path.clone();
                        row.folder = a.folder.clone();
                        row.content_hash = Some(a.content_hash.clone());
                        row.status = "active".into();
                    }
                    continue;
                }
            }
            insert.execute(rusqlite::params![
                root_id,
                a.rel_path,
                a.path,
                a.folder,
                a.filename,
                a.ext,
                a.size,
                a.mtime,
                a.width,
                a.height,
                a.content_hash,
            ])?;
            let new_id = tx.last_insert_rowid();
            current.insert(
                new_id,
                CurrentScanRow {
                    id: new_id,
                    rel_path: a.rel_path.clone(),
                    path: a.path.clone(),
                    folder: a.folder.clone(),
                    content_hash: Some(a.content_hash.clone()),
                    status: "active".into(),
                },
            );
            inserted += 1;
            applied += 1;
        }
    }

    if activate {
        // Activate before syncing characters so the scan's root-scoped
        // character rows/next_seq target the newly active library.
        tx.execute(
            "UPDATE roots SET enabled = CASE WHEN id = ?1 THEN 1 ELSE 0 END",
            [root_id],
        )?;
    }
    names::sync_characters_from_scan(&tx)?;
    tx.commit()?;
    if let Some(p) = progress {
        p(ScanProgress {
            phase: "done",
            done: total_todo,
            total: total_todo,
        });
    }

    Ok(ScanStats {
        count: unchanged + applied,
        inserted,
        claimed,
        missing,
        unchanged,
        switched: activate && prev_active != Some(root_id),
    })
}

/// Single-connection convenience wrapper used by tests and callers that
/// already hold the writer.
pub fn scan_root_with(
    conn: &Connection,
    root_id: i64,
    root: &Path,
    progress: Option<ScanProgressFn<'_>>,
    cancel: Option<CancelFn<'_>>,
) -> AppResult<ScanStats> {
    let canonical = root.canonicalize()?;
    let existing = load_existing(conn, root_id)?;
    let prepared = prepare_scan(existing, &canonical, progress, cancel)?;
    apply_scan(conn, root_id, prepared, progress)
}

fn derive_folder_and_name(root: &Path, path: &Path, rel_path: &str) -> (String, String) {
    let rel = path.strip_prefix(root).unwrap_or(path);
    let mut comps = rel.components();
    let first = comps
        .next()
        .and_then(|c| c.as_os_str().to_str())
        .unwrap_or("");
    // Files directly under the root belong to the unnamed bucket; files in a
    // subfolder belong to that first-level folder (= character).
    let folder = if comps.next().is_some() && !first.is_empty() {
        first.to_string()
    } else {
        UNNAMED_FOLDER.to_string()
    };
    let filename = rel_path.rsplit('/').next().unwrap_or("").to_string();
    (folder, filename)
}

/// Read image dimensions by sniffing the file header (not the extension, so
/// mislabeled files still report real dimensions). Returns (0, 0) on failure.
pub fn sniff_dimensions(path: &Path) -> (u32, u32) {
    image::ImageReader::open(path)
        .ok()
        .and_then(|r| r.with_guessed_format().ok())
        .and_then(|r| r.into_dimensions().ok())
        .unwrap_or((0, 0))
}

fn build_asset_from(c: &Candidate) -> AppResult<ScannedAsset> {
    // Sniff the real format from the file header: `image_dimensions` trusts
    // the extension, so a PNG saved as .jpg would silently get 0x0 here
    // while thumbnails (which sniff) still render it.
    let (width, height) = sniff_dimensions(&c.path);
    let content_hash = hash::content_hash(&c.path)?;
    Ok(ScannedAsset {
        rel_path: c.rel_path.clone(),
        path: c.path.to_string_lossy().to_string(),
        folder: c.folder.clone(),
        filename: c.filename.clone(),
        ext: c.ext.clone(),
        size: c.size,
        mtime: c.mtime,
        width: width as i64,
        height: height as i64,
        content_hash,
    })
}
