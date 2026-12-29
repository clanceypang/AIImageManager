//! R2 fileops engine integration tests: partial failures, never-overwrite,
//! crash recovery for imports, recycle restore conflicts, purge guards and
//! character metadata/collection round-trips through undo/redo.

use std::fs;
use std::path::{Path, PathBuf};

use aiimage_lib::commands::characters::{
    merge_character, redo_character, rename_character, undo_character,
};
use aiimage_lib::commands::trash;
use aiimage_lib::core::{db, fileops, import, scan};
use image::{Rgb, RgbImage};
use rusqlite::Connection;
use serde_json::json;

fn make_image(path: &Path, color: [u8; 3]) {
    let img = RgbImage::from_pixel(96, 96, Rgb(color));
    img.save(path).expect("save image");
}

fn temp(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("aiimage-r2-{name}-{}", uuid::Uuid::new_v4()))
}

struct Lib {
    dir: PathBuf,
    lib: PathBuf,
    conn: Connection,
}

type FileSpec = (&'static str, [u8; 3]);
type FolderSpec = (&'static str, &'static [FileSpec]);

impl Lib {
    fn new(name: &str, folders: &[FolderSpec]) -> Self {
        let dir = temp(name);
        let lib = dir.join("library");
        fs::create_dir_all(&lib).expect("mkdir lib");
        for (folder, files) in folders {
            let fd = lib.join(folder);
            fs::create_dir_all(&fd).expect("mkdir folder");
            for (filename, color) in *files {
                make_image(&fd.join(filename), *color);
            }
        }
        let conn = db::init(&dir.join("test.db")).expect("init db");
        let root = lib.to_string_lossy().to_string();
        conn.execute(
            "INSERT INTO roots (path, label, enabled, created_at)
             VALUES (?1, '', 1, strftime('%s', 'now'))",
            [&root],
        )
        .expect("insert root");
        let root_id: i64 = conn
            .query_row("SELECT id FROM roots WHERE path = ?1", [&root], |r| {
                r.get(0)
            })
            .expect("root id");
        scan::scan_root(&conn, root_id, &lib).expect("scan");
        Self { dir, lib, conn }
    }

    fn asset_ids(&self, folder: &str) -> Vec<i64> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id FROM assets WHERE folder = ?1 AND status = 'active' ORDER BY filename",
            )
            .expect("prepare");
        let rows = stmt
            .query_map([folder], |r| r.get::<_, i64>(0))
            .expect("query");
        rows.filter_map(|r| r.ok()).collect()
    }

    fn folder_of(&self, id: i64) -> String {
        self.conn
            .query_row("SELECT folder FROM assets WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .expect("folder")
    }

    fn op_status(&self, op_id: &str) -> String {
        self.conn
            .query_row("SELECT status FROM ops WHERE id = ?1", [op_id], |r| {
                r.get(0)
            })
            .expect("status")
    }

    fn cleanup(self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn assign_partial_failure_is_recoverable_by_undo() {
    let case = Lib::new(
        "partial",
        &[
            (
                "美杜莎",
                &[("a_001.jpg", [10, 20, 30]), ("a_002.jpg", [40, 50, 60])],
            ),
            ("云韵", &[("b_001.png", [70, 80, 90])]),
        ],
    );
    let ids = case.asset_ids("美杜莎");
    assert_eq!(ids.len(), 2);
    let moves = fileops::plan_assign(&case.conn, &case.lib, &ids, "云韵").expect("plan");
    assert_eq!(moves.len(), 2);
    assert_eq!(moves[0].after_filename, "云韵_002.jpg");
    assert_eq!(moves[1].after_filename, "云韵_003.jpg");

    // Second source disappears before execution -> that item fails, first succeeds.
    fs::remove_file(&moves[1].before_path).expect("remove source");
    let op = fileops::NewOp {
        op_id: uuid::Uuid::new_v4().to_string(),
        kind: fileops::KIND_ASSIGN.to_string(),
        summary: "partial assign".into(),
        params: json!({}),
        mode: fileops::FileMode::Move,
        root: case.lib.clone(),
        moves,
    };
    let outcome = fileops::run_op(&case.conn, op, None).expect("run");
    assert_eq!(outcome.status, "partial");
    assert_eq!(outcome.moved, 1);
    assert_eq!(outcome.failed, 1);
    assert!(case.lib.join("云韵/云韵_002.jpg").exists());
    assert_eq!(case.folder_of(ids[0]), "云韵");
    assert_eq!(case.folder_of(ids[1]), "美杜莎");

    // Undo reverts only the item that was done.
    let undone = fileops::undo_op(&case.conn, &outcome.op_id, fileops::ConflictPolicy::Reject)
        .expect("undo");
    assert_eq!(undone.reverted, 1);
    assert!(case.lib.join("美杜莎/a_001.jpg").exists());
    assert!(!case.lib.join("云韵/云韵_002.jpg").exists());
    assert_eq!(case.folder_of(ids[0]), "美杜莎");
    assert_eq!(case.op_status(&outcome.op_id), "undone");
    case.cleanup();
}

#[test]
fn assign_target_conflict_is_skipped_and_never_overwritten() {
    let case = Lib::new(
        "conflict",
        &[
            (
                "美杜莎",
                &[("a_001.jpg", [10, 20, 30]), ("a_002.jpg", [40, 50, 60])],
            ),
            ("云韵", &[("b_001.png", [70, 80, 90])]),
        ],
    );
    let ids = case.asset_ids("美杜莎");
    let moves = fileops::plan_assign(&case.conn, &case.lib, &ids, "云韵").expect("plan");

    // Target appears after planning with sentinel content.
    let sentinel = b"do not overwrite";
    fs::write(&moves[0].after_path, sentinel).expect("write sentinel");

    let op = fileops::NewOp {
        op_id: uuid::Uuid::new_v4().to_string(),
        kind: fileops::KIND_ASSIGN.to_string(),
        summary: "conflict assign".into(),
        params: json!({}),
        mode: fileops::FileMode::Move,
        root: case.lib.clone(),
        moves: moves.clone(),
    };
    let outcome = fileops::run_op(&case.conn, op, None).expect("run");
    assert_eq!(outcome.skipped, 1);
    assert_eq!(outcome.moved, 1);
    assert_eq!(outcome.status, "partial");
    assert_eq!(fs::read(&moves[0].after_path).unwrap(), sentinel);
    assert!(moves[0].before_path.exists(), "conflicted source untouched");
    assert!(moves[1].after_path.exists());

    // Undo only reverts the completed item; the sentinel stays intact.
    let undone = fileops::undo_op(&case.conn, &outcome.op_id, fileops::ConflictPolicy::Reject)
        .expect("undo");
    assert_eq!(undone.reverted, 1);
    assert_eq!(fs::read(&moves[0].after_path).unwrap(), sentinel);
    assert!(moves[1].before_path.exists());
    assert!(!moves[1].after_path.exists());
    assert!(
        fs::metadata(&moves[0].before_path).unwrap().len() > 0,
        "conflicted source file still present"
    );
    case.cleanup();
}

#[test]
fn import_crash_recovery_copy_and_move() {
    let case = Lib::new("import-crash", &[("美杜莎", &[("seed.jpg", [1, 2, 3])])]);
    let src = case.dir.join("source");
    fs::create_dir_all(&src).expect("mkdir src");
    make_image(&src.join("p1.jpg"), [90, 10, 10]);
    make_image(&src.join("p2.jpg"), [10, 90, 10]);

    // ---- copy mode ----
    let res = import::run(&case.conn, &case.lib, &src, "美杜莎", true).expect("import copy");
    assert_eq!(res.imported, 2);
    assert!(src.join("p1.jpg").exists());
    assert!(case.lib.join("美杜莎/美杜莎_002.jpg").exists());

    // Simulate a crash: journal unfinished and per-item intents persisted
    // (`running`) with asset ids already journaled (intent-first protocol).
    case.conn
        .execute(
            "UPDATE ops SET status = 'running', finished_at = NULL, undone_at = NULL WHERE id = ?1",
            [&res.op_id],
        )
        .expect("mark running");
    case.conn
        .execute(
            "UPDATE op_items SET result = 'running' WHERE op_id = ?1",
            [&res.op_id],
        )
        .expect("mark running items");

    let report = fileops::recover_all(&case.conn);
    assert_eq!(report.recovered, 1, "{:?}", report.messages);
    assert_eq!(case.op_status(&res.op_id), "undone");
    assert!(
        !case.lib.join("美杜莎/美杜莎_002.jpg").exists(),
        "copied file rolled back"
    );
    assert!(!case.lib.join("美杜莎/美杜莎_003.jpg").exists());
    assert!(src.join("p1.jpg").exists(), "source kept in copy mode");
    let active: i64 = case
        .conn
        .query_row(
            "SELECT COUNT(*) FROM assets WHERE status = 'active'",
            [],
            |r| r.get(0),
        )
        .expect("count");
    assert_eq!(active, 1, "imported asset rows removed on rollback");

    // ---- move mode ----
    let res = import::run(&case.conn, &case.lib, &src, "美杜莎", false).expect("import move");
    assert_eq!(res.imported, 2);
    assert!(!src.join("p1.jpg").exists(), "source moved");
    let imported_paths: Vec<String> = {
        let mut stmt = case
            .conn
            .prepare("SELECT path FROM assets WHERE folder = '美杜莎' AND filename <> 'seed.jpg'")
            .expect("prepare");
        let rows = stmt.query_map([], |r| r.get(0)).expect("query");
        rows.filter_map(|r| r.ok()).collect()
    };
    assert_eq!(imported_paths.len(), 2);
    for p in &imported_paths {
        assert!(Path::new(p).exists(), "imported file exists: {p}");
    }

    case.conn
        .execute(
            "UPDATE ops SET status = 'running', finished_at = NULL, undone_at = NULL WHERE id = ?1",
            [&res.op_id],
        )
        .expect("mark running");
    case.conn
        .execute(
            "UPDATE op_items SET result = 'running' WHERE op_id = ?1",
            [&res.op_id],
        )
        .expect("mark running items");

    let report = fileops::recover_all(&case.conn);
    assert_eq!(report.recovered, 1, "{:?}", report.messages);
    assert_eq!(case.op_status(&res.op_id), "undone");
    assert!(
        src.join("p1.jpg").exists(),
        "moved file rolled back to source"
    );
    assert!(src.join("p2.jpg").exists());
    for p in &imported_paths {
        assert!(!Path::new(p).exists(), "moved file rolled back: {p}");
    }
    let active: i64 = case
        .conn
        .query_row(
            "SELECT COUNT(*) FROM assets WHERE status = 'active'",
            [],
            |r| r.get(0),
        )
        .expect("count");
    assert_eq!(active, 1, "only the seed asset remains");
    case.cleanup();
}

#[test]
fn recycle_restore_conflict_suffix_and_purge_guard() {
    let case = Lib::new(
        "recycle",
        &[
            (
                "美杜莎",
                &[("a_001.jpg", [10, 20, 30]), ("a_002.jpg", [40, 50, 60])],
            ),
            ("云韵", &[("photo.jpg", [70, 80, 90])]),
        ],
    );
    let ids = case.asset_ids("美杜莎");
    let outcome = fileops::recycle_assets(&case.conn, &case.lib, &ids, "trash").expect("recycle");
    assert_eq!(outcome.moved, 2);
    assert!(case.lib.join("_aim_public_trash").exists());
    assert_eq!(case.folder_of(ids[0]), "_aim_public_trash");

    // A new file occupies one original path before restore.
    let conflict = case.lib.join("美杜莎/a_001.jpg");
    fs::write(&conflict, b"new occupant").expect("write conflict");

    let restored = trash::restore_batch(&case.conn, &outcome.op_id).expect("restore");
    assert_eq!(restored, 2);
    assert_eq!(fs::read(&conflict).unwrap(), b"new occupant");
    assert!(case.lib.join("美杜莎/a_001_restored.jpg").exists());
    assert!(case.lib.join("美杜莎/a_002.jpg").exists());
    assert_eq!(case.folder_of(ids[0]), "美杜莎");
    assert_eq!(case.folder_of(ids[1]), "美杜莎");
    let fname: String = case
        .conn
        .query_row("SELECT filename FROM assets WHERE id = ?1", [ids[0]], |r| {
            r.get(0)
        })
        .expect("filename");
    assert_eq!(fname, "a_001_restored.jpg");

    // Purge refuses non-recycle operations.
    let ids_yun = case.asset_ids("云韵");
    let assigned = fileops::assign_assets(&case.conn, &case.lib, &ids_yun, "美杜莎")
        .expect("assign for purge guard");
    assert!(trash::purge_batch(&case.conn, &assigned.op_id).is_err());

    // Purge works on a recycle batch and deletes files + rows + op.
    let recycled =
        fileops::recycle_assets(&case.conn, &case.lib, &[ids[1]], "trash").expect("recycle again");
    let purged = trash::purge_batch(&case.conn, &recycled.op_id).expect("purge");
    assert_eq!(purged, 1);
    let row: i64 = case
        .conn
        .query_row(
            "SELECT COUNT(*) FROM ops WHERE id = ?1",
            [&recycled.op_id],
            |r| r.get(0),
        )
        .expect("op count");
    assert_eq!(row, 0);
    case.cleanup();
}

#[test]
fn rename_undo_redo_preserves_metadata_and_collection_rules() {
    let case = Lib::new(
        "rename",
        &[(
            "美杜莎",
            &[
                ("美杜莎_001.jpg", [10, 20, 30]),
                ("美杜莎_002.jpg", [40, 50, 60]),
            ],
        )],
    );
    case.conn
        .execute(
            "UPDATE characters SET display_name = 'Alias', source = '作品S', author = '作者A',
                    rating = 4, note = '备注N' WHERE name = '美杜莎'",
            [],
        )
        .expect("set metadata");
    case.conn
        .execute(
            "INSERT INTO collections (name, kind, rules_json, created_at)
             VALUES ('c1', 'smart', '{\"folder\":\"美杜莎\"}', strftime('%s','now'))",
            [],
        )
        .expect("insert collection");

    let op = rename_character(&case.conn, &case.lib, "美杜莎", "新名").expect("rename");
    assert!(case.lib.join("新名/新名_001.jpg").exists());
    assert!(case.lib.join("新名/新名_002.jpg").exists());
    assert!(!case.lib.join("美杜莎").exists(), "old folder removed");

    let meta: (String, String, String, i64, String) = case
        .conn
        .query_row(
            "SELECT display_name, source, author, rating, note FROM characters WHERE name = '新名'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .expect("renamed metadata");
    assert_eq!(
        meta,
        (
            "Alias".to_string(),
            "作品S".to_string(),
            "作者A".to_string(),
            4,
            "备注N".to_string()
        )
    );
    let rules: String = case
        .conn
        .query_row(
            "SELECT rules_json FROM collections WHERE name = 'c1'",
            [],
            |r| r.get(0),
        )
        .expect("rules");
    assert!(
        rules.contains("新名"),
        "collection folder rule updated: {rules}"
    );

    // Undo restores files, metadata, collection rule and removes the new folder.
    let undone = undo_character(&case.conn, &op).expect("undo rename");
    assert_eq!(undone, 2);
    assert!(case.lib.join("美杜莎/美杜莎_001.jpg").exists());
    assert!(!case.lib.join("新名").exists());
    let meta: (String, String, String, i64, String) = case
        .conn
        .query_row(
            "SELECT display_name, source, author, rating, note FROM characters WHERE name = '美杜莎'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .expect("restored metadata");
    assert_eq!(meta.0, "Alias");
    assert_eq!(meta.1, "作品S");
    assert_eq!(meta.2, "作者A");
    assert_eq!(meta.3, 4);
    assert_eq!(meta.4, "备注N");
    let rules: String = case
        .conn
        .query_row(
            "SELECT rules_json FROM collections WHERE name = 'c1'",
            [],
            |r| r.get(0),
        )
        .expect("rules");
    assert!(rules.contains("美杜莎"), "rule restored: {rules}");

    // Redo renames again with metadata intact.
    let redone = redo_character(&case.conn, &op).expect("redo rename");
    assert_eq!(redone, 2);
    assert!(case.lib.join("新名/新名_001.jpg").exists());
    assert!(!case.lib.join("美杜莎").exists());
    let note: String = case
        .conn
        .query_row(
            "SELECT note FROM characters WHERE name = '新名'",
            [],
            |r| r.get(0),
        )
        .expect("redo metadata");
    assert_eq!(note, "备注N");
    case.cleanup();
}

#[test]
fn merge_undo_restores_source_character_metadata() {
    let case = Lib::new(
        "merge",
        &[
            (
                "美杜莎",
                &[
                    ("美杜莎_001.jpg", [10, 20, 30]),
                    ("美杜莎_002.jpg", [40, 50, 60]),
                ],
            ),
            ("云韵", &[("云韵_001.jpg", [70, 80, 90])]),
        ],
    );
    case.conn
        .execute(
            "UPDATE characters SET source = '作品S', author = '作者A', rating = 5, note = '备注M'
             WHERE name = '云韵'",
            [],
        )
        .expect("set metadata");

    let op = merge_character(&case.conn, &case.lib, "云韵", "美杜莎").expect("merge");
    assert!(case.lib.join("美杜莎/美杜莎_003.jpg").exists());
    assert!(!case.lib.join("云韵").exists());
    let from_rows: i64 = case
        .conn
        .query_row(
            "SELECT COUNT(*) FROM characters WHERE name = '云韵'",
            [],
            |r| r.get(0),
        )
        .expect("from rows");
    assert_eq!(from_rows, 0);

    let undone = undo_character(&case.conn, &op).expect("undo merge");
    assert_eq!(undone, 1);
    assert!(case.lib.join("云韵/云韵_001.jpg").exists());
    assert!(!case.lib.join("美杜莎/美杜莎_003.jpg").exists());
    let meta: (String, String, i64, String, i64) = case
        .conn
        .query_row(
            "SELECT source, author, rating, note, next_seq FROM characters WHERE name = '云韵'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .expect("restored from row");
    assert_eq!(meta.0, "作品S");
    assert_eq!(meta.1, "作者A");
    assert_eq!(meta.2, 5);
    assert_eq!(meta.3, "备注M");
    assert_eq!(meta.4, 2, "next_seq corrected to max seq + 1");
    case.cleanup();
}

#[test]
fn ops_history_lists_recent_operations() {
    let case = Lib::new("history", &[("美杜莎", &[("a_001.jpg", [10, 20, 30])])]);
    let ids = case.asset_ids("美杜莎");
    let outcome = fileops::assign_assets(&case.conn, &case.lib, &ids, "云韵").expect("assign");
    let list = fileops::list_ops(&case.conn, 10).expect("list");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, outcome.op_id);
    assert_eq!(list[0].kind, "assign");
    assert_eq!(list[0].status, "done");
    assert_eq!(list[0].item_count, 1);
    assert_eq!(list[0].done_count, 1);
    case.cleanup();
}
