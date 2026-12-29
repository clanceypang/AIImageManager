//! Review-only integration tests. Put beside ipc_regressions.rs in an isolated copy.
//! All input images are synthetic. All mutations use common::Harness temporary roots.
mod common;
use aiimage_lib::core::{import, scan};
use common::{make_image, Harness};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

fn image(path: &Path, n: u8) {
    make_image(path, 30 + n as u32, 24, [n, 20, 30]);
}
fn source(h: &Harness, name: &str, n: u8, copy: bool) -> (Value, PathBuf) {
    let src = h.dir.join(name);
    let path = src.join("source.png");
    image(&path, n);
    let r = h.ok(
        "import_run",
        json!({"source":src,"targetChar":null,"copy":copy}),
    );
    assert_eq!(r["imported"], 1);
    (r["op_id"].clone(), path)
}
fn assign(h: &Harness, id: i64, target: &str) -> Value {
    h.ok("ops_assign", json!({"assetIds":[id],"targetChar":target}))["op_id"].clone()
}
fn location(h: &Harness, id: i64) -> PathBuf {
    h.db()
        .query_row("select path from assets where id=?1", [id], |r| {
            r.get::<_, String>(0)
        })
        .unwrap()
        .into()
}
#[test]
fn protect_last_copy_when_source_was_removed() {
    let h = Harness::new("review-last");
    h.scan();
    let (op, path) = source(&h, "in", 1, true);
    let dest = location(&h, 1);
    assert!(dest.is_file());
    fs::remove_file(&path).unwrap();
    let r = h.call("import_undo", json!({"opId":op}));
    let count = walkdir::WalkDir::new(&h.lib)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_file())
        .count();
    assert!(
        count > 0,
        "last copy lost: undo={r:?}, remaining files={count}"
    );
}
#[test]
fn undo_old_copy_must_not_delete_unrelated_moved_file() {
    let h = Harness::new("review-reuse");
    h.scan();
    let (op, _) = source(&h, "first", 1, true);
    let a_id = h.asset_id("未命名", "未命名_001.png");
    let original = location(&h, a_id);
    assign(&h, a_id, "Alice");
    let a_now = location(&h, a_id);
    let (_, b_src) = source(&h, "second", 2, false);
    let b_id = h.assets(json!({"folder":"未命名"}))["items"][0]["id"]
        .as_i64()
        .unwrap();
    let b_now = location(&h, b_id);
    let reused = original == b_now;
    assert!(b_now.is_file() && !b_src.exists());
    let r = h.call("ops_undo", json!({"opId":op}));
    let rows = h.assets(json!({}))["total"].clone();
    assert!(
        b_now.is_file() && a_now.is_file() && rows == 2,
        "reused={reused}, undo={r:?}; A={}, B={}, B source={}, indexed={rows}",
        a_now.exists(),
        b_now.exists(),
        b_src.exists()
    );
}
#[test]
fn global_history_cannot_restore_another_library() {
    let h = Harness::new("review-root");
    let f = h.lib.join("Alice/a.png");
    image(&f, 1);
    h.scan();
    let id = h.asset_id("Alice", "a.png");
    let op = h.ok("trash_assets", json!({"assetIds":[id]}));
    let other = h.dir.join("B");
    image(&other.join("Bob/b.png"), 2);
    h.ok("scan_library", json!({"root":other}));
    assert_eq!(h.assets(json!({}))["total"], 1);
    assert!(h.call("trash_restore", json!({"opId":op})).is_err());
    let history = h.ok("ops_list", json!({"limit":500}));
    let exposed = history[0]["id"] == op;
    let r = h.call("ops_undo", json!({"opId":op}));
    let total = h.assets(json!({}))["total"].clone();
    assert!(
        !f.exists() && total == 1,
        "A in history={exposed}, global undo={r:?}, A restored={}, B visible={total}",
        f.exists()
    );
}
#[test]
fn revalidate_exact_duplicates_after_replacement() {
    let h = Harness::new("review-dups");
    let a = h.lib.join("Alice/a.png");
    let b = h.lib.join("Alice/b.png");
    image(&a, 1);
    fs::copy(&a, &b).unwrap();
    h.scan();
    let id = h.asset_id("Alice", "a.png");
    h.ok("dups_detect", json!({"kind":"exact","threshold":null}));
    let gid = h.ok("dups_list", json!({}))["groups"][0]["id"].clone();
    h.ok("dups_set_keeper", json!({"groupId":gid,"assetId":id}));
    image(&b, 35);
    h.scan();
    assert_ne!(
        h.asset("Alice", "a.png")["content_hash"],
        h.asset("Alice", "b.png")["content_hash"]
    );
    let groups = h.ok("dups_list", json!({}))["groups"]
        .as_array()
        .unwrap()
        .len();
    let r = h.call("dups_process", json!({"groupIds":[gid]}));
    assert!(
        b.is_file(),
        "old groups visible={groups}, replaced file recycled: {r:?}"
    );
}
#[test]
fn rescan_must_not_hide_concurrent_assignment() {
    let h = Harness::new("review-scan");
    image(&h.lib.join("Alice/a.png"), 1);
    h.scan();
    let db = h.db();
    let id = h.asset_id("Alice", "a.png");
    let root_id: i64 = db
        .query_row("select id from roots where enabled=1", [], |r| r.get(0))
        .unwrap();
    let x = scan::prepare_scan(
        scan::load_existing(&db, root_id).unwrap(),
        &h.lib,
        None,
        None,
    )
    .unwrap();
    assign(&h, id, "Bob");
    let dest = location(&h, id);
    assert!(dest.exists());
    let applied = scan::apply_scan(&db, root_id, x, None);
    let n = h.assets(json!({}))["total"].clone();
    let status: String = db
        .query_row("select status from assets where id=?1", [id], |r| r.get(0))
        .unwrap();
    assert_eq!(
        n,
        1,
        "scan OK={}, status={status}, actual file exists={}",
        applied.is_ok(),
        dest.exists()
    );
}
#[test]
fn stale_ai_predictions_do_not_follow_replaced_content() {
    let h = Harness::new("review-ai");
    let p = h.lib.join("Alice/a.png");
    image(&p, 1);
    h.scan();
    let a = h.asset("Alice", "a.png");
    let id = a["id"].as_i64().unwrap();
    let old = json!({"results":[{"id":id,"face":true,"candidates":[{"char":"Alice","score":0.99}]}],"assets":{id.to_string():a}});
    h.db().execute("insert into ai_runs(kind,params_json,result_json,created_at) values('identify','{}',?1,1)",[old.to_string()]).unwrap();
    image(&p, 46);
    h.scan();
    let b = h.asset("Alice", "a.png");
    assert_eq!(a["id"], b["id"]);
    assert_ne!(a["content_hash"], b["content_hash"]);
    let latest = h.ok("ai_latest_runs", json!({}));
    let n = latest["identify"]["results"].as_array().map_or(0, Vec::len);
    assert_eq!(n, 0, "prediction on replaced image: {latest}");
}
#[test]
fn undo_empty_rename_cannot_orphan_later_assignment() {
    let h = Harness::new("review-empty");
    image(&h.lib.join("Alice/a.png"), 1);
    h.scan();
    h.ok("characters_create", json!({"name":"EmptyA"}));
    let op = h.ok(
        "characters_rename",
        json!({"oldName":"EmptyA","newName":"EmptyB"}),
    );
    let id = h.asset_id("Alice", "a.png");
    assign(&h, id, "EmptyB");
    let r = h.call("ops_undo", json!({"opId":op}));
    let path = location(&h, id);
    assert!(
        path.is_file(),
        "undo={r:?}, indexed path missing: {path:?}, moved to old dir={}",
        h.lib.join("EmptyA/EmptyB_001.png").exists()
    );
}
#[test]
fn undo_merge_preserves_preexisting_empty_target() {
    let h = Harness::new("review-merge");
    image(&h.lib.join("Alice/a.png"), 1);
    h.scan();
    h.ok("characters_create", json!({"name":"Bob"}));
    let op = h.ok("characters_merge", json!({"from":"Alice","to":"Bob"}));
    h.ok("ops_undo", json!({"opId":op}));
    let kept = h.lib.join("Bob").is_dir();
    let redo = h.call("ops_redo", json!({"opId":op}));
    assert!(
        kept && redo.is_ok(),
        "empty target still exists={kept}, redo={redo:?}"
    );
}
#[test]
fn undo_cancelled_import_finishes_history() {
    let h = Harness::new("review-cancel");
    h.scan();
    let src = h.dir.join("src");
    image(&src.join("x.png"), 1);
    image(&src.join("y.png"), 2);
    let db = h.db();
    let (target, files, skipped) =
        import::collect_new(&import::active_hashes(&db).unwrap(), &src, "", None, None).unwrap();
    let flag = AtomicBool::new(false);
    let progress = |n: usize, _: usize| {
        if n == 1 {
            flag.store(true, Ordering::SeqCst)
        }
    };
    let cancel = || flag.load(Ordering::SeqCst);
    let op = import::run_collected(
        &db,
        &h.lib.canonicalize().unwrap(),
        &target,
        files,
        skipped,
        true,
        Some(&progress),
        Some(&cancel),
    )
    .unwrap();
    assert!(op.cancelled && op.imported == 1);
    let r = h.call("import_undo", json!({"opId":op.op_id}));
    let status = h.ok("ops_list", json!({"limit":5}))[0]["status"].clone();
    let retry = h.call("ops_undo", json!({"opId":op.op_id}));
    assert_eq!(
        status, "undone",
        "undo={r:?}, status={status}, retry={retry:?}"
    );
}
#[test]
fn db_write_errors_keep_paths_consistent_on_forward_and_undo() {
    let h = Harness::new("review-fault");
    let a = h.lib.join("Alice/a.png");
    image(&a, 1);
    h.scan();
    let id = h.asset_id("Alice", "a.png");
    let db = h.db();
    let fail="CREATE TRIGGER fail_path BEFORE UPDATE OF path ON assets BEGIN SELECT RAISE(ABORT,'injected write error'); END;";
    db.execute_batch(fail).unwrap();
    let first = h.call("ops_assign", json!({"assetIds":[id],"targetChar":"Bob"}));
    assert!(first.is_err() && a.exists() && location(&h, id).exists());
    db.execute_batch("DROP TRIGGER fail_path").unwrap();
    let op = assign(&h, id, "Bob");
    let new_path = location(&h, id);
    assert!(new_path.is_file());
    db.execute_batch(fail).unwrap();
    let undo = h.call("ops_undo", json!({"opId":op}));
    assert!(undo.is_err() && new_path.is_file() && location(&h, id).exists());
    db.execute_batch("DROP TRIGGER fail_path").unwrap();
    h.ok("ops_undo", json!({"opId":op}));
    assert!(a.is_file() && location(&h, id).exists());
}

#[test]
fn startup_copy_recovery_must_protect_the_last_surviving_file() {
    let h = Harness::new("review-startup");
    h.scan();
    let (op, src) = source(&h, "source", 3, true);
    let dest = location(&h, 1);
    assert!(dest.is_file() && src.is_file());
    let db = h.db();
    // Reconstruct the window after the item is recorded but before the batch finishes.
    db.execute(
        "update ops set status='running', finished_at=NULL where id=?1",
        [op.as_str().unwrap()],
    )
    .unwrap();
    fs::remove_file(&src).unwrap();
    let report = aiimage_lib::core::fileops::recover_all(&db);
    let files = walkdir::WalkDir::new(&h.lib)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_file())
        .count();
    assert!(
        files > 0,
        "recovery messages={:?}, remaining files={files}",
        report.messages
    );
}
#[test]
fn partial_character_rename_can_undo_completed_items() {
    let h = Harness::new("review-partial-rename");
    let a = h.lib.join("Alice/a.png");
    let b = h.lib.join("Alice/b.png");
    image(&a, 2);
    image(&b, 3);
    h.scan();
    fs::remove_file(&b).unwrap();
    let forward = h.call(
        "characters_rename",
        json!({"oldName":"Alice","newName":"Bob"}),
    );
    let op = h.ok("ops_list", json!({"limit":5}))[0].clone();
    let was_moved = !a.exists();
    let undo = if was_moved {
        Some(h.call("ops_undo", json!({"opId":op["id"]})))
    } else {
        None
    };
    assert!(
        a.exists(),
        "forward={forward:?}, moved first={was_moved}, status={}, undo={undo:?}",
        op["status"]
    );
}
#[test]
fn after_root_switch_direct_assignment_must_refuse_old_id() {
    let h = Harness::new("review-switch");
    let f = h.lib.join("Alice/a.png");
    image(&f, 1);
    h.scan();
    let id = h.asset_id("Alice", "a.png");
    let other = h.dir.join("B");
    image(&other.join("Bob/b.png"), 2);
    h.ok("scan_library", json!({"root":other}));
    assert_eq!(h.assets(json!({}))["total"], 1);
    let r = h.call("ops_assign", json!({"assetIds":[id],"targetChar":"Bob"}));
    assert!(r.is_err() && f.is_file());
}
#[test]
fn suffix_restored_redo_preserves_new_occupant() {
    let h = Harness::new("review-clash");
    let f = h.lib.join("Alice/a.png");
    image(&f, 1);
    h.scan();
    let id = h.asset_id("Alice", "a.png");
    let op = h.ok("trash_assets", json!({"assetIds":[id]}));
    image(&f, 3);
    let neighbor = fs::read(&f).unwrap();
    h.ok("trash_restore", json!({"opId":op}));
    let restored = location(&h, id);
    assert!(restored.is_file());
    h.ok("ops_redo", json!({"opId":op}));
    assert_eq!(fs::read(&f).unwrap(), neighbor);
    assert!(!restored.exists());
}
