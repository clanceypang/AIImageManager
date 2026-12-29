//! docs/13 §4–§5 backend tests: reference status + unnamed total + cluster
//! pending flags, known/unknown/uncertain review cards, persistent rejection,
//! snapshot confirm with partial success, group merge, and incremental
//! conservative snapshot maintenance (isolated harness DB + synthetic images).

mod common;

use std::fs;
use std::path::Path;

use common::{make_image, Harness};
use rusqlite::params;
use serde_json::{json, Value};

const MODEL_VERSION: &str = "w600k_r50-f32-v2";

fn color(n: usize) -> [u8; 3] {
    [
        (n % 251) as u8,
        ((n / 251) % 251) as u8,
        ((n / 63001) % 251) as u8,
    ]
}

fn make_unnamed(lib: &Path, n: usize) {
    for i in 0..n {
        make_image(
            &lib.join(format!("未命名/未命名_{:03}.png", i + 1)),
            16,
            16,
            color(i),
        );
    }
}

fn items(h: &Harness, filter: &str, limit: i64) -> Vec<Value> {
    h.ok(
        "organize_list",
        json!({
            "roundId": null,
            "filter": filter,
            "groupId": null,
            "search": null,
            "limit": limit,
            "offset": 0
        }),
    )["items"]
        .as_array()
        .unwrap()
        .clone()
}

fn seed_ai_raw(h: &Harness, item_id: i64, asset_id: i64, payload: Value) {
    let n = h
        .db()
        .execute(
            "UPDATE organize_items
             SET ai_json = ?1, ai_content_hash = content_hash, ai_model_version = ?2
             WHERE id = ?3",
            params![payload.to_string(), MODEL_VERSION, item_id],
        )
        .unwrap();
    assert_eq!(n, 1, "seeded ai for item {item_id} asset {asset_id}");
}

fn seed_ai(h: &Harness, item_id: i64, asset_id: i64, face: bool, cands: Value) {
    seed_ai_raw(
        h,
        item_id,
        asset_id,
        json!({
            "id": asset_id,
            "face": face,
            "candidates": cands,
            "status": if face { "ok" } else { "no_face" }
        }),
    );
}

fn root_id(h: &Harness) -> i64 {
    h.db()
        .query_row(
            "SELECT id FROM roots WHERE enabled = 1 ORDER BY id ASC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap()
}

fn round_id(h: &Harness) -> i64 {
    h.db()
        .query_row(
            "SELECT id FROM organize_rounds ORDER BY id DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap()
}

/// Snapshot entry for an item's current asset row.
fn asset_snap(h: &Harness, asset_id: i64) -> Value {
    let db = h.db();
    let (filename, folder, content_hash): (String, String, String) = db
        .query_row(
            "SELECT filename, folder, COALESCE(content_hash, '') FROM assets WHERE id = ?1",
            [asset_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    json!({ "filename": filename, "folder": folder, "content_hash": content_hash })
}

fn insert_organize_cluster_run(
    h: &Harness,
    round_id: i64,
    assets: Value,
    groups: Value,
    doubtful: Value,
    no_face: Value,
) {
    let rid = root_id(h);
    let params_json = json!({
        "mode": "conservative",
        "source": "organize",
        "round_id": round_id,
        "root_id": rid,
        "min_cluster_size": 2,
        "min_size": 2,
        "max_group_size": 12,
        "min_similarity": 0.70,
        "model_version": MODEL_VERSION,
    })
    .to_string();
    let processed: Vec<i64> = assets
        .as_object()
        .unwrap()
        .keys()
        .filter_map(|k| k.parse::<i64>().ok())
        .collect();
    let result = json!({
        "mode": "conservative",
        "threshold": 0.70,
        "min_size": 2,
        "max_group_size": 12,
        "groups": groups,
        "doubtful": doubtful,
        "no_face": no_face,
        "invalid": [],
        "decode_failed": [],
        "processed": processed,
        "assets": assets,
    });
    h.db()
        .execute(
            "INSERT INTO ai_runs (kind, params_json, result_json, created_at, root_id, model_version)
             VALUES ('organize_cluster', ?1, ?2, strftime('%s','now'), ?3, ?4)",
            params![params_json, result.to_string(), rid, MODEL_VERSION],
        )
        .unwrap();
}

fn classified_signature(h: &Harness) -> String {
    let db = h.db();
    let rid = root_id(h);
    let mut stmt = db
        .prepare(
            "SELECT id, folder, COALESCE(content_hash, '') FROM assets
             WHERE status = 'active' AND folder <> '未命名' AND substr(folder, 1, 1) <> '_'
               AND root_id = ?1 ORDER BY id",
        )
        .unwrap();
    let rows = stmt
        .query_map([rid], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .unwrap();
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"classified-v2\n");
    let mut count = 0usize;
    for row in rows {
        let (id, folder, hash) = row.unwrap();
        hasher.update(id.to_string().as_bytes());
        hasher.update(b"\0");
        hasher.update(folder.as_bytes());
        hasher.update(b"\0");
        hasher.update(hash.as_bytes());
        hasher.update(b"\n");
        count += 1;
    }
    hasher.update(format!("n={count}").as_bytes());
    hasher.finalize().to_hex().to_string()
}

fn write_manifest(h: &Harness, model_version: &str, signature: &str) {
    fs::write(h.dir.join("ai_reference.npz"), b"dummy").unwrap();
    let manifest = json!({
        "model_version": model_version,
        "signature": signature,
        "chars": 1,
        "images": 1,
        "skipped": 0,
        "created_at": 1,
    });
    fs::write(
        h.dir.join("ai_reference_manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
}

#[test]
fn organize_state_reference_status_and_cluster_pending() {
    let h = Harness::new("cards-state");
    make_image(&h.lib.join("Alice/a.png"), 16, 16, [1, 2, 3]);
    make_unnamed(&h.lib, 2);
    h.scan();

    // No round yet: new fields are still returned.
    // Existing ai_cluster callers omit the new optional mode/min_similarity
    // args; missing options must still deserialize (default behaviour kept).
    let cluster_default = h.ok("ai_cluster", json!({ "assetIds": [], "minClusterSize": 2 }));
    assert_eq!(cluster_default["groups"], json!([]));

    let st = h.ok("organize_state", json!({ "roundId": null }));
    assert!(st["round"].is_null(), "{st}");
    assert_eq!(st["unnamed_total"], json!(2), "{st}");
    assert_eq!(st["reference_state"], json!("missing"), "{st}");
    assert!(st["reference_message"].as_str().unwrap().contains("参照库"));
    assert_eq!(st["cluster_pending"], json!(false));

    // Ready manifest -> ready; wrong signature / model -> stale.
    let sig = classified_signature(&h);
    write_manifest(&h, MODEL_VERSION, &sig);
    let st = h.ok("organize_state", json!({ "roundId": null }));
    assert_eq!(st["reference_state"], json!("ready"), "{st}");
    assert!(st["reference_message"].is_null());

    write_manifest(&h, MODEL_VERSION, "wrong-signature");
    let st = h.ok("organize_state", json!({ "roundId": null }));
    assert_eq!(st["reference_state"], json!("stale"), "{st}");
    assert!(st["reference_message"].as_str().unwrap().contains("过期"));

    write_manifest(&h, "old-model", &sig);
    let st = h.ok("organize_state", json!({ "roundId": null }));
    assert_eq!(st["reference_state"], json!("stale"), "{st}");
    assert!(st["reference_message"].as_str().unwrap().contains("版本"));

    write_manifest(&h, MODEL_VERSION, &sig);
    let started = h.ok("organize_start", json!({}));
    assert_eq!(started["unnamed_total"], json!(2));
    assert_eq!(started["reference_state"], json!("ready"));
    assert_eq!(started["ai_pending"], json!(2));
    assert_eq!(started["cluster_pending"], json!(false));

    let list = items(&h, "unprocessed", 10);
    assert_eq!(list.len(), 2);
    for it in &list {
        seed_ai(
            &h,
            it["id"].as_i64().unwrap(),
            it["asset_id"].as_i64().unwrap(),
            true,
            json!([{ "char": "Alice", "score": 0.9 }]),
        );
    }
    let st = h.ok("organize_state", json!({ "roundId": null }));
    assert_eq!(st["ai_pending"], json!(0), "{st}");
    assert_eq!(
        st["cluster_pending"],
        json!(true),
        "fresh AI without a valid grouping snapshot needs grouping"
    );

    // A valid snapshot covering only one item still leaves the other pending.
    let rid = round_id(&h);
    let a0 = list[0]["asset_id"].as_i64().unwrap();
    let a1 = list[1]["asset_id"].as_i64().unwrap();
    let snap0 = json!({ a0.to_string(): asset_snap(&h, a0) });
    insert_organize_cluster_run(&h, rid, snap0, json!([]), json!([]), json!([a0]));
    let st = h.ok("organize_state", json!({ "roundId": null }));
    assert_eq!(st["cluster_pending"], json!(true), "{st}");

    // Snapshot covering both with zero groups / zero faces counts as processed.
    let mut snap_both = serde_json::Map::new();
    snap_both.insert(a0.to_string(), asset_snap(&h, a0));
    snap_both.insert(a1.to_string(), asset_snap(&h, a1));
    insert_organize_cluster_run(
        &h,
        rid,
        Value::Object(snap_both),
        json!([]),
        json!([]),
        json!([a0, a1]),
    );
    let st = h.ok("organize_state", json!({ "roundId": null }));
    assert_eq!(st["cluster_pending"], json!(false), "{st}");

    // Legacy face=false rows without status are re-verified (not frozen as
    // no-face): counted in ai_pending, not treated as fresh for grouping.
    let db = h.db();
    let (i1, a1) = {
        let it = &list[1];
        (it["id"].as_i64().unwrap(), it["asset_id"].as_i64().unwrap())
    };
    db.execute(
        "UPDATE organize_items SET ai_json = ?1, ai_content_hash = content_hash,
                ai_model_version = ?2 WHERE id = ?3",
        params![
            json!({ "id": a1, "face": false, "candidates": [] }).to_string(),
            MODEL_VERSION,
            i1
        ],
    )
    .unwrap();
    let st = h.ok("organize_state", json!({ "roundId": null }));
    assert_eq!(
        st["ai_pending"],
        json!(1),
        "legacy face=false rechecked: {st}"
    );

    // Decode error is surfaced as error, never as no_face.
    seed_ai_raw(
        &h,
        i1,
        a1,
        json!({
            "id": a1,
            "face": false,
            "candidates": [],
            "status": "error",
            "error": { "code": "DECODE_ERROR", "message": "图片损坏，无法解码" }
        }),
    );
    let st = h.ok("organize_state", json!({ "roundId": null }));
    assert_eq!(st["ai_pending"], json!(0), "{st}");
    let review = h.ok("organize_review", json!({ "roundId": null, "limit": 60 }));
    let err_item = review["uncertain"]
        .as_array()
        .unwrap()
        .iter()
        .find(|it| it["asset_id"] == json!(a1))
        .expect("error item in uncertain");
    assert_eq!(err_item["ai_state"], json!("error"), "{err_item}");
    assert_eq!(err_item["face"], Value::Null, "{err_item}");
    assert!(err_item["ai_error"].as_str().unwrap().contains("图片损坏"));
}

#[test]
fn organize_review_known_unknown_uncertain_and_persistent_reject() {
    let h = Harness::new("cards-review");
    make_unnamed(&h.lib, 8);
    h.scan();
    h.ok("characters_create", json!({ "name": "美杜莎" }));
    h.ok("characters_create", json!({ "name": "云韵" }));
    h.ok("organize_start", json!({}));
    let list = items(&h, "unprocessed", 20);
    assert_eq!(list.len(), 8);
    let item = |i: usize| {
        (
            list[i]["id"].as_i64().unwrap(),
            list[i]["asset_id"].as_i64().unwrap(),
        )
    };

    // 0: reliable 美杜莎; 1: reliable margin; 2: low score; 3: small margin;
    // 4: no face; 5: decode error; 6: reliable 云韵; 7: 美杜莎 top + 云韵 second.
    seed_ai(
        &h,
        item(0).0,
        item(0).1,
        true,
        json!([{ "char": "美杜莎", "score": 0.92 }]),
    );
    seed_ai(
        &h,
        item(1).0,
        item(1).1,
        true,
        json!([
            { "char": "美杜莎", "score": 0.90 },
            { "char": "云韵", "score": 0.80 }
        ]),
    );
    seed_ai(
        &h,
        item(2).0,
        item(2).1,
        true,
        json!([{ "char": "美杜莎", "score": 0.60 }]),
    );
    seed_ai(
        &h,
        item(3).0,
        item(3).1,
        true,
        json!([
            { "char": "美杜莎", "score": 0.90 },
            { "char": "云韵", "score": 0.85 }
        ]),
    );
    seed_ai(&h, item(4).0, item(4).1, false, json!([]));
    seed_ai_raw(
        &h,
        item(5).0,
        item(5).1,
        json!({
            "id": item(5).1,
            "face": false,
            "candidates": [],
            "status": "error",
            "error": { "code": "DECODE_ERROR", "message": "无法解码" }
        }),
    );
    seed_ai(
        &h,
        item(6).0,
        item(6).1,
        true,
        json!([{ "char": "云韵", "score": 0.95 }]),
    );
    seed_ai(
        &h,
        item(7).0,
        item(7).1,
        true,
        json!([
            { "char": "美杜莎", "score": 0.95 },
            { "char": "云韵", "score": 0.90 }
        ]),
    );

    let review = h.ok("organize_review", json!({ "roundId": null, "limit": 60 }));
    let known = review["known"].as_array().unwrap();
    let medusa = known
        .iter()
        .find(|k| k["char"] == json!("美杜莎"))
        .expect("美杜莎 card");
    let medusa_suggested: Vec<i64> = medusa["suggested"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["item"]["asset_id"].as_i64().unwrap())
        .collect();
    assert_eq!(
        medusa_suggested,
        vec![item(0).1, item(1).1],
        "reliable candidates sorted by score: {medusa}"
    );
    assert!(medusa["suggested"][0]["reason"].is_null());
    assert_eq!(medusa["suggested"][0]["score"], json!(0.92));
    let medusa_review: Vec<i64> = medusa["review"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["item"]["asset_id"].as_i64().unwrap())
        .collect();
    assert_eq!(
        medusa_review,
        vec![item(7).1, item(3).1, item(2).1],
        "{medusa}"
    );
    let reasons: Vec<&str> = medusa["review"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["reason"].as_str().unwrap())
        .collect();
    assert!(reasons[0].contains("差距"), "{reasons:?}");
    assert!(reasons[1].contains("差距"), "{reasons:?}");
    assert!(reasons[2].contains("阈值"), "{reasons:?}");
    let yun = known
        .iter()
        .find(|k| k["char"] == json!("云韵"))
        .expect("云韵 card");
    assert_eq!(yun["suggested"].as_array().unwrap().len(), 1);
    assert_eq!(yun["suggested"][0]["item"]["asset_id"], json!(item(6).1));

    let uncertain_ids: Vec<i64> = review["uncertain"]
        .as_array()
        .unwrap()
        .iter()
        .map(|it| it["asset_id"].as_i64().unwrap())
        .collect();
    assert!(uncertain_ids.contains(&item(4).1));
    assert!(uncertain_ids.contains(&item(5).1));
    assert!(
        !uncertain_ids.contains(&item(0).1),
        "known cards are exclusive"
    );
    let err_item = review["uncertain"]
        .as_array()
        .unwrap()
        .iter()
        .find(|it| it["asset_id"] == json!(item(5).1))
        .unwrap();
    assert_eq!(err_item["ai_state"], json!("error"));
    assert_eq!(err_item["ai_error"], json!("无法解码"));

    // --- persistent rejection with frozen snapshot fields ---
    let bad = h.ok(
        "organize_reject",
        json!({
            "roundId": null,
            "entries": [{
                "itemId": item(0).0,
                "suggestionChar": "美杜莎",
                "suggestionKey": "char:美杜莎",
                "assetId": item(1).1
            }]
        }),
    );
    assert_eq!(bad["results"][0]["outcome"], json!("failed"), "{bad}");
    let fb_count: i64 = h
        .db()
        .query_row(
            "SELECT COUNT(*) FROM ai_feedback WHERE action='rejected'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(fb_count, 0);

    let rj = h.ok(
        "organize_reject",
        json!({
            "roundId": null,
            "entries": [{
                "itemId": item(0).0,
                "suggestionChar": "美杜莎",
                "suggestionKey": "char:美杜莎",
                "assetId": item(0).1,
                "contentHash": list[0]["content_hash"],
                "state": "unprocessed"
            }]
        }),
    );
    assert_eq!(rj["results"][0]["outcome"], json!("rejected"), "{rj}");
    assert_eq!(rj["results"][0]["feedback"], json!("ok"));
    let (fb_root, fb_hash, fb_char): (i64, String, String) = h
        .db()
        .query_row(
            "SELECT root_id, content_hash, suggested_char FROM ai_feedback
             WHERE action='rejected' ORDER BY id DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(fb_root, root_id(&h));
    assert_eq!(fb_hash, list[0]["content_hash"].as_str().unwrap());
    assert_eq!(fb_char, "美杜莎");
    // Decisions are round-local; ai_feedback alone must keep the rejection.
    h.db()
        .execute("DELETE FROM organize_decisions", [])
        .unwrap();
    let review = h.ok("organize_review", json!({ "roundId": null, "limit": 60 }));
    let medusa = review["known"]
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["char"] == json!("美杜莎"))
        .unwrap();
    let ids: Vec<i64> = medusa["suggested"]
        .as_array()
        .unwrap()
        .iter()
        .chain(medusa["review"].as_array().unwrap().iter())
        .map(|c| c["item"]["asset_id"].as_i64().unwrap())
        .collect();
    assert!(
        !ids.contains(&item(0).1),
        "rejected person not recommended again"
    );
    let uncertain_ids: Vec<i64> = review["uncertain"]
        .as_array()
        .unwrap()
        .iter()
        .map(|it| it["asset_id"].as_i64().unwrap())
        .collect();
    assert!(
        uncertain_ids.contains(&item(0).1),
        "after rejecting the only candidate the item can be re-evaluated in the unknown pool"
    );

    // Rejecting 美杜莎 on item 7 reveals its next candidate 云韵 (reliable).
    let rj7 = h.ok(
        "organize_reject",
        json!({
            "roundId": null,
            "entries": [{
                "itemId": item(7).0,
                "suggestionChar": "美杜莎",
                "suggestionKey": "char:美杜莎",
                "assetId": item(7).1,
                "contentHash": list[7]["content_hash"]
            }]
        }),
    );
    assert_eq!(rj7["results"][0]["outcome"], json!("rejected"), "{rj7}");
    let review = h.ok("organize_review", json!({ "roundId": null, "limit": 60 }));
    let yun = review["known"]
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["char"] == json!("云韵"))
        .unwrap();
    let yun_ids: Vec<i64> = yun["suggested"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["item"]["asset_id"].as_i64().unwrap())
        .collect();
    assert!(
        yun_ids.contains(&item(7).1),
        "next candidate surfaces: {yun}"
    );

    // Rejecting item 2's only candidate moves it into the unknown pool.
    h.ok(
        "organize_reject",
        json!({
            "roundId": null,
            "entries": [{
                "itemId": item(2).0,
                "suggestionChar": "美杜莎",
                "assetId": item(2).1,
                "contentHash": list[2]["content_hash"]
            }]
        }),
    );
    let missing = h.ok(
        "organize_reject",
        json!({
            "roundId": null,
            "entries": [{ "itemId": item(3).0, "assetId": item(3).1 }]
        }),
    );
    assert_eq!(
        missing["results"][0]["outcome"],
        json!("failed"),
        "{missing}"
    );

    // --- conservative unknown run populates unknown/uncertain; a newer
    // default-mode run must not displace it. ---
    let rid = round_id(&h);
    let mut assets = serde_json::Map::new();
    for i in 0..8 {
        assets.insert(item(i).1.to_string(), asset_snap(&h, item(i).1));
    }
    let group_items = vec![item(0).1, item(1).1, item(2).1];
    let params_json = json!({
        "mode": "conservative",
        "source": "organize",
        "round_id": rid,
        "root_id": root_id(&h),
        "min_cluster_size": 2,
        "min_size": 2,
        "max_group_size": 12,
        "min_similarity": 0.70,
        "model_version": MODEL_VERSION,
    })
    .to_string();
    let result = json!({
        "mode": "conservative",
        "threshold": 0.70,
        "min_size": 2,
        "max_group_size": 12,
        "groups": [{ "items": group_items, "size": group_items.len(), "similarity": 0.7712 }],
        "doubtful": [item(4).1, item(5).1],
        "no_face": [item(4).1],
        "invalid": [],
        "decode_failed": [],
        "processed": assets.keys().filter_map(|k| k.parse::<i64>().ok()).collect::<Vec<_>>(),
        "assets": assets,
    });
    h.db()
        .execute(
            "INSERT INTO ai_runs (kind, params_json, result_json, created_at, root_id, model_version)
             VALUES ('organize_cluster', ?1, ?2, strftime('%s','now'), ?3, ?4)",
            params![params_json, result.to_string(), root_id(&h), MODEL_VERSION],
        )
        .unwrap();
    // 21 newer default HDBSCAN runs (mode absent) with a different grouping
    // must neither displace nor hide the valid organizing snapshot.
    for _ in 0..21 {
        h.db()
            .execute(
                "INSERT INTO ai_runs (kind, params_json, result_json, created_at, root_id, model_version)
                 VALUES ('cluster', ?1, ?2, strftime('%s','now'), ?3, ?4)",
                params![
                    json!({ "min_cluster_size": 2, "requested": 2, "fb_max": 0 }).to_string(),
                    json!({ "groups": [{ "items": [item(4).1, item(5).1], "size": 2 }], "assets": {} }).to_string(),
                    root_id(&h),
                    MODEL_VERSION
                ],
            )
            .unwrap();
    }
    // Older-round organize_cluster rows newer than the valid one are ignored
    // (no cross-round compatibility fallback).
    for _ in 0..3 {
        let wrong_round_params = json!({
            "mode": "conservative",
            "source": "organize",
            "round_id": rid + 99,
            "root_id": root_id(&h),
            "min_cluster_size": 2,
            "min_size": 2,
            "max_group_size": 12,
            "min_similarity": 0.70,
            "model_version": MODEL_VERSION,
        })
        .to_string();
        h.db()
            .execute(
                "INSERT INTO ai_runs (kind, params_json, result_json, created_at, root_id, model_version)
                 VALUES ('organize_cluster', ?1, ?2, strftime('%s','now'), ?3, ?4)",
                params![
                    wrong_round_params,
                    json!({ "mode": "conservative", "groups": [], "assets": {} }).to_string(),
                    root_id(&h),
                    MODEL_VERSION
                ],
            )
            .unwrap();
    }

    let review = h.ok("organize_review", json!({ "roundId": null, "limit": 60 }));
    let unknown = review["unknown"].as_array().unwrap();
    assert_eq!(unknown.len(), 1, "{review}");
    assert_eq!(unknown[0]["similarity"], json!(0.7712), "{unknown:?}");
    let unknown_ids: Vec<i64> = unknown[0]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|it| it["asset_id"].as_i64().unwrap())
        .collect();
    // item 1 is in known.suggested (美杜莎) -> excluded from unknown; items 0 and 2 remain.
    assert_eq!(unknown_ids, vec![item(0).1, item(2).1], "{unknown_ids:?}");
    assert!(unknown[0]["key"].as_str().unwrap().starts_with("unknown:"));
    let uncertain_ids: Vec<i64> = review["uncertain"]
        .as_array()
        .unwrap()
        .iter()
        .map(|it| it["asset_id"].as_i64().unwrap())
        .collect();
    assert!(uncertain_ids.contains(&item(4).1));
    assert!(uncertain_ids.contains(&item(5).1));
    assert!(!uncertain_ids.contains(&item(0).1));
    assert!(!uncertain_ids.contains(&item(2).1));
}

#[test]
fn organize_confirm_snapshot_validation_and_partial_success() {
    let h = Harness::new("cards-confirm");
    make_unnamed(&h.lib, 5);
    h.scan();
    h.ok("characters_create", json!({ "name": "Alice" }));
    h.ok("organize_start", json!({}));
    let list = items(&h, "unprocessed", 20);
    let item = |i: usize| {
        (
            list[i]["id"].as_i64().unwrap(),
            list[i]["asset_id"].as_i64().unwrap(),
        )
    };
    let hash = |i: usize| list[i]["content_hash"].as_str().unwrap().to_string();

    let entries = json!([
        { "itemId": item(0).0, "char": "Alice", "assetId": item(0).1, "contentHash": hash(0), "state": "unprocessed" },
        { "itemId": item(1).0, "char": "Alice", "assetId": 999999, "contentHash": hash(1), "state": "unprocessed" },
        { "itemId": item(2).0, "char": "Alice", "assetId": item(2).1, "contentHash": "deadbeef", "state": "unprocessed" },
        { "itemId": item(3).0, "char": "Alice", "assetId": item(3).1, "contentHash": hash(3), "state": "deferred" },
        { "itemId": item(4).0, "char": "Bob", "assetId": item(4).1, "contentHash": hash(4), "state": "unprocessed" }
    ]);
    let res = h.ok(
        "organize_confirm",
        json!({ "roundId": round_id(&h), "entries": entries }),
    );
    assert_eq!(res["requested"], json!(5), "{res}");
    assert_eq!(res["archived"], json!(2), "{res}");
    assert_eq!(res["failed"], json!(3), "{res}");
    assert_eq!(res["conflicts"], json!(0), "{res}");
    assert_eq!(res["partial"], json!(true), "{res}");
    let results = res["results"].as_array().unwrap();
    let outcome_of = |idx: usize| {
        results
            .iter()
            .find(|r| r["item_id"] == json!(item(idx).0))
            .unwrap()["outcome"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert_eq!(outcome_of(0), "archived");
    assert_eq!(outcome_of(4), "archived");
    for i in 1..=3 {
        assert_eq!(outcome_of(i), "failed");
        let r = results
            .iter()
            .find(|r| r["item_id"] == json!(item(i).0))
            .unwrap();
        let reason = r["reason"].as_str().unwrap();
        assert!(
            reason.contains("快照") || reason.contains("状态"),
            "snapshot reason: {reason}"
        );
    }
    // Only the two confirmed items moved; failures remain unprocessed.
    let alice = fs::read_dir(h.lib.join("Alice")).unwrap().count();
    let bob = fs::read_dir(h.lib.join("Bob")).unwrap().count();
    assert_eq!((alice, bob), (1, 1));
    assert_eq!(fs::read_dir(h.lib.join("未命名")).unwrap().count(), 3);
    let counts = h.ok("organize_state", json!({ "roundId": null }))["counts"].clone();
    assert_eq!(counts["archived"], json!(2));
    assert_eq!(counts["unprocessed"], json!(3));
    let bob_rows: i64 = h
        .db()
        .query_row(
            "SELECT COUNT(*) FROM characters WHERE name='Bob'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(bob_rows, 1, "new character metadata created for new target");

    // Partial success: one selected file disappears before confirm -> conflict,
    // the other still archives.
    fs::remove_file(h.lib.join(list[1]["rel_path"].as_str().unwrap())).unwrap();
    let res2 = h.ok(
        "organize_confirm",
        json!({
            "roundId": round_id(&h),
            "entries": [
                { "itemId": item(1).0, "char": "Alice", "assetId": item(1).1, "contentHash": hash(1) },
                { "itemId": item(2).0, "char": "Alice", "assetId": item(2).1, "contentHash": hash(2) }
            ]
        }),
    );
    assert_eq!(res2["archived"], json!(1), "{res2}");
    assert_eq!(res2["conflicts"], json!(1), "{res2}");
    assert_eq!(res2["partial"], json!(true), "{res2}");
    let outcomes: Vec<&str> = res2["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["outcome"].as_str().unwrap())
        .collect();
    assert_eq!(outcomes.len(), 2, "{res2}");
    assert!(outcomes.contains(&"conflict") && outcomes.contains(&"archived"));
    assert_eq!(fs::read_dir(h.lib.join("Alice")).unwrap().count(), 2);

    // Feedback rows only for moved items.
    let accepted: i64 = h
        .db()
        .query_row(
            "SELECT COUNT(*) FROM ai_feedback WHERE action='accepted'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(accepted, 3);
}

#[test]
fn organize_group_create_merges_locked_groups() {
    let h = Harness::new("cards-merge");
    make_unnamed(&h.lib, 4);
    h.scan();
    h.ok("organize_start", json!({}));
    let list = items(&h, "unprocessed", 20);
    let ids: Vec<i64> = list.iter().map(|i| i["id"].as_i64().unwrap()).collect();

    let ga = h.ok(
        "organize_group_create",
        json!({ "roundId": null, "itemIds": [ids[0], ids[1]], "label": "A" }),
    );
    let gb = h.ok(
        "organize_group_create",
        json!({ "roundId": null, "itemIds": [ids[2], ids[3]], "label": "B" }),
    );
    assert_eq!(ga["items"].as_array().unwrap().len(), 2);
    assert_eq!(gb["items"].as_array().unwrap().len(), 2);

    // Partial merge: one member from each group.
    let merged = h.ok(
        "organize_group_create",
        json!({ "roundId": null, "itemIds": [ids[0], ids[2]], "label": "M1" }),
    );
    assert_eq!(merged["items"].as_array().unwrap().len(), 2);
    assert!(merged["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|i| i["locked"] == json!(true) && i["state"] == json!("pending_name")));
    let groups = h.ok("organize_groups", json!({ "roundId": null }));
    let groups = groups.as_array().unwrap();
    assert_eq!(
        groups.len(),
        3,
        "source groups keep remaining members: {groups:?}"
    );
    let a = groups.iter().find(|g| g["label"] == json!("A")).unwrap();
    assert_eq!(a["items"].as_array().unwrap().len(), 1);
    assert_eq!(a["items"][0]["id"], json!(ids[1]));
    let b = groups.iter().find(|g| g["label"] == json!("B")).unwrap();
    assert_eq!(b["items"].as_array().unwrap().len(), 1);
    assert_eq!(b["items"][0]["id"], json!(ids[3]));

    // Merge all remaining members: old source groups disappear, new group has 4.
    let all = h.ok(
        "organize_group_create",
        json!({ "roundId": null, "itemIds": [ids[0], ids[1], ids[2], ids[3]], "label": "M2" }),
    );
    let gid = all["id"].as_i64().unwrap();
    assert_eq!(all["items"].as_array().unwrap().len(), 4);
    let groups = h.ok("organize_groups", json!({ "roundId": null }));
    let groups = groups.as_array().unwrap();
    assert_eq!(groups.len(), 1, "emptied source groups removed: {groups:?}");
    assert_eq!(groups[0]["id"], json!(gid));
    assert_eq!(groups[0]["items"].as_array().unwrap().len(), 4);
    let counts = h.ok("organize_state", json!({ "roundId": null }))["counts"].clone();
    assert_eq!(counts["pending_name"], json!(4));
    assert_eq!(counts["unprocessed"], json!(0));
}

#[test]
fn organize_run_ai_incremental_snapshot_without_sidecar() {
    let h = Harness::new("cards-snapshot");
    make_unnamed(&h.lib, 2);
    h.scan();
    h.ok("characters_create", json!({ "name": "Alice" }));
    h.ok("organize_start", json!({}));
    let list = items(&h, "unprocessed", 20);
    let (i0, a0) = (
        list[0]["id"].as_i64().unwrap(),
        list[0]["asset_id"].as_i64().unwrap(),
    );
    let (i1, a1) = (
        list[1]["id"].as_i64().unwrap(),
        list[1]["asset_id"].as_i64().unwrap(),
    );
    for (iid, aid) in [(i0, a0), (i1, a1)] {
        seed_ai(
            &h,
            iid,
            aid,
            true,
            json!([{ "char": "Alice", "score": 0.9 }]),
        );
    }
    let rid = round_id(&h);

    // Previous valid snapshot covers only item 0 (zero groups / zero faces).
    let mut snap = serde_json::Map::new();
    snap.insert(a0.to_string(), asset_snap(&h, a0));
    insert_organize_cluster_run(
        &h,
        rid,
        Value::Object(snap),
        json!([]),
        json!([]),
        json!([a0]),
    );
    let st = h.ok("organize_state", json!({ "roundId": null }));
    assert_eq!(st["ai_pending"], json!(0), "{st}");
    assert_eq!(st["cluster_pending"], json!(true), "{st}");

    // No AI work left; organize_run_ai fills the missing grouping incrementally
    // (one uncovered item -> no sidecar needed) and covers both assets.
    let res = h.ok(
        "organize_run_ai",
        json!({ "roundId": rid, "batchSize": 20 }),
    );
    assert_eq!(res["processed"], json!(0), "{res}");
    assert_eq!(res["remaining"], json!(0), "{res}");
    assert_eq!(res["cancelled"], json!(false), "{res}");
    assert_eq!(res["cluster_updated"], json!(true), "{res}");
    assert!(res["cluster_error"].is_null(), "{res}");
    let st = h.ok("organize_state", json!({ "roundId": null }));
    assert_eq!(st["cluster_pending"], json!(false), "{st}");

    let runs: i64 = h
        .db()
        .query_row(
            "SELECT COUNT(*) FROM ai_runs WHERE kind='organize_cluster'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(runs, 2, "previous snapshot row preserved, new row added");
    let (result_json, params_json): (String, String) = h
        .db()
        .query_row(
            "SELECT result_json, params_json FROM ai_runs WHERE kind='organize_cluster'
             ORDER BY id DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    let result: Value = serde_json::from_str(&result_json).unwrap();
    let processed: Vec<i64> = result["processed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_i64().unwrap())
        .collect();
    assert_eq!(processed, vec![a0, a1]);
    assert_eq!(result["groups"], json!([]));
    let no_face: Vec<i64> = result["no_face"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_i64().unwrap())
        .collect();
    assert!(
        no_face.contains(&a0),
        "previous status list preserved: {result}"
    );
    let params: Value = serde_json::from_str(&params_json).unwrap();
    assert_eq!(
        params["max_group_size"],
        json!(12),
        "small-group cap recorded"
    );
    assert_eq!(params["min_similarity"], json!(0.70));
    assert_eq!(params["mode"], json!("conservative"));

    // Already covered: a further call does no work and saves no new run.
    let res = h.ok(
        "organize_run_ai",
        json!({ "roundId": rid, "batchSize": 20 }),
    );
    assert_eq!(res["processed"], json!(0), "{res}");
    assert_eq!(res["remaining"], json!(0), "{res}");
    assert_eq!(res["cluster_updated"], json!(false), "{res}");
    let runs2: i64 = h
        .db()
        .query_row(
            "SELECT COUNT(*) FROM ai_runs WHERE kind='organize_cluster'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(runs2, 2);

    // Snapshot invalidated by a content-hash change (asset + item + AI hash
    // stay consistent with each other, but differ from the snapshot) ->
    // cluster pending again.
    h.db()
        .execute(
            "UPDATE assets SET content_hash = 'changed' WHERE id = ?1",
            [a1],
        )
        .unwrap();
    h.db()
        .execute(
            "UPDATE organize_items SET content_hash = 'changed', ai_content_hash = 'changed' WHERE id = ?1",
            [i1],
        )
        .unwrap();
    let st = h.ok("organize_state", json!({ "roundId": null }));
    assert_eq!(st["cluster_pending"], json!(true), "{st}");
}

/// End-to-end incremental conservative grouping through the real sidecar
/// message entry (`main.py` `cluster` with `incremental`), using a temporary
/// embedding cache so no real images/models inference is needed beyond model
/// loading. Opt-in by environment availability (sidecar venv + models).
#[test]
fn organize_run_ai_incremental_through_sidecar_cache() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let sidecar = manifest.join("..").join("sidecar");
    let py = sidecar.join(".venv/Scripts/python.exe");
    let script = sidecar.join("ai_sidecar/main.py");
    let models = std::env::var("AIMP_E2E_MODELS")
        .map(std::path::PathBuf::from)
        .unwrap_or_default();
    if !py.exists()
        || !script.exists()
        || !models.join("face_detect_best_s.onnx").exists()
        || !models.join("insight_w600k_r50.onnx").exists()
    {
        eprintln!("[skip] sidecar venv or face models unavailable");
        return;
    }
    std::env::set_var("AIMP_SIDECAR", &sidecar);
    std::env::set_var("AIMP_MODELS", &models);

    let h = Harness::new("cards-sidecar-inc");
    make_unnamed(&h.lib, 4);
    h.scan();
    h.ok("organize_start", json!({}));
    let list = items(&h, "unprocessed", 20);
    let (i, a): (Vec<i64>, Vec<i64>) = (
        list.iter().map(|x| x["id"].as_i64().unwrap()).collect(),
        list.iter()
            .map(|x| x["asset_id"].as_i64().unwrap())
            .collect(),
    );
    let hashes: Vec<String> = list
        .iter()
        .map(|x| x["content_hash"].as_str().unwrap().to_string())
        .collect();
    for k in 0..4 {
        seed_ai(
            &h,
            i[k],
            a[k],
            true,
            json!([{ "char": "Alice", "score": 0.9 }]),
        );
    }
    // Temp embedding cache: a0/a1/a2 near [1,0,...], a3 orthogonal.
    let mut base = vec![0.0f32; 512];
    base[0] = 1.0;
    let near = |eps: f32| -> Vec<f32> {
        let mut v = base.clone();
        v[1] = eps;
        let n = (v.iter().map(|x| x * x).sum::<f32>()).sqrt();
        v.iter().map(|x| x / n).collect()
    };
    let vecs = [base.clone(), near(0.05), near(0.10), {
        let mut v = vec![0.0f32; 512];
        v[1] = 1.0;
        v
    }];
    let cache = rusqlite::Connection::open(h.dir.join("ai_embeddings.sqlite")).unwrap();
    cache
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS embed_cache (
                cache_key TEXT NOT NULL,
                model_version TEXT NOT NULL,
                dim INTEGER NOT NULL,
                embedding BLOB,
                updated_at INTEGER NOT NULL,
                kind TEXT,
                PRIMARY KEY (cache_key, model_version));",
        )
        .unwrap();
    for k in 0..4 {
        let bytes: Vec<u8> = vecs[k].iter().flat_map(|f| f.to_le_bytes()).collect();
        cache
            .execute(
                "INSERT OR REPLACE INTO embed_cache
                    (cache_key, model_version, dim, embedding, updated_at, kind)
                 VALUES (?1, ?2, 512, ?3, strftime('%s','now'), 'face')",
                params![hashes[k], MODEL_VERSION, bytes],
            )
            .unwrap();
    }
    drop(cache);

    // Previous cumulative snapshot: group [a0, a1]; a2/a3 still uncovered.
    let rid = round_id(&h);
    let mut assets = serde_json::Map::new();
    assets.insert(a[0].to_string(), asset_snap(&h, a[0]));
    assets.insert(a[1].to_string(), asset_snap(&h, a[1]));
    insert_organize_cluster_run(
        &h,
        rid,
        Value::Object(assets),
        json!([{ "items": [a[0], a[1]], "size": 2, "similarity": 0.99 }]),
        json!([]),
        json!([]),
    );
    let st = h.ok("organize_state", json!({ "roundId": null }));
    assert_eq!(st["cluster_pending"], json!(true), "{st}");

    // Batch-empty path: clusters uncovered [a2, a3] against previous group via
    // sidecar incremental; a2 joins the group across batches, a3 is doubtful.
    let res = h.ok(
        "organize_run_ai",
        json!({ "roundId": rid, "batchSize": 20 }),
    );
    assert_eq!(res["processed"], json!(0), "{res}");
    assert_eq!(res["remaining"], json!(0), "{res}");
    assert_eq!(res["cluster_updated"], json!(true), "{res}");
    assert!(res["cluster_error"].is_null(), "{res}");
    let (result_json,): (String,) = h
        .db()
        .query_row(
            "SELECT result_json FROM ai_runs WHERE kind='organize_cluster'
             ORDER BY id DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?,)),
        )
        .unwrap();
    let result: Value = serde_json::from_str(&result_json).unwrap();
    let groups = result["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 1, "{result}");
    let mut members: Vec<i64> = groups[0]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_i64().unwrap())
        .collect();
    members.sort_unstable();
    let mut expect = vec![a[0], a[1], a[2]];
    expect.sort_unstable();
    assert_eq!(members, expect, "cross-batch attach: {result}");
    let doubtful: Vec<i64> = result["doubtful"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_i64().unwrap())
        .collect();
    assert_eq!(doubtful, vec![a[3]], "{result}");
    let processed: Vec<i64> = result["processed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_i64().unwrap())
        .collect();
    assert_eq!(processed.len(), 4, "{result}");
    let st = h.ok("organize_state", json!({ "roundId": null }));
    assert_eq!(st["cluster_pending"], json!(false), "{st}");
}

#[test]
fn organize_group_suggestions_use_daily_snapshot_and_add_confirmed() {
    let h = Harness::new("cards-suggest");
    make_unnamed(&h.lib, 3);
    h.scan();
    h.ok("characters_create", json!({ "name": "Alice" }));
    h.ok("characters_create", json!({ "name": "Bob" }));
    h.ok("organize_start", json!({}));
    let list = items(&h, "unprocessed", 20);
    let item = |k: usize| {
        (
            list[k]["id"].as_i64().unwrap(),
            list[k]["asset_id"].as_i64().unwrap(),
        )
    };
    // Locked pending group with items 0 and 1.
    let g = h.ok(
        "organize_group_create",
        json!({ "roundId": null, "itemIds": [item(0).0, item(1).0], "label": "待命名" }),
    );
    let gid = g["id"].as_i64().unwrap();
    seed_ai(
        &h,
        item(0).0,
        item(0).1,
        true,
        json!([{ "char": "Alice", "score": 0.9 }]),
    );
    seed_ai(
        &h,
        item(1).0,
        item(1).1,
        true,
        json!([{ "char": "Alice", "score": 0.9 }]),
    );
    // Item 2 has a different AI candidate; only the grouping snapshot links it.
    seed_ai(
        &h,
        item(2).0,
        item(2).1,
        true,
        json!([{ "char": "Bob", "score": 0.95 }]),
    );
    let rid = round_id(&h);
    let mut assets = serde_json::Map::new();
    for k in 0..3 {
        assets.insert(item(k).1.to_string(), asset_snap(&h, item(k).1));
    }
    insert_organize_cluster_run(
        &h,
        rid,
        Value::Object(assets),
        json!([{ "items": [item(0).1, item(1).1, item(2).1], "size": 3, "similarity": 0.81 }]),
        json!([]),
        json!([]),
    );
    let sugg = h.ok("organize_group_suggestions", json!({ "groupId": gid }));
    let sugg_ids: Vec<i64> = sugg
        .as_array()
        .unwrap()
        .iter()
        .map(|it| it["id"].as_i64().unwrap())
        .collect();
    assert_eq!(
        sugg_ids,
        vec![item(2).0],
        "snapshot keeps locked members: {sugg}"
    );
    // Nothing changed before user confirmation.
    assert_eq!(
        h.ok("organize_groups", json!({ "roundId": null }))[0]["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let added = h.ok(
        "organize_group_add",
        json!({ "groupId": gid, "itemIds": [item(2).0] }),
    );
    assert_eq!(added["items"].as_array().unwrap().len(), 3);
    assert!(added["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|it| it["locked"] == json!(true)));
}

#[test]
fn organize_review_enforces_045_floor_and_releases_low_scores_to_unknown_groups() {
    let h = Harness::new("cards-review-floor");
    make_image(&h.lib.join("美杜莎/ref.png"), 16, 16, [1, 1, 1]);
    make_unnamed(&h.lib, 5);
    h.scan();
    h.ok("organize_start", json!({}));
    let list = items(&h, "unprocessed", 20);
    let item = |k: usize| {
        (
            list[k]["id"].as_i64().unwrap(),
            list[k]["asset_id"].as_i64().unwrap(),
        )
    };
    // 0: high score >= 0.70 with margin >= 0.08 -> suggested
    seed_ai(
        &h,
        item(0).0,
        item(0).1,
        true,
        json!([{ "char": "美杜莎", "score": 0.78 }, { "char": "云韵", "score": 0.55 }]),
    );
    // 1: medium score at 0.45 boundary -> review
    seed_ai(
        &h,
        item(1).0,
        item(1).1,
        true,
        json!([{ "char": "美杜莎", "score": 0.45 }]),
    );
    // 2 & 3: low scores < 0.45 -> released from known_map into unknown_pool and grouped!
    seed_ai(
        &h,
        item(2).0,
        item(2).1,
        true,
        json!([{ "char": "美杜莎", "score": 0.44 }]),
    );
    seed_ai(
        &h,
        item(3).0,
        item(3).1,
        true,
        json!([{ "char": "美杜莎", "score": 0.28 }]),
    );
    // 4: low score < 0.45 and ungrouped -> uncertain
    seed_ai(
        &h,
        item(4).0,
        item(4).1,
        true,
        json!([{ "char": "美杜莎", "score": 0.31 }]),
    );

    let rid = round_id(&h);
    let mut snap_assets = serde_json::Map::new();
    for k in 0..5 {
        snap_assets.insert(item(k).1.to_string(), asset_snap(&h, item(k).1));
    }
    insert_organize_cluster_run(
        &h,
        rid,
        Value::Object(snap_assets),
        json!([{ "items": [item(2).1, item(3).1], "size": 2, "similarity": 0.86 }]),
        json!([item(4).1]),
        json!([]),
    );

    let review = h.ok("organize_review", json!({ "roundId": null, "limit": 60 }));
    let known = review["known"].as_array().unwrap();
    assert_eq!(known.len(), 1, "{review}");
    assert_eq!(known[0]["char"], json!("美杜莎"));
    let sug: Vec<i64> = known[0]["suggested"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["item"]["asset_id"].as_i64().unwrap())
        .collect();
    let rev: Vec<i64> = known[0]["review"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["item"]["asset_id"].as_i64().unwrap())
        .collect();
    assert_eq!(sug, vec![item(0).1], "high score goes to suggested");
    assert_eq!(rev, vec![item(1).1], "0.45 boundary goes to review");

    let unknown = review["unknown"].as_array().unwrap();
    assert_eq!(
        unknown.len(),
        1,
        "low-score pair released into unknown group: {review}"
    );
    let mut unk_ids: Vec<i64> = unknown[0]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|it| it["asset_id"].as_i64().unwrap())
        .collect();
    unk_ids.sort_unstable();
    let mut expected_unk = vec![item(2).1, item(3).1];
    expected_unk.sort_unstable();
    assert_eq!(unk_ids, expected_unk);

    let unc_ids: Vec<i64> = review["uncertain"]
        .as_array()
        .unwrap()
        .iter()
        .map(|it| it["asset_id"].as_i64().unwrap())
        .collect();
    assert_eq!(
        unc_ids,
        vec![item(4).1],
        "ungrouped low-score goes to uncertain"
    );
}

#[test]
fn ai_cluster_and_latest_runs_strictly_exclude_assigned_character_photos() {
    let h = Harness::new("cluster-unnamed-only");
    make_image(&h.lib.join("Alice/a1.png"), 16, 16, [10, 20, 30]);
    make_image(&h.lib.join("Alice/a2.png"), 16, 16, [11, 21, 31]);
    make_image(&h.lib.join("未命名/u1.png"), 16, 16, [40, 50, 60]);
    make_image(&h.lib.join("未命名/u2.png"), 16, 16, [41, 51, 61]);
    h.scan();
    let a1 = h.asset_id("Alice", "a1.png");
    let a2 = h.asset_id("Alice", "a2.png");
    let u1 = h.asset_id("未命名", "u1.png");
    let u2 = h.asset_id("未命名", "u2.png");

    // Passing only assigned-character assets to ai_cluster (default or conservative)
    // must exclude them at the SQL layer and return zero groups / zero assets.
    let res_default = h.ok(
        "ai_cluster",
        json!({ "assetIds": [a1, a2], "minClusterSize": 2 }),
    );
    assert_eq!(res_default["groups"], json!([]), "{res_default}");
    assert_eq!(res_default["assets"], json!({}), "{res_default}");

    let res_cons = h.ok(
        "ai_cluster",
        json!({ "assetIds": [a1, a2], "minClusterSize": 2, "mode": "conservative" }),
    );
    assert_eq!(res_cons["groups"], json!([]), "{res_cons}");
    assert_eq!(res_cons["assets"], json!({}), "{res_cons}");

    // Even a historical persisted cluster run containing assigned-character photos
    // must strip them during `ai_latest_runs` restoration.
    let mut assets = serde_json::Map::new();
    for id in [a1, a2, u1, u2] {
        assets.insert(id.to_string(), asset_snap(&h, id));
    }
    let result = json!({
        "groups": [
            { "items": [a1, a2], "size": 2 },
            { "items": [a1, u1, u2], "size": 3 }
        ],
        "assets": assets,
        "doubtful": [a1, u1],
        "no_face": [a2],
        "decode_failed": []
    });
    h.db()
        .execute(
            "INSERT INTO ai_runs (kind, params_json, result_json, created_at, root_id, model_version)
             VALUES ('cluster', ?1, ?2, strftime('%s','now'), ?3, ?4)",
            params![
                json!({ "min_cluster_size": 2, "requested": 4, "fb_max": 0 }).to_string(),
                result.to_string(),
                root_id(&h),
                MODEL_VERSION
            ],
        )
        .unwrap();
    let latest = h.ok("ai_latest_runs", json!({}));
    let cluster = &latest["cluster"];
    let groups = cluster["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 1, "assigned-only group dropped: {cluster}");
    let mut kept: Vec<i64> = groups[0]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_i64().unwrap())
        .collect();
    kept.sort_unstable();
    assert_eq!(kept, vec![u1.min(u2), u1.max(u2)]);
    let restored_assets = cluster["assets"].as_object().unwrap();
    assert!(!restored_assets.contains_key(&a1.to_string()));
    assert!(!restored_assets.contains_key(&a2.to_string()));
    assert_eq!(cluster["no_face"], json!([]));
    assert_eq!(cluster["doubtful"], json!([u1]));
}

#[test]
fn reference_decoupling_missing_sets_cluster_pending_and_stale_remains_usable() {
    let h = Harness::new("cards-ref-decouple");
    make_image(&h.lib.join("Alice/a.png"), 16, 16, [1, 2, 3]);
    make_unnamed(&h.lib, 2);
    h.scan();

    // Missing reference: usable=false; after organize_start, ai_pending=0 and cluster_pending=true
    // so smart organize can run similar-face grouping without blocking on reference build.
    let started = h.ok("organize_start", json!({}));
    assert_eq!(started["reference_state"], json!("missing"), "{started}");
    assert_eq!(started["reference_usable"], json!(false), "{started}");
    assert_eq!(started["ai_pending"], json!(0), "{started}");
    assert_eq!(started["cluster_pending"], json!(true), "{started}");

    // Stale legacy reference (same model, outdated signature): usable=true!
    write_manifest(&h, MODEL_VERSION, "outdated-sig");
    let st = h.ok("organize_state", json!({ "roundId": null }));
    assert_eq!(st["reference_state"], json!("stale"), "{st}");
    assert_eq!(st["reference_usable"], json!(true), "{st}");
    assert_eq!(st["ai_pending"], json!(2), "{st}");

    // Stale with wrong model version: usable=false!
    write_manifest(&h, "old-model-v1", "outdated-sig");
    let st_old = h.ok("organize_state", json!({ "roundId": null }));
    assert_eq!(st_old["reference_state"], json!("stale"), "{st_old}");
    assert_eq!(st_old["reference_usable"], json!(false), "{st_old}");
    assert_eq!(st_old["ai_pending"], json!(0), "{st_old}");
    assert_eq!(st_old["cluster_pending"], json!(true), "{st_old}");
}
