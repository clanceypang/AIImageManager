//! A04/A05 object-identity acceptance: ambiguous scan claims, external-move
//! folder truth vs old AI feedback, same-path content swap rejected before AI
//! reuse, AI run model/reference version checks, and the late-pHash guard.

mod common;

use std::fs;

use aiimage_lib::core::dup;
use common::{make_image, Harness};
use serde_json::{json, Value};

fn img(path: &std::path::Path, n: u8) {
    make_image(path, 24, 24, [n, 40, 80]);
}

#[test]
fn scan_claim_ambiguity_and_folder_truth_over_feedback_history() {
    let h = Harness::new("accept-scan");
    // Two identical files in different folders -> same content hash.
    img(&h.lib.join("美杜莎/x.png"), 9);
    fs::create_dir_all(h.lib.join("云韵")).unwrap();
    fs::copy(h.lib.join("美杜莎/x.png"), h.lib.join("云韵/y.png")).unwrap();
    // A distinct file to test unambiguous claim + folder truth.
    img(&h.lib.join("云韵/c.png"), 10);
    h.scan();
    let x_id = h.asset_id("美杜莎", "x.png");
    let y_id = h.asset_id("云韵", "y.png");
    let c_id = h.asset_id("云韵", "c.png");

    // Remove both identical files and drop one new copy elsewhere: ambiguous
    // (2 missing rows share the hash) -> must NOT guess which identity it is.
    fs::remove_file(h.lib.join("美杜莎/x.png")).unwrap();
    fs::remove_file(h.lib.join("云韵/y.png")).unwrap();
    img(&h.lib.join("云韵/moved_ambig.png"), 9);
    let stats = h.scan();
    assert_eq!(
        stats["claimed"],
        json!(0),
        "ambiguous move is not claimed: {stats}"
    );
    assert_eq!(
        stats["inserted"],
        json!(1),
        "ambiguous move becomes a new row: {stats}"
    );
    let active = h.assets(json!({}));
    assert_eq!(active["total"], json!(2), "new ambiguous row + c.png");
    // Both old rows stay missing (untouched) rather than arbitrarily re-used.
    let missing: i64 = h
        .db()
        .query_row(
            "SELECT COUNT(*) FROM assets WHERE id IN (?1, ?2) AND status = 'missing'",
            rusqlite::params![x_id, y_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(missing, 2);

    // Unambiguous external move: identity (id + metadata) follows the content
    // to the new folder; old AI feedback stays as history but never overrides
    // the current folder.
    h.ok("assets_set_rating", json!({ "assetId": c_id, "rating": 4 }));
    h.ok(
        "ai_feedback_add",
        json!({ "assetId": c_id, "suggested": "云韵", "accepted": "云韵", "action": "accepted", "score": 0.9 }),
    );
    fs::rename(h.lib.join("云韵/c.png"), h.lib.join("美杜莎/c_moved.png")).unwrap();
    let stats = h.scan();
    assert_eq!(stats["claimed"], json!(1), "{stats}");
    let moved = h.asset("美杜莎", "c_moved.png");
    assert_eq!(moved["id"], json!(c_id), "row identity preserved");
    assert_eq!(moved["rating"], json!(4), "metadata follows content");
    let fb_rows: i64 = h
        .db()
        .query_row(
            "SELECT COUNT(*) FROM ai_feedback WHERE asset_id = ?1",
            [c_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(fb_rows, 1, "old AI feedback retained as history");
    // Physical folder is the truth: 云韵 no longer lists c.png; 美杜莎 does.
    let yun = h.assets(json!({ "folder": "云韵" }));
    assert!(!yun["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|a| a["id"] == json!(c_id)));
    let med = h.assets(json!({ "folder": "美杜莎" }));
    assert!(med["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|a| a["id"] == json!(c_id) && a["folder"] == json!("美杜莎")));

    // A stale persisted AI run must not resurrect the old folder either: its
    // snapshot says folder 云韵, current folder is 美杜莎 -> dropped.
    let old_hash = moved["content_hash"].clone();
    let run = json!({
        "results": [{ "id": c_id, "face": true, "candidates": [{ "char": "云韵", "score": 0.99 }] }],
        "assets": { c_id.to_string(): { "filename": "c.png", "folder": "云韵", "content_hash": old_hash } }
    });
    h.db()
        .execute(
            "INSERT INTO ai_runs (kind, params_json, result_json, created_at, root_id)
             VALUES ('identify', ?1, ?2, 0, (SELECT id FROM roots WHERE enabled=1))",
            rusqlite::params![json!({ "fb_max": 0 }).to_string(), run.to_string()],
        )
        .unwrap();
    let latest = h.ok("ai_latest_runs", json!({}));
    let n = latest["identify"]["results"]
        .as_array()
        .map_or(0, |a| a.len());
    assert_eq!(n, 0, "moved asset's stale candidate dropped: {latest}");
    h.cleanup();
}

#[test]
fn same_path_swap_is_rejected_before_ai_reuse_and_versions_are_checked() {
    let h = Harness::new("accept-ai-scope");
    img(&h.lib.join("未命名/a.png"), 11);
    h.scan();
    let id = h.asset_id("未命名", "a.png");
    let hash = h.asset("未命名", "a.png")["content_hash"].clone();

    // Fake reference artifacts sufficient for ensure_reference_fresh (no
    // classified characters -> n=0 signature); the sidecar is never reached
    // for the swapped case.
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"classified-v2\n");
    hasher.update(b"n=0");
    let sig = hasher.finalize().to_hex().to_string();
    fs::write(h.dir.join("ai_reference.npz"), b"fake").unwrap();
    fs::write(
        h.dir.join("ai_reference_manifest.json"),
        json!({
            "model_version": "w600k_r50-f32-v2",
            "signature": sig,
            "chars": 0,
            "images": 0,
            "skipped": 0,
            "created_at": 0
        })
        .to_string(),
    )
    .unwrap();

    // Unchanged file: query_items passes and the sidecar error (if any) is not
    // about changed content.
    let before = h.call("ai_identify", json!({ "assetIds": [id], "topK": 5 }));
    if let Err(e) = &before {
        let msg = e.as_str().unwrap_or("");
        assert!(
            !msg.contains("内容已变化"),
            "fresh file should pass identity check: {msg}"
        );
    }
    // Replace the file at the same path WITHOUT rescanning: AI must refuse.
    std::thread::sleep(std::time::Duration::from_millis(25));
    make_image(&h.lib.join("未命名/a.png"), 40, 40, [1, 2, 3]);
    let err = h.err("ai_identify", json!({ "assetIds": [id], "topK": 5 }));
    assert!(
        err.contains("内容已变化") && err.contains("重新扫描"),
        "{err}"
    );

    // Version checks for persisted runs.
    h.scan(); // refreshes the row to the new content
    let new_hash = h.asset("未命名", "a.png")["content_hash"].clone();
    let run_for = |hash: &Value, candidates: Value| -> Value {
        json!({
            "results": [{ "id": id, "face": true, "candidates": candidates }],
            "assets": { id.to_string(): { "filename": "a.png", "folder": "未命名", "content_hash": hash } }
        })
    };
    let insert_run = |params: Value, result: Value| {
        h.db()
            .execute(
                "INSERT INTO ai_runs (kind, params_json, result_json, created_at, root_id, model_version)
                 VALUES ('identify', ?1, ?2, 0, (SELECT id FROM roots WHERE enabled=1), NULL)",
                rusqlite::params![params.to_string(), result.to_string()],
            )
            .unwrap();
    };
    // 1) old model version -> not restored
    insert_run(
        json!({ "fb_max": 0, "model_version": "old-model-v1" }),
        run_for(&new_hash, json!([{ "char": "Alice", "score": 0.9 }])),
    );
    let latest = h.ok("ai_latest_runs", json!({}));
    assert_eq!(
        latest["identify"]["results"]
            .as_array()
            .map_or(0, |a| a.len()),
        0,
        "run from another model version dropped: {latest}"
    );
    // 2) different reference signature -> not restored
    insert_run(
        json!({ "fb_max": 0, "model_version": "w600k_r50-f32-v2", "ref_sig": "deadbeef" }),
        run_for(&new_hash, json!([{ "char": "Alice", "score": 0.9 }])),
    );
    let latest = h.ok("ai_latest_runs", json!({}));
    assert_eq!(
        latest["identify"]["results"]
            .as_array()
            .map_or(0, |a| a.len()),
        0,
        "run from another reference signature dropped: {latest}"
    );
    // 3) current model + matching reference + matching content -> restored
    insert_run(
        json!({ "fb_max": 0, "model_version": "w600k_r50-f32-v2", "ref_sig": sig }),
        run_for(&new_hash, json!([{ "char": "Alice", "score": 0.9 }])),
    );
    let latest = h.ok("ai_latest_runs", json!({}));
    assert_eq!(
        latest["identify"]["results"]
            .as_array()
            .map_or(0, |a| a.len()),
        1,
        "matching run restored: {latest}"
    );
    assert_eq!(
        latest["identify"]["assets"][id.to_string()]["content_hash"],
        new_hash
    );

    // Late pHash results never land on replaced content.
    let conn = h.db();
    assert!(dup::apply_phash_cache(&conn, &[(id, 12345, Some("stale-hash".into()))]).is_ok());
    let ph: Option<i64> = conn
        .query_row("SELECT p_hash FROM assets WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(ph.is_none(), "stale snapshot hash must not write p_hash");
    let cur_hash: Option<String> = conn
        .query_row("SELECT content_hash FROM assets WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(cur_hash, Some(new_hash.as_str().unwrap().to_string()));
    dup::apply_phash_cache(&conn, &[(id, 12345, cur_hash)]).unwrap();
    let ph: Option<i64> = conn
        .query_row("SELECT p_hash FROM assets WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(ph, Some(12345), "matching snapshot writes p_hash");
    let _ = hash;
    drop(conn);
    h.cleanup();
}

#[test]
fn character_metadata_and_sequence_are_isolated_per_library() {
    let h = Harness::new("accept-char-isolation");
    img(&h.lib.join("同名/a.png"), 31);
    let lib_b = h.dir.join("library_b");
    img(&lib_b.join("同名/b.png"), 32);
    h.scan();
    h.ok(
        "characters_update",
        json!({ "name": "同名", "source": "A作品", "author": "A作者", "rating": 5, "note": "A备注", "displayName": "A显示" }),
    );
    let da = h.ok("characters_detail", json!({ "name": "同名" }));
    assert_eq!(da["display_name"], json!("A显示"));
    assert_eq!(da["source"], json!("A作品"));

    // Switch to library B: same folder name, but B must not inherit A's
    // profile metadata; sequences start fresh in B.
    h.ok("scan_library", json!({ "root": lib_b.to_string_lossy() }));
    let db = h.ok("characters_detail", json!({ "name": "同名" }));
    assert_eq!(
        db["display_name"],
        json!(""),
        "B must not show A display name: {db}"
    );
    assert_eq!(db["source"], json!(""), "B must not show A source: {db}");
    assert_eq!(db["count"], json!(1));
    h.ok(
        "characters_update",
        json!({ "name": "同名", "source": "B作品", "author": "B作者", "rating": 2, "note": "B备注", "displayName": "B显示" }),
    );
    let id_b = h.asset_id("同名", "b.png");
    let op_b = h.ok(
        "ops_assign",
        json!({ "assetIds": [id_b], "targetChar": "另一个" }),
    );
    assert_eq!(op_b["moved"], json!(1));
    assert!(
        lib_b.join("另一个/另一个_001.png").is_file(),
        "B sequence starts at 001"
    );
    let rows: i64 = h
        .db()
        .query_row(
            "SELECT COUNT(*) FROM characters WHERE name = '同名'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(rows, 2, "one character row per library");

    // Back to A: A's metadata is intact and independent of B's edits.
    h.scan();
    let da2 = h.ok("characters_detail", json!({ "name": "同名" }));
    assert_eq!(da2["display_name"], json!("A显示"), "{da2}");
    assert_eq!(da2["source"], json!("A作品"));
    assert_eq!(da2["rating"], json!(5));
    // Switch to B again: B's edits are intact too.
    h.ok("scan_library", json!({ "root": lib_b.to_string_lossy() }));
    let db2 = h.ok("characters_detail", json!({ "name": "同名" }));
    assert_eq!(db2["display_name"], json!("B显示"), "{db2}");
    assert_eq!(db2["source"], json!("B作品"));
    h.cleanup();
}
