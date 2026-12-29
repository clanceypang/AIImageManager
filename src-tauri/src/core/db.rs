use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use rusqlite::{Connection, OptionalExtension};

use crate::core::paths::normalize_rel;
use crate::error::{AppError, AppResult};

/// Small pool of read-only connections. WAL allows readers to proceed while a
/// writer (scan / fileops) holds the single write connection.
pub struct ReadPool {
    conns: Vec<Mutex<Connection>>,
    next: AtomicUsize,
}

impl ReadPool {
    pub fn open(db_path: &Path, size: usize) -> AppResult<Self> {
        let n = size.max(1);
        let mut conns = Vec::with_capacity(n);
        for _ in 0..n {
            let conn = Connection::open(db_path)?;
            conn.execute_batch("PRAGMA query_only = ON; PRAGMA busy_timeout = 5000;")?;
            conns.push(Mutex::new(conn));
        }
        Ok(Self {
            conns,
            next: AtomicUsize::new(0),
        })
    }

    pub fn with<T>(&self, f: impl FnOnce(&Connection) -> AppResult<T>) -> AppResult<T> {
        let idx = self.next.fetch_add(1, Ordering::Relaxed) % self.conns.len();
        let conn = self.conns[idx]
            .lock()
            .map_err(|_| AppError::Other("数据库读连接锁异常".into()))?;
        f(&conn)
    }
}

/// Fold the write-ahead log back into the main database and truncate it.
/// Best-effort: returns `(busy, log_pages, checkpointed_pages)`; callers
/// ignore failures. Running this after a bulk scan and at shutdown prevents
/// the WAL from staying at hundreds of megabytes / being lost independently
/// of the main file.
pub fn checkpoint_truncate(conn: &Connection) -> (i64, i64, i64) {
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?))
    })
    .unwrap_or((-1, -1, -1))
}

/// Initialize the SQLite database at `db_path`, apply WAL + foreign keys, and
/// run pending migrations. Safe to call on every startup: migrations are
/// tracked in `schema_migrations` and only applied once.
pub fn init(db_path: &Path) -> AppResult<Connection> {
    let conn = Connection::open(db_path)?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000;",
    )?;
    run_migrations(&conn)?;
    repair_schema(&conn)?;
    repair_legacy_rel_paths(&conn)?;
    backfill_library_ownership(&conn)?;
    Ok(conn)
}

/// Normalize a Windows path for prefix/equality comparison (case-insensitive,
/// forward slashes, no verbatim prefix, no trailing slash).
fn norm_cmp_path(raw: &str) -> String {
    let mut s = raw.replace('\\', "/").to_ascii_lowercase();
    if let Some(rest) = s.strip_prefix("//?/") {
        s = rest.to_string();
    }
    while s.len() > 1 && s.ends_with('/') {
        s.pop();
    }
    s
}

fn path_under_root(norm_root: &str, norm_path: &str) -> bool {
    if norm_root.is_empty() || norm_path.is_empty() {
        return false;
    }
    norm_path == norm_root
        || (norm_path.starts_with(norm_root) && norm_path[norm_root.len()..].starts_with('/'))
}

/// Migration 014 backfill: legacy rows get a library owner only when ownership
/// can be proven from recorded params or from their asset rows/paths. Anything
/// ambiguous stays NULL (read-only in history) — never guessed.
fn backfill_library_ownership(conn: &Connection) -> AppResult<()> {
    let roots: Vec<(i64, String)> = {
        let mut stmt = conn.prepare("SELECT id, path FROM roots ORDER BY id")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    if roots.is_empty() {
        return Ok(());
    }
    let norm_roots: Vec<(i64, String)> = roots
        .iter()
        .map(|(id, p)| (*id, norm_cmp_path(p)))
        .collect();

    // --- ops.root_id ---
    let pending_ops: Vec<(String, String)> = {
        let mut stmt =
            conn.prepare("SELECT id, params_json FROM ops WHERE root_id IS NULL ORDER BY rowid")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (op_id, params_json) in pending_ops {
        let mut owner: Option<i64> = None;
        // 1) params.root recorded at plan time.
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&params_json) {
            if let Some(root) = v.get("root").and_then(|r| r.as_str()) {
                let nr = norm_cmp_path(root);
                if !nr.is_empty() {
                    if let Some((id, _)) = norm_roots.iter().find(|(_, p)| p == &nr) {
                        owner = Some(*id);
                    }
                }
            }
        }
        // 2) item paths: every in-root path must agree on one root.
        if owner.is_none() {
            let mut item_paths: Vec<String> = Vec::new();
            let mut asset_ids: Vec<i64> = Vec::new();
            if let Ok(mut stmt) = conn
                .prepare("SELECT before_path, after_path, asset_id FROM op_items WHERE op_id = ?1")
            {
                if let Ok(rows) = stmt.query_map([&op_id], |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, Option<i64>>(2)?,
                    ))
                }) {
                    for row in rows.flatten() {
                        if let Some(p) = row.0 {
                            item_paths.push(p);
                        }
                        if let Some(p) = row.1 {
                            item_paths.push(p);
                        }
                        if let Some(id) = row.2 {
                            asset_ids.push(id);
                        }
                    }
                }
            }
            let mut found: Option<i64> = None;
            let mut ambiguous = false;
            for path in &item_paths {
                let np = norm_cmp_path(path);
                let hits: Vec<i64> = norm_roots
                    .iter()
                    .filter(|(_, r)| path_under_root(r, &np))
                    .map(|(id, _)| *id)
                    .collect();
                if hits.len() == 1 {
                    match found {
                        None => found = Some(hits[0]),
                        Some(prev) if prev != hits[0] => ambiguous = true,
                        _ => {}
                    }
                } else if hits.len() > 1 {
                    ambiguous = true;
                }
            }
            if !ambiguous {
                owner = found;
            }
            // 3) asset rows referenced by the op.
            if owner.is_none() {
                let mut ids: Vec<i64> = asset_ids.clone();
                ids.sort_unstable();
                ids.dedup();
                let mut owners: Vec<i64> = Vec::new();
                for id in ids.into_iter().take(500) {
                    if let Ok(rid) =
                        conn.query_row("SELECT root_id FROM assets WHERE id = ?1", [id], |r| {
                            r.get::<_, i64>(0)
                        })
                    {
                        if !owners.contains(&rid) {
                            owners.push(rid);
                        }
                    }
                }
                if owners.len() == 1 {
                    owner = Some(owners[0]);
                }
            }
        }
        if let Some(rid) = owner {
            conn.execute(
                "UPDATE ops SET root_id = ?1 WHERE id = ?2 AND root_id IS NULL",
                rusqlite::params![rid, op_id],
            )?;
        }
    }

    // --- op_items.content_hash from still-indexed asset rows ---
    let missing_hashes: Vec<(i64, i64)> = {
        let mut stmt = conn.prepare(
            "SELECT id, asset_id FROM op_items WHERE content_hash IS NULL AND asset_id IS NOT NULL",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (item_id, asset_id) in missing_hashes {
        if let Ok(Some(hash)) = conn
            .query_row(
                "SELECT content_hash FROM assets WHERE id = ?1",
                [asset_id],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()
        {
            if hash.is_some() {
                conn.execute(
                    "UPDATE op_items SET content_hash = ?1 WHERE id = ?2",
                    rusqlite::params![hash, item_id],
                )?;
            }
        }
    }

    // --- dup_runs.root_id from their member assets ---
    let dup_runs: Vec<i64> = {
        let mut stmt = conn.prepare("SELECT id FROM dup_runs WHERE root_id IS NULL")?;
        let rows = stmt.query_map([], |r| r.get::<_, i64>(0))?;
        rows.filter_map(|r| r.ok()).collect()
    };
    for run_id in dup_runs {
        let owners: Vec<i64> = {
            let mut stmt = conn.prepare(
                "SELECT DISTINCT a.root_id FROM dup_items i
                 JOIN dup_groups g ON g.id = i.group_id
                 JOIN assets a ON a.id = i.asset_id
                 WHERE g.run_id = ?1 LIMIT 2",
            )?;
            let rows = stmt.query_map([run_id], |r| r.get::<_, i64>(0))?;
            rows.filter_map(|r| r.ok()).collect()
        };
        if owners.len() == 1 {
            conn.execute(
                "UPDATE dup_runs SET root_id = ?1 WHERE id = ?2",
                rusqlite::params![owners[0], run_id],
            )?;
        }
    }

    // --- ai_runs.root_id from assets referenced in result_json ---
    let ai_runs: Vec<(i64, String)> = {
        let mut stmt = conn.prepare("SELECT id, result_json FROM ai_runs WHERE root_id IS NULL")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (run_id, result_json) in ai_runs {
        let v: Option<serde_json::Value> = serde_json::from_str(&result_json).ok();
        let Some(v) = v else { continue };
        let mut ids: Vec<i64> = Vec::new();
        if let Some(assets) = v.get("assets").and_then(|a| a.as_object()) {
            for k in assets.keys() {
                if let Ok(id) = k.parse::<i64>() {
                    ids.push(id);
                }
            }
        }
        if ids.is_empty() {
            if let Some(results) = v.get("results").and_then(|r| r.as_array()) {
                for r in results {
                    if let Some(id) = r.get("id").and_then(|x| x.as_i64()) {
                        ids.push(id);
                    }
                }
            }
        }
        if ids.is_empty() {
            if let Some(groups) = v.get("groups").and_then(|g| g.as_array()) {
                for g in groups {
                    if let Some(items) = g.get("items").and_then(|i| i.as_array()) {
                        for it in items {
                            if let Some(id) = it.as_i64() {
                                ids.push(id);
                            }
                        }
                    }
                }
            }
        }
        ids.sort_unstable();
        ids.dedup();
        let mut owners: Vec<i64> = Vec::new();
        for id in ids.into_iter().take(500) {
            if let Ok(rid) = conn.query_row("SELECT root_id FROM assets WHERE id = ?1", [id], |r| {
                r.get::<_, i64>(0)
            }) {
                if !owners.contains(&rid) {
                    owners.push(rid);
                }
            }
        }
        if owners.len() == 1 {
            conn.execute(
                "UPDATE ai_runs SET root_id = ?1 WHERE id = ?2",
                rusqlite::params![owners[0], run_id],
            )?;
        }
    }

    // --- ai_feedback.root_id from the asset row ---
    conn.execute(
        "UPDATE ai_feedback
         SET root_id = (SELECT a.root_id FROM assets a WHERE a.id = ai_feedback.asset_id)
         WHERE root_id IS NULL AND asset_id IS NOT NULL
           AND EXISTS (SELECT 1 FROM assets a WHERE a.id = ai_feedback.asset_id)",
        [],
    )?;

    Ok(())
}

/// One-time repair for databases written by older builds:
/// - normalizes `rel_path` to `/` separators (Windows scans used to store `\`
///   while operations stored `/`, causing re-scans to insert duplicates);
/// - merges rows that collide on the normalized path (keeps the active row,
///   ORs favorites, keeps the higher rating and moves tags/collection links).
fn repair_legacy_rel_paths(conn: &Connection) -> AppResult<()> {
    struct Row {
        id: i64,
        root_id: i64,
        rel_path: String,
        status: String,
        rating: i64,
        favorite: i64,
    }
    let rows: Vec<Row> = {
        let mut stmt =
            conn.prepare("SELECT id, root_id, rel_path, status, rating, favorite FROM assets")?;
        let mapped = stmt.query_map([], |r| {
            Ok(Row {
                id: r.get(0)?,
                root_id: r.get(1)?,
                rel_path: r.get(2)?,
                status: r.get(3)?,
                rating: r.get(4)?,
                favorite: r.get(5)?,
            })
        })?;
        mapped.collect::<rusqlite::Result<Vec<_>>>()?
    };
    if !rows.iter().any(|r| r.rel_path.contains('\\')) {
        return Ok(());
    }

    let mut groups: HashMap<(i64, String), Vec<Row>> = HashMap::new();
    for row in rows {
        let key = (row.root_id, normalize_rel(&row.rel_path));
        groups.entry(key).or_default().push(row);
    }

    let tx = conn.unchecked_transaction()?;
    for ((_root_id, rel), mut members) in groups {
        // Keeper: active first, then higher rating, then lower id.
        members.sort_by(|a, b| {
            let act = |r: &Row| (r.status == "active") as i64;
            act(b)
                .cmp(&act(a))
                .then_with(|| b.rating.cmp(&a.rating))
                .then_with(|| a.id.cmp(&b.id))
        });
        let keeper = &members[0];
        for dup in &members[1..] {
            let _ = tx.execute(
                "INSERT OR IGNORE INTO asset_tags (asset_id, tag_id)
                 SELECT ?1, tag_id FROM asset_tags WHERE asset_id = ?2",
                rusqlite::params![keeper.id, dup.id],
            );
            let _ = tx.execute(
                "INSERT OR IGNORE INTO collection_assets (collection_id, asset_id)
                 SELECT collection_id, ?1 FROM collection_assets WHERE asset_id = ?2",
                rusqlite::params![keeper.id, dup.id],
            );
            let _ = tx.execute(
                "INSERT OR IGNORE INTO asset_keeps
                    (root_id, asset_id, status, source, content_hash, rel_path,
                     file_size, file_mtime, last_batch_id, kept_at, revoked_at, updated_at)
                 SELECT root_id, ?1, status, source, content_hash, rel_path,
                        file_size, file_mtime, last_batch_id, kept_at, revoked_at, updated_at
                 FROM asset_keeps WHERE asset_id = ?2",
                rusqlite::params![keeper.id, dup.id],
            );
            tx.execute("DELETE FROM assets WHERE id = ?1", [dup.id])?;
        }
        let rating = members.iter().map(|r| r.rating).max().unwrap_or(0);
        let favorite = members.iter().map(|r| r.favorite).max().unwrap_or(0);
        if keeper.rel_path != rel || keeper.rating != rating || keeper.favorite != favorite {
            tx.execute(
                "UPDATE assets SET rel_path = ?1, rating = ?2, favorite = ?3 WHERE id = ?4",
                rusqlite::params![rel, rating, favorite, keeper.id],
            )?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// Non-destructive schema repairs for databases created by older builds.
///
/// `assets.status` was added to migration 002 after some dev databases had
/// already applied it, so those databases never received the column. Add it
/// if missing (fresh databases already have it; this is a no-op there).
fn repair_schema(conn: &Connection) -> AppResult<()> {
    let mut stmt = conn.prepare("PRAGMA table_info(assets)")?;
    let columns: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(1))?
        .filter_map(|r| r.ok())
        .collect();
    drop(stmt);
    if !columns.iter().any(|c| c == "status") {
        conn.execute_batch("ALTER TABLE assets ADD COLUMN status TEXT NOT NULL DEFAULT 'active';")?;
    }
    Ok(())
}

/// Ordered list of migrations. Each entry is `(version, sql)`.
const MIGRATIONS: &[(i64, &str)] = &[
    (1, include_str!("../../migrations/001_init.sql")),
    (2, include_str!("../../migrations/002_assets.sql")),
    (3, include_str!("../../migrations/003_ops.sql")),
    (4, include_str!("../../migrations/004_dups.sql")),
    (5, include_str!("../../migrations/005_meta.sql")),
    (6, include_str!("../../migrations/006_tags.sql")),
    (7, include_str!("../../migrations/007_ai_feedback.sql")),
    (8, include_str!("../../migrations/008_character_meta.sql")),
    (9, include_str!("../../migrations/009_fileops.sql")),
    (10, include_str!("../../migrations/010_search.sql")),
    (11, include_str!("../../migrations/011_ai_runs.sql")),
    (12, include_str!("../../migrations/012_phash_cache.sql")),
    (13, include_str!("../../migrations/013_undo_seq.sql")),
    (14, include_str!("../../migrations/014_ops_safety.sql")),
    (15, include_str!("../../migrations/015_organize.sql")),
    (
        16,
        include_str!("../../migrations/016_characters_scope.sql"),
    ),
    (
        17,
        include_str!("../../migrations/017_keep_and_screening_drafts.sql"),
    ),
];

fn run_migrations(conn: &Connection) -> AppResult<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version    INTEGER PRIMARY KEY,
            applied_at INTEGER NOT NULL
        );",
    )?;

    // `MAX(version)` returns NULL on an empty table, so read it as
    // `Option<i64>` and flatten the row-optional into a plain `Option<i64>`.
    let current: Option<i64> = conn
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |r| {
            r.get::<_, Option<i64>>(0)
        })
        .optional()?
        .flatten();

    let applied = current.unwrap_or(0);

    for (version, sql) in MIGRATIONS {
        if *version > applied {
            // Each migration and its version record commit atomically; an
            // interrupted migration is rolled back instead of leaving a
            // half-applied schema that fails on every later start.
            let tx = conn.unchecked_transaction()?;
            tx.execute_batch(sql)?;
            tx.execute(
                "INSERT INTO schema_migrations (version, applied_at)
                 VALUES (?1, strftime('%s', 'now'))",
                [*version],
            )?;
            tx.commit()?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_db() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("aiimage-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir.join("app.db")
    }

    #[test]
    fn migration_creates_core_tables() {
        let path = temp_db();
        let conn = init(&path).expect("init db");

        let settings: i64 = conn
            .query_row("SELECT COUNT(*) FROM settings", [], |r| r.get(0))
            .expect("settings table");
        assert_eq!(settings, 0);

        let roots: i64 = conn
            .query_row("SELECT COUNT(*) FROM roots", [], |r| r.get(0))
            .expect("roots table");
        assert_eq!(roots, 0);

        let version: i64 = conn
            .query_row(
                "SELECT version FROM schema_migrations WHERE version = 17",
                [],
                |r| r.get(0),
            )
            .expect("migration recorded");
        assert_eq!(version, 17);

        for tbl in [
            "keep_batches",
            "asset_keeps",
            "screening_drafts",
            "screening_draft_items",
        ] {
            let n: i64 = conn
                .query_row(&format!("SELECT COUNT(*) FROM {tbl}"), [], |r| r.get(0))
                .unwrap_or_else(|e| panic!("table {tbl}: {e}"));
            assert_eq!(n, 0);
        }

        let assets: i64 = conn
            .query_row("SELECT COUNT(*) FROM assets", [], |r| r.get(0))
            .expect("assets table");
        assert_eq!(assets, 0);

        let ops: i64 = conn
            .query_row("SELECT COUNT(*) FROM ops", [], |r| r.get(0))
            .expect("ops table");
        assert_eq!(ops, 0);

        let dup_runs: i64 = conn
            .query_row("SELECT COUNT(*) FROM dup_runs", [], |r| r.get(0))
            .expect("dup_runs table");
        assert_eq!(dup_runs, 0);

        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn migration_is_idempotent() {
        let path = temp_db();
        let _first = init(&path).expect("first init");
        let second = init(&path).expect("second init");

        let count: i64 = second
            .query_row("SELECT COUNT(*) FROM schema_migrations", [], |r| r.get(0))
            .expect("migration count");
        assert_eq!(count, 17, "migrations must not be applied twice");

        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn checkpoint_truncates_wal_with_idle_readers() {
        let path = temp_db();
        let writer = init(&path).expect("init");
        let readers = ReadPool::open(&path, 4).expect("readers");
        // Warm a reader so both sides have WAL state.
        let _: i64 = readers
            .with(|c| Ok(c.query_row("SELECT COUNT(*) FROM assets", [], |r| r.get(0))?))
            .expect("read");
        let tx = writer.unchecked_transaction().expect("tx");
        tx.execute(
            "INSERT INTO roots (id, path, label, enabled, created_at) VALUES (1, 'C:\\lib', '', 1, 0)",
            [],
        )
        .expect("root");
        for i in 0..200 {
            tx.execute(
                "INSERT INTO assets (root_id, rel_path, path, folder, filename, ext, size, mtime,
                                     width, height, content_hash, status, added_at)
                 VALUES (1, ?1, ?2, 'f', ?3, 'jpg', 1, 0, 1, 1, ?4, 'active', 0)",
                rusqlite::params![
                    format!("f/a_{i}.jpg"),
                    format!(r"C:\lib\f\a_{i}.jpg"),
                    format!("a_{i}.jpg"),
                    format!("h{i}")
                ],
            )
            .expect("insert");
        }
        tx.commit().expect("commit");
        let wal = std::path::PathBuf::from(format!("{}-wal", path.to_string_lossy()));
        let before = std::fs::metadata(&wal).map(|m| m.len()).unwrap_or(0);
        assert!(before > 0, "WAL should hold pages before checkpoint");
        let (busy, _log, _ckpt) = checkpoint_truncate(&writer);
        assert_eq!(busy, 0, "idle readers must not block a truncate checkpoint");
        let after = std::fs::metadata(&wal).map(|m| m.len()).unwrap_or(0);
        assert_eq!(after, 0, "WAL file truncated to zero bytes");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
