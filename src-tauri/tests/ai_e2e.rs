//! Real AI pipeline end-to-end test (Gate B style) through the IPC commands
//! and the Python sidecar with ONNX models.
//!
//! Opt-in: set `AIMP_E2E_SAMPLES` to a folder of character subfolders
//! containing face images (e.g. copies of a few library images) and place
//! the two ONNX models in `AIMP_E2E_MODELS` (defaults to the v1 models
//! path). Without those inputs the test prints a skip line and passes, so a
//! normal `cargo test` never depends on real user data or models.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::Harness;
use serde_json::json;

fn copy_dir(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap().flatten() {
        let p = entry.path();
        if p.is_file() {
            fs::copy(&p, dst.join(entry.file_name())).unwrap();
        }
    }
}

#[test]
fn ai_pipeline_end_to_end() {
    let samples = match std::env::var("AIMP_E2E_SAMPLES") {
        Ok(s) if Path::new(&s).is_dir() => PathBuf::from(s),
        _ => {
            eprintln!("[skip] AIMP_E2E_SAMPLES not set; skipping AI e2e test");
            return;
        }
    };
    let models = std::env::var("AIMP_E2E_MODELS")
        .map(PathBuf::from)
        .unwrap_or_default();
    if !models.join("face_detect_best_s.onnx").exists()
        || !models.join("insight_w600k_r50.onnx").exists()
    {
        eprintln!(
            "[skip] models missing at {}; skipping AI e2e test",
            models.display()
        );
        return;
    }
    let sidecar = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("sidecar");
    if !sidecar.join(".venv/Scripts/python.exe").exists() {
        eprintln!(
            "[skip] sidecar venv missing at {}; skipping AI e2e test",
            sidecar.display()
        );
        return;
    }
    std::env::set_var("AIMP_SIDECAR", &sidecar);

    let h = Harness::new("ai-e2e");
    // Copy the character folders, plus two identical unnamed copies (for the
    // 2-image clustering fallback that HDBSCAN alone cannot produce).
    let mut first_sample: Option<PathBuf> = None;
    for entry in fs::read_dir(&samples).unwrap().flatten() {
        let p = entry.path();
        if p.is_dir() {
            let name = entry.file_name();
            let dst = h.lib.join(&name);
            copy_dir(&p, &dst);
            if first_sample.is_none() {
                if let Some(f) = fs::read_dir(&dst)
                    .unwrap()
                    .flatten()
                    .map(|e| e.path())
                    .find(|f| f.is_file())
                {
                    first_sample = Some(f);
                }
            }
        }
    }
    let Some(first) = first_sample else {
        eprintln!("[skip] no sample images found under {}", samples.display());
        return;
    };
    fs::create_dir_all(h.lib.join("未命名")).unwrap();
    fs::copy(&first, h.lib.join("未命名/dup_a.jpg")).unwrap();
    fs::copy(&first, h.lib.join("未命名/dup_b.jpg")).unwrap();

    let stats = h.scan();
    assert!(stats["inserted"].as_u64().unwrap() >= 10, "{stats}");
    let total = h.ok("assets_list", json!({ "limit": 200, "offset": 0 }))["total"]
        .as_i64()
        .unwrap();

    // --- status / models dir setting ---
    h.ok(
        "set_setting",
        json!({ "key": "ai_models_dir", "value": models.to_string_lossy() }),
    );
    let status = h.ok("ai_status", json!({}));
    assert_eq!(status["available"], json!(true), "AI status: {status}");
    assert_eq!(status["model_version"], json!("w600k_r50-f32-v2"));

    // --- build reference (new content-hash cache + signature digest) ---
    let built = h.ok("ai_build_reference", json!({}));
    let images = built["images"].as_u64().unwrap();
    let chars = built["chars"].as_u64().unwrap();
    assert!(images >= 8, "reference built images={images}: {built}");
    assert!(chars >= 2, "reference built chars={chars}: {built}");

    // Cache uses content hashes (never asset ids); duplicate content shares a key.
    let cache_db = h.dir.join("ai_embeddings.sqlite");
    let cache = rusqlite::Connection::open(&cache_db).unwrap();
    let keys: Vec<String> = {
        let mut stmt = cache
            .prepare("SELECT DISTINCT cache_key FROM embed_cache")
            .unwrap();
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).unwrap();
        rows.filter_map(|r| r.ok()).collect()
    };
    assert!(!keys.is_empty(), "embed_cache populated");
    assert!(
        keys.iter()
            .all(|k| k.len() == 64 && k.chars().all(|c| c.is_ascii_hexdigit())),
        "all cache keys are 64-hex content hashes: {:?}",
        &keys[..keys.len().min(3)]
    );
    let db = h.db();
    let hashes: Vec<String> = {
        let mut stmt = db
            .prepare("SELECT DISTINCT content_hash FROM assets WHERE content_hash IS NOT NULL")
            .unwrap();
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).unwrap();
        rows.filter_map(|r| r.ok()).collect()
    };
    for k in &keys {
        assert!(
            hashes.contains(k),
            "cache key {k} must match an asset content hash"
        );
    }
    let dup_hash: String = db
        .query_row(
            "SELECT content_hash FROM assets WHERE rel_path = '未命名/dup_a.jpg'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        keys.contains(&dup_hash),
        "identical duplicates share one cache entry"
    );

    // --- identify (cached embeddings; self-match should rank its own folder) ---
    let real_folders: Vec<String> = {
        let mut stmt = db
            .prepare(
                "SELECT folder FROM assets WHERE folder <> '未命名' AND substr(folder, 1, 1) <> '_'
                 GROUP BY folder ORDER BY folder LIMIT 2",
            )
            .unwrap();
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).unwrap();
        let got: Vec<String> = rows.filter_map(|r| r.ok()).collect();
        got
    };
    assert!(
        real_folders.len() >= 2,
        "need two character folders: {real_folders:?}"
    );
    let folder_asset: (i64, String) = {
        let mut stmt = db
            .prepare("SELECT id, folder FROM assets WHERE folder = ?1 ORDER BY id LIMIT 1")
            .unwrap();
        let rows = stmt
            .query_map([&real_folders[0]], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        let got = rows.filter_map(|r| r.ok()).next();
        drop(stmt);
        got.unwrap()
    };
    let dup_a_id: i64 = db
        .query_row(
            "SELECT id FROM assets WHERE rel_path = '未命名/dup_a.jpg'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let dup_b_id: i64 = db
        .query_row(
            "SELECT id FROM assets WHERE rel_path = '未命名/dup_b.jpg'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let identified = h.ok(
        "ai_identify",
        json!({ "assetIds": [folder_asset.0, dup_a_id], "topK": 5 }),
    );
    let results = identified["results"].as_array().unwrap();
    assert_eq!(results.len(), 2, "{identified}");
    let first = results
        .iter()
        .find(|r| r["id"] == json!(folder_asset.0))
        .expect("result for folder asset");
    assert_eq!(first["face"], json!(true));
    assert_eq!(
        first["candidates"][0]["char"],
        json!(folder_asset.1),
        "self match ranks first"
    );
    assert!(identified["assets"][folder_asset.0.to_string()]["content_hash"].is_string());

    // --- cluster: 2 identical faces (minimum selection) must form one group ---
    let clustered = h.ok(
        "ai_cluster",
        json!({ "assetIds": [dup_a_id, dup_b_id], "minClusterSize": 2 }),
    );
    let groups = clustered["groups"].as_array().unwrap();
    assert_eq!(
        groups.len(),
        1,
        "2-image fallback groups identical faces: {clustered}"
    );
    assert_eq!(groups[0]["size"], json!(2));
    assert_eq!(groups[0]["items"].as_array().unwrap().len(), 2);

    // --- calibrate (leave-one-out on the small sample set) ---
    let cal = h.ok("ai_calibrate", json!({ "maxPerChar": 4 }));
    let cal_total = cal["total"].as_u64().unwrap();
    assert!(cal_total >= 4, "calibration samples: {cal}");
    assert!(cal["top1"].as_f64().unwrap() >= 0.0 && cal["top1"].as_f64().unwrap() <= 1.0);
    assert_eq!(cal["curve"].as_array().unwrap().len(), 9);
    assert!(!cal["per_char"].as_array().unwrap().is_empty());

    // --- persisted runs are returned by ai_latest_runs ---
    let latest = h.ok("ai_latest_runs", json!({}));
    assert_eq!(
        latest["identify"]["results"].as_array().unwrap().len(),
        2,
        "{latest}"
    );
    assert_eq!(latest["cluster"]["groups"].as_array().unwrap().len(), 1);
    assert!(latest["calibrate"]["total"].as_u64().unwrap() >= 4);

    // --- reference staleness: moving an asset between two existing folders
    // marks the reference stale (usable=true) without blocking ai_identify,
    // and rebuilding brings it back to ready ---
    h.ok(
        "ops_assign",
        json!({ "assetIds": [folder_asset.0], "targetChar": real_folders[1] }),
    );
    let ref_st = h.ok("ai_reference_status", json!({}));
    assert_eq!(ref_st["state"], json!("stale"), "{ref_st}");
    assert_eq!(ref_st["usable"], json!(true), "{ref_st}");
    let with_stale = h.ok("ai_identify", json!({ "assetIds": [dup_a_id], "topK": 5 }));
    assert_eq!(with_stale["results"].as_array().unwrap().len(), 1);
    let rebuilt = h.ok("ai_build_reference", json!({}));
    assert!(
        rebuilt["images"].as_u64().unwrap() >= 8,
        "rebuild after move: {rebuilt}"
    );
    let again = h.ok("ai_identify", json!({ "assetIds": [dup_a_id], "topK": 5 }));
    assert_eq!(again["results"].as_array().unwrap().len(), 1);

    // --- feedback after a real move ---
    h.ok(
        "ai_feedback_add",
        json!({ "assetId": dup_a_id, "suggested": null, "accepted": "云曦", "action": "accepted", "score": null }),
    );
    let stats = h.ok("ai_feedback_stats", json!({}));
    assert_eq!(stats["total"], json!(1), "{stats}");
    assert_eq!(stats["accepted"], json!(1));

    eprintln!(
        "[ai-e2e] total_assets={total} ref_images={images} ref_chars={chars} cal_total={cal_total} cache_keys={}",
        keys.len()
    );
    h.cleanup();
}
