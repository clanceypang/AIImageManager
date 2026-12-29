//! A09 crash recovery: constructed journal states (idempotent double recovery)
//! and real subprocess kills at persisted points of the forward / undo / redo
//! lifecycles.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use aiimage_lib::core::{db, fileops, scan};
use common::{make_image, Harness};
use rusqlite::Connection;
use serde_json::json;

fn img(path: &Path, n: u8) {
    make_image(path, 24, 24, [n, 40, 80]);
}

fn hash_of(path: &Path) -> String {
    aiimage_lib::core::hash::content_hash(path).unwrap()
}

fn transient_items(conn: &Connection, op_id: &str) -> i64 {
    conn.query_row(
        "SELECT COUNT(*) FROM op_items WHERE op_id = ?1
           AND result IN ('pending', 'running', 'undoing', 'redoing')",
        [op_id],
        |r| r.get(0),
    )
    .unwrap()
}

fn row_state(conn: &Connection, asset_id: i64) -> (String, String, String) {
    conn.query_row(
        "SELECT path, rel_path, status FROM assets WHERE id = ?1",
        [asset_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
    .unwrap()
}

/* ------------------------- child process helper ------------------------- */

/// Not a normal test: spawned (and killed) by the parent tests below with
/// `--exact crash_child_helper --ignored`. It runs the real fileops code and
/// blocks at the env-selected debug crash point (`AIMP_TEST_PAUSE_POINT`).
#[test]
#[ignore]
fn crash_child_helper() {
    let Ok(dir) = std::env::var("AIMP_CHILD_DIR") else {
        return;
    };
    let scenario = std::env::var("AIMP_CHILD_SCENARIO").unwrap_or_default();
    let conn = db::init(&Path::new(&dir).join("app.db")).expect("child db");
    let root_path: String = conn
        .query_row(
            "SELECT path FROM roots WHERE enabled = 1 ORDER BY id LIMIT 1",
            [],
            |r| r.get(0),
        )
        .expect("child root");
    let root = PathBuf::from(root_path);
    match scenario.as_str() {
        "forward" => {
            let ids: Vec<i64> = std::env::var("AIMP_CHILD_IDS")
                .unwrap_or_default()
                .split(',')
                .filter_map(|s| s.parse().ok())
                .collect();
            let target = std::env::var("AIMP_CHILD_TARGET").unwrap_or_else(|_| "Bob".into());
            let _ = fileops::assign_assets(&conn, &root, &ids, &target);
        }
        "undo" => {
            let op = std::env::var("AIMP_CHILD_OP").unwrap();
            let _ = fileops::undo_op(&conn, &op, fileops::ConflictPolicy::Reject);
        }
        "redo" => {
            let op = std::env::var("AIMP_CHILD_OP").unwrap();
            let _ = fileops::redo_op(&conn, &op);
        }
        other => panic!("unknown child scenario: {other}"),
    }
}

fn spawn_and_kill(
    dir: &Path,
    scenario: &str,
    point: &str,
    ids: &[i64],
    op: Option<&str>,
    target: &str,
) {
    let marker = dir.join(format!("pause-{point}.marker"));
    let _ = fs::remove_file(&marker);
    let exe = std::env::current_exe().expect("current exe");
    let mut cmd = Command::new(exe);
    cmd.args(["--exact", "crash_child_helper", "--ignored", "--nocapture"])
        .env("AIMP_CHILD_DIR", dir)
        .env("AIMP_CHILD_SCENARIO", scenario)
        .env("AIMP_TEST_PAUSE_POINT", point)
        .env("AIMP_TEST_PAUSE_MARKER", &marker)
        .env(
            "AIMP_CHILD_IDS",
            ids.iter()
                .map(|i| i.to_string())
                .collect::<Vec<_>>()
                .join(","),
        )
        .env("AIMP_CHILD_TARGET", target)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(op) = op {
        cmd.env("AIMP_CHILD_OP", op);
    }
    let mut child = cmd.spawn().expect("spawn crash child");
    let start = Instant::now();
    loop {
        if marker.exists() {
            break;
        }
        if let Ok(Some(status)) = child.try_wait() {
            panic!("child exited before reaching pause point {point}: {status}");
        }
        if start.elapsed() > Duration::from_secs(40) {
            let _ = child.kill();
            panic!("child did not reach pause point {point}");
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    // The child is now blocked inside the real code path with its intent
    // committed; hard-kill the process (no Drop / cleanup runs).
    child.kill().expect("kill child");
    let _ = child.wait();
    let _ = fs::remove_file(&marker);
}

/* --------------------------- forward kill tests ------------------------- */

#[test]
fn subprocess_kill_during_forward_recovers_from_real_state() {
    for point in [
        "forward_after_intent",
        "forward_after_file",
        "forward_after_index",
    ] {
        let h = Harness::new(&format!("kill-forward-{point}"));
        fs::create_dir_all(h.lib.join("未命名")).unwrap();
        img(&h.lib.join("未命名/a.png"), 1);
        img(&h.lib.join("未命名/b.png"), 2);
        h.scan();
        let a = h.asset_id("未命名", "a.png");
        let b = h.asset_id("未命名", "b.png");
        let ha = hash_of(&h.lib.join("未命名/a.png"));
        let hb = hash_of(&h.lib.join("未命名/b.png"));
        spawn_and_kill(&h.dir, "forward", point, &[a, b], None, "Bob");

        let conn = h.db();
        // Right after the hard kill the journal is still mid-flight.
        let op_id: String = conn
            .query_row("SELECT id FROM ops ORDER BY rowid DESC LIMIT 1", [], |r| {
                r.get(0)
            })
            .unwrap();
        let status: String = conn
            .query_row("SELECT status FROM ops WHERE id = ?1", [&op_id], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(status, "running", "{point}: crash leaves the op running");

        let first = fileops::recover_all(&conn);
        assert_eq!(first.recovered, 1, "{point}: {:?}", first.messages);
        let second = fileops::recover_all(&conn);
        assert_eq!(second.recovered, 0, "{point}: recovery is idempotent");
        assert_eq!(
            transient_items(&conn, &op_id),
            0,
            "{point}: no transient item states remain"
        );
        let status: String = conn
            .query_row("SELECT status FROM ops WHERE id = ?1", [&op_id], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(
            status, "undone",
            "{point}: interrupted forward op rolled back"
        );
        // Files, bytes and index rows are all back at the before-state.
        assert!(h.lib.join("未命名/a.png").is_file(), "{point}: a back");
        assert!(h.lib.join("未命名/b.png").is_file(), "{point}: b back");
        assert_eq!(hash_of(&h.lib.join("未命名/a.png")), ha, "{point}: a bytes");
        assert_eq!(hash_of(&h.lib.join("未命名/b.png")), hb, "{point}: b bytes");
        assert!(
            !h.lib.join("Bob/Bob_001.png").exists(),
            "{point}: no stray target"
        );
        assert!(
            !h.lib.join("Bob/Bob_002.png").exists(),
            "{point}: no stray target"
        );
        for id in [a, b] {
            let (path, rel, st) = row_state(&conn, id);
            assert!(
                Path::new(&path).is_file() && rel.starts_with("未命名/") && st == "active",
                "{point}: row for {id} restored: {path} {rel} {st}"
            );
        }
        drop(conn);
        h.cleanup();
    }
}

/* --------------------------- undo kill tests ---------------------------- */

#[test]
fn subprocess_kill_during_undo_recovers_from_real_state() {
    for point in [
        "undo_after_intent",
        "undo_between_file_and_index",
        "undo_after_file_index",
        "undo_after_index",
    ] {
        let h = Harness::new(&format!("kill-undo-{point}"));
        fs::create_dir_all(h.lib.join("未命名")).unwrap();
        img(&h.lib.join("未命名/a.png"), 3);
        img(&h.lib.join("未命名/b.png"), 4);
        h.scan();
        let a = h.asset_id("未命名", "a.png");
        let b = h.asset_id("未命名", "b.png");
        let ha = hash_of(&h.lib.join("未命名/a.png"));
        let hb = hash_of(&h.lib.join("未命名/b.png"));
        let op = h.ok(
            "ops_assign",
            json!({ "assetIds": [a, b], "targetChar": "Alice" }),
        )["op_id"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(h.lib.join("Alice/Alice_001.png").is_file());
        spawn_and_kill(&h.dir, "undo", point, &[], Some(&op), "");

        let conn = h.db();
        let status: String = conn
            .query_row("SELECT status FROM ops WHERE id = ?1", [&op], |r| r.get(0))
            .unwrap();
        assert_eq!(status, "undoing", "{point}: crash leaves the op undoing");
        let first = fileops::recover_all(&conn);
        assert_eq!(first.recovered, 1, "{point}: {:?}", first.messages);
        let second = fileops::recover_all(&conn);
        assert_eq!(second.recovered, 0, "{point}: recovery is idempotent");
        assert_eq!(
            transient_items(&conn, &op),
            0,
            "{point}: no transient items"
        );
        let status: String = conn
            .query_row("SELECT status FROM ops WHERE id = ?1", [&op], |r| r.get(0))
            .unwrap();
        assert_eq!(status, "undone", "{point}: interrupted undo completed");
        assert!(h.lib.join("未命名/a.png").is_file(), "{point}: a back");
        assert!(h.lib.join("未命名/b.png").is_file(), "{point}: b back");
        assert_eq!(hash_of(&h.lib.join("未命名/a.png")), ha, "{point}: a bytes");
        assert_eq!(hash_of(&h.lib.join("未命名/b.png")), hb, "{point}: b bytes");
        assert!(
            !h.lib.join("Alice/Alice_001.png").exists(),
            "{point}: no leftover in Alice"
        );
        assert!(
            !h.lib.join("Alice/Alice_002.png").exists(),
            "{point}: no leftover in Alice"
        );
        for id in [a, b] {
            let (path, rel, st) = row_state(&conn, id);
            assert!(
                Path::new(&path).is_file() && rel.starts_with("未命名/") && st == "active",
                "{point}: row {id}: {path} {rel} {st}"
            );
        }
        drop(conn);
        h.cleanup();
    }
}

/* --------------------------- redo kill tests ---------------------------- */

#[test]
fn subprocess_kill_during_redo_recovers_from_real_state() {
    for point in [
        "redo_after_intent",
        "redo_between_file_and_index",
        "redo_after_file_index",
        "redo_after_index",
    ] {
        let h = Harness::new(&format!("kill-redo-{point}"));
        fs::create_dir_all(h.lib.join("未命名")).unwrap();
        img(&h.lib.join("未命名/a.png"), 5);
        img(&h.lib.join("未命名/b.png"), 6);
        h.scan();
        let a = h.asset_id("未命名", "a.png");
        let b = h.asset_id("未命名", "b.png");
        let ha = hash_of(&h.lib.join("未命名/a.png"));
        let hb = hash_of(&h.lib.join("未命名/b.png"));
        let op = h.ok(
            "ops_assign",
            json!({ "assetIds": [a, b], "targetChar": "Alice" }),
        )["op_id"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(h.ok("ops_undo", json!({ "opId": op })), json!(2));
        assert!(h.lib.join("未命名/a.png").is_file());
        spawn_and_kill(&h.dir, "redo", point, &[], Some(&op), "");

        let conn = h.db();
        let status: String = conn
            .query_row("SELECT status FROM ops WHERE id = ?1", [&op], |r| r.get(0))
            .unwrap();
        assert_eq!(status, "redoing", "{point}: crash leaves the op redoing");
        let first = fileops::recover_all(&conn);
        assert_eq!(first.recovered, 1, "{point}: {:?}", first.messages);
        let second = fileops::recover_all(&conn);
        assert_eq!(second.recovered, 0, "{point}: recovery is idempotent");
        assert_eq!(
            transient_items(&conn, &op),
            0,
            "{point}: no transient items"
        );
        let status: String = conn
            .query_row("SELECT status FROM ops WHERE id = ?1", [&op], |r| r.get(0))
            .unwrap();
        assert_eq!(status, "done", "{point}: interrupted redo completed");
        assert!(
            h.lib.join("Alice/Alice_001.png").is_file(),
            "{point}: a in Alice"
        );
        assert!(
            h.lib.join("Alice/Alice_002.png").is_file(),
            "{point}: b in Alice"
        );
        assert_eq!(
            hash_of(&h.lib.join("Alice/Alice_001.png")),
            ha,
            "{point}: a bytes"
        );
        assert_eq!(
            hash_of(&h.lib.join("Alice/Alice_002.png")),
            hb,
            "{point}: b bytes"
        );
        for id in [a, b] {
            let (path, rel, st) = row_state(&conn, id);
            assert!(
                Path::new(&path).is_file() && rel.starts_with("Alice/") && st == "active",
                "{point}: row {id}: {path} {rel} {st}"
            );
        }
        drop(conn);
        h.cleanup();
    }
}

/* ----------------------- constructed journal states ---------------------- */

fn core_setup(name: &str) -> (PathBuf, PathBuf, Connection, i64) {
    let dir =
        std::env::temp_dir().join(format!("aiimage-recovery-{name}-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(dir.join("library")).unwrap();
    let lib = dir.join("library").canonicalize().unwrap();
    let conn = db::init(&dir.join("app.db")).unwrap();
    let root = lib.to_string_lossy().to_string();
    conn.execute(
        "INSERT INTO roots (path, label, enabled, created_at) VALUES (?1, '', 1, strftime('%s','now'))",
        [&root],
    )
    .unwrap();
    let root_id: i64 = conn
        .query_row("SELECT id FROM roots WHERE enabled = 1", [], |r| r.get(0))
        .unwrap();
    (dir, lib, conn, root_id)
}

#[test]
fn constructed_interrupted_states_recover_idempotently() {
    // (a) Forward op crashed after intent persisted (item running, no file
    //     moved) with a second pending item: nothing is lost, pending ends
    //     cancelled, a second recovery does nothing.
    let (dir, lib, conn, root_id) = core_setup("intent");
    fs::create_dir_all(lib.join("未命名")).unwrap();
    img(&lib.join("未命名/a.png"), 7);
    img(&lib.join("未命名/b.png"), 8);
    scan::scan_root(&conn, root_id, &lib).unwrap();
    let a = conn
        .query_row("SELECT id FROM assets WHERE filename='a.png'", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap();
    let b = conn
        .query_row("SELECT id FROM assets WHERE filename='b.png'", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap();
    let op_id = uuid::Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO ops (id, kind, summary, status, params_json, created_at, root_id)
         VALUES (?1, 'assign', 'interrupted forward', 'running', '{\"mode\":\"move\"}', 0, ?2)",
        rusqlite::params![op_id, root_id],
    )
    .unwrap();
    let ha = hash_of(&lib.join("未命名/a.png"));
    let hb = hash_of(&lib.join("未命名/b.png"));
    for (seq, asset, name, hash, result) in [
        (0i64, a, "a.png", ha.as_str(), "running"),
        (1, b, "b.png", hb.as_str(), "pending"),
    ] {
        conn.execute(
            "INSERT INTO op_items (op_id, seq, asset_id, before_path, after_path, before_rel, after_rel,
                                   before_folder, after_folder, before_filename, after_filename, result, content_hash)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, '未命名', 'Bob', ?8, ?9, ?10, ?11)",
            rusqlite::params![
                op_id,
                seq,
                asset,
                lib.join("未命名").join(name).to_string_lossy(),
                lib.join(format!("Bob/Bob_{:03}.png", seq + 1)).to_string_lossy(),
                format!("未命名/{name}"),
                format!("Bob/Bob_{:03}.png", seq + 1),
                name,
                format!("Bob_{:03}.png", seq + 1),
                result,
                hash
            ],
        )
        .unwrap();
    }
    let r1 = fileops::recover_all(&conn);
    assert_eq!(r1.recovered, 1, "{:?}", r1.messages);
    let r2 = fileops::recover_all(&conn);
    assert_eq!(r2.recovered, 0, "second recovery is a no-op");
    let (status, op_err): (String, Option<String>) = conn
        .query_row(
            "SELECT status, error FROM ops WHERE id = ?1",
            [&op_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    let states: Vec<String> = conn
        .prepare("SELECT result FROM op_items WHERE op_id = ?1 ORDER BY seq")
        .unwrap()
        .query_map([&op_id], |r| r.get::<_, String>(0))
        .unwrap()
        .filter_map(|r| r.ok())
        .collect();
    let item_err: Option<String> = conn
        .query_row(
            "SELECT error FROM op_items WHERE op_id = ?1 AND seq = 0",
            [&op_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        status, "undone",
        "states={states:?} error={op_err:?} item_err={item_err:?} msgs={:?}",
        r1.messages
    );
    assert_eq!(states, vec!["reverted", "cancelled"], "{states:?}");
    assert!(lib.join("未命名/a.png").is_file() && lib.join("未命名/b.png").is_file());
    drop(conn);
    let _ = fs::remove_dir_all(&dir);

    // (b) Copy-import crash with two identical items and NO independent kept
    //     copy: both are in the delete set, so recovery must keep both files
    //     and report conflicts rather than delete the last data.
    let (dir, lib, conn, _root_id) = core_setup("lastcopy");
    fs::create_dir_all(lib.join("未命名")).unwrap();
    img(&lib.join("未命名/one.png"), 21);
    fs::copy(lib.join("未命名/one.png"), lib.join("未命名/two.png")).unwrap();
    let h = hash_of(&lib.join("未命名/one.png"));
    let op_id = uuid::Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO ops (id, kind, summary, status, params_json, created_at, root_id)
         VALUES (?1, 'import', 'two identical copies', 'running', '{\"mode\":\"copy\"}', 0, 1)",
        [&op_id],
    )
    .unwrap();
    for (seq, name) in [(0i64, "one.png"), (1, "two.png")] {
        conn.execute(
            "INSERT INTO op_items (op_id, seq, asset_id, before_path, after_path, before_rel, after_rel,
                                   before_folder, after_folder, before_filename, after_filename, result, content_hash)
             VALUES (?1, ?2, NULL, ?3, ?4, '', ?5, '', '未命名', ?6, ?6, 'running', ?7)",
            rusqlite::params![
                op_id,
                seq,
                lib.join("elsewhere").join(name).to_string_lossy(),
                lib.join("未命名").join(name).to_string_lossy(),
                format!("未命名/{name}"),
                name,
                h
            ],
        )
        .unwrap();
    }
    let r1 = fileops::recover_all(&conn);
    assert_eq!(r1.recovered, 1, "{:?}", r1.messages);
    let r2 = fileops::recover_all(&conn);
    assert_eq!(r2.recovered, 0);
    assert!(lib.join("未命名/one.png").is_file(), "first copy preserved");
    assert!(
        lib.join("未命名/two.png").is_file(),
        "second copy preserved (all in delete set)"
    );
    let status: String = conn
        .query_row("SELECT status FROM ops WHERE id = ?1", [&op_id], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(status, "partial");
    let conflicts: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM op_items WHERE op_id = ?1 AND result = 'undo_conflict'",
            [&op_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(conflicts, 2, "both items flagged as conflicts, not deleted");
    drop(conn);
    let _ = fs::remove_dir_all(&dir);
}
