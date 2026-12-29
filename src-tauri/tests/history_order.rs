//! P0.1 acceptance: strict per-library latest-step undo/redo ordering,
//! same-second operations, >500 history, redo invalidation by a new write,
//! import not redoable (top of stack not skipped), restart and library switch.

mod common;

use common::{make_image, Harness};
use serde_json::json;

fn assign(h: &Harness, id: i64, target: &str) -> String {
    h.ok(
        "ops_assign",
        json!({ "assetIds": [id], "targetChar": target }),
    )["op_id"]
        .as_str()
        .unwrap()
        .to_string()
}

#[test]
fn strict_order_same_second_redo_invalidation_and_import_top() {
    let h = Harness::new("history-order");
    for i in 1..=5 {
        make_image(
            &h.lib.join(format!("未命名/未命名_{i:03}.png")),
            24,
            24,
            [i as u8 * 10, 40, 60],
        );
    }
    h.scan();
    let ids: Vec<i64> = (1..=5)
        .map(|i| h.asset_id("未命名", &format!("未命名_{i:03}.png")))
        .collect();

    // Three operations created within the same second.
    let op1 = assign(&h, ids[0], "Alice");
    let op2 = assign(&h, ids[1], "Bob");
    let op3 = assign(&h, ids[2], "Alice");
    let list = h.ok("ops_list", json!({ "limit": 10 }));
    let order: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        order,
        vec![op3.as_str(), op2.as_str(), op1.as_str()],
        "same-second order is deterministic"
    );

    // A01: jumping to an older step is refused by the backend.
    let err = h.err("ops_undo", json!({ "opId": op1 }));
    assert!(err.contains("只能按顺序撤销最近一步"), "{err}");
    assert!(err.contains("最近一步"), "{err}");
    assert!(
        h.lib.join("Alice/Alice_001.png").is_file(),
        "no file touched"
    );
    assert!(h.lib.join("Bob/Bob_001.png").is_file(), "no file touched");

    // Latest-first sequential undo works and reports the right summary.
    let u = h.ok("ops_undo_latest", json!({}));
    assert_eq!(u["op_id"], json!(op3), "{u}");
    assert!(h.lib.join("未命名/未命名_003.png").is_file());
    // Duplicate submit of the same (now undone) op is refused.
    let dup = h.err("ops_undo", json!({ "opId": op3 }));
    assert!(
        dup.contains("已经撤销") || dup.contains("只能按顺序"),
        "{dup}"
    );
    assert_eq!(h.ok("ops_undo_latest", json!({}))["op_id"], json!(op2));
    assert_eq!(h.ok("ops_undo_latest", json!({}))["op_id"], json!(op1));
    assert!(h.err("ops_undo_latest", json!({})).contains("没有可撤销"));

    // Redo follows reverse undo order (op1, then op2, then op3).
    assert_eq!(h.ok("ops_redo_latest", json!({}))["op_id"], json!(op1));
    assert_eq!(h.ok("ops_redo_latest", json!({}))["op_id"], json!(op2));
    // Skipping the redo order to an older undone step is refused.
    let redo_skip = h.err("ops_redo", json!({ "opId": op1 }));
    assert!(
        redo_skip.contains("只有已撤销") || redo_skip.contains("逆序"),
        "{redo_skip}"
    );
    assert_eq!(h.ok("ops_redo_latest", json!({}))["op_id"], json!(op3));

    // New successful write invalidates the old redo branch of this library.
    h.ok("ops_undo", json!({ "opId": op3 }));
    let op4 = assign(&h, ids[3], "Alice");
    let list = h.ok("ops_list", json!({ "limit": 10 }));
    let op3_row = list
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == json!(op3))
        .unwrap();
    assert_eq!(op3_row["redo_invalidated"], json!(true), "{op3_row}");
    let err = h.err("ops_redo", json!({ "opId": op3 }));
    assert!(err.contains("取代") || err.contains("无法重做"), "{err}");
    let err = h.err("ops_redo_latest", json!({}));
    assert!(err.contains("没有可重做") || err.contains("取代"), "{err}");

    // Import is not redoable; an import at the top of the redo stack is
    // reported explicitly and never skipped to an older undone step.
    let src = h.dir.join("import_src");
    make_image(&src.join("new.png"), 20, 20, [7, 8, 9]);
    let imp = h.ok(
        "import_run",
        json!({ "source": src.to_string_lossy(), "targetChar": null, "copy": true }),
    );
    let op_imp = imp["op_id"].as_str().unwrap().to_string();
    assert_eq!(h.ok("ops_undo", json!({ "opId": op_imp })), json!(1));
    let err = h.err("ops_redo_latest", json!({}));
    assert!(err.contains("导入操作暂不支持重做"), "{err}");
    // Undo still works on the previous active step; then redo restores that
    // step first and the import stays at the top of the redo stack.
    let u4 = h.ok("ops_undo_latest", json!({}));
    assert_eq!(u4["op_id"], json!(op4));
    assert_eq!(h.ok("ops_redo_latest", json!({}))["op_id"], json!(op4));
    let err = h.err("ops_redo_latest", json!({}));
    assert!(err.contains("导入操作暂不支持重做"), "{err}");

    // Restart: order, statuses and memberships survive a fresh connection.
    let dir = h.dir.clone();
    let lib = h.lib.clone();
    drop(h);
    let h = Harness::open(&dir, &lib);
    let list = h.ok("ops_list", json!({ "limit": 20 }));
    let ids_listed: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["id"].as_str().unwrap())
        .collect();
    assert!(ids_listed.contains(&op_imp.as_str()));
    assert!(ids_listed.contains(&op4.as_str()));
    assert!(ids_listed.contains(&op1.as_str()));
    // Undo the newest active step after restart.
    let undo_after = h.ok("ops_undo_latest", json!({}));
    assert_eq!(undo_after["op_id"], json!(op4));
    assert!(h.lib.join("未命名/未命名_004.png").is_file());
    h.cleanup();
}

#[test]
fn history_beyond_500_cross_library_and_legacy_unconfirmed() {
    let h = Harness::new("history-500");
    make_image(&h.lib.join("Alice/a.png"), 24, 24, [10, 20, 30]);
    make_image(&h.lib.join("Alice/b.png"), 24, 24, [11, 20, 30]);
    h.scan();
    let root_a: i64 = h
        .db()
        .query_row("SELECT id FROM roots WHERE enabled = 1", [], |r| r.get(0))
        .unwrap();
    // Seed 520 synthetic completed steps (same second) for library A.
    {
        let db = h.db();
        let tx = db.unchecked_transaction().unwrap();
        for i in 0..520 {
            tx.execute(
                "INSERT INTO ops (id, kind, summary, status, params_json, created_at, finished_at, root_id)
                 VALUES (?1, 'assign', ?2, 'done', '{}', 1000, 1000, ?3)",
                rusqlite::params![format!("fake-{i:04}"), format!("历史步骤 {i}"), root_a],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }
    // A real operation after the seeded history.
    let id_a = h.asset_id("Alice", "a.png");
    let real_op = assign(&h, id_a, "Bob");
    assert!(h.lib.join("Bob/Bob_001.png").is_file());

    // History list returns at most `limit`; the newest 500 hide nothing about
    // the latest actual step (backend does not rely on this list).
    let listed = h.ok("ops_list", json!({ "limit": 500 }));
    assert_eq!(listed.as_array().unwrap().len(), 500);
    assert_eq!(listed[0]["id"], json!(real_op));

    // Latest undo finds the real op even with >500 rows; skipping to a fake
    // older op is refused.
    let err = h.err("ops_undo", json!({ "opId": "fake-0000" }));
    assert!(err.contains("只能按顺序撤销最近一步"), "{err}");
    let u = h.ok("ops_undo_latest", json!({}));
    assert_eq!(u["op_id"], json!(real_op));
    assert!(h.lib.join("Alice/a.png").is_file());
    // The next latest step is the highest-rowid seeded step (fake-0519).
    let u2 = h.ok("ops_undo_latest", json!({}));
    assert_eq!(u2["op_id"], json!("fake-0519"), "{u2}");

    // Cross-library isolation: switch to library B.
    let lib_b = h.dir.join("library_b");
    make_image(&lib_b.join("云韵/c.png"), 24, 24, [50, 60, 70]);
    h.ok("scan_library", json!({ "root": lib_b.to_string_lossy() }));
    let id_b = h.asset_id("云韵", "c.png");
    let op_b = assign(&h, id_b, "Carol");
    assert!(lib_b.join("Carol/Carol_001.png").is_file());
    let hist_b = h.ok("ops_list", json!({ "limit": 500 }));
    let ids_b: Vec<&str> = hist_b
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids_b, vec![op_b.as_str()], "library A history hidden in B");
    // Direct old-ID calls from library A are refused in B.
    assert!(h
        .err("ops_undo", json!({ "opId": real_op }))
        .contains("其他图库"));
    assert!(h
        .err("ops_redo", json!({ "opId": real_op }))
        .contains("其他图库"));
    assert!(h
        .err("ops_undo", json!({ "opId": "fake-0518" }))
        .contains("其他图库"));
    // B's own operation undoes normally.
    assert_eq!(h.ok("ops_undo", json!({ "opId": op_b })), json!(1));
    assert!(lib_b.join("云韵/c.png").is_file());

    // Switch back to A: history and undo continue where they left off.
    h.scan();
    let hist_a = h.ok("ops_list", json!({ "limit": 500 }));
    assert_eq!(hist_a[0]["id"], json!(real_op));
    assert!(hist_a
        .as_array()
        .unwrap()
        .iter()
        .all(|o| o["id"] != json!(op_b)));
    assert!(h
        .err("ops_undo", json!({ "opId": op_b }))
        .contains("其他图库"));
    let ua = h.ok("ops_undo_latest", json!({}));
    assert_eq!(ua["op_id"], json!("fake-0518"));

    // Legacy row whose library ownership cannot be proven: visible read-only.
    h.db()
        .execute(
            "INSERT INTO ops (id, kind, summary, status, params_json, created_at, root_id)
             VALUES ('legacy-unknown', 'assign', '无法确认归属的旧记录', 'done', '{}', 500, NULL)",
            [],
        )
        .unwrap();
    let list = h.ok("ops_list", json!({ "limit": 500 }));
    let legacy = list
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == json!("legacy-unknown"))
        .expect("unconfirmed legacy row shown read-only");
    assert_eq!(legacy["root_unconfirmed"], json!(true));
    assert!(h
        .err("ops_undo", json!({ "opId": "legacy-unknown" }))
        .contains("无法确认"));
    h.cleanup();
}
