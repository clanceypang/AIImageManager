//! IPC-level tests for assign / undo / redo / history, recycle bin lifecycle
//! (batches, conflicts, partial batches), and character CRUD + rename/merge
//! with full undo/redo.

mod common;

use std::fs;

use common::{make_image, Harness};
use serde_json::{json, Value};

fn op_by_id<'a>(ops: &'a Value, id: &str) -> &'a Value {
    ops.as_array()
        .expect("ops array")
        .iter()
        .find(|o| o["id"] == json!(id))
        .unwrap_or_else(|| panic!("op {id} missing from {ops}"))
}

fn file_bytes(path: &std::path::Path) -> Vec<u8> {
    fs::read(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

#[test]
fn assign_undo_redo_and_validation() {
    let h = Harness::new("assign");
    make_image(&h.lib.join("美杜莎/a_001.jpg"), 40, 40, [10, 20, 30]);
    make_image(&h.lib.join("美杜莎/a_002.jpg"), 40, 40, [40, 50, 60]);
    make_image(&h.lib.join("云韵/b_001.jpg"), 40, 40, [70, 80, 90]);
    h.scan();

    let a1 = h.asset_id("美杜莎", "a_001.jpg");
    let a2 = h.asset_id("美杜莎", "a_002.jpg");
    let b1 = h.asset_id("云韵", "b_001.jpg");

    // --- assign one asset, allocator picks the next free sequence ---
    let res = h.ok(
        "ops_assign",
        json!({ "assetIds": [a1], "targetChar": "云韵" }),
    );
    assert_eq!(res["moved"], json!(1));
    assert_eq!(res["skipped"], json!([]));
    let op1 = res["op_id"].as_str().unwrap().to_string();
    assert!(h.lib.join("云韵/云韵_002.jpg").exists());
    assert!(!h.lib.join("美杜莎/a_001.jpg").exists());
    let moved = h.asset("云韵", "云韵_002.jpg");
    assert_eq!(moved["id"], json!(a1));
    assert_eq!(h.assets(json!({}))["total"], json!(3));
    let ops = h.ok("ops_list", json!({ "limit": 10 }));
    let entry = op_by_id(&ops, &op1);
    assert_eq!(entry["kind"], json!("assign"));
    assert_eq!(entry["status"], json!("done"));
    assert_eq!(entry["item_count"], json!(1));
    assert_eq!(entry["done_count"], json!(1));

    // --- assign to a brand-new character folder ---
    let res = h.ok(
        "ops_assign",
        json!({ "assetIds": [a2], "targetChar": " 新角色 " }),
    );
    assert_eq!(res["moved"], json!(1));
    let op_new = res["op_id"].as_str().unwrap().to_string();
    assert!(h.lib.join("新角色/新角色_001.jpg").exists());
    assert_eq!(h.asset("新角色", "新角色_001.jpg")["id"], json!(a2));
    let chars = h.ok("characters_list", json!({}));
    let names: Vec<&str> = chars["characters"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"新角色"));
    assert_eq!(h.asset("云韵", "b_001.jpg")["id"], json!(b1));

    // --- batch assign with collision-free sequence allocation ---
    let res = h.ok(
        "ops_assign",
        json!({ "assetIds": [a1, a2], "targetChar": "美杜莎" }),
    );
    assert_eq!(res["moved"], json!(2));
    let op_batch = res["op_id"].as_str().unwrap().to_string();
    assert!(
        h.lib.join("美杜莎/美杜莎_003.jpg").exists(),
        "next_seq from scan"
    );
    assert!(h.lib.join("美杜莎/美杜莎_004.jpg").exists());
    assert_eq!(h.asset("美杜莎", "美杜莎_003.jpg")["id"], json!(a1));
    assert_eq!(h.asset("美杜莎", "美杜莎_004.jpg")["id"], json!(a2));

    // --- undo batch -> both files return to their previous names ---
    assert_eq!(h.ok("ops_undo", json!({ "opId": op_batch })), json!(2));
    assert!(h.lib.join("云韵/云韵_002.jpg").exists());
    assert!(h.lib.join("新角色/新角色_001.jpg").exists());
    assert_eq!(h.asset("云韵", "云韵_002.jpg")["id"], json!(a1));
    assert_eq!(h.asset("新角色", "新角色_001.jpg")["id"], json!(a2));
    assert_eq!(
        op_by_id(&h.ok("ops_list", json!({})), &op_batch)["status"],
        json!("undone")
    );
    // Undo again is refused.
    assert!(h
        .err("ops_undo", json!({ "opId": op_batch }))
        .contains("已经撤销"));

    // --- redo batch ---
    assert_eq!(h.ok("ops_redo", json!({ "opId": op_batch })), json!(2));
    assert!(h.lib.join("美杜莎/美杜莎_003.jpg").exists());
    assert!(h.lib.join("美杜莎/美杜莎_004.jpg").exists());
    assert_eq!(
        op_by_id(&h.ok("ops_list", json!({})), &op_batch)["status"],
        json!("done")
    );
    // Redo only applies to undone ops.
    assert!(h
        .err("ops_redo", json!({ "opId": op_batch }))
        .contains("只有已撤销"));
    // Undo the earlier single assigns in reverse order still works.
    assert_eq!(h.ok("ops_undo", json!({ "opId": op_batch })), json!(2));
    assert_eq!(h.ok("ops_undo", json!({ "opId": op_new })), json!(1));
    assert_eq!(h.ok("ops_undo", json!({ "opId": op1 })), json!(1));
    assert!(h.lib.join("美杜莎/a_001.jpg").exists());
    assert!(h.lib.join("美杜莎/a_002.jpg").exists());

    // --- validation: bad targets / empty / unknown ids change nothing ---
    let before_files: Vec<_> = {
        let mut v: Vec<String> = walk_files(&h.lib);
        v.sort();
        v
    };
    for bad in [
        "",
        "  ",
        "../evil",
        "a/b",
        "a\\b",
        "_隐藏",
        "未命名",
        "CON",
        "bad:name",
        "trail.",
    ] {
        let e = h.err("ops_assign", json!({ "assetIds": [a1], "targetChar": bad }));
        assert!(!e.is_empty(), "bad target {bad:?} should fail");
    }
    assert!(h
        .err(
            "ops_assign",
            json!({ "assetIds": [], "targetChar": "云韵" })
        )
        .contains("没有可指派"));
    assert!(!h
        .err(
            "ops_assign",
            json!({ "assetIds": [987654], "targetChar": "云韵" })
        )
        .is_empty());
    let after_files: Vec<String> = {
        let mut v: Vec<String> = walk_files(&h.lib);
        v.sort();
        v
    };
    assert_eq!(
        before_files, after_files,
        "failed assigns must not touch files"
    );
    assert_eq!(h.assets(json!({}))["total"], json!(3));
    assert!(!h.lib.join("云韵/evil").exists());

    // --- trashed (deleted) assets are not assignable ---
    let op_trash = h
        .ok("trash_assets", json!({ "assetIds": [b1] }))
        .as_str()
        .unwrap()
        .to_string();
    let trash_files_before = walk_files(&h.lib.join("_aim_public_trash"));
    let e = h.err(
        "ops_assign",
        json!({ "assetIds": [b1], "targetChar": "云韵" }),
    );
    assert!(
        e.contains("不在库中") || e.contains("不存在"),
        "assigning a trashed asset must be rejected, got: {e}"
    );
    let mut trash_files_after = walk_files(&h.lib.join("_aim_public_trash"));
    trash_files_after.sort();
    let mut before_trash = trash_files_before;
    before_trash.sort();
    assert_eq!(
        before_trash, trash_files_after,
        "trash contents untouched by rejected assign"
    );
    // Cleaning up the trash batch.
    h.ok("trash_restore", json!({ "opId": op_trash }));
    assert!(h.lib.join("云韵/b_001.jpg").exists());

    h.cleanup();
}

fn walk_files(root: &std::path::Path) -> Vec<String> {
    let mut out = Vec::new();
    if !root.exists() {
        return out;
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if let Ok(rd) = fs::read_dir(&dir) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else {
                    out.push(p.to_string_lossy().to_string());
                }
            }
        }
    }
    out
}

#[test]
fn trash_batches_restore_conflicts_purge_and_partial() {
    let h = Harness::new("trash");
    for i in 1..=4 {
        make_image(
            &h.lib.join(format!("美杜莎/m_{i:03}.jpg")),
            40,
            40,
            [i as u8, 10, 20],
        );
    }
    make_image(&h.lib.join("云韵/y_001.jpg"), 40, 40, [9, 9, 9]);
    make_image(&h.lib.join("云韵/y_002.jpg"), 40, 40, [8, 8, 8]);
    h.scan();
    let ids: Vec<i64> = ["m_001.jpg", "m_002.jpg", "m_003.jpg", "m_004.jpg"]
        .iter()
        .map(|f| h.asset_id("美杜莎", f))
        .collect();
    let y1 = h.asset_id("云韵", "y_001.jpg");
    let y2 = h.asset_id("云韵", "y_002.jpg");

    // --- two back-to-back trash batches in the same second must stay separate ---
    let op1 = h
        .ok("trash_assets", json!({ "assetIds": [ids[0], ids[1]] }))
        .as_str()
        .unwrap()
        .to_string();
    let op2 = h
        .ok("trash_assets", json!({ "assetIds": [ids[2]] }))
        .as_str()
        .unwrap()
        .to_string();
    assert!(h
        .lib
        .join("_aim_public_trash")
        .join(&op1)
        .join(format!("{}_{}", ids[0], "m_001.jpg"))
        .exists());
    assert!(!h.lib.join("美杜莎/m_001.jpg").exists());
    assert_eq!(h.assets(json!({}))["total"], json!(3));
    // Force identical created_at (same-second writes) to expose ordering bugs.
    h.db()
        .execute(
            "UPDATE ops SET created_at = 1000 WHERE id IN (?1, ?2)",
            rusqlite::params![op1, op2],
        )
        .unwrap();
    let batches = h.ok("trash_list", json!({}));
    let arr = batches.as_array().unwrap();
    assert_eq!(arr.len(), 2, "two batches, got: {batches}");
    let b1 = arr
        .iter()
        .find(|b| b["op_id"] == json!(op1))
        .expect("batch 1 present");
    let b2 = arr
        .iter()
        .find(|b| b["op_id"] == json!(op2))
        .expect("batch 2 present");
    assert_eq!(b1["count"], json!(2));
    assert_eq!(b2["count"], json!(1));
    assert_eq!(b1["items"].as_array().unwrap().len(), 2);
    assert_eq!(b2["items"].as_array().unwrap().len(), 1);
    assert!(b1["total_size"].as_i64().unwrap() > 0);
    let item = &b2["items"][0];
    assert_eq!(item["filename"], json!("m_003.jpg"));
    assert_eq!(item["original_folder"], json!("美杜莎"));
    assert_eq!(item["asset_id"], json!(ids[2]));

    // --- strict order: restoring an older batch while a newer step exists is refused ---
    let skip_err = h.err("trash_restore", json!({ "opId": op1 }));
    assert!(
        skip_err.contains("只能按顺序撤销最近一步操作"),
        "skip-step restore must be refused: {skip_err}"
    );
    assert!(
        h.lib.join("_aim_public_trash").join(&op1).exists()
            && h.lib.join("_aim_public_trash").join(&op2).exists(),
        "refused restore must not touch any file"
    );

    // --- restore strictly newest-first: op2, then op1 (metadata preserved) ---
    assert_eq!(h.ok("trash_restore", json!({ "opId": op2 })), json!(1));
    assert!(h.lib.join("美杜莎/m_003.jpg").exists());
    h.ok(
        "assets_set_rating",
        json!({ "assetId": ids[0], "rating": 4 }),
    );
    assert_eq!(h.ok("trash_restore", json!({ "opId": op1 })), json!(2));
    assert!(h.lib.join("美杜莎/m_001.jpg").exists());
    assert!(h.lib.join("美杜莎/m_002.jpg").exists());
    assert_eq!(
        h.asset("美杜莎", "m_001.jpg")["rating"],
        json!(4),
        "rating survives trash round-trip"
    );
    let batches = h.ok("trash_list", json!({}));
    assert_eq!(batches.as_array().unwrap().len(), 0);
    // Re-restoring an already restored batch is refused.
    assert!(h
        .err("trash_restore", json!({ "opId": op1 }))
        .contains("无法恢复"));

    // --- restore into an occupied path uses a `_restored` suffix ---
    let op3 = h
        .ok("trash_assets", json!({ "assetIds": [y1] }))
        .as_str()
        .unwrap()
        .to_string();
    make_image(&h.lib.join("云韵/y_001.jpg"), 40, 40, [250, 0, 0]);
    let incumbent = file_bytes(&h.lib.join("云韵/y_001.jpg"));
    assert_eq!(h.ok("trash_restore", json!({ "opId": op3 })), json!(1));
    assert!(
        h.lib.join("云韵/y_001_restored.jpg").exists(),
        "conflict gets _restored suffix"
    );
    assert_eq!(
        file_bytes(&h.lib.join("云韵/y_001.jpg")),
        incumbent,
        "occupied file never overwritten"
    );
    let restored = h.assets(json!({ "folder": "云韵" }));
    let restored_asset = restored["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == json!(y1))
        .expect("restored asset row");
    assert_eq!(restored_asset["filename"], json!("y_001_restored.jpg"));
    assert_eq!(restored_asset["folder"], json!("云韵"));

    // Redo after a suffix-restored restore must move the *restored* file back
    // to trash and never touch the new incumbent file.
    let redo_res = h.call("ops_redo", json!({ "opId": op3 }));
    assert!(redo_res.is_ok(), "redo of recycle failed: {redo_res:?}");
    assert_eq!(
        file_bytes(&h.lib.join("云韵/y_001.jpg")),
        incumbent,
        "incumbent must stay intact"
    );
    assert!(
        !h.lib.join("云韵/y_001_restored.jpg").exists(),
        "restored file moved back to trash"
    );
    let trash_path = h
        .db()
        .query_row("SELECT path FROM assets WHERE id = ?1", [y1], |r| {
            r.get::<_, String>(0)
        })
        .unwrap();
    assert!(
        trash_path.contains("_aim_public_trash") && std::path::Path::new(&trash_path).exists(),
        "{trash_path}"
    );
    // Undo again goes back to the restored suffix name, incumbent still intact.
    assert_eq!(h.ok("ops_undo", json!({ "opId": op3 })), json!(1));
    assert!(h.lib.join("云韵/y_001_restored.jpg").exists());
    assert_eq!(file_bytes(&h.lib.join("云韵/y_001.jpg")), incumbent);
    // Active asset rows in 云韵: the restored y1 + y2 (the incumbent file was
    // created outside the scanner and has no asset row).
    assert_eq!(
        h.assets(json!({ "folder": "云韵" }))["total"],
        json!(2),
        "y2 + restored y1"
    );

    // --- partial recycle batch (one source file vanished) stays visible ---
    fs::remove_file(h.lib.join("美杜莎/m_004.jpg")).unwrap();
    let op_partial = h
        .call("trash_assets", json!({ "assetIds": [ids[3], y2] }))
        .expect("partial trash returns op id")
        .as_str()
        .unwrap()
        .to_string();
    let batches = h.ok("trash_list", json!({}));
    let partial = batches
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["op_id"] == json!(op_partial))
        .unwrap_or_else(|| panic!("partial batch hidden from trash_list: {batches}"));
    assert_eq!(partial["count"], json!(1), "only the moved item is listed");
    assert_eq!(partial["items"][0]["filename"], json!("y_002.jpg"));
    // Restoring the partial batch restores its done item.
    assert_eq!(
        h.ok("trash_restore", json!({ "opId": op_partial })),
        json!(1)
    );
    assert!(h.lib.join("云韵/y_002.jpg").exists());

    // --- purge: deletes files + rows + journal ---
    let op_purge = h
        .ok("trash_assets", json!({ "assetIds": [ids[2]] }))
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(h.ok("trash_purge", json!({ "opId": op_purge })), json!(1));
    assert!(!h.lib.join("美杜莎/m_003.jpg").exists());
    let row: i64 = h
        .db()
        .query_row("SELECT COUNT(*) FROM assets WHERE id = ?1", [ids[2]], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(row, 0, "purged asset row deleted");
    assert!(h
        .err("trash_purge", json!({ "opId": "nope" }))
        .contains("不存在"));
    assert!(h
        .err("trash_restore", json!({ "opId": op_purge }))
        .contains("不存在"));

    // --- empty: purges every remaining batch ---
    let op5 = h
        .ok("trash_assets", json!({ "assetIds": [ids[0]] }))
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(h.ok("trash_list", json!({}))[0]["op_id"], json!(op5));
    let n = h.ok("trash_empty", json!({})).as_i64().unwrap();
    assert_eq!(n, 1, "empties the remaining batch");
    assert_eq!(h.ok("trash_list", json!({})).as_array().unwrap().len(), 0);
    assert!(!h.lib.join("美杜莎/m_001.jpg").exists());
    // Active rows left: m_002, m_003? no (purged), m_004 (missing file, still
    // active until rescan), restored y1, y2.
    let active = h.assets(json!({}))["total"].as_i64().unwrap();
    assert_eq!(active, 4, "m_002 + m_004 + y1(restored) + y2 remain active");
    let row: i64 = h
        .db()
        .query_row("SELECT COUNT(*) FROM assets WHERE id = ?1", [ids[0]], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(row, 0, "emptied asset row deleted");

    h.cleanup();
}

#[test]
fn characters_crud_rename_merge_covering_undo_redo() {
    let h = Harness::new("characters");
    make_image(&h.lib.join("美杜莎/美杜莎_001.jpg"), 48, 48, [10, 10, 10]);
    make_image(&h.lib.join("美杜莎/美杜莎_002.jpg"), 48, 48, [20, 20, 20]);
    make_image(&h.lib.join("美杜莎/美杜莎_003.png"), 48, 48, [30, 30, 30]);
    make_image(&h.lib.join("云韵/云韵_001.jpg"), 48, 48, [40, 40, 40]);
    make_image(&h.lib.join("云韵/云韵_002.jpg"), 48, 48, [50, 50, 50]);
    h.scan();

    let m1 = h.asset_id("美杜莎", "美杜莎_001.jpg");
    let m2 = h.asset_id("美杜莎", "美杜莎_002.jpg");

    // --- metadata update + detail ---
    h.ok(
        "characters_update",
        json!({ "name": "美杜莎", "source": "斗破苍穹", "author": "天蚕土豆",
                "rating": 99, "note": "蛇人族女王", "displayName": " 美杜莎女王 " }),
    );
    let detail = h.ok("characters_detail", json!({ "name": "美杜莎" }));
    assert_eq!(detail["display_name"], json!("美杜莎女王"));
    assert_eq!(detail["source"], json!("斗破苍穹"));
    assert_eq!(detail["rating"], json!(5), "rating clamped to 5");
    assert_eq!(detail["note"], json!("蛇人族女王"));
    assert_eq!(detail["count"], json!(3));
    assert!(detail["cover_hash"].is_string());
    // Passing displayName: null keeps the existing display name.
    h.ok(
        "characters_update",
        json!({ "name": "美杜莎", "source": "斗破苍穹", "author": "天蚕土豆",
                "rating": -2, "note": "蛇人族女王", "displayName": null }),
    );
    let detail = h.ok("characters_detail", json!({ "name": "美杜莎" }));
    assert_eq!(detail["rating"], json!(0));
    assert_eq!(detail["display_name"], json!("美杜莎女王"));
    assert!(h
        .err(
            "characters_update",
            json!({ "name": "_bad", "source": "", "author": "", "rating": 1, "note": "" })
        )
        .contains("_"));
    let too_long = "长".repeat(101);
    assert!(h.err("characters_update", json!({ "name": "美杜莎", "source": "", "author": "", "rating": 1, "note": "", "displayName": too_long })).contains("过长"));
    assert!(h
        .ok("characters_detail", json!({ "name": "不存在" }))
        .is_null());

    // --- cover selection + validation ---
    h.ok(
        "characters_set_cover",
        json!({ "name": "美杜莎", "assetId": m2 }),
    );
    let detail = h.ok("characters_detail", json!({ "name": "美杜莎" }));
    assert_eq!(
        detail["cover_hash"],
        h.asset("美杜莎", "美杜莎_002.jpg")["content_hash"]
    );
    let wrong = h.err(
        "characters_set_cover",
        json!({ "name": "美杜莎", "assetId": h.asset_id("云韵", "云韵_001.jpg") }),
    );
    assert!(wrong.contains("不属于"));

    // --- create ---
    assert_eq!(
        h.ok("characters_create", json!({ "name": "新人物" })),
        json!("新人物")
    );
    assert!(h.lib.join("新人物").is_dir());
    assert!(h
        .err("characters_create", json!({ "name": "美杜莎" }))
        .contains("已存在"));
    for bad in ["", "..", "a/b", "_x", "未命名", "NUL", "x."] {
        assert!(!h
            .err("characters_create", json!({ "name": bad }))
            .is_empty());
    }
    // Creating the same empty character twice is idempotent (no active assets).
    assert_eq!(
        h.ok("characters_create", json!({ "name": "空角色" })),
        json!("空角色")
    );
    // Empty characters are visible in lists and can be deleted directly.
    let listed = h.ok("characters_list", json!({}));
    let empty = listed["characters"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == json!("空角色"))
        .unwrap_or_else(|| panic!("empty character missing from list: {listed}"));
    assert_eq!(empty["count"], json!(0));
    assert_eq!(
        h.ok("characters_detail", json!({ "name": "空角色" }))["count"],
        json!(0)
    );
    assert_eq!(
        h.ok("characters_delete", json!({ "name": "空角色" })),
        json!("")
    );
    assert!(!h.lib.join("空角色").exists());
    assert!(h
        .err("characters_delete", json!({ "name": "空角色" }))
        .contains("没有可删除"));
    // Empty characters are selectable as assign targets.
    let chars = h.ok("chars_list", json!({}));
    assert!(chars
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["name"] == json!("新人物") && c["count"] == json!(0)));

    // --- smart collection that follows the folder rename ---
    let cid = h
        .ok(
            "collections_create",
            json!({ "name": "美杜莎合集", "rulesJson": json!({ "folder": "美杜莎" }).to_string() }),
        )
        .as_i64()
        .unwrap();
    assert_eq!(h.ok("collections_list", json!({}))[0]["count"], json!(3));

    // --- rename with metadata + cover + collection rule preservation ---
    let op_rename = h
        .ok(
            "characters_rename",
            json!({ "oldName": "美杜莎", "newName": "蛇发女妖" }),
        )
        .as_str()
        .unwrap()
        .to_string();
    assert!(!h.lib.join("美杜莎").exists(), "old empty folder removed");
    assert!(h.lib.join("蛇发女妖/蛇发女妖_001.jpg").exists());
    assert!(h.lib.join("蛇发女妖/蛇发女妖_002.jpg").exists());
    assert!(h.lib.join("蛇发女妖/蛇发女妖_003.png").exists());
    let detail = h.ok("characters_detail", json!({ "name": "蛇发女妖" }));
    assert_eq!(detail["display_name"], json!("美杜莎女王"));
    assert_eq!(
        detail["cover_hash"],
        h.asset("蛇发女妖", "蛇发女妖_002.jpg")["content_hash"]
    );
    assert!(h
        .ok("characters_detail", json!({ "name": "美杜莎" }))
        .is_null());
    let rules: String = h
        .db()
        .query_row(
            "SELECT rules_json FROM collections WHERE id = ?1",
            [cid],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        rules.contains("蛇发女妖") && !rules.contains("美杜莎"),
        "collection rule: {rules}"
    );
    assert_eq!(h.ok("collections_list", json!({}))[0]["count"], json!(3));

    // rename validation errors leave state untouched
    assert!(h
        .err(
            "characters_rename",
            json!({ "oldName": "蛇发女妖", "newName": "蛇发女妖" })
        )
        .contains("相同"));
    assert!(h
        .err(
            "characters_rename",
            json!({ "oldName": "蛇发女妖", "newName": "云韵" })
        )
        .contains("已存在"));
    assert!(h
        .err(
            "characters_rename",
            json!({ "oldName": "不存在", "newName": "随便" })
        )
        .contains("没有"));
    assert!(h
        .err(
            "characters_rename",
            json!({ "oldName": "蛇发女妖", "newName": "_坏名字" })
        )
        .contains("_"));
    assert!(h.lib.join("蛇发女妖/蛇发女妖_001.jpg").exists());

    // undo rename via ops_undo (dispatch) and via characters_undo (same path)
    assert_eq!(h.ok("ops_undo", json!({ "opId": op_rename })), json!(3));
    assert!(h.lib.join("美杜莎/美杜莎_001.jpg").exists());
    assert!(h.lib.join("美杜莎/美杜莎_003.png").exists());
    assert!(
        !h.lib.join("蛇发女妖").exists(),
        "new empty folder cleaned up"
    );
    let detail = h.ok("characters_detail", json!({ "name": "美杜莎" }));
    assert_eq!(detail["display_name"], json!("美杜莎女王"));
    let rules: String = h
        .db()
        .query_row(
            "SELECT rules_json FROM collections WHERE id = ?1",
            [cid],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        rules.contains("美杜莎") && !rules.contains("蛇发女妖"),
        "collection rule restored: {rules}"
    );

    // redo rename via ops_redo, then undo again
    assert_eq!(h.ok("ops_redo", json!({ "opId": op_rename })), json!(3));
    assert!(h.lib.join("蛇发女妖/蛇发女妖_001.jpg").exists());
    assert_eq!(
        h.ok("characters_detail", json!({ "name": "蛇发女妖" }))["display_name"],
        json!("美杜莎女王")
    );
    assert_eq!(
        h.ok("characters_undo", json!({ "opId": op_rename })),
        json!(3)
    );
    assert!(h.lib.join("美杜莎/美杜莎_001.jpg").exists());

    // --- merge 云韵 into 美杜莎 ---
    h.ok(
        "characters_update",
        json!({ "name": "云韵", "source": "斗破", "author": "土豆", "rating": 3, "note": "云岚宗宗主", "displayName": "云芝" }),
    );
    let op_merge = h
        .ok(
            "characters_merge",
            json!({ "from": "云韵", "to": "美杜莎" }),
        )
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        !h.lib.join("云韵").exists(),
        "source folder removed after merge"
    );
    let merged = h.assets(json!({ "folder": "美杜莎" }));
    assert_eq!(merged["total"], json!(5));
    let names: Vec<&str> = merged["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["filename"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"美杜莎_004.jpg") && names.contains(&"美杜莎_005.jpg"),
        "{names:?}"
    );
    assert!(h
        .ok("characters_detail", json!({ "name": "云韵" }))
        .is_null());
    // Merge validation
    assert!(h
        .err(
            "characters_merge",
            json!({ "from": "美杜莎", "to": "美杜莎" })
        )
        .contains("自身"));
    assert!(h
        .err(
            "characters_merge",
            json!({ "from": "美杜莎", "to": "不存在" })
        )
        .contains("不存在"));
    assert!(h
        .err(
            "characters_merge",
            json!({ "from": "不存在", "to": "美杜莎" })
        )
        .contains("没有"));
    assert!(!h
        .err(
            "characters_merge",
            json!({ "from": "美杜莎", "to": "未命名" })
        )
        .is_empty());

    // undo merge -> 云韵 folder + metadata row restored, 美杜莎 back to 3
    assert_eq!(h.ok("ops_undo", json!({ "opId": op_merge })), json!(2));
    assert!(h.lib.join("云韵/云韵_001.jpg").exists());
    assert!(h.lib.join("云韵/云韵_002.jpg").exists());
    let detail = h.ok("characters_detail", json!({ "name": "云韵" }));
    assert_eq!(detail["display_name"], json!("云芝"));
    assert_eq!(detail["note"], json!("云岚宗宗主"));
    assert_eq!(h.assets(json!({ "folder": "美杜莎" }))["total"], json!(3));
    // redo merge
    assert_eq!(h.ok("ops_redo", json!({ "opId": op_merge })), json!(2));
    assert!(!h.lib.join("云韵").exists());
    assert_eq!(h.assets(json!({ "folder": "美杜莎" }))["total"], json!(5));
    // undo merge again for the next step
    assert_eq!(h.ok("ops_undo", json!({ "opId": op_merge })), json!(2));

    // --- delete character -> recycle all its images (undoable) ---
    let op_del = h
        .ok("characters_delete", json!({ "name": "云韵" }))
        .as_str()
        .unwrap()
        .to_string();
    assert!(!h.lib.join("云韵/云韵_001.jpg").exists());
    let list = h.ok("characters_list", json!({}));
    let names: Vec<&str> = list["characters"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert!(
        !names.contains(&"云韵"),
        "deleted character hidden from list: {names:?}"
    );
    let trash = h.ok("trash_list", json!({}));
    assert_eq!(trash[0]["op_id"], json!(op_del));
    assert_eq!(trash[0]["count"], json!(2));
    // undo restores files and character row metadata
    assert_eq!(h.ok("ops_undo", json!({ "opId": op_del })), json!(2));
    assert!(h.lib.join("云韵/云韵_001.jpg").exists());
    assert_eq!(
        h.ok("characters_detail", json!({ "name": "云韵" }))["display_name"],
        json!("云芝")
    );

    // --- characters_undo rejects non-character ops ---
    let assign = h.ok(
        "ops_assign",
        json!({ "assetIds": [m1], "targetChar": "云韵" }),
    );
    let assign_op = assign["op_id"].as_str().unwrap();
    assert!(h
        .err("characters_undo", json!({ "opId": assign_op }))
        .contains("不支持"));

    h.cleanup();
}
