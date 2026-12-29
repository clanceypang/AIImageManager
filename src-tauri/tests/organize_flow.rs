//! P1 organizing workbench tests: fixed round manifest, five exclusive
//! states, batch confirm with per-item results, feedback failure/retry,
//! pending-name groups, defer/undefer, conflict retry, reject/exclude,
//! `_aim_public_docs` persistence + restore (including same-name swap / duplicate copy
//! ambiguity / cross-library rejection), and docs write failure retry.

mod common;

use std::fs;
use std::path::Path;

use common::{make_image, Harness};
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
            24,
            24,
            color(i),
        );
    }
}

fn item_ids(h: &Harness, filter: &str, limit: i64) -> Vec<i64> {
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
        .iter()
        .map(|it| it["id"].as_i64().unwrap())
        .collect()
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

fn seed_ai(h: &Harness, item_id: i64, asset_id: i64, face: bool, cands: Value) {
    let payload = json!({ "id": asset_id, "face": face, "candidates": cands });
    let n = h
        .db()
        .execute(
            "UPDATE organize_items
             SET ai_json = ?1, ai_content_hash = content_hash, ai_model_version = ?2
             WHERE id = ?3",
            rusqlite::params![payload.to_string(), MODEL_VERSION, item_id],
        )
        .unwrap();
    assert_eq!(n, 1, "seeded ai for item {item_id}");
}

fn counts(h: &Harness) -> Value {
    h.ok("organize_state", json!({ "roundId": null }))["counts"].clone()
}

fn assert_sum_24(c: &Value) {
    let sum = [
        "archived",
        "pending_name",
        "deferred",
        "conflict",
        "unprocessed",
    ]
    .iter()
    .map(|k| c[*k].as_i64().unwrap())
    .sum::<i64>();
    assert_eq!(sum, 24, "five states must sum to the round total: {c}");
}

#[test]
fn organize_round_batch_confirm_conflicts_feedback_and_undo() {
    let h = Harness::new("organize-core");
    make_unnamed(&h.lib, 24);
    h.scan();
    h.ok("characters_create", json!({ "name": "美杜莎" }));
    h.ok("characters_create", json!({ "name": "云韵" }));

    // --- start: fixed manifest of 24 ---
    let state = h.ok("organize_start", json!({}));
    assert_eq!(state["round"]["total"], json!(24));
    assert_eq!(state["counts"]["unprocessed"], json!(24));
    assert_eq!(state["reviewed"], json!(0));
    let items_unprocessed = items(&h, "unprocessed", 100);
    assert_eq!(items_unprocessed.len(), 24);

    // --- seed AI: first 20 items suggest 美杜莎 with high confidence ---
    let mut seeded: Vec<(i64, i64)> = Vec::new(); // (item_id, asset_id)
    for (idx, it) in items_unprocessed.iter().take(20).enumerate() {
        let item_id = it["id"].as_i64().unwrap();
        let asset_id = it["asset_id"].as_i64().unwrap();
        seed_ai(
            &h,
            item_id,
            asset_id,
            true,
            json!([{ "char": "美杜莎", "score": 0.9 - idx as f64 * 0.001 }]),
        );
        seeded.push((item_id, asset_id));
    }

    let review = h.ok("organize_review", json!({ "roundId": null, "limit": 60 }));
    let groups = review["groups"].as_array().unwrap();
    let candidate_group = groups
        .iter()
        .find(|g| g["source"] == json!("candidate") && g["suggested_char"] == json!("美杜莎"))
        .expect("candidate-consistent group");
    assert_eq!(candidate_group["items"].as_array().unwrap().len(), 20);
    assert_eq!(review["manual"].as_array().unwrap().len(), 4);

    // --- 2 of 20 files disappear before confirm: 18 archive, 2 conflict ---
    let file_of = |idx: usize| -> String {
        let it = &items_unprocessed
            .iter()
            .find(|x| x["id"] == json!(seeded[idx].0))
            .unwrap();
        it["rel_path"].as_str().unwrap().to_string()
    };
    fs::remove_file(h.lib.join(file_of(0))).unwrap();
    fs::remove_file(h.lib.join(file_of(1))).unwrap();

    let entries: Vec<Value> = seeded
        .iter()
        .map(|(item_id, _)| {
            json!({
                "itemId": item_id,
                "char": "美杜莎",
                "suggested": "美杜莎",
                "score": 0.9
            })
        })
        .collect();
    let confirm = h.ok(
        "organize_confirm",
        json!({ "roundId": null, "entries": entries }),
    );
    assert_eq!(confirm["archived"], json!(18), "{confirm}");
    assert_eq!(confirm["conflicts"], json!(2), "{confirm}");
    assert_eq!(confirm["feedback_failed"], json!(0), "{confirm}");
    let op_id = confirm["op_id"].as_str().unwrap().to_string();
    let results = confirm["results"].as_array().unwrap();
    assert_eq!(results.len(), 20);
    assert_eq!(
        results
            .iter()
            .filter(|r| r["outcome"] == json!("archived"))
            .count(),
        18
    );
    let conflicts: Vec<&Value> = results
        .iter()
        .filter(|r| r["outcome"] == json!("conflict"))
        .collect();
    assert_eq!(conflicts.len(), 2);
    for c in &conflicts {
        assert!(
            c["reason"].as_str().unwrap().contains("缺失")
                || c["reason"].as_str().unwrap().contains("文件")
        );
    }
    // Only actually archived images received accepted feedback.
    let accepted: i64 = h
        .db()
        .query_row(
            "SELECT COUNT(*) FROM ai_feedback WHERE action = 'accepted'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(accepted, 18, "feedback only for archived images");
    // 18 files in the character folder, 2 still conflict items.
    let moved_files = walk_files(&h.lib.join("美杜莎")).len();
    assert_eq!(moved_files, 18, "18 archived files moved");
    let c = counts(&h);
    assert_eq!(c["archived"], json!(18));
    assert_eq!(c["conflict"], json!(2));
    assert_eq!(c["unprocessed"], json!(4));
    assert_sum_24(&c);
    let st = h.ok("organize_state", json!({ "roundId": null }));
    assert_eq!(
        st["reviewed"],
        json!(18),
        "reviewed counts real human reviews"
    );

    // --- undo the batch: state/counts revert, decisions remain review history ---
    assert_eq!(h.ok("ops_undo", json!({ "opId": op_id })), json!(18));
    assert_eq!(walk_files(&h.lib.join("美杜莎")).len(), 0);
    assert_eq!(walk_files(&h.lib.join("未命名")).len(), 22);
    let c = counts(&h);
    assert_eq!(c["archived"], json!(0), "{c}");
    assert_eq!(c["conflict"], json!(2), "{c}");
    assert_eq!(c["unprocessed"], json!(22), "{c}");
    assert_sum_24(&c);
    let st = h.ok("organize_state", json!({ "roundId": null }));
    assert_eq!(
        st["reviewed"],
        json!(18),
        "undo does not erase review records"
    );

    // --- restore the 2 missing files + rescan -> conflicts resolve to 待审 ---
    make_image(&h.lib.join(file_of(0)), 24, 24, color(0));
    make_image(&h.lib.join(file_of(1)), 24, 24, color(1));
    h.scan();
    let c = counts(&h);
    assert_eq!(c["conflict"], json!(0), "{c}");
    assert_eq!(c["unprocessed"], json!(24), "{c}");

    // --- defer / undefer ---
    let un = item_ids(&h, "unprocessed", 100);
    let defer_ids = un[2..5].to_vec();
    let r = h.ok(
        "organize_defer",
        json!({ "roundId": null, "itemIds": defer_ids }),
    );
    assert!(r["docs_error"].is_null(), "{r}");
    let c = counts(&h);
    assert_eq!(c["deferred"], json!(3), "{c}");
    assert_eq!(c["unprocessed"], json!(21), "{c}");
    // Deferred items are not in the review queue.
    let review = h.ok("organize_review", json!({ "roundId": null, "limit": 60 }));
    let shown_ids: Vec<i64> = review["groups"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|g| g["items"].as_array().unwrap().iter())
        .chain(review["manual"].as_array().unwrap().iter())
        .map(|it| it["id"].as_i64().unwrap())
        .collect();
    assert!(defer_ids.iter().all(|id| !shown_ids.contains(id)));
    h.ok(
        "organize_undefer",
        json!({ "roundId": null, "itemIds": [defer_ids[0]] }),
    );
    let c = counts(&h);
    assert_eq!(c["deferred"], json!(2), "{c}");
    h.ok(
        "organize_undefer",
        json!({ "roundId": null, "itemIds": [defer_ids[1], defer_ids[2]] }),
    );
    assert_eq!(counts(&h)["deferred"], json!(0));

    // --- reject write failure keeps the item retryable and is visible ---
    let rejected_item = seeded[0].0;
    h.db()
        .execute_batch(
            "CREATE TRIGGER fail_feedback BEFORE INSERT ON ai_feedback \
             BEGIN SELECT RAISE(ABORT, 'injected feedback failure'); END;",
        )
        .unwrap();
    let fail = h.ok(
        "organize_reject",
        json!({
            "roundId": null,
            "entries": [{ "itemId": rejected_item, "suggestionChar": "美杜莎", "suggestionKey": "char:美杜莎" }]
        }),
    );
    assert_eq!(fail["results"][0]["outcome"], json!("failed"), "{fail}");
    assert_eq!(fail["results"][0]["feedback"], json!("failed"), "{fail}");
    assert!(fail["results"][0]["reason"]
        .as_str()
        .unwrap()
        .contains("可重试"));
    let dec_count: i64 = h
        .db()
        .query_row(
            "SELECT COUNT(*) FROM organize_decisions WHERE action = 'rejected'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(dec_count, 0, "failed reject must roll back the decision");
    assert_eq!(counts(&h)["unprocessed"], json!(24));
    h.db().execute_batch("DROP TRIGGER fail_feedback;").unwrap();

    let ok = h.ok(
        "organize_reject",
        json!({
            "roundId": null,
            "entries": [{ "itemId": rejected_item, "suggestionChar": "美杜莎", "suggestionKey": "char:美杜莎" }]
        }),
    );
    assert_eq!(ok["results"][0]["outcome"], json!("rejected"), "{ok}");
    // Rejected suggestion no longer occupies the queue top, but the image is
    // still unprocessed and manually reviewable.
    let review = h.ok("organize_review", json!({ "roundId": null, "limit": 60 }));
    let cand_group = review["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["source"] == json!("candidate") && g["suggested_char"] == json!("美杜莎"))
        .expect("candidate group for remaining 19");
    assert_eq!(cand_group["items"].as_array().unwrap().len(), 19);
    assert!(review["groups"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|g| g["items"].as_array().unwrap().iter())
        .all(|it| it["id"] != json!(rejected_item)));
    assert!(review["manual"]
        .as_array()
        .unwrap()
        .iter()
        .any(|it| it["id"] == json!(rejected_item)
            && it["ai_state"] == json!("ok")
            && it["candidates"].as_array().unwrap().is_empty()));
    assert_eq!(
        counts(&h)["unprocessed"],
        json!(24),
        "reject neither archives nor defers"
    );

    // --- move succeeds but feedback write fails -> separate report + retry ---
    let two: Vec<i64> = seeded[2..4].iter().map(|(i, _)| *i).collect();
    h.db()
        .execute_batch(
            "CREATE TRIGGER fail_feedback2 BEFORE INSERT ON ai_feedback \
             BEGIN SELECT RAISE(ABORT, 'injected feedback failure 2'); END;",
        )
        .unwrap();
    let confirm2 = h.ok(
        "organize_confirm",
        json!({
            "roundId": null,
            "entries": two.iter().map(|id| json!({ "itemId": id, "char": "云韵", "suggested": "美杜莎" })).collect::<Vec<_>>()
        }),
    );
    assert_eq!(confirm2["archived"], json!(2), "{confirm2}");
    assert_eq!(confirm2["feedback_failed"], json!(2), "{confirm2}");
    let op2 = confirm2["op_id"].as_str().unwrap().to_string();
    assert_eq!(walk_files(&h.lib.join("云韵")).len(), 2);
    let st = h.ok("organize_state", json!({ "roundId": null }));
    assert_eq!(st["feedback_pending"], json!(2));
    assert_eq!(st["counts"]["archived"], json!(2));
    let dir_before = sorted_files(&h.lib);
    let paths_before: Vec<String> = two
        .iter()
        .map(|item_id| {
            let rel: String = h
                .db()
                .query_row(
                    "SELECT a.rel_path FROM organize_items i JOIN assets a ON a.id = i.asset_id WHERE i.id = ?1",
                    [item_id],
                    |r| r.get(0),
                )
                .unwrap();
            rel
        })
        .collect();
    h.db()
        .execute_batch("DROP TRIGGER fail_feedback2;")
        .unwrap();
    let retry = h.ok("organize_retry_feedback", json!({}));
    assert_eq!(retry["repaired"], json!(2), "{retry}");
    assert_eq!(retry["failed"], json!(0), "{retry}");
    let st = h.ok("organize_state", json!({ "roundId": null }));
    assert_eq!(st["feedback_pending"], json!(0));
    assert_eq!(st["counts"]["archived"], json!(2));
    // Retry never moves files again.
    assert_eq!(sorted_files(&h.lib), dir_before);
    for item_id in &two {
        let rel: String = h
            .db()
            .query_row(
                "SELECT a.rel_path FROM organize_items i JOIN assets a ON a.id = i.asset_id WHERE i.id = ?1",
                [item_id],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            paths_before.contains(&rel),
            "archived path unchanged: {rel}"
        );
    }
    let fb_for_yun: i64 = h
        .db()
        .query_row(
            "SELECT COUNT(*) FROM ai_feedback WHERE accepted_char = '云韵' AND action = 'corrected'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(fb_for_yun, 2, "retry writes the accepted feedback once");
    // reviewed is deduped by asset: 18 (batch1) + 1 rejected + (two assets
    // were already counted in batch1) = 19.
    let st = h.ok("organize_state", json!({ "roundId": null }));
    assert_eq!(st["reviewed"], json!(19), "reviewed deduped by asset");
    let _ = op2;
    h.cleanup();
}

fn walk_files(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if let Ok(rd) = fs::read_dir(&dir) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p
                    .file_name()
                    .map(|n| !n.to_string_lossy().starts_with('.'))
                    .unwrap_or(true)
                {
                    out.push(p.to_string_lossy().to_string());
                }
            }
        }
    }
    out
}

fn sorted_files(root: &Path) -> Vec<String> {
    let mut v = walk_files(root);
    v.sort();
    v
}

fn copy_tree(src: &Path, dst: &Path, skip_docs: bool) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap().flatten() {
        let name = entry.file_name();
        if skip_docs && name == "_aim_public_docs" {
            continue;
        }
        let from = entry.path();
        let to = dst.join(&name);
        if from.is_dir() {
            copy_tree(&from, &to, skip_docs);
        } else {
            fs::copy(&from, &to).unwrap();
        }
    }
}

fn fresh_library(name: &str) -> Harness {
    let h = Harness::new(name);
    // Copy the organizer store is empty; caller fills files then scans.
    h
}

#[test]
fn organize_pending_groups_docs_restore_ambiguity_and_isolation() {
    let h = Harness::new("organize-groups");
    make_unnamed(&h.lib, 6);
    h.scan();
    h.ok("characters_create", json!({ "name": "Alice" }));
    let st = h.ok("organize_start", json!({}));
    assert_eq!(st["round"]["total"], json!(6));
    let un = items(&h, "unprocessed", 100);
    let ids: Vec<i64> = un.iter().map(|i| i["id"].as_i64().unwrap()).collect();
    let assets: Vec<i64> = un.iter().map(|i| i["asset_id"].as_i64().unwrap()).collect();

    // Seed AI for the first 4 (Alice) to drive majority suggestions.
    for k in 0..4 {
        seed_ai(
            &h,
            ids[k],
            assets[k],
            true,
            json!([{ "char": "Alice", "score": 0.95 }]),
        );
    }
    // --- pending-name group: 3 locked members, files stay in 未命名 ---
    let g = h.ok(
        "organize_group_create",
        json!({ "roundId": null, "itemIds": ids[0..3], "label": "神秘人" }),
    );
    let gid = g["id"].as_i64().unwrap();
    assert_eq!(g["origin"], json!("pending"));
    assert_eq!(g["items"].as_array().unwrap().len(), 3);
    assert!(g["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|i| i["locked"] == json!(true)));
    assert_eq!(
        walk_files(&h.lib.join("未命名")).len(),
        6,
        "files stay in place"
    );
    assert_eq!(counts(&h)["pending_name"], json!(3));

    // Docs file: versioned, relative paths + content hashes, no absolute paths.
    let docs_path = h.lib.join("_aim_public_docs/organize_state.json");
    assert!(docs_path.is_file(), "_aim_public_docs record written");
    let raw = fs::read_to_string(&docs_path).unwrap();
    let docs: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(docs["version"], json!(1));
    assert!(docs["library_key"].as_str().unwrap().len() > 10);
    assert_eq!(docs["groups"].as_array().unwrap().len(), 1);
    assert_eq!(docs["groups"][0]["members"].as_array().unwrap().len(), 3);
    assert_eq!(docs["groups"][0]["label"], json!("神秘人"));
    assert!(
        !raw.contains(&h.lib.to_string_lossy().to_string()),
        "no absolute root path"
    );
    assert!(!raw.contains("\\\\?\\") && !raw.contains(":/") && !raw.contains(":\\\\"));

    // --- AI suggestions only suggest; user approval adds + locks ---
    let sugg = h.ok("organize_group_suggestions", json!({ "groupId": gid }));
    let sugg_ids: Vec<i64> = sugg
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_i64().unwrap())
        .collect();
    assert!(
        sugg_ids.contains(&ids[3]),
        "majority candidate suggests item 4: {sugg}"
    );
    assert!(
        !sugg_ids.contains(&ids[4]),
        "different candidate is not suggested"
    );
    // No auto change before approval.
    let groups = h.ok("organize_groups", json!({ "roundId": null }));
    assert_eq!(groups[0]["items"].as_array().unwrap().len(), 3);
    let g = h.ok(
        "organize_group_add",
        json!({ "groupId": gid, "itemIds": [ids[3]] }),
    );
    assert_eq!(g["items"].as_array().unwrap().len(), 4);
    assert!(g["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|i| i["locked"] == json!(true)));

    // --- whole-group naming & archive, then undo restores 待命名 ---
    h.ok(
        "organize_group_update",
        json!({ "groupId": gid, "label": "锁定的4人", "targetChar": "Alice" }),
    );
    let arch = h.ok(
        "organize_group_archive",
        json!({ "groupId": gid, "char": "Alice" }),
    );
    assert_eq!(arch["archived"], json!(4), "{arch}");
    let arch_op = arch["op_id"].as_str().unwrap().to_string();
    assert_eq!(walk_files(&h.lib.join("Alice")).len(), 4);
    assert_eq!(counts(&h)["archived"], json!(4));
    assert_eq!(counts(&h)["pending_name"], json!(0));
    assert_eq!(
        h.ok("organize_groups", json!({ "roundId": null }))[0]["status"],
        json!("archived")
    );

    assert_eq!(h.ok("ops_undo", json!({ "opId": arch_op })), json!(4));
    assert_eq!(walk_files(&h.lib.join("Alice")).len(), 0);
    assert_eq!(walk_files(&h.lib.join("未命名")).len(), 6);
    let c = counts(&h);
    assert_eq!(c["archived"], json!(0));
    assert_eq!(
        c["pending_name"],
        json!(4),
        "undo restores pending_name state"
    );
    let groups = h.ok("organize_groups", json!({ "roundId": null }));
    assert_eq!(groups[0]["status"], json!("open"));
    assert_eq!(groups[0]["items"].as_array().unwrap().len(), 4);
    assert!(groups[0]["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|i| i["locked"] == json!(true)));
    assert_eq!(groups[0]["label"], json!("锁定的4人"));
    assert_eq!(groups[0]["target_char"], json!("Alice"));

    // --- defer item 5, reject candidate on item 6 ---
    let d = h.ok(
        "organize_defer",
        json!({ "roundId": null, "itemIds": [ids[4]] }),
    );
    assert!(d["docs_error"].is_null(), "{d}");
    seed_ai(
        &h,
        ids[5],
        assets[5],
        true,
        json!([{ "char": "Bob", "score": 0.8 }]),
    );
    let rj = h.ok(
        "organize_reject",
        json!({
            "roundId": null,
            "entries": [{ "itemId": ids[5], "suggestionChar": "Bob", "suggestionKey": "char:Bob" }]
        }),
    );
    assert_eq!(rj["results"][0]["outcome"], json!("rejected"), "{rj}");
    let c = counts(&h);
    assert_eq!(c["pending_name"], json!(4));
    assert_eq!(c["deferred"], json!(1));
    assert_eq!(c["unprocessed"], json!(1));
    let docs: Value = serde_json::from_str(&fs::read_to_string(&docs_path).unwrap()).unwrap();
    assert_eq!(docs["deferred"].as_array().unwrap().len(), 1);
    assert_eq!(docs["rejected"].as_array().unwrap().len(), 1);
    // map asset id -> rel_path/hash from docs group for restore scenarios
    let group_members: Vec<(String, String)> = docs["groups"][0]["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            (
                m["rel_path"].as_str().unwrap().to_string(),
                m["content_hash"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(group_members.len(), 4);

    // =============== A13 (1): fresh library copy -> restore from _aim_public_docs ===============
    {
        let h2 = fresh_library("organize-restore");
        copy_tree(&h.lib, &h2.lib, false);
        h2.scan();
        let s2 = h2.ok("organize_start", json!({}));
        assert_eq!(s2["round"]["total"], json!(6));
        let res = h2.ok("organize_restore_docs", json!({}));
        assert_eq!(res["applied_groups"], json!(1), "{res}");
        assert_eq!(res["applied_members"], json!(4), "{res}");
        assert_eq!(res["applied_deferred"], json!(1), "{res}");
        assert_eq!(res["applied_rejected"], json!(1), "{res}");
        assert_eq!(res["ambiguous"].as_array().unwrap().len(), 0, "{res}");
        let c2 = h2.ok("organize_state", json!({ "roundId": null }))["counts"].clone();
        assert_eq!(c2["pending_name"], json!(4), "{c2}");
        assert_eq!(c2["deferred"], json!(1), "{c2}");
        assert_eq!(c2["unprocessed"], json!(1), "{c2}");
        let g2 = h2.ok("organize_groups", json!({ "roundId": null }));
        assert_eq!(g2[0]["items"].as_array().unwrap().len(), 4);
        assert_eq!(g2[0]["target_char"], json!("Alice"));
        assert!(g2[0]["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["locked"] == json!(true)));
        // Rejected suggestion restored -> review for item 6 hides Bob candidate.
        let rv = h2.ok("organize_review", json!({ "roundId": null, "limit": 60 }));
        let all_ids: Vec<i64> = rv["groups"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|g| g["items"].as_array().unwrap().iter())
            .chain(rv["manual"].as_array().unwrap().iter())
            .map(|it| it["id"].as_i64().unwrap())
            .collect();
        // item6 is unprocessed with filtered-out candidate -> in manual list
        let item6_in_manual = rv["manual"]
            .as_array()
            .unwrap()
            .iter()
            .any(|it| it["candidates"].as_array().unwrap().is_empty());
        assert!(item6_in_manual && all_ids.len() == 1, "{rv}");
        assert_eq!(
            h2.ok("ops_list", json!({ "limit": 10 }))
                .as_array()
                .unwrap()
                .len(),
            0
        );
        h2.cleanup();
    }

    // =============== A13 (2): same-name swap + duplicate copies -> ambiguous ===============
    {
        let h3 = fresh_library("organize-ambiguous");
        copy_tree(&h.lib, &h3.lib, true);
        // member 0: same path, replaced content (同名换图)
        let m0_path = h3.lib.join(&group_members[0].0);
        make_image(&m0_path, 22, 22, [1, 2, 3]);
        let m0_bytes = fs::read(&m0_path).unwrap();
        // member 1: original path missing, two identical copies elsewhere
        let m1_path = h3.lib.join(&group_members[1].0);
        let m1_bytes = fs::read(&m1_path).unwrap();
        fs::remove_file(&m1_path).unwrap();
        fs::copy(
            h.lib.join(&group_members[1].0),
            h3.lib.join("未命名/副本A.png"),
        )
        .unwrap();
        fs::copy(
            h.lib.join(&group_members[1].0),
            h3.lib.join("未命名/副本B.png"),
        )
        .unwrap();
        copy_tree(
            &h.lib.join("_aim_public_docs"),
            &h3.lib.join("_aim_public_docs"),
            false,
        );
        h3.scan();
        h3.ok("organize_start", json!({}));
        assert_eq!(counts(&h3)["unprocessed"], json!(7));
        let res = h3.ok("organize_restore_docs", json!({}));
        let amb = res["ambiguous"].as_array().unwrap();
        assert!(
            amb.iter()
                .any(|a| a["reason"].as_str().unwrap().contains("同名")),
            "same-name swap listed as ambiguous: {res}"
        );
        assert!(
            amb.iter()
                .any(|a| a["reason"].as_str().unwrap().contains("多个")),
            "multiple identical copies listed as ambiguous: {res}"
        );
        assert_eq!(res["applied_groups"], json!(1), "{res}");
        assert_eq!(
            res["applied_members"],
            json!(2),
            "only unambiguous members grouped: {res}"
        );
        assert_eq!(res["applied_deferred"], json!(1), "{res}");
        assert_eq!(res["applied_rejected"], json!(1), "{res}");
        // Images untouched.
        assert_eq!(
            fs::read(&m0_path).unwrap(),
            m0_bytes,
            "swapped image bytes unchanged"
        );
        assert!(h3.lib.join("未命名/副本A.png").is_file());
        assert!(h3.lib.join("未命名/副本B.png").is_file());
        assert_eq!(fs::read(h3.lib.join("未命名/副本A.png")).unwrap(), m1_bytes);
        let c3 = counts(&h3);
        assert_eq!(c3["pending_name"], json!(2), "{c3}");
        assert_eq!(c3["deferred"], json!(1), "{c3}");
        assert_eq!(
            c3["unprocessed"],
            json!(4),
            "ambiguous members stay 待审: {c3}"
        );
        h3.cleanup();
    }

    // =============== A13 (3): _aim_public_docs from another library must be rejected ===============
    {
        let h4 = fresh_library("organize-other-lib");
        for i in 0..3 {
            make_image(
                &h4.lib.join(format!("未命名/other_{i}.png")),
                20,
                20,
                [200, i as u8 * 10, 7],
            );
        }
        copy_tree(
            &h.lib.join("_aim_public_docs"),
            &h4.lib.join("_aim_public_docs"),
            false,
        );
        h4.scan();
        h4.ok("organize_start", json!({}));
        let err = h4.err("organize_restore_docs", json!({}));
        assert!(
            err.contains("其他图库") || err.contains("不匹配"),
            "cross-library docs rejected: {err}"
        );
        let decisions: i64 = h4
            .db()
            .query_row("SELECT COUNT(*) FROM organize_decisions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(decisions, 0, "nothing imported from another library");
        let groups: i64 = h4
            .db()
            .query_row("SELECT COUNT(*) FROM organize_groups", [], |r| r.get(0))
            .unwrap();
        assert_eq!(groups, 0);
        h4.cleanup();
    }

    // =============== docs write failure is visible + retryable ===============
    {
        let h5 = fresh_library("organize-docs-fail");
        make_image(&h5.lib.join("未命名/a.png"), 20, 20, [10, 20, 30]);
        h5.scan();
        h5.ok("organize_start", json!({}));
        let one = item_ids(&h5, "unprocessed", 10);
        // Block the _aim_public_docs path with a regular file.
        fs::write(h5.lib.join("_aim_public_docs"), b"blocker").unwrap();
        let r = h5.ok(
            "organize_defer",
            json!({ "roundId": null, "itemIds": [one[0]] }),
        );
        assert!(
            r["docs_error"].is_string(),
            "docs write failure reported: {r}"
        );
        let st = h5.ok("organize_state", json!({ "roundId": null }));
        assert!(st["docs_error"].is_string());
        assert_eq!(
            st["counts"]["deferred"],
            json!(1),
            "state change still applied"
        );
        fs::remove_file(h5.lib.join("_aim_public_docs")).unwrap();
        let st2 = h5.ok("organize_retry_docs", json!({}));
        assert!(st2["docs_error"].is_null(), "{st2}");
        assert!(h5
            .lib
            .join("_aim_public_docs/organize_state.json")
            .is_file());
        h5.cleanup();
    }

    h.cleanup();
}
