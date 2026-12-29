//! IPC/service integration tests for supplement S1 item ⑥ (automatic cover
//! head framing). Uses isolated temp libraries + Harness; no real user
//! library, no real images/model weights, no DB migrations.

mod common;

use std::fs;

use common::{make_image, Harness};
use serde_json::{json, Value};

fn setting_keys(h: &Harness) -> Vec<(String, String)> {
    let conn = h.db();
    let mut stmt = conn
        .prepare("SELECT key, value FROM settings ORDER BY key")
        .unwrap();
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .unwrap();
    rows.filter_map(|r| r.ok()).collect()
}

fn non_db_files(h: &Harness) -> Vec<String> {
    let mut out = Vec::new();
    fn walk(dir: &std::path::Path, base: &std::path::Path, out: &mut Vec<String>) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, base, out);
            } else if let Ok(rel) = p.strip_prefix(base) {
                let s = rel.to_string_lossy().replace('\\', "/");
                if !s.starts_with("app.db") && !s.starts_with("thumbs/") {
                    out.push(s);
                }
            }
        }
    }
    walk(&h.dir, &h.dir, &mut out);
    out.sort();
    out
}

fn root_id(h: &Harness, enabled: bool) -> i64 {
    h.db()
        .query_row(
            "SELECT id FROM roots WHERE enabled = ?1 ORDER BY id ASC LIMIT 1",
            [if enabled { 1 } else { 0 }],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn cover_head_box_degrades_without_models_and_never_writes_or_leaks() {
    let h = Harness::new("cover-head-missing");
    make_image(&h.lib.join("Alice/001.jpg"), 480, 600, [40, 90, 140]);
    make_image(&h.lib.join("Alice/002.jpg"), 480, 600, [140, 90, 40]);
    let stats = h.scan();
    assert!(stats["inserted"].as_u64().unwrap() >= 2, "{stats}");
    let detail = h.ok("characters_detail", json!({ "name": "Alice" }));
    let cover_hash = detail["cover_hash"]
        .as_str()
        .expect("cover hash")
        .to_string();

    // Point the model directory at a missing folder so the detector is
    // unavailable without spawning the sidecar.
    let missing_models = h.dir.join("no-models-here");
    h.ok(
        "set_setting",
        json!({ "key": "ai_models_dir", "value": missing_models.to_string_lossy() }),
    );
    let rid = root_id(&h, true);
    let manual_key = format!("characters.cover_framing.v1:root-{rid}");
    let manual_val = r#"{"Alice":{"mode":"fill","x":0.25,"y":0.6,"zoom":1.2,"coverHash":"h"}}"#;
    h.ok(
        "set_setting",
        json!({ "key": manual_key, "value": manual_val }),
    );
    let settings_before = setting_keys(&h);
    let files_before = non_db_files(&h);
    let db = h.db();
    let assets_before: Vec<(i64, String, Option<String>, String)> = {
        let mut stmt = db
            .prepare("SELECT id, folder, content_hash, status FROM assets ORDER BY id")
            .unwrap();
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap();
        rows.filter_map(|r| r.ok()).collect()
    };
    let chars_before: Vec<(i64, String, Option<i64>)> = {
        let mut stmt = db
            .prepare("SELECT root_id, name, cover_asset_id FROM characters ORDER BY root_id, name")
            .unwrap();
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap();
        rows.filter_map(|r| r.ok()).collect()
    };
    drop(db);

    let started = std::time::Instant::now();
    let first = h.ok(
        "cover_head_box",
        json!({ "name": "Alice", "coverHash": cover_hash }),
    );
    let first_ms = started.elapsed().as_millis();
    assert_eq!(first["reliable"], json!(false));
    assert_eq!(first["status"], json!("model_unavailable"));
    assert_eq!(first["reason_code"], json!("model_unavailable"));
    assert_eq!(first["cached"], json!(false));
    assert_eq!(first["face_count"], json!(0));
    assert!(first["auto_portrait"].is_null() && first["auto_square"].is_null());
    assert!(first["best_box"].is_null() && first["confidence"].is_null());

    let started = std::time::Instant::now();
    let second = h.ok(
        "cover_head_box",
        json!({ "name": "Alice", "coverHash": cover_hash }),
    );
    let cached_ms = started.elapsed().as_millis();
    assert_eq!(second["cached"], json!(true));
    assert_eq!(second["reliable"], json!(false));
    assert_eq!(second["status"], json!("model_unavailable"));
    assert!(
        cached_ms < 500,
        "negative cache should be fast, {cached_ms}ms"
    );
    assert!(
        first_ms < 2000,
        "missing-model degrade must be quick, {first_ms}ms"
    );

    // Never leaks a filesystem path into the response.
    let text = serde_json::to_string(&first).unwrap();
    assert!(!text.contains(&h.dir.to_string_lossy().to_string()));
    assert!(!text.contains("001.jpg"));
    assert!(!text.contains("no-models-here"));

    // Cover-hash binding: wrong/empty hash and missing character degrade.
    let wrong = h.ok(
        "cover_head_box",
        json!({ "name": "Alice", "coverHash": "different-hash" }),
    );
    assert_eq!(wrong["reliable"], json!(false));
    assert_eq!(wrong["reason_code"], json!("cover_changed"));
    let empty = h.ok(
        "cover_head_box",
        json!({ "name": "Alice", "coverHash": "" }),
    );
    assert_eq!(empty["reason_code"], json!("cover_changed"));
    let missing = h.ok(
        "cover_head_box",
        json!({ "name": "Nobody", "coverHash": cover_hash }),
    );
    assert_eq!(missing["reliable"], json!(false));
    assert_eq!(missing["reason_code"], json!("asset_missing"));

    // No settings, assets, characters or files changed (no embeddings, no
    // image copies, no manual framing overwrite).
    assert_eq!(setting_keys(&h), settings_before);
    assert_eq!(non_db_files(&h), files_before);
    assert!(!h.dir.join("ai_embeddings.sqlite").exists());
    assert!(!h.dir.join("ai_reference.npz").exists());
    let db = h.db();
    let assets_after: Vec<(i64, String, Option<String>, String)> = {
        let mut stmt = db
            .prepare("SELECT id, folder, content_hash, status FROM assets ORDER BY id")
            .unwrap();
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap();
        rows.filter_map(|r| r.ok()).collect()
    };
    let chars_after: Vec<(i64, String, Option<i64>)> = {
        let mut stmt = db
            .prepare("SELECT root_id, name, cover_asset_id FROM characters ORDER BY root_id, name")
            .unwrap();
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap();
        rows.filter_map(|r| r.ok()).collect()
    };
    assert_eq!(assets_after, assets_before);
    assert_eq!(chars_after, chars_before);

    // Model files appearing / changing weights invalidate the negative cache
    // (detector key carries the detector SHA-256).
    let models = h.dir.join("fake-models");
    fs::create_dir_all(&models).unwrap();
    fs::write(models.join("face_detect_best_s.onnx"), b"dummy-detector-v1").unwrap();
    fs::write(models.join("insight_w600k_r50.onnx"), b"dummy-embed-v1").unwrap();
    h.ok(
        "set_setting",
        json!({ "key": "ai_models_dir", "value": models.to_string_lossy() }),
    );
    let changed = h.ok(
        "cover_head_box",
        json!({ "name": "Alice", "coverHash": cover_hash }),
    );
    assert_eq!(changed["reliable"], json!(false));
    assert_eq!(
        changed["cached"],
        json!(false),
        "detector key changed: {changed}"
    );
    assert_ne!(changed["status"], json!("model_unavailable"));
    let changed_cached = h.ok(
        "cover_head_box",
        json!({ "name": "Alice", "coverHash": cover_hash }),
    );
    assert_eq!(changed_cached["cached"], json!(true));

    // Same-size detector content change still changes SHA-256 -> cache miss.
    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(models.join("face_detect_best_s.onnx"), b"dummy-detector-v2").unwrap();
    let changed2 = h.ok(
        "cover_head_box",
        json!({ "name": "Alice", "coverHash": cover_hash }),
    );
    assert_eq!(
        changed2["cached"],
        json!(false),
        "weights changed: {changed2}"
    );
    assert_eq!(changed2["reliable"], json!(false));

    // Manual framing entry still intact after all detector calls.
    let conn = h.db();
    let stored: String = conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [&manual_key],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(stored, manual_val);
    drop(conn);
    h.cleanup();
}

#[test]
fn cover_head_box_scopes_active_library_and_cover_changes() {
    let h = Harness::new("cover-head-scope");
    make_image(&h.lib.join("Alice/a.jpg"), 480, 600, [10, 60, 120]);
    make_image(&h.lib.join("Alice/b.jpg"), 480, 600, [180, 80, 20]);
    h.scan();
    let rid1 = root_id(&h, true);
    let missing_models = h.dir.join("missing-models");
    h.ok(
        "set_setting",
        json!({ "key": "ai_models_dir", "value": missing_models.to_string_lossy() }),
    );

    let detail = h.ok("characters_detail", json!({ "name": "Alice" }));
    let hash_a = detail["cover_hash"].as_str().unwrap().to_string();
    let r_a = h.ok(
        "cover_head_box",
        json!({ "name": "Alice", "coverHash": hash_a }),
    );
    assert_eq!(r_a["status"], json!("model_unavailable"));
    assert_eq!(r_a["cached"], json!(false));

    // Switch cover to the second image within the same library.
    let items = h.ok(
        "assets_list",
        json!({ "folder": "Alice", "limit": 10, "offset": 0 }),
    );
    let items = items["items"].as_array().unwrap();
    let other = items
        .iter()
        .find(|a| a["content_hash"].as_str() != Some(hash_a.as_str()))
        .expect("second asset");
    let other_id = other["id"].as_i64().unwrap();
    let hash_b = other["content_hash"].as_str().unwrap().to_string();
    h.ok(
        "characters_set_cover",
        json!({ "name": "Alice", "assetId": other_id }),
    );
    let stale = h.ok(
        "cover_head_box",
        json!({ "name": "Alice", "coverHash": hash_a }),
    );
    assert_eq!(stale["reliable"], json!(false));
    assert_eq!(stale["reason_code"], json!("cover_changed"));
    let r_b = h.ok(
        "cover_head_box",
        json!({ "name": "Alice", "coverHash": hash_b }),
    );
    assert_eq!(r_b["status"], json!("model_unavailable"));
    assert_eq!(
        r_b["cached"],
        json!(false),
        "new content hash => new cache key"
    );
    let r_b_hit = h.ok(
        "cover_head_box",
        json!({ "name": "Alice", "coverHash": hash_b }),
    );
    assert_eq!(r_b_hit["cached"], json!(true));

    // Second library with the same character name and different cover.
    let hash_c = "hash-root2-c";
    {
        let conn = h.db();
        conn.execute(
            "INSERT INTO roots (path, label, enabled, created_at)
             VALUES (?1, 'lib2', 1, strftime('%s','now'))",
            [h.dir.join("lib2").to_string_lossy().to_string()],
        )
        .unwrap();
        let rid2: i64 = conn
            .query_row("SELECT MAX(id) FROM roots", [], |r| r.get(0))
            .unwrap();
        conn.execute(
            "INSERT INTO assets
             (root_id, rel_path, path, folder, filename, ext, size, mtime, width, height,
              content_hash, status, added_at)
             VALUES (?1, 'Alice/c.jpg', 'synthetic/lib2/Alice/c.jpg', 'Alice', 'c.jpg',
                     'jpg', 1, 1, 480, 600, ?2, 'active', 1)",
            rusqlite::params![rid2, hash_c],
        )
        .unwrap();
        let aid: i64 = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO characters (root_id, name, cover_asset_id, created_at, updated_at)
             VALUES (?1, 'Alice', ?2, strftime('%s','now'), strftime('%s','now'))",
            rusqlite::params![rid2, aid],
        )
        .unwrap();
        conn.execute(
            "UPDATE roots SET enabled = CASE WHEN id = ?1 THEN 1 ELSE 0 END",
            [rid2],
        )
        .unwrap();
    }
    let r_c = h.ok(
        "cover_head_box",
        json!({ "name": "Alice", "coverHash": hash_c }),
    );
    assert_eq!(r_c["status"], json!("model_unavailable"));
    assert_eq!(
        r_c["cached"],
        json!(false),
        "root isolation => new cache key"
    );
    // Root1 hashes are not visible in root2 (never cross-library reuse).
    let old_b_in_root2 = h.ok(
        "cover_head_box",
        json!({ "name": "Alice", "coverHash": hash_b }),
    );
    assert_eq!(old_b_in_root2["reason_code"], json!("cover_changed"));
    let old_a_in_root2 = h.ok(
        "cover_head_box",
        json!({ "name": "Alice", "coverHash": hash_a }),
    );
    assert_eq!(old_a_in_root2["reason_code"], json!("cover_changed"));

    // Switch back to root1: its cached geometry is still isolated & reusable.
    {
        let conn = h.db();
        conn.execute(
            "UPDATE roots SET enabled = CASE WHEN id = ?1 THEN 1 ELSE 0 END",
            [rid1],
        )
        .unwrap();
    }
    let back = h.ok(
        "cover_head_box",
        json!({ "name": "Alice", "coverHash": hash_b }),
    );
    assert_eq!(back["cached"], json!(true));
    assert_eq!(back["status"], json!("model_unavailable"));
    let back_old = h.ok(
        "cover_head_box",
        json!({ "name": "Alice", "coverHash": hash_a }),
    );
    assert_eq!(back_old["reason_code"], json!("cover_changed"));

    h.cleanup();
}

#[test]
fn cover_head_box_serializes_expected_shape() {
    // Guard the IPC JSON field names consumed by src/lib/ipc.ts.
    let h = Harness::new("cover-head-shape");
    make_image(&h.lib.join("Alice/only.jpg"), 480, 600, [90, 90, 90]);
    h.scan();
    h.ok(
        "set_setting",
        json!({ "key": "ai_models_dir", "value": h.dir.join("missing").to_string_lossy() }),
    );
    let detail: Value = h.ok("characters_detail", json!({ "name": "Alice" }));
    let res = h.ok(
        "cover_head_box",
        json!({ "name": "Alice", "coverHash": detail["cover_hash"] }),
    );
    let obj = res.as_object().expect("object result");
    for key in [
        "reliable",
        "status",
        "reason_code",
        "reason",
        "face_count",
        "low_face_count",
        "best_box",
        "confidence",
        "image_width",
        "image_height",
        "auto_portrait",
        "auto_square",
        "cached",
    ] {
        assert!(obj.contains_key(key), "missing field {key}: {res}");
    }
    h.cleanup();
}
