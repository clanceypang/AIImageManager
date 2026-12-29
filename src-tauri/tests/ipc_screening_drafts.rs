//! Integration tests for single-scope screening draft & resume persistence
//! (docs/22 TC-10, TC-11, TC-12 / V3-07).

mod common;

use std::fs;

use common::{make_image, make_pattern, Harness};
use serde_json::{json, Value};

fn item_input(a: &Value) -> Value {
    json!({
        "asset_id": a["id"],
        "content_hash": a["content_hash"],
        "rel_path": a["rel_path"],
        "filename": a["filename"],
        "size": a["size"],
        "mtime": a["mtime"],
    })
}

#[test]
fn tc10_150_images_cross_page_100_101_save_restart_and_resume() {
    let h = Harness::new("draft_tc10");
    let dir = h.dir.clone();
    let lib = h.lib.clone();
    for i in 1..=150 {
        make_pattern(
            &lib.join("Alice").join(format!("img_{i:03}.jpg")),
            20,
            20,
            i,
        );
    }
    h.ok("scan_library", json!({ "root": lib.to_string_lossy() }));

    let all = h.ok(
        "assets_list",
        json!({ "folder": "Alice", "limit": 200, "offset": 0 }),
    );
    let items = all["items"].as_array().unwrap();
    assert_eq!(items.len(), 150);

    // Pick #2 (idx 1), #5 (idx 4), #101 (idx 100), #120 (idx 119); cursor on #101 (idx 100).
    let picks = vec![
        item_input(&items[1]),
        item_input(&items[4]),
        item_input(&items[100]),
        item_input(&items[119]),
    ];
    let cur = item_input(&items[100]);
    let expected_ids = vec![
        items[1]["id"].as_i64().unwrap(),
        items[4]["id"].as_i64().unwrap(),
        items[100]["id"].as_i64().unwrap(),
        items[119]["id"].as_i64().unwrap(),
    ];
    let expected_cur_id = items[100]["id"].as_i64().unwrap();

    let saved = h.ok(
        "screening_draft_save",
        json!({
            "input": {
                "scope_key": "char:Alice|scope:all",
                "character_name": "Alice",
                "filter_scope": "all",
                "expected_version": null,
                "current": cur,
                "anchor_asset_id": expected_cur_id,
                "scroll_top": 1820,
                "loaded_count": 200,
                "total_snapshot": 150,
                "items": picks,
            }
        }),
    );
    assert_eq!(saved["version"], 1);
    assert_eq!(saved["saved_count"], 4);

    // Simulate full application restart with a fresh SQLite connection & ReadPool.
    drop(h);
    let h2 = Harness::open(&dir, &lib);
    let loaded = h2.ok(
        "screening_draft_load",
        json!({ "scopeKey": "char:Alice|scope:all" }),
    );
    assert_eq!(loaded["found"], true);
    assert_eq!(loaded["version"], 1);
    assert_eq!(loaded["resolved_current_id"], expected_cur_id);
    assert_eq!(loaded["resolved_current_index"], 100);
    assert_eq!(loaded["recommended_limit"], 200);
    assert_eq!(loaded["scroll_top"], 1820);
    assert_eq!(loaded["valid_picked_ids"], json!(expected_ids));
    assert_eq!(loaded["issues"].as_array().unwrap().len(), 0);

    let summaries = h2.ok("screening_drafts_summary", json!({}));
    assert_eq!(summaries.as_array().unwrap().len(), 1);
    assert_eq!(summaries[0]["picked_count"], 4);
}

#[test]
fn tc11_external_delete_rename_move_out_and_inplace_content_replace() {
    let h = Harness::new("draft_tc11");
    let p_del = h.lib.join("Alice").join("01_del.jpg");
    let p_ren = h.lib.join("Alice").join("02_ren.jpg");
    let p_mov = h.lib.join("Alice").join("03_mov.jpg");
    let p_rep = h.lib.join("Alice").join("04_rep.jpg");
    let p_ok = h.lib.join("Alice").join("05_ok.jpg");
    make_pattern(&p_del, 24, 24, 1);
    make_pattern(&p_ren, 24, 24, 2);
    make_pattern(&p_mov, 24, 24, 3);
    make_pattern(&p_rep, 24, 24, 4);
    make_pattern(&p_ok, 24, 24, 5);

    h.ok("scan_library", json!({ "root": h.lib.to_string_lossy() }));
    let items = h.ok("assets_list", json!({ "folder": "Alice", "limit": 20 }))["items"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(items.len(), 5);

    let id_del = items[0]["id"].as_i64().unwrap();
    let id_ren = items[1]["id"].as_i64().unwrap();
    let id_mov = items[2]["id"].as_i64().unwrap();
    let id_rep = items[3]["id"].as_i64().unwrap();
    let id_ok = items[4]["id"].as_i64().unwrap();

    h.ok(
        "screening_draft_save",
        json!({
            "input": {
                "scope_key": "char:Alice|scope:all",
                "character_name": "Alice",
                "filter_scope": "all",
                "expected_version": null,
                "current": item_input(&items[3]), // cursor on replaced image
                "anchor_asset_id": id_ok,
                "scroll_top": 120,
                "loaded_count": 100,
                "total_snapshot": 5,
                "items": items.iter().map(item_input).collect::<Vec<_>>(),
            }
        }),
    );

    // Apply all 4 real external filesystem changes while paused:
    // 1) Delete 01_del.jpg
    fs::remove_file(&p_del).unwrap();
    // 2) Rename 02_ren.jpg inside Alice -> 02_renamed.jpg
    fs::rename(&p_ren, h.lib.join("Alice").join("02_renamed.jpg")).unwrap();
    // 3) Move 03_mov.jpg to Bob/03_mov.jpg
    fs::create_dir_all(h.lib.join("Bob")).unwrap();
    fs::rename(&p_mov, h.lib.join("Bob").join("03_mov.jpg")).unwrap();
    // 4) Overwrite 04_rep.jpg in place with completely different pixels & dimensions
    std::thread::sleep(std::time::Duration::from_millis(20));
    make_image(&p_rep, 48, 48, [250, 20, 20]);

    h.ok("scan_library", json!({ "root": h.lib.to_string_lossy() }));

    let loaded = h.ok(
        "screening_draft_load",
        json!({ "scopeKey": "char:Alice|scope:all" }),
    );
    assert_eq!(loaded["found"], true);
    // Only relocated (id_ren) and unchanged (id_ok) remain valid picked IDs!
    assert_eq!(loaded["valid_picked_ids"], json!([id_ren, id_ok]));
    // Cursor was on replaced image -> must NOT mis-point to new image!
    assert_eq!(loaded["resolved_current_id"], Value::Null);

    let issues = loaded["issues"].as_array().unwrap();
    assert_eq!(issues.len(), 4);
    let find_issue = |aid: i64| {
        issues
            .iter()
            .find(|i| i["asset_id"].as_i64() == Some(aid))
            .unwrap()
    };
    assert_eq!(find_issue(id_del)["kind"], "missing");
    assert_eq!(find_issue(id_del)["filename"], "01_del.jpg");
    assert_eq!(find_issue(id_ren)["kind"], "relocated");
    assert_eq!(find_issue(id_ren)["filename"], "02_renamed.jpg");
    assert_eq!(find_issue(id_mov)["kind"], "moved_out_of_scope");
    assert_eq!(find_issue(id_rep)["kind"], "content_changed");
}

#[test]
fn tc12_optimistic_version_conflict_cross_library_isolation_and_clear() {
    let h = Harness::new("draft_tc12");
    let lib_a = h.lib.clone();
    let lib_b = h.dir.join("library_b");
    fs::create_dir_all(&lib_b).unwrap();

    make_pattern(&lib_a.join("Alice").join("a1.jpg"), 20, 20, 1);
    make_pattern(&lib_a.join("Alice").join("a2.jpg"), 20, 20, 2);
    make_pattern(&lib_b.join("Alice").join("b1.jpg"), 20, 20, 99);

    h.ok("scan_library", json!({ "root": lib_a.to_string_lossy() }));
    let items_a = h.ok("assets_list", json!({ "folder": "Alice", "limit": 20 }))["items"]
        .as_array()
        .unwrap()
        .clone();

    let s1 = h.ok(
        "screening_draft_save",
        json!({
            "input": {
                "scope_key": "char:Alice|scope:all",
                "character_name": "Alice",
                "filter_scope": "all",
                "expected_version": null,
                "current": item_input(&items_a[0]),
                "items": [item_input(&items_a[0])],
            }
        }),
    );
    assert_eq!(s1["version"], 1);

    // Valid next save with expected_version = 1 -> version = 2.
    let s2 = h.ok(
        "screening_draft_save",
        json!({
            "input": {
                "scope_key": "char:Alice|scope:all",
                "character_name": "Alice",
                "filter_scope": "all",
                "expected_version": 1,
                "current": item_input(&items_a[1]),
                "items": [item_input(&items_a[0]), item_input(&items_a[1])],
            }
        }),
    );
    assert_eq!(s2["version"], 2);

    // Stale save carrying expected_version = 1 MUST fail with VERSION_CONFLICT and NOT overwrite v2!
    let err = h.err(
        "screening_draft_save",
        json!({
            "input": {
                "scope_key": "char:Alice|scope:all",
                "character_name": "Alice",
                "filter_scope": "all",
                "expected_version": 1,
                "current": item_input(&items_a[0]),
                "items": [item_input(&items_a[0])],
            }
        }),
    );
    assert!(err.contains("VERSION_CONFLICT"), "{err}");

    let still_v2 = h.ok(
        "screening_draft_load",
        json!({ "scopeKey": "char:Alice|scope:all" }),
    );
    assert_eq!(still_v2["version"], 2);
    assert_eq!(still_v2["valid_picked_ids"].as_array().unwrap().len(), 2);

    // Switch to Library B (same character folder name "Alice"!) -> MUST NOT leak Library A's draft!
    h.ok("scan_library", json!({ "root": lib_b.to_string_lossy() }));
    let lib_b_load = h.ok(
        "screening_draft_load",
        json!({ "scopeKey": "char:Alice|scope:all" }),
    );
    assert_eq!(lib_b_load["found"], false);
    assert_eq!(
        h.ok("screening_drafts_summary", json!({}))
            .as_array()
            .unwrap()
            .len(),
        0
    );

    // Switch back to Library A -> draft v2 intact, then clear it.
    h.ok("scan_library", json!({ "root": lib_a.to_string_lossy() }));
    let back_a = h.ok(
        "screening_draft_load",
        json!({ "scopeKey": "char:Alice|scope:all" }),
    );
    assert_eq!(back_a["found"], true);
    assert_eq!(back_a["version"], 2);

    let cleared = h.ok(
        "screening_draft_clear",
        json!({ "scopeKey": "char:Alice|scope:all" }),
    );
    assert_eq!(cleared, true);
    let after_clear = h.ok(
        "screening_draft_load",
        json!({ "scopeKey": "char:Alice|scope:all" }),
    );
    assert_eq!(after_clear["found"], false);
}
