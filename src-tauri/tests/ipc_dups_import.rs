//! IPC-level tests for duplicate detection/processing (exact + near) and the
//! import flow (preview, run copy/move, undo, validation).

mod common;

use std::fs;
use std::path::Path;

use common::{make_image, make_pattern, Harness};
use image::{Rgb, RgbImage};
use serde_json::{json, Value};

fn group_by_asset(groups: &Value, asset_id: i64) -> &Value {
    groups
        .as_array()
        .expect("groups array")
        .iter()
        .find(|g| {
            g["assets"]
                .as_array()
                .unwrap()
                .iter()
                .any(|a| a["asset_id"] == json!(asset_id))
        })
        .unwrap_or_else(|| panic!("asset {asset_id} not found in groups: {groups}"))
}

#[test]
fn dups_exact_near_keeper_ignore_and_process() {
    let h = Harness::new("dups");
    make_pattern(&h.lib.join("美杜莎/orig.jpg"), 120, 90, 7);
    make_pattern(&h.lib.join("美杜莎/random.jpg"), 120, 90, 91);
    fs::create_dir_all(h.lib.join("云韵")).unwrap();
    fs::copy(
        h.lib.join("美杜莎/orig.jpg"),
        h.lib.join("云韵/orig_copy1.jpg"),
    )
    .unwrap();
    fs::copy(
        h.lib.join("美杜莎/orig.jpg"),
        h.lib.join("美杜莎/orig_copy2.jpg"),
    )
    .unwrap();
    // Near variant: same picture with a small brightness shift.
    let src = image::ImageReader::open(h.lib.join("美杜莎/orig.jpg"))
        .unwrap()
        .decode()
        .unwrap()
        .to_rgb8();
    let near = RgbImage::from_fn(src.width(), src.height(), |x, y| {
        let p = src.get_pixel(x, y).0;
        Rgb([
            p[0].saturating_add(4),
            p[1].saturating_add(4),
            p[2].saturating_add(4),
        ])
    });
    near.save(h.lib.join("美杜莎/orig_near.png")).unwrap();
    h.scan();

    let orig = h.asset_id("美杜莎", "orig.jpg");
    let copy1 = h.asset_id("云韵", "orig_copy1.jpg");
    let copy2 = h.asset_id("美杜莎", "orig_copy2.jpg");
    let near_id = h.asset_id("美杜莎", "orig_near.png");
    let random_id = h.asset_id("美杜莎", "random.jpg");
    assert_eq!(h.assets(json!({}))["total"], json!(5));

    // --- exact duplicates: 3 identical files ---
    let res = h.ok("dups_detect", json!({ "kind": "exact", "threshold": null }));
    assert_eq!(res["kind"], json!("exact"));
    assert_eq!(res["group_count"], json!(1), "{res}");
    assert_eq!(res["asset_count"], json!(3));
    let listed = h.ok("dups_list", json!({}));
    assert_eq!(listed["run"]["kind"], json!("exact"));
    assert_eq!(listed["run"]["id"], res["run_id"]);
    let groups = &listed["groups"];
    assert_eq!(groups.as_array().unwrap().len(), 1);
    let gid = groups[0]["id"].as_i64().unwrap();
    let assets = groups[0]["assets"].as_array().unwrap();
    assert_eq!(assets.len(), 3);
    assert_eq!(
        assets
            .iter()
            .filter(|a| a["is_keeper"] == json!(true))
            .count(),
        1,
        "default keeper flagged"
    );
    assert!(assets.iter().all(|a| a["distance_bits"].is_null()));
    assert!(
        groups[0]["keeper_asset_id"].is_i64(),
        "default keeper recorded"
    );
    assert_eq!(h.ok("dups_list", json!({}))["run"]["threshold"], json!(6));

    // --- set keeper / ignore / invalid ids ---
    h.ok(
        "dups_set_keeper",
        json!({ "groupId": gid, "assetId": orig }),
    );
    let listed = h.ok("dups_list", json!({}));
    assert_eq!(listed["groups"][0]["keeper_asset_id"], json!(orig));
    let keeper_flags: Vec<(i64, bool)> = listed["groups"][0]["assets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| {
            (
                a["asset_id"].as_i64().unwrap(),
                a["is_keeper"].as_bool().unwrap(),
            )
        })
        .collect();
    assert!(keeper_flags.contains(&(orig, true)));
    assert_eq!(keeper_flags.iter().filter(|(_, k)| *k).count(), 1);
    assert!(h
        .err(
            "dups_set_keeper",
            json!({ "groupId": gid, "assetId": random_id })
        )
        .contains("不属于"));
    assert!(h
        .err(
            "dups_set_ignored",
            json!({ "groupId": 999999, "ignored": true })
        )
        .contains("不存在"));
    h.ok(
        "dups_set_ignored",
        json!({ "groupId": gid, "ignored": true }),
    );
    assert_eq!(
        h.ok("dups_list", json!({}))["groups"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    h.ok(
        "dups_set_ignored",
        json!({ "groupId": gid, "ignored": false }),
    );
    assert_eq!(
        h.ok("dups_list", json!({}))["groups"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // --- near duplicates (threshold 10 bits): orig + copies + near variant ---
    let res = h.ok("dups_detect", json!({ "kind": "near", "threshold": 10 }));
    assert_eq!(res["kind"], json!("near"));
    assert_eq!(res["group_count"], json!(1), "{res}");
    assert_eq!(
        res["asset_count"],
        json!(4),
        "near group excludes the random image: {res}"
    );
    let listed = h.ok("dups_list", json!({}));
    assert_eq!(listed["run"]["kind"], json!("near"));
    assert_eq!(listed["run"]["threshold"], json!(10));
    let groups = &listed["groups"];
    let near_group = group_by_asset(groups, near_id);
    let ngid = near_group["id"].as_i64().unwrap();
    let ids: Vec<i64> = near_group["assets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["asset_id"].as_i64().unwrap())
        .collect();
    assert!(
        ids.contains(&orig)
            && ids.contains(&copy1)
            && ids.contains(&copy2)
            && ids.contains(&near_id)
    );
    assert!(!ids.contains(&random_id));
    for a in near_group["assets"].as_array().unwrap() {
        let d = a["distance_bits"].as_i64().unwrap();
        assert!((0..=10).contains(&d), "distance within threshold: {d}");
        assert!(!a["rel_path"].as_str().unwrap().is_empty());
    }

    // --- near duplicates are review-only: processing is refused ---
    h.ok(
        "dups_set_keeper",
        json!({ "groupId": ngid, "assetId": near_id }),
    );
    let err = h.err("dups_process", json!({ "groupIds": [ngid] }));
    assert!(err.contains("相似图仅供复核"), "{err}");
    assert!(h.lib.join("美杜莎/orig_near.png").exists());
    assert_eq!(h.assets(json!({}))["total"], json!(5));

    // --- exact duplicates spanning different person folders are kept twice ---
    let res = h.ok("dups_detect", json!({ "kind": "exact", "threshold": null }));
    assert_eq!(res["group_count"], json!(1));
    let listed = h.ok("dups_list", json!({}));
    let gid_cross = listed["groups"][0]["id"].as_i64().unwrap();
    assert_eq!(listed["groups"][0]["stale"], json!(false));
    let res = h.ok("dups_process", json!({ "groupIds": [gid_cross] }));
    assert_eq!(res["recycled"], json!(0), "{res}");
    assert!(res["skipped"].as_u64().unwrap() >= 1);
    let msgs = res["messages"].to_string();
    assert!(
        msgs.contains("多个目录") && msgs.contains("人工裁决"),
        "{msgs}"
    );
    assert_eq!(h.assets(json!({}))["total"], json!(5));
    assert!(h.lib.join("美杜莎/orig.jpg").exists());
    assert!(h.lib.join("美杜莎/orig_copy2.jpg").exists());
    assert!(h.lib.join("云韵/orig_copy1.jpg").exists());

    // --- invalid input ---
    assert!(h
        .err("dups_detect", json!({ "kind": "magic", "threshold": null }))
        .contains("未知"));
    let _ = h.ok("dups_detect", json!({ "kind": "near", "threshold": 999 }));
    let _ = h.ok("dups_detect", json!({ "kind": "near", "threshold": -5 }));

    h.cleanup();
}

#[test]
fn dups_exact_same_folder_revalidates_and_processes() {
    let h = Harness::new("dups-same-folder");
    make_pattern(&h.lib.join("美杜莎/a.jpg"), 120, 90, 7);
    fs::copy(h.lib.join("美杜莎/a.jpg"), h.lib.join("美杜莎/b.jpg")).unwrap();
    fs::copy(h.lib.join("美杜莎/a.jpg"), h.lib.join("美杜莎/c.jpg")).unwrap();
    make_pattern(&h.lib.join("美杜莎/other.jpg"), 120, 90, 91);
    h.scan();
    let a = h.asset_id("美杜莎", "a.jpg");
    let b = h.asset_id("美杜莎", "b.jpg");
    let c = h.asset_id("美杜莎", "c.jpg");

    // (a) same-folder exact duplicates process (recycled), undo restores all.
    let res = h.ok("dups_detect", json!({ "kind": "exact", "threshold": null }));
    assert_eq!(res["group_count"], json!(1));
    let listed = h.ok("dups_list", json!({}));
    let gid = listed["groups"][0]["id"].as_i64().unwrap();
    h.ok("dups_set_keeper", json!({ "groupId": gid, "assetId": a }));
    let proc = h.ok("dups_process", json!({ "groupIds": [gid] }));
    assert_eq!(proc["recycled"], json!(2), "{proc}");
    let op_proc = proc["op_id"].as_str().unwrap().to_string();
    assert_eq!(h.assets(json!({}))["total"], json!(2));
    assert!(h.lib.join("美杜莎/a.jpg").exists());
    assert!(!h.lib.join("美杜莎/b.jpg").exists());
    assert_eq!(h.ok("ops_undo", json!({ "opId": op_proc })), json!(2));
    assert_eq!(h.assets(json!({}))["total"], json!(4));
    assert!(h.lib.join("美杜莎/b.jpg").exists() && h.lib.join("美杜莎/c.jpg").exists());

    // (b) replacing a member WITH rescan invalidates the old group.
    let res = h.ok("dups_detect", json!({ "kind": "exact", "threshold": null }));
    assert_eq!(res["group_count"], json!(1));
    let gid = h.ok("dups_list", json!({}))["groups"][0]["id"]
        .as_i64()
        .unwrap();
    make_pattern(&h.lib.join("美杜莎/b.jpg"), 100, 80, 33);
    h.scan();
    let listed = h.ok("dups_list", json!({}));
    assert_eq!(listed["groups"][0]["stale"], json!(true), "{listed}");
    assert!(listed["groups"][0]["stale_reason"]
        .as_str()
        .unwrap_or("")
        .contains("重新检测"));
    let err = h.err("dups_process", json!({ "groupIds": [gid] }));
    assert!(err.contains("过期") && err.contains("重新检测"), "{err}");
    assert!(h.lib.join("美杜莎/b.jpg").exists());

    // restore b to the duplicate content for the next scenarios
    fs::copy(h.lib.join("美杜莎/a.jpg"), h.lib.join("美杜莎/b.jpg")).unwrap();
    h.scan();

    // (c) replacing a member WITHOUT rescan is also detected by live hashing.
    let res = h.ok("dups_detect", json!({ "kind": "exact", "threshold": null }));
    assert_eq!(res["group_count"], json!(1));
    let gid = h.ok("dups_list", json!({}))["groups"][0]["id"]
        .as_i64()
        .unwrap();
    make_pattern(&h.lib.join("美杜莎/c.jpg"), 100, 80, 44); // no rescan
    let err = h.err("dups_process", json!({ "groupIds": [gid] }));
    assert!(err.contains("过期") && err.contains("重新检测"), "{err}");
    assert!(h.lib.join("美杜莎/c.jpg").exists());
    // restore c
    fs::copy(h.lib.join("美杜莎/a.jpg"), h.lib.join("美杜莎/c.jpg")).unwrap();
    h.scan();

    // (d) moving the keeper (with rescan) invalidates the old group.
    let res = h.ok("dups_detect", json!({ "kind": "exact", "threshold": null }));
    assert_eq!(res["group_count"], json!(1));
    let listed = h.ok("dups_list", json!({}));
    let gid = listed["groups"][0]["id"].as_i64().unwrap();
    h.ok("dups_set_keeper", json!({ "groupId": gid, "assetId": a }));
    fs::create_dir_all(h.lib.join("云韵")).unwrap();
    fs::rename(h.lib.join("美杜莎/a.jpg"), h.lib.join("云韵/a_moved.jpg")).unwrap();
    h.scan();
    let err = h.err("dups_process", json!({ "groupIds": [gid] }));
    assert!(err.contains("过期") || err.contains("重新检测"), "{err}");
    assert!(h.lib.join("云韵/a_moved.jpg").exists());
    // move it back and rescan
    fs::rename(h.lib.join("云韵/a_moved.jpg"), h.lib.join("美杜莎/a.jpg")).unwrap();
    h.scan();

    // (e) unique annotations block automatic cleanup of that group.
    let res = h.ok("dups_detect", json!({ "kind": "exact", "threshold": null }));
    assert_eq!(res["group_count"], json!(1));
    let listed = h.ok("dups_list", json!({}));
    let gid = listed["groups"][0]["id"].as_i64().unwrap();
    h.ok("assets_set_rating", json!({ "assetId": b, "rating": 5 }));
    let proc = h.ok("dups_process", json!({ "groupIds": [gid] }));
    assert_eq!(proc["recycled"], json!(0), "{proc}");
    assert!(proc["messages"].to_string().contains("独有标注"));
    assert_eq!(h.assets(json!({}))["total"], json!(4));
    assert_eq!(h.asset("美杜莎", "b.jpg")["rating"], json!(5));

    // (f) a new zero-group detection clears the previous results.
    h.ok("assets_set_rating", json!({ "assetId": b, "rating": 0 }));
    make_pattern(&h.lib.join("美杜莎/b.jpg"), 100, 80, 55);
    make_pattern(&h.lib.join("美杜莎/c.jpg"), 100, 80, 56);
    h.scan();
    let res = h.ok("dups_detect", json!({ "kind": "exact", "threshold": null }));
    assert_eq!(res["group_count"], json!(0), "{res}");
    let listed = h.ok("dups_list", json!({}));
    assert_eq!(listed["run"]["id"], res["run_id"]);
    assert_eq!(listed["groups"].as_array().unwrap().len(), 0);
    assert!(b > 0 && c > 0 && h.assets(json!({}))["total"].as_i64().unwrap() == 4);

    h.cleanup();
}

fn files_in(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter(|e| e.path().is_file())
                .map(|e| e.file_name().to_string_lossy().to_string())
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

#[test]
fn import_preview_copy_move_undo_and_validation() {
    let h = Harness::new("import");
    make_image(&h.lib.join("美杜莎/美杜莎_001.jpg"), 40, 40, [10, 20, 30]);
    make_image(&h.lib.join("云韵/云韵_001.jpg"), 40, 40, [40, 50, 60]);
    make_image(&h.lib.join("云韵/dup_of_medusa.jpg"), 40, 40, [10, 20, 30]);
    h.scan();
    // dup_of_medusa.jpg has identical content to 美杜莎_001.jpg -> would already
    // be an exact duplicate; use a distinct copy source for import dup test.
    let src = h.dir.join("import_src");
    fs::create_dir_all(src.join("sub")).unwrap();
    make_image(&src.join("new1.jpg"), 30, 30, [1, 22, 33]);
    make_image(&src.join("new2.png"), 31, 31, [44, 5, 66]);
    make_image(&src.join("sub/new3.jpg"), 32, 32, [77, 88, 9]);
    fs::copy(h.lib.join("美杜莎/美杜莎_001.jpg"), src.join("dup.jpg")).unwrap();
    fs::write(src.join("notes.txt"), b"ignored").unwrap();

    let src_str = src.to_string_lossy().to_string();

    // --- preview: read-only classification ---
    let preview = h.ok(
        "import_preview",
        json!({ "source": src_str, "targetChar": "云韵" }),
    );
    assert_eq!(preview["total"], json!(4));
    assert_eq!(preview["new"], json!(3));
    assert_eq!(preview["duplicate"], json!(1));
    let files = preview["files"].as_array().unwrap();
    assert_eq!(files.len(), 4);
    assert!(files.iter().all(|f| f["target_folder"] == json!("云韵")));
    let dup = files
        .iter()
        .find(|f| f["filename"] == json!("dup.jpg"))
        .unwrap();
    assert_eq!(dup["duplicate"], json!(true));
    assert!(
        files
            .iter()
            .filter(|f| f["duplicate"] == json!(false))
            .count()
            == 3
    );
    // Preview changes nothing.
    assert_eq!(h.assets(json!({}))["total"], json!(3));
    assert!(src.join("new1.jpg").exists());
    // Preview with default target shows 未命名; validation errors.
    let preview_default = h.ok(
        "import_preview",
        json!({ "source": src_str, "targetChar": null }),
    );
    assert!(preview_default["files"]
        .as_array()
        .unwrap()
        .iter()
        .all(|f| f["target_folder"] == json!("未命名")));
    let evil = h.err(
        "import_preview",
        json!({ "source": src_str, "targetChar": "../evil" }),
    );
    assert!(!evil.is_empty(), "invalid target must be rejected");
    assert!(h
        .err(
            "import_preview",
            json!({ "source": src.join("nope").to_string_lossy(), "targetChar": null })
        )
        .contains("不存在"));

    // --- copy import into 云韵 ---
    let res = h.ok(
        "import_run",
        json!({ "source": src_str, "targetChar": "云韵", "copy": true }),
    );
    assert_eq!(res["imported"], json!(3));
    assert_eq!(res["skipped_dup"], json!(1));
    let op_copy = res["op_id"].as_str().unwrap().to_string();
    assert_eq!(
        files_in(&h.lib.join("云韵")),
        vec![
            "dup_of_medusa.jpg",
            "云韵_001.jpg",
            "云韵_002.jpg",
            "云韵_003.png",
            "云韵_004.jpg"
        ]
    );
    assert!(src.join("new1.jpg").exists(), "copy mode keeps sources");
    assert_eq!(h.assets(json!({ "folder": "云韵" }))["total"], json!(5));
    let imported = h.asset("云韵", "云韵_004.jpg");
    assert_eq!(imported["width"], json!(32));
    assert!(imported["content_hash"].is_string());
    // Duplicate is skipped, never overwritten.
    let ops = h.ok("ops_list", json!({ "limit": 5 }));
    let copy_entry = ops
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == json!(op_copy))
        .unwrap();
    assert_eq!(copy_entry["kind"], json!("import"));
    assert_eq!(copy_entry["status"], json!("done"));
    assert_eq!(copy_entry["done_count"], json!(3));

    // --- re-import same source: everything is a duplicate now ---
    let res = h.ok(
        "import_run",
        json!({ "source": src_str, "targetChar": "云韵", "copy": true }),
    );
    assert_eq!(res["imported"], json!(0));
    assert_eq!(res["skipped_dup"], json!(4));
    assert_eq!(res["op_id"], json!(""));

    // --- undo copy import: copies and rows removed, sources intact ---
    assert_eq!(h.ok("import_undo", json!({ "opId": op_copy })), json!(3));
    assert_eq!(
        files_in(&h.lib.join("云韵")),
        vec!["dup_of_medusa.jpg", "云韵_001.jpg"]
    );
    assert_eq!(h.assets(json!({ "folder": "云韵" }))["total"], json!(2));
    assert!(src.join("new1.jpg").exists() && src.join("sub/new3.jpg").exists());
    assert!(h
        .err("ops_redo", json!({ "opId": op_copy }))
        .contains("暂不支持重做"));
    // import_undo rejects non-import ops.
    let op_assign = h.ok(
        "ops_assign",
        json!({ "assetIds": [h.asset_id("云韵", "dup_of_medusa.jpg")], "targetChar": "美杜莎" }),
    )["op_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(h
        .err("import_undo", json!({ "opId": op_assign }))
        .contains("不是导入"));
    h.ok("ops_undo", json!({ "opId": op_assign }));

    // --- move import into 未命名 (default target), undo moves files back ---
    let res = h.ok(
        "import_run",
        json!({ "source": src_str, "targetChar": null, "copy": false }),
    );
    assert_eq!(res["imported"], json!(3), "moved three new files: {res}");
    assert_eq!(res["skipped_dup"], json!(1));
    let op_move = res["op_id"].as_str().unwrap().to_string();
    assert!(!src.join("new1.jpg").exists(), "move mode removes source");
    assert!(src.join("dup.jpg").exists(), "duplicate stays in source");
    assert_eq!(
        files_in(&h.lib.join("未命名")),
        vec!["未命名_001.jpg", "未命名_002.png", "未命名_003.jpg"]
    );
    assert_eq!(h.assets(json!({ "folder": "未命名" }))["total"], json!(3));
    assert_eq!(h.ok("import_undo", json!({ "opId": op_move })), json!(3));
    assert!(
        src.join("new1.jpg").exists()
            && src.join("new2.png").exists()
            && src.join("sub/new3.jpg").exists()
    );
    assert_eq!(h.assets(json!({ "folder": "未命名" }))["total"], json!(0));
    assert_eq!(files_in(&h.lib.join("未命名")).len(), 0);

    // --- import into a brand-new character folder (explicit 未命名 alias) ---
    let res = h.ok(
        "import_run",
        json!({ "source": src_str, "targetChar": "新建人物", "copy": true }),
    );
    assert_eq!(res["imported"], json!(3));
    assert!(h.lib.join("新建人物/新建人物_001.jpg").exists());
    assert!(h.asset("新建人物", "新建人物_001.jpg")["id"]
        .as_i64()
        .is_some());
    let op_new = res["op_id"].as_str().unwrap().to_string();
    assert_eq!(h.ok("import_undo", json!({ "opId": op_new })), json!(3));
    assert_eq!(h.assets(json!({ "folder": "新建人物" }))["total"], json!(0));

    // --- empty source / errors ---
    let empty = h.dir.join("empty_src");
    fs::create_dir_all(&empty).unwrap();
    let res = h.ok(
        "import_run",
        json!({ "source": empty.to_string_lossy(), "targetChar": null, "copy": true }),
    );
    assert_eq!(res["imported"], json!(0));
    assert_eq!(res["op_id"], json!(""));
    assert!(h.err("import_run", json!({ "source": src.join("nope").to_string_lossy(), "targetChar": null, "copy": true })).contains("不存在"));
    assert!(!h
        .err(
            "import_run",
            json!({ "source": src_str, "targetChar": "_bad", "copy": true })
        )
        .is_empty());

    // --- uppercase extension is normalized in the DB/name ---
    let upper = h.dir.join("upper_src");
    fs::create_dir_all(&upper).unwrap();
    make_image(&upper.join("PIC.JPG"), 24, 24, [5, 6, 7]);
    let res = h.ok(
        "import_run",
        json!({ "source": upper.to_string_lossy(), "targetChar": "美杜莎", "copy": false }),
    );
    assert_eq!(res["imported"], json!(1));
    let medusa = h.assets(json!({ "folder": "美杜莎", "limit": 100 }));
    let imported = medusa["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["width"] == json!(24))
        .unwrap_or_else(|| panic!("uppercase source image not imported: {medusa}"));
    assert_eq!(imported["ext"], json!("jpg"));
    assert!(imported["filename"].as_str().unwrap().ends_with(".jpg"));

    h.cleanup();
}
