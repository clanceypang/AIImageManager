//! On-demand clustering status passthrough: no_face / decode_failed / doubtful
//! must survive both fresh `ai_cluster` runs and `ai_latest_runs` restore
//! (filtered by the same content/folder/feedback keeper rules as groups).

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::{make_image, Harness};
use rusqlite::params;
use serde_json::{json, Value};

const MODEL_VERSION: &str = "w600k_r50-f32-v2";

fn root_id(h: &Harness) -> i64 {
    h.db()
        .query_row(
            "SELECT id FROM roots WHERE enabled = 1 ORDER BY id ASC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap()
}

fn asset_snap(h: &Harness, asset_id: i64) -> Value {
    let (filename, folder, content_hash): (String, String, String) = h
        .db()
        .query_row(
            "SELECT filename, folder, COALESCE(content_hash, '') FROM assets WHERE id = ?1",
            [asset_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    json!({ "filename": filename, "folder": folder, "content_hash": content_hash })
}

#[test]
fn ai_latest_runs_passes_cluster_status_with_keeper_filter() {
    let h = Harness::new("cluster-status-latest");
    for i in 0..5 {
        make_image(
            &h.lib.join(format!("未命名/img_{i}.png")),
            16,
            16,
            [i as u8, 2, 3],
        );
    }
    h.scan();
    let ids: Vec<i64> = {
        let db = h.db();
        let mut stmt = db.prepare("SELECT id FROM assets ORDER BY id").unwrap();
        let rows = stmt.query_map([], |r| r.get::<_, i64>(0)).unwrap();
        rows.map(|r| r.unwrap()).collect()
    };
    assert_eq!(ids.len(), 5);
    let (a0, a1, a2, a3, a4) = (ids[0], ids[1], ids[2], ids[3], ids[4]);
    let mut assets = serde_json::Map::new();
    for id in &ids {
        assets.insert(id.to_string(), asset_snap(&h, *id));
    }
    let result = json!({
        "groups": [{ "items": [a0, a1], "size": 2 }],
        "assets": assets,
        "no_face": [a2, a4],
        "decode_failed": [{ "id": a3, "code": "DECODE_ERROR", "reason": "损坏" }],
        "doubtful": [],
    });
    h.db()
        .execute(
            "INSERT INTO ai_runs (kind, params_json, result_json, created_at, root_id, model_version)
             VALUES ('cluster', ?1, ?2, strftime('%s','now'), ?3, ?4)",
            params![
                json!({ "min_cluster_size": 2, "requested": 5, "fb_max": 0 }).to_string(),
                result.to_string(),
                root_id(&h),
                MODEL_VERSION
            ],
        )
        .unwrap();
    // a4 disappears before restore -> keeper drops it from no_face and assets.
    fs::remove_file(h.lib.join("未命名/img_4.png")).unwrap();

    let latest = h.ok("ai_latest_runs", json!({}));
    let cluster = &latest["cluster"];
    assert_eq!(cluster["groups"].as_array().unwrap().len(), 1, "{latest}");
    assert_eq!(cluster["no_face"], json!([a2]), "{latest}");
    assert_eq!(
        cluster["decode_failed"],
        json!([{ "id": a3, "code": "DECODE_ERROR", "reason": "损坏" }]),
        "{latest}"
    );
    assert_eq!(cluster["doubtful"], json!([]));
    let restored_assets = cluster["assets"].as_object().unwrap();
    assert!(restored_assets.contains_key(&a0.to_string()));
    assert!(restored_assets.contains_key(&a1.to_string()));
    assert!(
        restored_assets.contains_key(&a2.to_string()),
        "no_face snapshot restored: {latest}"
    );
    assert!(
        restored_assets.contains_key(&a3.to_string()),
        "decode_failed snapshot restored: {latest}"
    );
    assert!(
        !restored_assets.contains_key(&a4.to_string()),
        "missing file dropped: {latest}"
    );

    // Legacy run without status arrays stays compatible (no synthetic fields).
    let legacy = json!({ "groups": [], "assets": {} });
    h.db()
        .execute(
            "INSERT INTO ai_runs (kind, params_json, result_json, created_at, root_id, model_version)
             VALUES ('cluster', ?1, ?2, strftime('%s','now'), ?3, ?4)",
            params![
                json!({ "min_cluster_size": 2, "requested": 1, "fb_max": 0 }).to_string(),
                legacy.to_string(),
                root_id(&h),
                MODEL_VERSION
            ],
        )
        .unwrap();
    let latest = h.ok("ai_latest_runs", json!({}));
    assert_eq!(latest["cluster"]["groups"], json!([]));
    assert!(latest["cluster"].get("no_face").is_none());
    assert!(latest["cluster"].get("decode_failed").is_none());
}

/// Drive the default (non-conservative) `ai_cluster` through the real sidecar
/// with a temporary embedding cache: two face vectors, one cached no_face and
/// one corrupt uncached file. Opt-in when the sidecar venv/models exist.
#[test]
fn ai_cluster_default_passes_status_fields_through_cache() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let sidecar = manifest.join("..").join("sidecar");
    let py = sidecar.join(".venv/Scripts/python.exe");
    let script = sidecar.join("ai_sidecar/main.py");
    let models = std::env::var("AIMP_E2E_MODELS")
        .map(PathBuf::from)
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

    let h = Harness::new("cluster-status-default");
    for i in 0..3 {
        make_image(
            &h.lib.join(format!("未命名/ok_{i}.png")),
            16,
            16,
            [i as u8, 7, 9],
        );
    }
    h.scan();
    let ids: Vec<i64> = {
        let db = h.db();
        let mut stmt = db.prepare("SELECT id FROM assets ORDER BY id").unwrap();
        let rows = stmt.query_map([], |r| r.get::<_, i64>(0)).unwrap();
        rows.map(|r| r.unwrap()).collect()
    };
    assert_eq!(ids.len(), 3);
    let (a0, a1, a2) = (ids[0], ids[1], ids[2]);
    let hashes: Vec<String> = {
        let db = h.db();
        let mut out = Vec::new();
        for id in &ids {
            let hsh: String = db
                .query_row("SELECT content_hash FROM assets WHERE id = ?1", [id], |r| {
                    r.get(0)
                })
                .unwrap();
            out.push(hsh);
        }
        out
    };

    // Corrupt uncached image inserted directly with matching metadata so
    // `query_items` accepts it and the sidecar reports decode_failed.
    let bad_path = h.lib.join("未命名/bad.png");
    fs::write(&bad_path, b"not an image at all").unwrap();
    let md = fs::metadata(&bad_path).unwrap();
    let mtime_nanos = md
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos() as i64;
    h.db()
        .execute(
            "INSERT INTO assets (root_id, rel_path, path, folder, filename, ext, size, mtime,
                                 width, height, content_hash, status, added_at)
             VALUES (?1, '未命名/bad.png', ?2, '未命名', 'bad.png', 'png', ?3, ?4,
                     0, 0, 'badhash-corrupt', 'active', 0)",
            params![
                root_id(&h),
                bad_path.to_string_lossy().to_string(),
                md.len() as i64,
                mtime_nanos
            ],
        )
        .unwrap();
    let bad_id: i64 = h
        .db()
        .query_row(
            "SELECT id FROM assets WHERE filename = 'bad.png'",
            [],
            |r| r.get(0),
        )
        .unwrap();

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
    let mut vec = vec![0.0f32; 512];
    vec[0] = 1.0;
    let bytes: Vec<u8> = vec.iter().flat_map(|f| f.to_le_bytes()).collect();
    for k in 0..2 {
        cache
            .execute(
                "INSERT OR REPLACE INTO embed_cache
                    (cache_key, model_version, dim, embedding, updated_at, kind)
                 VALUES (?1, ?2, 512, ?3, strftime('%s','now'), 'face')",
                params![hashes[k], MODEL_VERSION, bytes],
            )
            .unwrap();
    }
    cache
        .execute(
            "INSERT OR REPLACE INTO embed_cache
                (cache_key, model_version, dim, embedding, updated_at, kind)
             VALUES (?1, ?2, 0, NULL, strftime('%s','now'), 'no_face')",
            params![hashes[2], MODEL_VERSION],
        )
        .unwrap();
    drop(cache);

    let res = h.ok(
        "ai_cluster",
        json!({ "assetIds": [a0, a1, a2, bad_id], "minClusterSize": 2 }),
    );
    assert_eq!(res["no_face"], json!([a2]), "{res}");
    let df = res["decode_failed"].as_array().unwrap();
    assert_eq!(df.len(), 1, "{res}");
    assert_eq!(df[0]["id"], json!(bad_id), "{res}");
    assert!(
        df[0]["reason"].as_str().unwrap().contains("无法")
            || !df[0]["reason"].as_str().unwrap().is_empty()
    );
    assert_eq!(res["doubtful"], json!([]), "{res}");
    let groups = res["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 1, "two identical cached faces group: {res}");
    let mut members: Vec<i64> = groups[0]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_i64().unwrap())
        .collect();
    members.sort_unstable();
    assert_eq!(members, vec![a0.min(a1), a0.max(a1)]);
    let assets = res["assets"].as_object().unwrap();
    for id in [a0, a1, a2, bad_id] {
        assert!(
            assets.contains_key(&id.to_string()),
            "assets snapshot {id}: {res}"
        );
    }
}
