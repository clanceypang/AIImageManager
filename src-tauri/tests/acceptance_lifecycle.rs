//! Acceptance scenarios A02 / A06 / A07: copy-import undo protection
//! (missing/changed/unreadable source, unique annotations, qualified kept
//! copy, retry), cancelled import finishing, and character rename/merge
//! lifecycle edge cases.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use aiimage_lib::core::{db, fileops, import, scan};
use common::{make_image, Harness};
use serde_json::json;

fn import_copy(h: &Harness, name: &str, color: [u8; 3]) -> (String, PathBuf, PathBuf) {
    let src = h.dir.join(name);
    let source = src.join("source.png");
    make_image(&source, 30, 24, color);
    let res = h.ok(
        "import_run",
        json!({ "source": src.to_string_lossy(), "targetChar": null, "copy": true }),
    );
    assert_eq!(res["imported"], json!(1), "{res}");
    let op = res["op_id"].as_str().unwrap().to_string();
    let dest: String = h
        .db()
        .query_row(
            "SELECT after_path FROM op_items WHERE op_id = ?1 LIMIT 1",
            [&op],
            |r| r.get(0),
        )
        .unwrap();
    (op, PathBuf::from(dest), source)
}

fn row_exists(h: &Harness, op: &str) -> bool {
    let n: i64 = h
        .db()
        .query_row(
            "SELECT COUNT(*) FROM assets WHERE path = (SELECT after_path FROM op_items WHERE op_id = ?1 LIMIT 1)",
            [op],
            |r| r.get(0),
        )
        .unwrap();
    n > 0
}

fn op_status(h: &Harness, op: &str) -> String {
    h.db()
        .query_row("SELECT status FROM ops WHERE id = ?1", [op], |r| r.get(0))
        .unwrap()
}

fn img(path: &Path, n: u8) {
    make_image(path, 30, 24, [n, 20, 30]);
}

#[test]
fn copy_import_undo_protects_files_conflicts_and_retries() {
    let h = Harness::new("accept-copy");
    h.scan();

    // (1) source removed -> last copy protected, conflict visible, retry works
    let (op, dest, source) = import_copy(&h, "s1", [1, 20, 30]);
    let src_bytes = fs::read(&source).unwrap();
    fs::remove_file(&source).unwrap();
    let err = h.err("import_undo", json!({ "opId": op }));
    assert!(
        err.contains("撤销未完成") || err.contains("冲突"),
        "conflict reported: {err}"
    );
    assert!(dest.is_file(), "last surviving copy must not be deleted");
    assert!(row_exists(&h, &op), "index row preserved");
    assert_eq!(op_status(&h, &op), "partial");
    // Retry while still unresolved: still refuses, still protected.
    let err2 = h.err("ops_undo", json!({ "opId": op }));
    assert!(
        err2.contains("撤销未完成") || err2.contains("冲突") || err2.contains("未完全成功"),
        "{err2}"
    );
    assert!(dest.is_file() && row_exists(&h, &op));
    // Restoring the source (same bytes) lets the retry complete.
    fs::write(&source, &src_bytes).unwrap();
    assert_eq!(h.ok("import_undo", json!({ "opId": op })), json!(1));
    assert!(!dest.exists(), "copy removed after safe retry");
    assert!(!row_exists(&h, &op), "row removed with the copy");
    assert_eq!(op_status(&h, &op), "undone");
    assert!(source.is_file(), "source untouched");

    // (2) source swapped to different content -> conflict, kept
    let (op, dest, source) = import_copy(&h, "s2", [2, 20, 30]);
    img(&source, 222);
    let err = h.err("import_undo", json!({ "opId": op }));
    assert!(err.contains("内容已变化") || err.contains("冲突"), "{err}");
    assert!(dest.is_file() && row_exists(&h, &op));
    assert_eq!(op_status(&h, &op), "partial");
    img(&source, 2);
    assert_eq!(h.ok("import_undo", json!({ "opId": op })), json!(1));
    assert!(!dest.exists());

    // (3) source unreadable (replaced by a directory) -> conflict, kept
    let (op, dest, source) = import_copy(&h, "s3", [3, 20, 30]);
    fs::remove_file(&source).unwrap();
    fs::create_dir(&source).unwrap();
    let err = h.err("import_undo", json!({ "opId": op }));
    assert!(err.contains("不可读") || err.contains("冲突"), "{err}");
    assert!(dest.is_file() && row_exists(&h, &op));
    fs::remove_dir(&source).unwrap();
    img(&source, 3);
    assert_eq!(h.ok("import_undo", json!({ "opId": op })), json!(1));
    assert!(!dest.exists());

    // (4) unique annotations block automatic cleanup even when source exists
    let (op, dest, source) = import_copy(&h, "s4", [4, 20, 30]);
    let asset_id: i64 = h
        .db()
        .query_row(
            "SELECT asset_id FROM op_items WHERE op_id = ?1",
            [&op],
            |r| r.get(0),
        )
        .unwrap();
    h.ok(
        "assets_set_rating",
        json!({ "assetId": asset_id, "rating": 5 }),
    );
    h.ok(
        "asset_tags_set",
        json!({ "assetId": asset_id, "tags": ["精选"] }),
    );
    let err = h.err("import_undo", json!({ "opId": op }));
    assert!(err.contains("独有标注"), "{err}");
    assert!(
        dest.is_file() && row_exists(&h, &op),
        "annotated copy preserved"
    );
    let filename: String = h
        .db()
        .query_row(
            "SELECT filename FROM assets WHERE id = ?1",
            [asset_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(h.asset("未命名", &filename)["rating"], json!(5));
    // Clear the annotations -> retry succeeds.
    h.ok(
        "assets_set_rating",
        json!({ "assetId": asset_id, "rating": 0 }),
    );
    h.ok("asset_tags_set", json!({ "assetId": asset_id, "tags": [] }));
    assert!(source.is_file());
    assert_eq!(h.ok("import_undo", json!({ "opId": op })), json!(1));
    assert!(!dest.exists());

    // (5) source gone, but another independent readable identical copy is kept
    let (op, dest, source) = import_copy(&h, "s5", [5, 20, 30]);
    let bytes = fs::read(&source).unwrap();
    fs::remove_file(&source).unwrap();
    make_image(&h.lib.join("云韵/keeper.png"), 30, 24, [5, 20, 30]);
    assert_eq!(fs::read(h.lib.join("云韵/keeper.png")).unwrap(), bytes);
    h.scan();
    let keeper_id = h.asset_id("云韵", "keeper.png");
    assert_eq!(h.ok("import_undo", json!({ "opId": op })), json!(1));
    assert!(!dest.exists(), "imported copy removed safely");
    assert!(
        h.lib.join("云韵/keeper.png").is_file(),
        "independent keeper stays"
    );
    assert_eq!(h.asset("云韵", "keeper.png")["id"], json!(keeper_id));
    assert_eq!(h.assets(json!({}))["total"], json!(1));
    // The kept copy is never deleted even if it were the only row.
    assert_eq!(h.assets(json!({ "folder": "云韵" }))["total"], json!(1));

    h.cleanup();
}

#[test]
fn cancelled_import_before_any_item_and_zero_items() {
    // Direct core pipeline: cancel before the first item executes.
    let dir = std::env::temp_dir().join(format!("aiimage-cancel0-{}", uuid::Uuid::new_v4()));
    let lib = dir.join("library");
    let src = dir.join("source");
    fs::create_dir_all(lib.join("原有")).unwrap();
    fs::create_dir_all(&src).unwrap();
    make_image(&lib.join("原有/seed.jpg"), 20, 20, [1, 2, 3]);
    make_image(&src.join("a.png"), 20, 20, [10, 20, 30]);
    make_image(&src.join("b.png"), 20, 20, [40, 50, 60]);
    let conn = db::init(&dir.join("app.db")).unwrap();
    let root_str = lib.to_string_lossy().to_string();
    conn.execute(
        "INSERT INTO roots (path, label, enabled, created_at) VALUES (?1, '', 1, strftime('%s','now'))",
        [&root_str],
    )
    .unwrap();
    let root_id: i64 = conn
        .query_row("SELECT id FROM roots WHERE enabled = 1", [], |r| r.get(0))
        .unwrap();
    scan::scan_root(&conn, root_id, &lib).unwrap();
    let hashes = import::active_hashes(&conn).unwrap();
    let (target, files, skipped) = import::collect_new(&hashes, &src, "", None, None).unwrap();
    assert_eq!(files.len(), 2);
    let cancel = || true;
    let res = import::run_collected(
        &conn,
        &lib.canonicalize().unwrap(),
        &target,
        files,
        skipped,
        true,
        None,
        Some(&cancel),
    );
    assert!(res.is_err(), "cancelled before any item returns error");
    let (status, err): (String, Option<String>) = conn
        .query_row(
            "SELECT status, error FROM ops ORDER BY rowid DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(status, "cancelled", "nothing executed -> cancelled state");
    assert!(err.unwrap_or_default().contains("已取消"));
    let states: Vec<String> = conn
        .prepare("SELECT result FROM op_items ORDER BY seq")
        .unwrap()
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .filter_map(|r| r.ok())
        .collect();
    assert_eq!(
        states,
        vec!["cancelled", "cancelled"],
        "unstarted items ended as cancelled"
    );
    // Sources untouched, nothing imported.
    assert!(src.join("a.png").is_file() && src.join("b.png").is_file());
    assert!(lib
        .join("未命名")
        .read_dir()
        .map(|mut d| d.next().is_none())
        .unwrap_or(true));
    // A cancelled op is not undoable and never blocks later history.
    let op_id: String = conn
        .query_row("SELECT id FROM ops ORDER BY rowid DESC LIMIT 1", [], |r| {
            r.get(0)
        })
        .unwrap();
    let e = fileops::undo_op(&conn, &op_id, fileops::ConflictPolicy::Reject).unwrap_err();
    assert!(
        e.to_string().contains("尚未完成") || e.to_string().contains("无法撤销"),
        "{e}"
    );

    // Partial cancel (first completed, cancel before second): undo finishes undone.
    let flag = AtomicBool::new(false);
    let progress = |n: usize, _: usize| {
        if n == 1 {
            flag.store(true, Ordering::SeqCst);
        }
    };
    let cancel = || flag.load(Ordering::SeqCst);
    let op = import::run_collected(
        &conn,
        &lib.canonicalize().unwrap(),
        &target,
        import::collect_new(&hashes, &src, "", None, None)
            .unwrap()
            .1,
        0,
        true,
        Some(&progress),
        Some(&cancel),
    )
    .unwrap();
    assert!(
        op.cancelled && op.imported == 1,
        "one item completed before cancel"
    );
    let n = import::undo(&conn, &op.op_id).unwrap();
    assert_eq!(n, 1);
    let status: String = conn
        .query_row("SELECT status FROM ops WHERE id = ?1", [&op.op_id], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(
        status, "undone",
        "completed item undone; cancelled item does not block"
    );
    assert!(src.join("a.png").is_file() && src.join("b.png").is_file());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn empty_rename_assign_skip_step_and_partial_rename_added_files() {
    let h = Harness::new("accept-char");
    img(&h.lib.join("Alice/a.png"), 1);
    img(&h.lib.join("Alice/b.png"), 2);
    h.scan();
    h.ok("characters_create", json!({ "name": "EmptyA" }));
    // Empty character rename EmptyA -> EmptyB.
    let op_rename_empty = h
        .ok(
            "characters_rename",
            json!({ "oldName": "EmptyA", "newName": "EmptyB" }),
        )
        .as_str()
        .unwrap()
        .to_string();
    assert!(h.lib.join("EmptyB").is_dir() && !h.lib.join("EmptyA").exists());
    // Assign Alice/a.png to EmptyB (newer op) -> undo old rename is a skip-step.
    let a_id = h.asset_id("Alice", "a.png");
    let op_assign = h.ok(
        "ops_assign",
        json!({ "assetIds": [a_id], "targetChar": "EmptyB" }),
    )["op_id"]
        .as_str()
        .unwrap()
        .to_string();
    let err = h.err("ops_undo", json!({ "opId": op_rename_empty }));
    assert!(err.contains("只能按顺序撤销最近一步"), "{err}");
    assert!(h.lib.join("EmptyB/EmptyB_001.png").is_file());
    // Sequential undo: assign first, then the empty rename moves the folder back.
    assert_eq!(h.ok("ops_undo", json!({ "opId": op_assign })), json!(1));
    assert!(h.lib.join("Alice/a.png").is_file());
    assert!(h.lib.join("EmptyB").is_dir());
    assert_eq!(
        h.ok("ops_undo", json!({ "opId": op_rename_empty })),
        json!(0)
    );
    assert!(h.lib.join("EmptyA").is_dir() && !h.lib.join("EmptyB").exists());
    assert_eq!(
        h.ok("characters_detail", json!({ "name": "EmptyA" }))["count"],
        json!(0)
    );

    // Empty rename undo refuses to move a directory that gained extra files.
    let op_rename_empty2 = h
        .ok(
            "characters_rename",
            json!({ "oldName": "EmptyA", "newName": "EmptyB" }),
        )
        .as_str()
        .unwrap()
        .to_string();
    img(&h.lib.join("EmptyB/extra_added_later.png"), 9);
    let err = h.err("ops_undo", json!({ "opId": op_rename_empty2 }));
    assert!(
        err.contains("后来新增") || err.contains("不属于该操作"),
        "{err}"
    );
    assert!(h.lib.join("EmptyB/extra_added_later.png").is_file());
    assert!(!h.lib.join("EmptyA").exists());
    fs::remove_file(h.lib.join("EmptyB/extra_added_later.png")).unwrap();
    assert_eq!(
        h.ok("ops_undo", json!({ "opId": op_rename_empty2 })),
        json!(0)
    );
    assert!(h.lib.join("EmptyA").is_dir());

    // Partial rename: one file moved, one missing -> undo completed items only,
    // leaving files added to the new folder untouched.
    fs::remove_file(h.lib.join("Alice/b.png")).unwrap();
    let res = h.call(
        "characters_rename",
        json!({ "oldName": "Alice", "newName": "Bob" }),
    );
    assert!(res.is_err(), "partial rename reports error");
    assert!(h.lib.join("Bob/Bob_001.png").is_file());
    let op_partial: String = h.ok("ops_list", json!({ "limit": 1 }))[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    img(&h.lib.join("Bob/added_later.png"), 11);
    assert_eq!(h.ok("ops_undo", json!({ "opId": op_partial })), json!(1));
    assert!(
        h.lib.join("Alice/a.png").is_file(),
        "completed item reverted"
    );
    assert!(
        h.lib.join("Bob/added_later.png").is_file(),
        "later file not moved/removed"
    );
    assert!(!h.lib.join("Bob/Bob_001.png").exists());
    assert_eq!(
        h.ok("characters_detail", json!({ "name": "Alice" }))["count"],
        json!(2),
        "failed item's row stays active until the next rescan"
    );

    // External same-name directory after a completed rename is a conflict.
    fs::remove_file(h.lib.join("Alice/b.png")).ok();
    img(&h.lib.join("Alice/a.png"), 1);
    h.scan();
    let op_done = h
        .ok(
            "characters_rename",
            json!({ "oldName": "Alice", "newName": "Carol" }),
        )
        .as_str()
        .unwrap()
        .to_string();
    fs::create_dir(h.lib.join("Alice")).unwrap(); // manual empty same-name dir
    let err = h.err("ops_undo", json!({ "opId": op_done }));
    assert!(
        err.contains("已被重新创建") || err.contains("同名目录"),
        "{err}"
    );
    assert!(
        h.lib.join("Carol/Carol_001.png").is_file(),
        "files untouched on conflict"
    );
    fs::remove_dir(h.lib.join("Alice")).unwrap();
    assert_eq!(h.ok("ops_undo", json!({ "opId": op_done })), json!(1));
    assert!(h.lib.join("Alice/a.png").is_file());

    // Merge into a pre-existing empty person keeps its folder + metadata
    // through undo and redo.
    h.ok("characters_create", json!({ "name": "EmptyTarget" }));
    h.ok(
        "characters_update",
        json!({ "name": "EmptyTarget", "source": "作品", "author": "作者", "rating": 4, "note": "保留", "displayName": "目标显示名" }),
    );
    let op_merge = h
        .ok(
            "characters_merge",
            json!({ "from": "Alice", "to": "EmptyTarget" }),
        )
        .as_str()
        .unwrap()
        .to_string();
    assert!(h.lib.join("EmptyTarget").is_dir());
    assert_eq!(
        h.assets(json!({ "folder": "EmptyTarget" }))["total"],
        json!(1)
    );
    assert_eq!(h.ok("ops_undo", json!({ "opId": op_merge })), json!(1));
    assert!(
        h.lib.join("EmptyTarget").is_dir(),
        "pre-existing empty target folder kept"
    );
    assert!(h.lib.join("Alice/a.png").is_file());
    let t = h.ok("characters_detail", json!({ "name": "EmptyTarget" }));
    assert_eq!(t["display_name"], json!("目标显示名"));
    assert_eq!(t["note"], json!("保留"));
    assert_eq!(t["count"], json!(0));
    assert_eq!(h.ok("ops_redo", json!({ "opId": op_merge })), json!(1));
    assert!(h.lib.join("EmptyTarget/EmptyTarget_001.png").is_file());
    assert!(!h.lib.join("Alice").exists());
    let t = h.ok("characters_detail", json!({ "name": "EmptyTarget" }));
    assert_eq!(t["display_name"], json!("目标显示名"));
    assert_eq!(t["count"], json!(1));

    h.cleanup();
}
