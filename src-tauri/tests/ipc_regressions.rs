//! Regression tests for defects found in the 2026-12-20 full audit:
//! scan case/mtime/legacy handling, root switching, recovery safety, retry
//! semantics, empty characters, collection rule preservation, trash root
//! scoping/cover cleanup, AI result reconciliation and feedback validation.

mod common;

use std::fs;
use std::path::Path;
use std::time::Duration;

use common::{make_image, make_pattern, Harness};
use serde_json::{json, Value};

#[test]
fn scan_case_only_rename_precise_mtime_and_sniffing() {
    let h = Harness::new("scan-regress");
    make_image(&h.lib.join("美杜莎/Alpha.bmp"), 16, 16, [200, 10, 10]);
    h.scan();
    let id = h.asset_id("美杜莎", "Alpha.bmp");
    assert_eq!(h.assets(json!({}))["total"], json!(1));

    // --- case-only rename must update the row, not duplicate it ---
    fs::rename(
        h.lib.join("美杜莎/Alpha.bmp"),
        h.lib.join("美杜莎/ALPHA.bmp"),
    )
    .unwrap();
    let stats = h.scan();
    assert_eq!(stats["inserted"], json!(0), "{stats}");
    assert_eq!(
        h.assets(json!({}))["total"],
        json!(1),
        "no duplicate row after case-only rename"
    );
    let renamed = h.asset("美杜莎", "ALPHA.bmp");
    assert_eq!(
        renamed["id"],
        json!(id),
        "same asset row updated to the new casing"
    );

    // --- legacy seconds-resolution mtime is upgraded without rehashing ---
    let secs: i64 = h
        .db()
        .query_row("SELECT mtime FROM assets WHERE id = ?1", [id], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap()
        / 1_000_000_000;
    h.db()
        .execute(
            "UPDATE assets SET mtime = ?1 WHERE id = ?2",
            rusqlite::params![secs, id],
        )
        .unwrap();
    let stats = h.scan();
    assert_eq!(
        stats["unchanged"],
        json!(1),
        "legacy seconds still match once: {stats}"
    );
    let upgraded: i64 = h
        .db()
        .query_row("SELECT mtime FROM assets WHERE id = ?1", [id], |r| r.get(0))
        .unwrap();
    assert!(
        upgraded > 1_000_000_000_000,
        "mtime upgraded to nanoseconds: {upgraded}"
    );

    // --- same-size, same-second overwrite is detected via nanosecond mtime ---
    let hash_before = renamed["content_hash"].clone();
    std::thread::sleep(Duration::from_millis(30));
    make_image(&h.lib.join("美杜莎/ALPHA.bmp"), 16, 16, [10, 10, 240]);
    let stats = h.scan();
    assert_eq!(
        stats["unchanged"],
        json!(0),
        "nanosecond mtime must invalidate the shortcut: {stats}"
    );
    let after = h.asset("美杜莎", "ALPHA.bmp");
    assert_ne!(
        after["content_hash"], hash_before,
        "content change rehashed"
    );
    assert_eq!(after["id"], json!(id));

    // --- mislabeled extension: PNG bytes named .jpg get real dimensions + pHash ---
    let png_tmp = h.dir.join("tmp_fake.png");
    make_pattern(&png_tmp, 40, 30, 5);
    fs::copy(&png_tmp, h.lib.join("美杜莎/fake.jpg")).unwrap();
    let stats = h.scan();
    assert_eq!(stats["inserted"], json!(1));
    let fake = h.asset("美杜莎", "fake.jpg");
    assert_eq!(fake["width"], json!(40), "{fake}");
    assert_eq!(fake["height"], json!(30), "{fake}");
    let fake_id = fake["id"].as_i64().unwrap();
    h.ok("dups_detect", json!({ "kind": "near", "threshold": 6 }));
    let p_hash: Option<i64> = h
        .db()
        .query_row("SELECT p_hash FROM assets WHERE id = ?1", [fake_id], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(
        p_hash.is_some(),
        "near-duplicate pHash must decode a mislabeled image"
    );

    // --- legacy active rows in reserved `_` folders are reconciled away ---
    make_image(&h.lib.join("_隔离区/legacy.jpg"), 20, 20, [1, 2, 3]);
    let root_id: i64 = h
        .db()
        .query_row("SELECT id FROM roots WHERE enabled = 1 LIMIT 1", [], |r| {
            r.get(0)
        })
        .unwrap();
    let canon = h.lib.canonicalize().unwrap();
    h.db()
        .execute(
            "INSERT INTO assets (root_id, rel_path, path, folder, filename, ext, size, mtime,
                                 width, height, content_hash, status, added_at)
             VALUES (?1, '_隔离区/legacy.jpg', ?2, '_隔离区', 'legacy.jpg', 'jpg', 1, 0, 1, 1, 'oldhash', 'active', 0)",
            rusqlite::params![root_id, canon.join("_隔离区/legacy.jpg").to_string_lossy()],
        )
        .unwrap();
    h.scan();
    let legacy_status: String = h
        .db()
        .query_row(
            "SELECT status FROM assets WHERE rel_path = '_隔离区/legacy.jpg'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        legacy_status, "missing",
        "reserved-folder legacy row hidden by scan"
    );

    h.cleanup();
}

#[test]
fn switching_root_hides_previous_assets_and_restores_metadata() {
    let h = Harness::new("root-switch");
    let lib_b = h.dir.join("library_b");
    make_image(&h.lib.join("美杜莎/a.jpg"), 32, 32, [10, 20, 30]);
    make_image(&lib_b.join("云韵/b.jpg"), 32, 32, [40, 50, 60]);
    h.scan();
    let id_a = h.asset_id("美杜莎", "a.jpg");
    h.ok("assets_set_rating", json!({ "assetId": id_a, "rating": 5 }));

    let b_root = lib_b.to_string_lossy().to_string();
    let stats = h.ok("scan_library", json!({ "root": b_root }));
    assert_eq!(stats["inserted"], json!(1), "{stats}");
    // Only root B's assets are visible.
    let list = h.assets(json!({}));
    assert_eq!(list["total"], json!(1), "{list}");
    assert_eq!(list["items"][0]["folder"], json!("云韵"));
    let folders = h.ok("folders_list", json!({}));
    let names: Vec<&str> = folders
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["云韵"]);
    let status_a: String = h
        .db()
        .query_row("SELECT status FROM assets WHERE id = ?1", [id_a], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(
        status_a, "active",
        "old-root rows stay active; isolation comes from root_id-scoped queries/writes, not status flips"
    );
    // Direct writes against an old-root asset are refused while another
    // library is active.
    assert!(h
        .call("assets_set_rating", json!({ "assetId": id_a, "rating": 1 }))
        .is_err());
    assert!(h
        .call("assets_toggle_favorite", json!({ "assetId": id_a }))
        .is_err());

    // Switch back to root A: the same row (and its rating) is visible again
    // without any need to flip statuses.
    let stats = h.scan();
    assert_eq!(stats["inserted"], json!(0), "{stats}");
    assert_eq!(stats["count"], json!(1), "{stats}");
    let restored = h.assets(json!({}));
    assert_eq!(restored["total"], json!(1));
    assert_eq!(restored["items"][0]["id"], json!(id_a));
    assert_eq!(
        restored["items"][0]["rating"],
        json!(5),
        "rating preserved across root switch"
    );

    h.cleanup();
}

fn seed_op(
    conn: &rusqlite::Connection,
    op_id: &str,
    kind: &str,
    mode: &str,
    items: &[(&Path, &Path, &str)],
) {
    conn.execute(
        "INSERT INTO ops (id, kind, summary, status, params_json, created_at)
         VALUES (?1, ?2, 'recover test', 'running', ?3, 0)",
        rusqlite::params![op_id, kind, json!({ "mode": mode }).to_string()],
    )
    .unwrap();
    for (seq, (before, after, result)) in items.iter().enumerate() {
        conn.execute(
            "INSERT INTO op_items
                (op_id, seq, asset_id, before_path, after_path, before_rel, after_rel,
                 before_folder, after_folder, before_filename, after_filename, result)
             VALUES (?1, ?2, NULL, ?3, ?4, 'b/x.jpg', 'a/y.jpg', 'b', 'a', 'x.jpg', 'y.jpg', ?5)",
            rusqlite::params![
                op_id,
                seq as i64,
                before.to_string_lossy(),
                after.to_string_lossy(),
                result
            ],
        )
        .unwrap();
    }
}

#[test]
fn recovery_never_deletes_unowned_targets_and_handles_crash_both_exist() {
    let dir = std::env::temp_dir().join(format!("aiimage-recover-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("app.db");
    let conn = aiimage_lib::core::db::init(&db_path).unwrap();
    conn.execute(
        "INSERT INTO roots (id, path, label, enabled, created_at) VALUES (1, 'C:\\lib', '', 1, 0)",
        [],
    )
    .unwrap();
    let before = dir.join("before.jpg");
    let after = dir.join("after.jpg");

    // 1) Copy-import conflict item: pre-existing target must NOT be deleted.
    fs::write(&after, b"pre-existing user file").unwrap();
    let op_conflict = uuid::Uuid::new_v4().to_string();
    seed_op(
        &conn,
        &op_conflict,
        "import",
        "copy",
        &[(&before, &after, "conflict")],
    );
    aiimage_lib::core::fileops::recover_all(&conn);
    assert_eq!(
        fs::read(&after).unwrap(),
        b"pre-existing user file",
        "pre-existing target kept"
    );

    // 2) Copy-import pending with NO asset row: target is not ours to delete.
    let op_pending_foreign = uuid::Uuid::new_v4().to_string();
    seed_op(
        &conn,
        &op_pending_foreign,
        "import",
        "copy",
        &[(&before, &after, "pending")],
    );
    aiimage_lib::core::fileops::recover_all(&conn);
    assert!(
        after.exists(),
        "pending copy without an asset row is not treated as ours"
    );
    fs::remove_file(&after).unwrap();

    // 3) Copy-import crashed after copy + asset row (new journal: intent
    //    `running`, recorded content hash + asset id) with the source still
    //    present (copy mode keeps it): roll back copy + row.
    fs::write(&before, b"our copy").unwrap();
    fs::write(&after, b"our copy").unwrap();
    let our_hash = aiimage_lib::core::hash::content_hash(&after).unwrap();
    conn.execute(
        "INSERT INTO assets (root_id, rel_path, path, folder, filename, ext, size, mtime,
                             width, height, content_hash, status, added_at)
         VALUES (1, 'a/y.jpg', ?1, 'a', 'y.jpg', 'jpg', 8, 0, 1, 1, ?2, 'active', 0)",
        rusqlite::params![after.to_string_lossy().to_string(), our_hash],
    )
    .unwrap();
    let our_asset_id = conn.last_insert_rowid();
    let op_pending_ours = uuid::Uuid::new_v4().to_string();
    seed_op(
        &conn,
        &op_pending_ours,
        "import",
        "copy",
        &[(&before, &after, "running")],
    );
    conn.execute(
        "UPDATE op_items SET asset_id = ?1, content_hash = ?2 WHERE op_id = ?3",
        rusqlite::params![our_asset_id, our_hash, op_pending_ours],
    )
    .unwrap();
    aiimage_lib::core::fileops::recover_all(&conn);
    assert!(!after.exists(), "our copied file is rolled back");
    assert!(before.exists(), "copy-mode source kept");
    let rows: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM assets WHERE rel_path = 'a/y.jpg'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(rows, 0, "import asset row removed on rollback");
    fs::remove_file(&before).unwrap();

    // 4) Move op crashed after copy fallback: identical before+after -> keep before, drop copy.
    fs::write(&before, b"same bytes").unwrap();
    fs::write(&after, b"same bytes").unwrap();
    let same_hash = aiimage_lib::core::hash::content_hash(&before).unwrap();
    conn.execute(
        "INSERT INTO assets (root_id, rel_path, path, folder, filename, ext, size, mtime,
                             width, height, content_hash, status, added_at)
         VALUES (1, 'b/x.jpg', ?1, 'b', 'x.jpg', 'jpg', 10, 0, 1, 1, ?2, 'active', 0)",
        rusqlite::params![before.to_string_lossy().to_string(), same_hash],
    )
    .unwrap();
    let same_asset_id = conn.last_insert_rowid();
    let op_move_same = uuid::Uuid::new_v4().to_string();
    seed_op(
        &conn,
        &op_move_same,
        "assign",
        "move",
        &[(&before, &after, "running")],
    );
    conn.execute(
        "UPDATE op_items SET asset_id = ?1, content_hash = ?2 WHERE op_id = ?3",
        rusqlite::params![same_asset_id, same_hash, op_move_same],
    )
    .unwrap();
    aiimage_lib::core::fileops::recover_all(&conn);
    assert!(before.exists(), "source kept");
    assert!(!after.exists(), "duplicate copy removed");
    let status: String = conn
        .query_row(
            "SELECT status FROM ops WHERE id = ?1",
            [&op_move_same],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(status, "undone", "identical-copy rollback completes");
    conn.execute("DELETE FROM assets WHERE id = ?1", [same_asset_id])
        .unwrap();

    // 5) Move op with both files present but different: conflict, never delete.
    fs::write(&before, b"AAAA").unwrap();
    fs::write(&after, b"BBBB").unwrap();
    let diff_hash = aiimage_lib::core::hash::content_hash(&before).unwrap();
    conn.execute(
        "INSERT INTO assets (root_id, rel_path, path, folder, filename, ext, size, mtime,
                             width, height, content_hash, status, added_at)
         VALUES (1, 'b/x.jpg', ?1, 'b', 'x.jpg', 'jpg', 4, 0, 1, 1, ?2, 'active', 0)",
        rusqlite::params![before.to_string_lossy().to_string(), diff_hash],
    )
    .unwrap();
    let diff_asset_id = conn.last_insert_rowid();
    let op_move_diff = uuid::Uuid::new_v4().to_string();
    seed_op(
        &conn,
        &op_move_diff,
        "assign",
        "move",
        &[(&before, &after, "running")],
    );
    conn.execute(
        "UPDATE op_items SET asset_id = ?1, content_hash = ?2 WHERE op_id = ?3",
        rusqlite::params![diff_asset_id, diff_hash, op_move_diff],
    )
    .unwrap();
    aiimage_lib::core::fileops::recover_all(&conn);
    assert!(
        before.exists() && after.exists(),
        "conflicting files preserved"
    );
    let status: String = conn
        .query_row(
            "SELECT status FROM ops WHERE id = ?1",
            [&op_move_diff],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(status, "partial", "conflict marks op partial");

    drop(conn);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn undo_refuses_to_finalize_with_unresolved_items_and_redo_zero_item_ops() {
    let dir = std::env::temp_dir().join(format!("aiimage-undo-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    let conn = aiimage_lib::core::db::init(&dir.join("app.db")).unwrap();
    let after = dir.join("after.jpg");
    fs::write(&after, b"x").unwrap();
    conn.execute(
        "INSERT INTO roots (id, path, label, enabled, created_at) VALUES (1, 'C:\\lib', '', 1, 0)",
        [],
    )
    .unwrap();

    // Op in partial state: one item already undone, one missing.
    let op_id = uuid::Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO ops (id, kind, summary, status, params_json, created_at, root_id)
         VALUES (?1, 'assign', 'partial undo', 'partial', '{}', 0, 1)",
        [&op_id],
    )
    .unwrap();
    for (seq, result) in [(0, "undone"), (1, "missing")] {
        conn.execute(
            "INSERT INTO op_items (op_id, seq, asset_id, before_path, after_path,
                                   before_rel, after_rel, before_folder, after_folder,
                                   before_filename, after_filename, result)
             VALUES (?1, ?2, ?3, ?4, ?5, 'b/x.jpg', 'a/x.jpg', 'b', 'a', 'x.jpg', 'x.jpg', ?6)",
            rusqlite::params![
                op_id,
                seq,
                seq + 1,
                dir.join("before.jpg").to_string_lossy(),
                after.to_string_lossy(),
                result
            ],
        )
        .unwrap();
    }
    // Unresolved items must not be silently finalized: the retry keeps the op
    // partial and reports the conflict (per-item partial-undo semantics).
    let out = aiimage_lib::core::fileops::undo_op(
        &conn,
        &op_id,
        aiimage_lib::core::fileops::ConflictPolicy::Reject,
    )
    .expect("partial undo reports conflicts through the outcome");
    assert!(
        !out.conflicts.is_empty() || !out.errors.is_empty() || out.missing > 0,
        "unresolved item must surface a conflict: {out:?}"
    );
    let status: String = conn
        .query_row("SELECT status FROM ops WHERE id = ?1", [&op_id], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(status, "partial");
    let op_error: Option<String> = conn
        .query_row("SELECT error FROM ops WHERE id = ?1", [&op_id], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(
        op_error.as_deref().unwrap_or("").contains("未能撤销"),
        "{op_error:?}"
    );

    // Zero-item metadata op: undo then redo transitions cleanly.
    let empty_op = uuid::Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO ops (id, kind, summary, status, params_json, created_at, root_id)
         VALUES (?1, 'rename_char', 'empty rename', 'done', '{}', 0, 1)",
        [&empty_op],
    )
    .unwrap();
    let out = aiimage_lib::core::fileops::undo_op(
        &conn,
        &empty_op,
        aiimage_lib::core::fileops::ConflictPolicy::Reject,
    )
    .unwrap();
    assert_eq!(out.reverted, 0);
    let status: String = conn
        .query_row("SELECT status FROM ops WHERE id = ?1", [&empty_op], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(status, "undone");
    assert_eq!(
        aiimage_lib::core::fileops::redo_op(&conn, &empty_op).unwrap(),
        0
    );
    let status: String = conn
        .query_row("SELECT status FROM ops WHERE id = ?1", [&empty_op], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(status, "done");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn empty_character_rename_merge_undo_and_rename_conflict() {
    let h = Harness::new("char-regress");
    make_image(&h.lib.join("美杜莎/美杜莎_001.jpg"), 32, 32, [1, 2, 3]);
    make_image(&h.lib.join("美杜莎/美杜莎_002.jpg"), 32, 32, [4, 5, 6]);
    h.scan();

    // --- empty character rename + undo/redo moves the folder too ---
    h.ok("characters_create", json!({ "name": "空角色" }));
    let op = h
        .ok(
            "characters_rename",
            json!({ "oldName": "空角色", "newName": "空角色B" }),
        )
        .as_str()
        .unwrap()
        .to_string();
    assert!(h.lib.join("空角色B").is_dir() && !h.lib.join("空角色").exists());
    let list = h.ok("characters_list", json!({}));
    assert!(list["characters"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["name"] == json!("空角色B")));
    assert_eq!(h.ok("ops_undo", json!({ "opId": op })), json!(0));
    assert!(h.lib.join("空角色").is_dir() && !h.lib.join("空角色B").exists());
    assert_eq!(h.ok("ops_redo", json!({ "opId": op })), json!(0));
    assert!(h.lib.join("空角色B").is_dir());
    assert_eq!(h.ok("ops_undo", json!({ "opId": op })), json!(0));

    // --- empty character merge into an existing character + undo restores folder ---
    let op_merge = h
        .ok(
            "characters_merge",
            json!({ "from": "空角色", "to": "美杜莎" }),
        )
        .as_str()
        .unwrap()
        .to_string();
    assert!(!h.lib.join("空角色").exists());
    let list = h.ok("characters_list", json!({}));
    assert!(!list["characters"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["name"] == json!("空角色")));
    assert_eq!(h.assets(json!({ "folder": "美杜莎" }))["total"], json!(2));
    assert_eq!(h.ok("ops_undo", json!({ "opId": op_merge })), json!(0));
    assert!(
        h.lib.join("空角色").is_dir(),
        "undo recreates the empty folder"
    );
    let list = h.ok("characters_list", json!({}));
    assert!(list["characters"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["name"] == json!("空角色")));
    assert_eq!(h.ok("ops_redo", json!({ "opId": op_merge })), json!(0));
    assert!(!h.lib.join("空角色").exists());
    assert_eq!(h.ok("ops_undo", json!({ "opId": op_merge })), json!(0));

    // --- undo rename is refused if the old name was re-created in between ---
    let op_rename = h
        .ok(
            "characters_rename",
            json!({ "oldName": "美杜莎", "newName": "蛇发女妖" }),
        )
        .as_str()
        .unwrap()
        .to_string();
    h.ok("characters_create", json!({ "name": "美杜莎" }));
    let err = h.err("characters_undo", json!({ "opId": op_rename }));
    assert!(err.contains("已被重新创建"), "{err}");
    assert!(
        h.lib.join("蛇发女妖/蛇发女妖_001.jpg").exists(),
        "files untouched on conflict"
    );
    assert!(
        h.lib.join("美杜莎").is_dir(),
        "new character folder untouched"
    );
    // Removing the new character lets the undo proceed.
    h.ok("characters_delete", json!({ "name": "美杜莎" }));
    assert_eq!(h.ok("ops_undo", json!({ "opId": op_rename })), json!(2));
    assert!(h.lib.join("美杜莎/美杜莎_001.jpg").exists());

    h.cleanup();
}

#[test]
fn collection_rules_preserve_later_edits_across_rename_undo_redo() {
    let h = Harness::new("collections-regress");
    make_image(&h.lib.join("美杜莎/美杜莎_001.jpg"), 32, 32, [10, 20, 30]);
    h.scan();
    let cid = h
        .ok(
            "collections_create",
            json!({ "name": "收藏集", "rulesJson": json!({ "folder": "美杜莎", "min_rating": 3 }).to_string() }),
        )
        .as_i64()
        .unwrap();
    let rules_of = |h: &Harness| -> Value {
        let raw: String = h
            .db()
            .query_row(
                "SELECT rules_json FROM collections WHERE id = ?1",
                [cid],
                |r| r.get(0),
            )
            .unwrap();
        serde_json::from_str(&raw).unwrap()
    };
    let op = h
        .ok(
            "characters_rename",
            json!({ "oldName": "美杜莎", "newName": "蛇发女妖" }),
        )
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(rules_of(&h)["folder"], json!("蛇发女妖"));
    assert_eq!(rules_of(&h)["min_rating"], json!(3));

    // User later edits the same collection (adds favorite) while renamed.
    h.ok(
        "collections_create",
        json!({ "name": "收藏集", "rulesJson": json!({ "folder": "蛇发女妖", "min_rating": 1, "favorite": true }).to_string() }),
    );
    // Undo must restore only the folder field and keep the later edits.
    h.ok("ops_undo", json!({ "opId": op }));
    let after_undo = rules_of(&h);
    assert_eq!(after_undo["folder"], json!("美杜莎"), "{after_undo}");
    assert_eq!(
        after_undo["min_rating"],
        json!(1),
        "later min_rating edit preserved"
    );
    assert_eq!(
        after_undo["favorite"],
        json!(true),
        "later favorite edit preserved"
    );

    // Redo rewrites only the folder again.
    h.ok("ops_redo", json!({ "opId": op }));
    let after_redo = rules_of(&h);
    assert_eq!(after_redo["folder"], json!("蛇发女妖"), "{after_redo}");
    assert_eq!(after_redo["min_rating"], json!(1));
    assert_eq!(after_redo["favorite"], json!(true));

    h.cleanup();
}

#[test]
fn trash_is_root_scoped_and_purge_clears_covers() {
    let h = Harness::new("trash-regress");
    let lib_b = h.dir.join("library_b");
    make_image(&h.lib.join("美杜莎/cover.jpg"), 32, 32, [1, 1, 1]);
    make_image(&h.lib.join("美杜莎/other.jpg"), 32, 32, [2, 2, 2]);
    make_image(&h.lib.join("美杜莎/remain.jpg"), 32, 32, [7, 7, 7]);
    make_image(&lib_b.join("云韵/b.jpg"), 32, 32, [3, 3, 3]);
    h.scan();
    let cover_id = h.asset_id("美杜莎", "cover.jpg");
    h.ok(
        "characters_set_cover",
        json!({ "name": "美杜莎", "assetId": cover_id }),
    );

    // Trash cover.jpg and immediately purge it: cover_asset_id is cleared and
    // the detail falls back to the other remaining asset in the same folder.
    let op_purge = h
        .ok("trash_assets", json!({ "assetIds": [cover_id] }))
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(h.ok("trash_purge", json!({ "opId": op_purge })), json!(1));
    let cover_col: Option<i64> = h
        .db()
        .query_row(
            "SELECT cover_asset_id FROM characters WHERE name = '美杜莎'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        cover_col.is_none(),
        "purge clears characters.cover_asset_id"
    );
    let detail = h.ok("characters_detail", json!({ "name": "美杜莎" }));
    assert_eq!(
        detail["cover_hash"],
        h.asset("美杜莎", "other.jpg")["content_hash"]
    );

    // Cover ownership: moving the cover asset to another character must not
    // keep showing it as the original character's cover.
    let other_id = h.asset_id("美杜莎", "other.jpg");
    h.ok(
        "characters_set_cover",
        json!({ "name": "美杜莎", "assetId": other_id }),
    );
    h.ok(
        "ops_assign",
        json!({ "assetIds": [other_id], "targetChar": "云韵" }),
    );
    let detail = h.ok("characters_detail", json!({ "name": "美杜莎" }));
    // The moved asset (now in 云韵) must not be used as 美杜莎's cover; the
    // folder falls back to its remaining active image.
    assert_eq!(detail["count"], json!(1));
    assert_eq!(
        detail["cover_hash"],
        h.asset("美杜莎", "remain.jpg")["content_hash"],
        "moved cover asset is not shown for the old character"
    );
    assert_ne!(
        detail["cover_hash"],
        h.asset("云韵", "云韵_001.jpg")["content_hash"]
    );

    // Put the asset back so subsequent trash tests have content.
    let op_back = h.ok("ops_list", json!({ "limit": 1 }))[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    h.ok("ops_undo", json!({ "opId": op_back }));

    // Create a trash batch under root A, then switch to root B.
    let medusa2 = h.asset_id("美杜莎", "other.jpg");
    let op_a = h
        .ok("trash_assets", json!({ "assetIds": [medusa2] }))
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(h.ok("trash_list", json!({})).as_array().unwrap().len(), 1);
    let b_root = lib_b.to_string_lossy().to_string();
    h.ok("scan_library", json!({ "root": b_root }));
    assert_eq!(
        h.ok("trash_list", json!({})).as_array().unwrap().len(),
        0,
        "root A batches hidden under root B"
    );
    let err = h.err("trash_restore", json!({ "opId": op_a }));
    assert!(err.contains("其他图库"), "{err}");
    // Cross-library purge/empty on an old-root batch is refused too (A03).
    let err = h.err("trash_purge", json!({ "opId": op_a }));
    assert!(err.contains("其他图库"), "{err}");
    assert!(h.lib.join("_aim_public_trash").join(&op_a).exists());
    // Switching back to root A makes the batch (and purge) available again.
    h.scan();
    assert_eq!(h.ok("trash_list", json!({})).as_array().unwrap().len(), 1);
    assert_eq!(h.ok("trash_purge", json!({ "opId": op_a })), json!(1));

    h.cleanup();
}

#[test]
fn ai_latest_runs_reconciles_and_feedback_validates() {
    let h = Harness::new("ai-regress");
    make_image(&h.lib.join("美杜莎/a.jpg"), 32, 32, [10, 10, 10]);
    make_image(&h.lib.join("美杜莎/b.jpg"), 32, 32, [20, 20, 20]);
    make_image(&h.lib.join("未命名/u1.jpg"), 32, 32, [30, 30, 30]);
    make_image(&h.lib.join("未命名/u2.jpg"), 32, 32, [40, 40, 40]);
    h.scan();
    let a = h.asset_id("美杜莎", "a.jpg");
    let b = h.asset_id("美杜莎", "b.jpg");
    let u1 = h.asset_id("未命名", "u1.jpg");
    let u2 = h.asset_id("未命名", "u2.jpg");
    let a_hash = h.asset("美杜莎", "a.jpg")["content_hash"].clone();
    let b_hash = h.asset("美杜莎", "b.jpg")["content_hash"].clone();
    let u1_hash = h.asset("未命名", "u1.jpg")["content_hash"].clone();
    let u2_hash = h.asset("未命名", "u2.jpg")["content_hash"].clone();
    h.ok("characters_create", json!({ "name": "新人物" }));

    // Seed persisted runs: identify can run on any folder; cluster only restores
    // unnamed (`未命名`) photos and strips assigned-character photos.
    let result = json!({
        "results": [
            { "id": a, "face": true, "candidates": [{ "char": "美杜莎", "score": 0.9 }, { "char": "已删除人物", "score": 0.4 }] },
            { "id": b, "face": true, "candidates": [{ "char": "美杜莎", "score": 0.8 }] },
        ],
        "assets": {
            a.to_string(): { "filename": "a.jpg", "folder": "美杜莎", "content_hash": a_hash },
            b.to_string(): { "filename": "b.jpg", "folder": "美杜莎", "content_hash": b_hash },
        }
    });
    h.db()
        .execute(
            "INSERT INTO ai_runs (kind, params_json, result_json, created_at) VALUES ('identify', ?1, ?2, 0)",
            rusqlite::params![json!({ "top_k": 5, "fb_max": 0 }).to_string(), result.to_string()],
        )
        .unwrap();
    let cluster = json!({
        "groups": [
            { "items": [a, b], "size": 2 },
            { "items": [u1, u2], "size": 2 }
        ],
        "assets": {
            a.to_string(): { "filename": "a.jpg", "folder": "美杜莎", "content_hash": a_hash },
            b.to_string(): { "filename": "b.jpg", "folder": "美杜莎", "content_hash": b_hash },
            u1.to_string(): { "filename": "u1.jpg", "folder": "未命名", "content_hash": u1_hash },
            u2.to_string(): { "filename": "u2.jpg", "folder": "未命名", "content_hash": u2_hash },
        }
    });
    h.db()
        .execute(
            "INSERT INTO ai_runs (kind, params_json, result_json, created_at) VALUES ('cluster', ?1, ?2, 0)",
            rusqlite::params![json!({ "min_cluster_size": 2, "fb_max": 0 }).to_string(), cluster.to_string()],
        )
        .unwrap();

    // Before any change: identify survives, unknown candidate filtered out;
    // cluster keeps only the unnamed group (assigned-character group stripped).
    let latest = h.ok("ai_latest_runs", json!({}));
    let id_res = &latest["identify"]["results"];
    assert_eq!(id_res.as_array().unwrap().len(), 2);
    let cands_a = id_res[0]["candidates"].as_array().unwrap();
    assert_eq!(
        cands_a.len(),
        1,
        "stale character candidate filtered: {cands_a:?}"
    );
    assert_eq!(cands_a[0]["char"], json!("美杜莎"));
    let cluster_groups = latest["cluster"]["groups"].as_array().unwrap();
    assert_eq!(cluster_groups.len(), 1);
    assert_eq!(cluster_groups[0]["items"], json!([u1, u2]));

    // Record a rejection for asset b after the run (fb_max = 0).
    h.ok(
        "ai_feedback_add",
        json!({ "assetId": b, "suggested": "美杜莎", "accepted": null, "action": "rejected", "score": 0.8 }),
    );
    // Move asset a and u1 to another folder (assign changes folder since the run).
    h.ok(
        "ops_assign",
        json!({ "assetIds": [a, u1], "targetChar": "新人物" }),
    );
    let latest = h.ok("ai_latest_runs", json!({}));
    assert_eq!(
        latest["identify"]["results"].as_array().unwrap().len(),
        0,
        "moved + rejected results dropped: {}",
        latest["identify"]
    );
    assert_eq!(
        latest["cluster"]["groups"].as_array().unwrap().len(),
        0,
        "cluster groups reconciled against moved/processed items"
    );

    // Feedback validation.
    assert!(!h
        .err("ai_feedback_add", json!({ "assetId": b, "suggested": null, "accepted": null, "action": "accepted", "score": null }))
        .is_empty());
    assert!(!h
        .err("ai_feedback_add", json!({ "assetId": b, "suggested": null, "accepted": "../evil", "action": "corrected", "score": null }))
        .is_empty());
    assert!(h.err("ai_feedback_add", json!({ "assetId": 999999, "suggested": null, "accepted": "美杜莎", "action": "accepted", "score": null })).contains("不在库中"));
    assert!(h.err("ai_feedback_add", json!({ "assetId": b, "suggested": null, "accepted": "美杜莎", "action": "bogus", "score": null })).contains("未知"));
    h.ok("ai_feedback_add", json!({ "assetId": b, "suggested": null, "accepted": "美杜莎", "action": "accepted", "score": 0.9 }));

    h.cleanup();
}

#[test]
fn thumbnails_composite_alpha_and_resolve_trashed_or_stale_paths() {
    // RGBA PNG with fully transparent left half (hidden RGB is red!) and
    // opaque blue right half: transparent area must composite to near-white.
    let dir = std::env::temp_dir().join(format!("aiimage-thumb-regress-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    let src = dir.join("alpha.png");
    let img = image::RgbaImage::from_fn(640, 320, |x, _| {
        if x < 320 {
            image::Rgba([220, 10, 10, 0]) // hidden red under alpha=0
        } else {
            image::Rgba([10, 10, 220, 255])
        }
    });
    img.save(&src).unwrap();
    for size in [320u32, 1280] {
        let bytes = aiimage_lib::core::thumb::make_thumb(src.to_str().unwrap(), size).unwrap();
        let out = image::load_from_memory(&bytes).unwrap().to_rgb8();
        let (w, h) = out.dimensions();
        let left = out.get_pixel(w / 4, h / 2).0;
        let right = out.get_pixel(w * 3 / 4, h / 2).0;
        assert!(
            left[0] > 235 && left[1] > 235 && left[2] > 235,
            "transparent -> white at {size}: {left:?}"
        );
        assert!(
            right[2] > 180 && right[0] < 90,
            "opaque blue preserved at {size}: {right:?}"
        );
    }
    let _ = fs::remove_dir_all(&dir);

    // Trash lookup: a recycled asset with no cached thumbnail resolves from
    // its `_aim_public_trash` path; a stale lower-id active duplicate row pointing at a
    // missing path must be skipped.
    let h = Harness::new("thumb-trash");
    h.scan(); // creates the root row
    let root_id: i64 = h
        .db()
        .query_row("SELECT id FROM roots WHERE enabled = 1", [], |r| r.get(0))
        .unwrap();
    let canon = h.lib.canonicalize().unwrap();
    for n in 1..=5 {
        h.db()
            .execute(
                "INSERT INTO assets (root_id, rel_path, path, folder, filename, ext, size, mtime,
                                     width, height, content_hash, status, added_at)
                 VALUES (?1, ?2, ?3, 'x', ?4, 'jpg', 1, 0, 1, 1, ?5, 'active', 0)",
                rusqlite::params![
                    root_id,
                    format!("dummy/d{n}.jpg"),
                    canon
                        .join("dummy")
                        .join(format!("d{n}.jpg"))
                        .to_string_lossy(),
                    format!("d{n}.jpg"),
                    format!("dummyhash{n}")
                ],
            )
            .unwrap();
    }
    make_pattern(&h.lib.join("美杜莎/a.jpg"), 64, 48, 3);
    h.scan();
    let id = h.asset_id("美杜莎", "a.jpg");
    assert!(id > 1, "real asset id {id}");
    let hash = h.asset("美杜莎", "a.jpg")["content_hash"]
        .as_str()
        .unwrap()
        .to_string();
    // Turn the lowest-id dummy into a stale active duplicate with the same hash.
    h.db()
        .execute(
            "UPDATE assets SET content_hash = ?1, path = 'C:\\does\\not\\exist\\stale.jpg' WHERE id = 1",
            [&hash],
        )
        .unwrap();
    // Recycle the real asset so its only row is status='deleted' under _aim_public_trash.
    h.ok("trash_assets", json!({ "assetIds": [id] }));
    let db = h.db();
    let path = aiimage_lib::core::thumb::lookup_active_source(&db, &hash)
        .unwrap()
        .expect("source resolves");
    assert!(
        path.contains("_aim_public_trash") && fs::metadata(&path).is_ok(),
        "resolved to trashed file: {path}"
    );
    let thumb = aiimage_lib::core::thumb::ensure_thumb(&db, &h.thumb_dir, &hash, 320).unwrap();
    assert!(thumb.exists(), "thumbnail generated for a trashed asset");

    h.cleanup();
}
