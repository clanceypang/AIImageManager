//! A12 scale simulation: 6,999 images mixed across archived / pending_name /
//! deferred / conflict / unprocessed, multiple confirm batches, undo, reject,
//! restart, no omissions, no double counting, locked group unchanged, five
//! states always sum to 6,999.

mod common;

use std::fs;
use std::path::Path;
use std::time::Instant;

use common::{make_image, Harness};
use serde_json::{json, Value};

const MODEL_VERSION: &str = "w600k_r50-f32-v2";
const N: usize = 6999;

fn color(i: usize) -> [u8; 3] {
    [
        (i % 251) as u8,
        ((i / 251) % 251) as u8,
        ((i / 63001) % 251) as u8,
    ]
}

fn counts(h: &Harness) -> Value {
    h.ok("organize_state", json!({ "roundId": null }))["counts"].clone()
}

fn sum_counts(c: &Value) -> i64 {
    [
        "archived",
        "pending_name",
        "deferred",
        "conflict",
        "unprocessed",
    ]
    .iter()
    .map(|k| c[*k].as_i64().unwrap())
    .sum()
}

fn assert_counts(
    c: &Value,
    archived: i64,
    pending: i64,
    deferred: i64,
    conflict: i64,
    unprocessed: i64,
    label: &str,
) {
    let got = (
        c["archived"].as_i64().unwrap(),
        c["pending_name"].as_i64().unwrap(),
        c["deferred"].as_i64().unwrap(),
        c["conflict"].as_i64().unwrap(),
        c["unprocessed"].as_i64().unwrap(),
    );
    assert_eq!(
        got,
        (archived, pending, deferred, conflict, unprocessed),
        "{label}: {c}"
    );
    assert_eq!(
        sum_counts(c),
        N as i64,
        "{label}: five states must sum to {N}"
    );
}

fn walk_count(root: &Path) -> usize {
    let mut n = 0;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if let Ok(rd) = fs::read_dir(&dir) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else {
                    n += 1;
                }
            }
        }
    }
    n
}

#[test]
fn organize_6999_mixed_batches_restart_undo_and_reject() {
    let t0 = Instant::now();
    let h = Harness::new("organize-6999");
    fs::create_dir_all(h.lib.join("未命名")).unwrap();
    for i in 0..N {
        make_image(
            &h.lib.join(format!("未命名/未命名_{:05}.png", i)),
            8,
            8,
            color(i),
        );
    }
    let t_gen = t0.elapsed();
    let stats = h.scan();
    assert_eq!(stats["count"], json!(N), "{stats}");
    h.ok("characters_create", json!({ "name": "Alice" }));
    let t_scan = t0.elapsed();
    let st = h.ok("organize_start", json!({}));
    assert_eq!(st["round"]["total"], json!(N));
    assert_counts(&st["counts"], 0, 0, 0, 0, N as i64, "start");

    // Collect (item_id, asset_id, rel) from the DB (the manifest was fixed at start).
    let all: Vec<(i64, i64, String)> = {
        let db = h.db();
        let mut stmt = db
            .prepare(
                "SELECT i.id, i.asset_id, a.rel_path FROM organize_items i
                 JOIN assets a ON a.id = i.asset_id ORDER BY i.id",
            )
            .unwrap();
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .unwrap();
        rows.filter_map(|r| r.ok()).collect()
    };
    assert_eq!(all.len(), N);
    let item_id = |k: usize| all[k].0;
    let asset_id = |k: usize| all[k].1;
    let rel_path = |k: usize| all[k].2.clone();

    // --- archive 1200 in 6 batches of 200 ---
    let mut op_ids: Vec<String> = Vec::new();
    for b in 0..6 {
        let entries: Vec<Value> = (b * 200..(b + 1) * 200)
            .map(|k| json!({ "itemId": item_id(k), "char": "美杜莎", "suggested": "美杜莎", "score": 0.9 }))
            .collect();
        let res = h.ok(
            "organize_confirm",
            json!({ "roundId": null, "entries": entries }),
        );
        assert_eq!(res["archived"], json!(200), "batch {b}: {res}");
        assert_eq!(res["conflicts"], json!(0), "batch {b}: {res}");
        assert_eq!(res["feedback_failed"], json!(0), "batch {b}: {res}");
        op_ids.push(res["op_id"].as_str().unwrap().to_string());
    }
    let c = counts(&h);
    assert_counts(
        &c,
        1200,
        0,
        0,
        0,
        (N - 1200) as i64,
        "after 6 archive batches",
    );
    assert_eq!(walk_count(&h.lib.join("美杜莎")), 1200);

    // --- undo the latest batch: counts revert, decision history stays ---
    let undone = h.ok("ops_undo", json!({ "opId": op_ids[5] }));
    assert_eq!(undone, json!(200));
    let c = counts(&h);
    assert_counts(
        &c,
        1000,
        0,
        0,
        0,
        (N - 1000) as i64,
        "after undo latest batch",
    );
    assert_eq!(walk_count(&h.lib.join("美杜莎")), 1000);
    assert_eq!(
        h.ok("organize_state", json!({ "roundId": null }))["reviewed"],
        json!(1200),
        "reviewed keeps deduped human records after undo"
    );

    // --- defer 300, undefer 100 ---
    let defer_ids: Vec<i64> = (1200..1500).map(item_id).collect();
    let r = h.ok(
        "organize_defer",
        json!({ "roundId": null, "itemIds": defer_ids }),
    );
    assert!(r["docs_error"].is_null(), "{r}");
    assert_counts(
        &counts(&h),
        1000,
        0,
        300,
        0,
        (N - 1300) as i64,
        "after defer 300",
    );
    let undefer_ids: Vec<i64> = (1200..1300).map(item_id).collect();
    h.ok(
        "organize_undefer",
        json!({ "roundId": null, "itemIds": undefer_ids }),
    );
    assert_counts(
        &counts(&h),
        1000,
        0,
        200,
        0,
        (N - 1200) as i64,
        "after undefer 100",
    );

    // --- pending-name locked group of 500 (300 create + 200 approved additions) ---
    let group_ids: Vec<i64> = (1500..2000).map(item_id).collect();
    let g = h.ok(
        "organize_group_create",
        json!({ "roundId": null, "itemIds": group_ids[..300], "label": "大批量待命名" }),
    );
    let gid = g["id"].as_i64().unwrap();
    assert_eq!(g["items"].as_array().unwrap().len(), 300);
    let g = h.ok(
        "organize_group_add",
        json!({ "groupId": gid, "itemIds": group_ids[300..] }),
    );
    assert_eq!(g["items"].as_array().unwrap().len(), 500);
    assert!(g["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|i| i["locked"] == json!(true)));
    assert_counts(
        &counts(&h),
        1000,
        500,
        200,
        0,
        (N - 1700) as i64,
        "after pending group 500",
    );

    // --- 50 conflicts: files disappear externally ---
    for k in 2000..2050 {
        fs::remove_file(h.lib.join(rel_path(k))).unwrap();
    }
    let c = counts(&h);
    assert_counts(
        &c,
        1000,
        500,
        200,
        50,
        (N - 1750) as i64,
        "after 50 missing files",
    );

    // --- reject 100 of 200 AI-suggested items: rejected suggestion does not loop back ---
    for k in 2050..2250 {
        let payload = json!({
            "id": asset_id(k),
            "face": true,
            "candidates": [{ "char": "Alice", "score": 0.72 }]
        });
        h.db()
            .execute(
                "UPDATE organize_items SET ai_json = ?1, ai_content_hash = content_hash, ai_model_version = ?2 WHERE id = ?3",
                rusqlite::params![payload.to_string(), MODEL_VERSION, item_id(k)],
            )
            .unwrap();
    }
    let reject_entries: Vec<Value> = (2050..2150)
        .map(|k| json!({ "itemId": item_id(k), "suggestionChar": "Alice", "suggestionKey": "char:Alice" }))
        .collect();
    let rej = h.ok(
        "organize_reject",
        json!({ "roundId": null, "entries": reject_entries }),
    );
    assert_eq!(rej["results"].as_array().unwrap().len(), 100);
    assert!(rej["results"]
        .as_array()
        .unwrap()
        .iter()
        .all(|r| r["outcome"] == json!("rejected")));
    assert_counts(
        &counts(&h),
        1000,
        500,
        200,
        50,
        (N - 1750) as i64,
        "reject does not change states",
    );

    // --- simulated restart: reopen the same data directory ---
    let dir = h.dir.clone();
    let lib = h.lib.clone();
    drop(h);
    let h = Harness::open(&dir, &lib);
    let st = h.ok("organize_state", json!({ "roundId": null }));
    assert_eq!(st["round"]["total"], json!(N), "manifest survives restart");
    assert_counts(
        &st["counts"],
        1000,
        500,
        200,
        50,
        (N - 1750) as i64,
        "after restart",
    );
    assert_eq!(
        st["reviewed"],
        json!(2100),
        "reviewed deduped across batches/restart"
    );
    // Locked group unchanged after restart.
    let groups = h.ok("organize_groups", json!({ "roundId": null }));
    let pending_group = groups
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["id"] == json!(gid))
        .expect("pending group survives restart");
    assert_eq!(pending_group["items"].as_array().unwrap().len(), 500);
    assert!(pending_group["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|i| i["locked"] == json!(true) && i["state"] == json!("pending_name")));
    // Rejected 100 do not resurface; remaining 100 form the Alice candidate group.
    let review = h.ok("organize_review", json!({ "roundId": null, "limit": 500 }));
    let alice_group = review["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["source"] == json!("candidate") && g["suggested_char"] == json!("Alice"))
        .expect("Alice candidate group");
    let alice_ids: Vec<i64> = alice_group["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_i64().unwrap())
        .collect();
    assert_eq!(
        alice_ids.len(),
        100,
        "only the 100 non-rejected remain in the queue"
    );
    let rejected_ids: Vec<i64> = (2050..2150).map(item_id).collect();
    assert!(alice_ids.iter().all(|id| !rejected_ids.contains(id)));
    let manual_ids: Vec<i64> = review["manual"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_i64().unwrap())
        .collect();
    assert!(
        rejected_ids.iter().any(|id| manual_ids.contains(id)),
        "rejected items stay manually reviewable"
    );

    // --- undo / redo across restart ---
    let undo_res = h.ok("ops_undo_latest", json!({}));
    assert_eq!(
        undo_res["op_id"],
        json!(op_ids[4]),
        "newest active step is batch #5"
    );
    assert_eq!(undo_res["reverted"], json!(200));
    assert_counts(
        &counts(&h),
        800,
        500,
        200,
        50,
        (N - 1550) as i64,
        "undo batch #5 after restart",
    );
    let redo_res = h.ok("ops_redo_latest", json!({}));
    assert_eq!(redo_res["op_id"], json!(op_ids[4]));
    assert_counts(
        &counts(&h),
        1000,
        500,
        200,
        50,
        (N - 1750) as i64,
        "redo batch #5 after restart",
    );
    assert_eq!(walk_count(&h.lib.join("美杜莎")), 1000);
    // New_manifest separation: a late unnamed file is counted separately.
    make_image(&h.lib.join("未命名/late_new.png"), 8, 8, [9, 9, 9]);
    h.scan();
    let st = h.ok("organize_state", json!({ "roundId": null }));
    assert_eq!(
        st["round"]["total"],
        json!(N),
        "round manifest does not drift"
    );
    assert_eq!(
        st["new_since_start"],
        json!(1),
        "new file counted separately"
    );
    assert_eq!(st["counts"]["unprocessed"], json!((N - 1750) as i64));

    eprintln!(
        "[organize-6999] gen={:?} scan={:?} total={:?}",
        t_gen,
        t_scan - t_gen,
        t0.elapsed()
    );
    let _ = fs::remove_dir_all(&dir);
}
