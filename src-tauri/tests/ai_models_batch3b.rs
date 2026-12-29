//! Integration tests for batch 3B item ⑦: model fingerprint/legacy
//! compatibility, package validation, per-model isolation, switch/rebuild/
//! rollback/interruption state machine and manual metadata preservation.
//! Uses isolated temp libraries + a synthetic mock sidecar (no real library,
//! no real models needed).

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::{make_image, Harness};
use serde_json::{json, Value};

fn venv_python() -> Option<PathBuf> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("sidecar")
        .join(".venv")
        .join("Scripts")
        .join("python.exe");
    p.exists().then_some(p)
}

fn setup_mock_sidecar(root: &Path, models_dir: &Path) -> Option<PathBuf> {
    let py = venv_python()?;
    let sidecar_dir = root.join("mock_sidecar");
    let scripts_dir = sidecar_dir.join(".venv").join("Scripts");
    let pkg_dir = sidecar_dir.join("ai_sidecar");
    fs::create_dir_all(&scripts_dir).unwrap();
    fs::create_dir_all(&pkg_dir).unwrap();
    fs::create_dir_all(models_dir).unwrap();
    fs::write(models_dir.join("face_detect_best_s.onnx"), vec![1u8; 4096]).unwrap();
    fs::write(models_dir.join("insight_w600k_r50.onnx"), vec![2u8; 8192]).unwrap();
    fs::copy(&py, scripts_dir.join("python.exe")).unwrap();
    let src_pyvenv = py.parent().unwrap().parent().unwrap().join("pyvenv.cfg");
    if src_pyvenv.exists() {
        fs::copy(src_pyvenv, sidecar_dir.join(".venv").join("pyvenv.cfg")).unwrap();
    }
    let script = r#"
import json, os, sys

def log_req(cmd, payload):
    cache = payload.get("cache_path")
    if not cache:
        return
    try:
        path = os.path.join(os.path.dirname(cache), "sidecar_requests.jsonl")
        with open(path, "a", encoding="utf-8") as f:
            f.write(json.dumps({"cmd": cmd, "payload": payload}, ensure_ascii=True) + "\n")
    except Exception:
        pass

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    req = json.loads(line)
    rid = req.get("id")
    cmd = req.get("cmd")
    p = req.get("payload") or {}
    log_req(cmd, p)
    if cmd == "build_reference":
        items = p.get("items") or []
        out = p["out"]
        names = [it["char"] for it in items]
        kind = (p.get("model") or {}).get("kind", "arcface")
        ref_model = p.get("ref_model", "")
        with open(out, "wb") as f:
            f.write(("MOCK:" + kind + ":" + ref_model + ":" + ",".join(names)).encode("utf-8"))
        sys.stdout.write(json.dumps({"id": rid, "event": "progress", "done": len(items), "total": len(items)}) + "\n")
        sys.stdout.flush()
        resp = {"id": rid, "ok": True, "data": {
            "chars": len(set(names)),
            "reused": 0,
            "images": len(names),
            "skipped": 0,
            "no_face": [],
            "decode_failed": [],
        }}
    elif cmd == "identify":
        kind = (p.get("model") or {}).get("kind", "arcface")
        results = []
        for it in p.get("items") or []:
            results.append({
                "id": it.get("id"),
                "face": True,
                "candidates": [{"char": ("Alpha" if kind == "arcface" else "Beta"), "score": 0.91}],
                "status": "ok",
                "detection_mode": "whole_image" if kind != "arcface" else "face_box",
                "detection": "not_run" if kind != "arcface" else "ok",
            })
        resp = {"id": rid, "ok": True, "data": {"results": results}}
    elif cmd == "cluster":
        resp = {"id": rid, "ok": True, "data": {"groups": [], "doubtful": [], "no_face": [], "decode_failed": [], "mode": p.get("mode", "hdbscan")}}
    elif cmd == "calibrate":
        kind = (p.get("model") or {}).get("kind", "arcface")
        items = p.get("items") or []
        resp = {"id": rid, "ok": True, "data": {
            "total": len(items),
            "chars": 2,
            "top1": 0.5,
            "top3": 1.0,
            "per_char": [],
            "curve": [{"threshold": 0.5, "coverage": 0.5, "precision": 0.9}],
            "no_face": [],
            "decode_failed": [],
            "model_kind": kind,
        }}
    elif cmd == "inspect_model":
        resp = {"id": rid, "ok": True, "data": {"ok": True, "kind": (p.get("model") or {}).get("kind")}}
    elif cmd == "reference_counts":
        resp = {"id": rid, "ok": True, "data": {"used": {}, "no_face": 0}}
    else:
        resp = {"id": rid, "ok": True, "data": {"proto": 1}}
    sys.stdout.write(json.dumps(resp, ensure_ascii=True) + "\n")
    sys.stdout.flush()
"#;
    fs::write(pkg_dir.join("main.py"), script).unwrap();
    Some(sidecar_dir)
}

fn sha256_of(path: &Path) -> String {
    aiimage_lib::core::ai_models::sha256_file(path).unwrap()
}

fn make_package(
    dir: &Path,
    id: &str,
    kind: &str,
    preprocess: &str,
    dim: usize,
    files: &[(&str, &str, &[u8])],
) -> PathBuf {
    let _ = fs::remove_dir_all(dir);
    fs::create_dir_all(dir).unwrap();
    let mut manifest_files = Vec::new();
    for (role, rel, bytes) in files {
        let p = dir.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&p, bytes).unwrap();
        manifest_files.push(json!({
            "role": role,
            "path": rel,
            "sha256": aiimage_lib::core::ai_models::sha256_bytes(bytes),
            "size": bytes.len(),
        }));
    }
    let manifest = json!({
        "schema_version": 1,
        "id": id,
        "name": format!("Test {id}"),
        "kind": kind,
        "preprocess_version": preprocess,
        "embed_dim": dim,
        "license": "test-only",
        "notes": "synthetic package",
        "files": manifest_files,
    });
    fs::write(
        dir.join("model-package.json"),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();
    dir.to_path_buf()
}

fn wait_switch_done(h: &Harness, timeout: Duration) -> Value {
    let started = Instant::now();
    loop {
        let st = h.ok("ai_model_switch_status", json!({}));
        let in_progress = st["in_progress"].as_bool().unwrap_or(false);
        if !in_progress {
            return st;
        }
        if started.elapsed() > timeout {
            panic!("switch did not finish: {st}");
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}

fn library_files_hash(lib: &Path) -> Vec<(String, String)> {
    let mut out = Vec::new();
    fn walk(dir: &Path, base: &Path, out: &mut Vec<(String, String)>) {
        let mut entries: Vec<_> = fs::read_dir(dir).unwrap().flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let p = e.path();
            if p.is_dir() {
                walk(&p, base, out);
            } else {
                let rel = p.strip_prefix(base).unwrap().to_string_lossy().to_string();
                out.push((rel, sha256_of(&p)));
            }
        }
    }
    walk(lib, lib, &mut out);
    out
}

fn request_log(data_dir: &Path) -> Vec<Value> {
    let p = data_dir.join("sidecar_requests.jsonl");
    fs::read_to_string(p)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .collect()
}

#[test]
fn model_management_isolation_switch_failure_and_recovery() {
    let h = Harness::new("batch3b-models");
    let models_dir = h.dir.join("models");
    let Some(sidecar_dir) = setup_mock_sidecar(&h.dir, &models_dir) else {
        eprintln!("[skip] sidecar venv missing");
        h.cleanup();
        return;
    };
    let prev_sidecar = std::env::var_os("AIMP_SIDECAR");
    std::env::set_var("AIMP_SIDECAR", &sidecar_dir);

    h.ok(
        "set_setting",
        json!({ "key": "ai_models_dir", "value": models_dir.to_string_lossy() }),
    );

    // Isolated library: 2 character folders with synthetic images + unnamed.
    for i in 0..3 {
        make_image(
            &h.lib.join(format!("Alpha/a{i}.png")),
            32,
            32,
            [10 + i as u8, 20, 30],
        );
    }
    for i in 0..2 {
        make_image(
            &h.lib.join(format!("Beta/b{i}.png")),
            32,
            32,
            [40 + i as u8, 50, 60],
        );
    }
    make_image(&h.lib.join("未命名/u0.png"), 32, 32, [80, 90, 100]);
    h.scan();
    let alpha_id = h.asset_id("Alpha", "a0.png");
    let unnamed_id = h.asset_id("未命名", "u0.png");

    // Manual metadata that must survive model switching untouched.
    h.ok(
        "assets_set_favorite_many",
        json!({ "assetIds": [alpha_id] }),
    );
    h.ok(
        "assets_set_rating_many",
        json!({ "assetIds": [alpha_id], "rating": 5 }),
    );
    h.ok(
        "keeps_confirm",
        json!({ "items": [{ "asset_id": alpha_id }], "scopeKey": null, "clientRequestId": null }),
    );
    let collection_id = h
        .ok("collections_create_manual", json!({ "name": "ManualTest" }))
        .as_i64()
        .expect("collection id");
    h.ok(
        "collections_manual_add_assets",
        json!({ "collectionId": collection_id, "assetIds": [alpha_id] }),
    );
    let files_before = library_files_hash(&h.lib);
    let db = h.db();
    let snapshot_manual = |db: &rusqlite::Connection| -> Value {
        let mut stmt = db
            .prepare("SELECT id, folder, favorite, rating, content_hash FROM assets ORDER BY id")
            .unwrap();
        let rows: Vec<Value> = stmt
            .query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, i64>(0)?,
                    "folder": r.get::<_, String>(1)?,
                    "favorite": r.get::<_, i64>(2)?,
                    "rating": r.get::<_, i64>(3)?,
                    "content_hash": r.get::<_, Option<String>>(4)?,
                }))
            })
            .unwrap()
            .filter_map(|r| r.ok())
            .collect();
        let mut kstmt = db
            .prepare("SELECT asset_id, status FROM asset_keeps ORDER BY asset_id, status")
            .unwrap();
        let keeps: Vec<Value> = kstmt
            .query_map([], |r| {
                Ok(json!({ "asset_id": r.get::<_, i64>(0)?, "status": r.get::<_, String>(1)? }))
            })
            .unwrap()
            .filter_map(|r| r.ok())
            .collect();
        let chars: i64 = db
            .query_row("SELECT COUNT(*) FROM characters", [], |r| r.get(0))
            .unwrap();
        let collections: i64 = db
            .query_row("SELECT COUNT(*) FROM collections", [], |r| r.get(0))
            .unwrap();
        let manual_items: i64 = db
            .query_row("SELECT COUNT(*) FROM collection_assets", [], |r| r.get(0))
            .unwrap_or(0);
        json!({ "assets": rows, "keeps": keeps, "characters": chars, "collections": collections, "manual_items": manual_items })
    };
    let manual_before = snapshot_manual(&db);
    assert_eq!(
        manual_before["manual_items"],
        json!(1),
        "manual collection seed failed"
    );

    // --- 1) Legacy default compatibility ---------------------------------
    // Build default ArcFace reference using legacy paths/keys.
    let built_a = h.ok("ai_build_reference", json!({}));
    assert_eq!(built_a["images"], json!(5), "{built_a}");
    let ref_a_path = h.dir.join("ai_reference.npz");
    let manifest_a_path = h.dir.join("ai_reference_manifest.json");
    assert!(ref_a_path.is_file() && manifest_a_path.is_file());
    let manifest_a_original = fs::read_to_string(&manifest_a_path).unwrap();
    let manifest_a_value: Value = serde_json::from_str(&manifest_a_original).unwrap();
    assert_eq!(
        manifest_a_value["plan"]["model_key"],
        json!(aiimage_lib::core::ai_models::legacy_model_key(&models_dir))
    );
    assert_eq!(manifest_a_value["model_version"], json!("w600k_r50-f32-v2"));
    assert!(manifest_a_value["model_fingerprint"].is_string());
    // Legacy manifest without the new fingerprint fields must still be ready.
    let mut legacy_manifest = manifest_a_value.clone();
    legacy_manifest
        .as_object_mut()
        .unwrap()
        .remove("model_fingerprint");
    legacy_manifest.as_object_mut().unwrap().remove("model_id");
    legacy_manifest
        .as_object_mut()
        .unwrap()
        .remove("model_kind");
    fs::write(
        &manifest_a_path,
        serde_json::to_vec(&legacy_manifest).unwrap(),
    )
    .unwrap();
    let legacy_status = h.ok("ai_reference_status", json!({}));
    assert_eq!(legacy_status["state"], json!("ready"), "{legacy_status}");
    assert_eq!(legacy_status["usable"], json!(true));
    assert_eq!(
        legacy_status["current_model_version"],
        json!("w600k_r50-f32-v2")
    );
    // Restore the new manifest for hash comparisons below.
    fs::write(&manifest_a_path, &manifest_a_original).unwrap();
    // Default identify creates an ai_runs row tagged with legacy version.
    let id_a = h.ok(
        "ai_identify",
        json!({ "assetIds": [unnamed_id], "topK": 5 }),
    );
    assert_eq!(id_a["results"][0]["candidates"][0]["char"], json!("Alpha"));
    let latest_a = h.ok("ai_latest_runs", json!({}));
    assert_eq!(latest_a["identify"]["results"].as_array().unwrap().len(), 1);
    assert_eq!(
        latest_a["identify"]["results"][0]["candidates"][0]["char"],
        json!("Alpha")
    );

    // --- 2) Model list + package import validation ------------------------
    let list0 = h.ok("ai_models_list", json!({}));
    assert_eq!(list0["active_id"], json!("arcface-default"));
    assert_eq!(list0["models"][0]["active"], json!(true));
    assert_eq!(list0["models"][0]["kind"], json!("arcface"));
    assert_eq!(list0["models"][0]["embed_dim"], json!(512));
    assert!(!list0["models"][0]["fingerprint"]
        .as_str()
        .unwrap()
        .is_empty());
    assert_eq!(list0["models"][0]["reference"]["state"], json!("ready"));

    let pkg_root = h.dir.join("packages");
    let good_ccip = make_package(
        &pkg_root.join("ccip"),
        "ccip-test",
        "ccip",
        "ccip-384-clip-v1",
        768,
        &[("embed", "weights/ccip_feat.onnx", b"fake-ccip-onnx-bytes")],
    );
    // Bad packages are rejected without changing the active model or leaving
    // half-imported directories.
    let policies = [
        ("missing-file", {
            let d = make_package(
                &pkg_root.join("missing"),
                "bad-missing",
                "ccip",
                "ccip-384-clip-v1",
                768,
                &[("embed", "w.onnx", b"abc")],
            );
            fs::remove_file(d.join("w.onnx")).unwrap();
            d
        }),
        ("hash-mismatch", {
            let d = make_package(
                &pkg_root.join("hash"),
                "bad-hash",
                "ccip",
                "ccip-384-clip-v1",
                768,
                &[("embed", "w.onnx", b"abc")],
            );
            let mut m: Value =
                serde_json::from_str(&fs::read_to_string(d.join("model-package.json")).unwrap())
                    .unwrap();
            m["files"][0]["sha256"] = json!("0".repeat(64));
            fs::write(
                d.join("model-package.json"),
                serde_json::to_vec(&m).unwrap(),
            )
            .unwrap();
            d
        }),
        ("size-mismatch", {
            let d = make_package(
                &pkg_root.join("size"),
                "bad-size",
                "ccip",
                "ccip-384-clip-v1",
                768,
                &[("embed", "w.onnx", b"abc")],
            );
            let mut m: Value =
                serde_json::from_str(&fs::read_to_string(d.join("model-package.json")).unwrap())
                    .unwrap();
            m["files"][0]["size"] = json!(99);
            fs::write(
                d.join("model-package.json"),
                serde_json::to_vec(&m).unwrap(),
            )
            .unwrap();
            d
        }),
        (
            "unknown-kind",
            make_package(
                &pkg_root.join("kind"),
                "bad-kind",
                "magic",
                "magic-v1",
                128,
                &[("embed", "w.onnx", b"abc")],
            ),
        ),
        (
            "wrong-preprocess",
            make_package(
                &pkg_root.join("pre"),
                "bad-pre",
                "ccip",
                "ccip-wrong-v9",
                768,
                &[("embed", "w.onnx", b"abc")],
            ),
        ),
        (
            "wrong-dim",
            make_package(
                &pkg_root.join("dim"),
                "bad-dim",
                "ccip",
                "ccip-384-clip-v1",
                512,
                &[("embed", "w.onnx", b"abc")],
            ),
        ),
        ("path-traversal", {
            let d = make_package(
                &pkg_root.join("trav"),
                "bad-trav",
                "ccip",
                "ccip-384-clip-v1",
                768,
                &[("embed", "w.onnx", b"abc")],
            );
            let mut m: Value =
                serde_json::from_str(&fs::read_to_string(d.join("model-package.json")).unwrap())
                    .unwrap();
            m["files"][0]["path"] = json!("../escape.onnx");
            fs::write(
                d.join("model-package.json"),
                serde_json::to_vec(&m).unwrap(),
            )
            .unwrap();
            d
        }),
        ("unknown-schema", {
            let d = make_package(
                &pkg_root.join("schema"),
                "bad-schema",
                "ccip",
                "ccip-384-clip-v1",
                768,
                &[("embed", "w.onnx", b"abc")],
            );
            let mut m: Value =
                serde_json::from_str(&fs::read_to_string(d.join("model-package.json")).unwrap())
                    .unwrap();
            m["schema_version"] = json!(999);
            fs::write(
                d.join("model-package.json"),
                serde_json::to_vec(&m).unwrap(),
            )
            .unwrap();
            d
        }),
        (
            "arcface-missing-detector",
            make_package(
                &pkg_root.join("arc"),
                "bad-arc",
                "arcface",
                "arcface-crop112-m020-v1",
                512,
                &[("embed", "w.onnx", b"abc")],
            ),
        ),
    ];
    for (label, dir) in &policies {
        let err = h.err("ai_model_import", json!({ "path": dir.to_string_lossy() }));
        assert!(!err.is_empty(), "{label}: expected explicit error");
        let list = h.ok("ai_models_list", json!({}));
        assert_eq!(
            list["active_id"],
            json!("arcface-default"),
            "{label}: active changed"
        );
        assert_eq!(
            list["models"].as_array().unwrap().len(),
            1,
            "{label}: bad model left in list"
        );
    }
    assert!(!h
        .dir
        .join("ai_models")
        .join("installed")
        .join("bad-hash")
        .exists());

    // Import the valid CCIP package.
    let imported = h.ok(
        "ai_model_import",
        json!({ "path": good_ccip.to_string_lossy() }),
    );
    assert_eq!(imported["id"], json!("ccip-test"));
    assert_eq!(imported["kind"], json!("ccip"));
    assert_eq!(imported["embed_dim"], json!(768));
    assert_eq!(imported["preprocess_version"], json!("ccip-384-clip-v1"));
    assert_eq!(imported["source"], json!("imported"));
    assert_eq!(imported["ready"], json!(true));
    assert_eq!(imported["active"], json!(false));
    let ccip_fp = imported["fingerprint"].as_str().unwrap().to_string();
    assert_eq!(ccip_fp.len(), 64);
    // Source deletion does not affect managed copy.
    fs::remove_dir_all(&good_ccip).unwrap();
    let list1 = h.ok("ai_models_list", json!({}));
    assert_eq!(list1["models"].as_array().unwrap().len(), 2);
    assert_eq!(list1["active_id"], json!("arcface-default"));
    let installed_path = h
        .dir
        .join("ai_models")
        .join("installed")
        .join("ccip-test")
        .join("weights")
        .join("ccip_feat.onnx");
    assert!(installed_path.is_file());
    // Duplicate import rejected cleanly.
    let dup = make_package(
        &pkg_root.join("dup"),
        "ccip-test",
        "ccip",
        "ccip-384-clip-v1",
        768,
        &[("embed", "w.onnx", b"other")],
    );
    assert!(h
        .err("ai_model_import", json!({ "path": dup.to_string_lossy() }))
        .contains("同 id"));

    // --- 3) Switch A -> B with progress, isolation and activation ---------
    let ref_a_hash = sha256_of(&ref_a_path);
    let manifest_a_hash = sha256_of(&manifest_a_path);
    let switch_started = h.ok("ai_model_switch", json!({ "modelId": "ccip-test" }));
    assert_eq!(switch_started["accepted"], json!(true));
    // Duplicate/concurrent switch while running is refused (if still running).
    let _ = h.call("ai_model_switch", json!({ "modelId": "arcface-default" }));
    let st_done = wait_switch_done(&h, Duration::from_secs(15));
    assert_eq!(st_done["active_id"], json!("ccip-test"), "{st_done}");
    assert_eq!(st_done["previous_id"], json!("arcface-default"));
    let sw = &st_done["switch"];
    assert_eq!(sw["state"], json!("succeeded"), "{sw}");
    assert_eq!(sw["target_id"], json!("ccip-test"));
    assert_eq!(sw["reference_state"], json!("ready"));

    // A legacy files unchanged and still present; B has its own isolated dir.
    assert_eq!(sha256_of(&ref_a_path), ref_a_hash);
    assert_eq!(sha256_of(&manifest_a_path), manifest_a_hash);
    let fp_short = &ccip_fp[..16];
    let ref_b_dir = h
        .dir
        .join("ai_model_data")
        .join(format!("ccip-test-{fp_short}"));
    assert!(
        ref_b_dir.join("ai_reference.npz").is_file(),
        "B npz missing at {}",
        ref_b_dir.display()
    );
    assert!(ref_b_dir.join("ai_reference_manifest.json").is_file());
    let manifest_b: Value = serde_json::from_str(
        &fs::read_to_string(ref_b_dir.join("ai_reference_manifest.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest_b["model_version"], json!(ccip_fp));
    assert_eq!(manifest_b["model_fingerprint"], json!(ccip_fp));
    assert_eq!(manifest_b["model_id"], json!("ccip-test"));
    assert_eq!(manifest_b["model_kind"], json!("ccip"));
    assert_ne!(sha256_of(&ref_b_dir.join("ai_reference.npz")), ref_a_hash);

    let status_b = h.ok("ai_reference_status", json!({}));
    assert_eq!(status_b["state"], json!("ready"), "{status_b}");
    assert_eq!(status_b["model_id"], json!("ccip-test"));
    assert_eq!(status_b["model_kind"], json!("ccip"));
    assert_eq!(status_b["model_embed_dim"], json!(768));
    assert_eq!(status_b["current_model_version"], json!(ccip_fp));
    assert_eq!(status_b["images"], json!(5));
    let ai_st = h.ok("ai_status", json!({}));
    assert_eq!(ai_st["active_model_id"], json!("ccip-test"));
    assert_eq!(ai_st["active_model_kind"], json!("ccip"));
    assert_eq!(ai_st["available"], json!(true));

    // Request log proves real model spec/namespace isolation at sidecar boundary.
    let logs_before = request_log(&h.dir);
    let build_b = logs_before
        .iter()
        .rev()
        .find(|e| e["cmd"] == "build_reference" && e["payload"]["model"]["kind"] == "ccip")
        .expect("build_reference payload for ccip");
    assert_eq!(build_b["payload"]["ref_model"], json!(ccip_fp));
    assert_eq!(
        build_b["payload"]["model_version"],
        json!(format!("m-{ccip_fp}"))
    );
    assert_eq!(build_b["payload"]["model"]["embed_dim"], json!(768));
    let build_a = logs_before
        .iter()
        .find(|e| e["cmd"] == "build_reference" && e["payload"]["model"]["kind"] == "arcface")
        .expect("build_reference payload for arcface");
    assert_eq!(
        build_a["payload"]["model_version"],
        json!("w600k_r50-f32-v2")
    );
    assert_eq!(
        build_a["payload"]["ref_model"],
        json!(aiimage_lib::core::ai_models::legacy_model_key(&models_dir))
    );

    // Identify under B uses B ref/dimension/cache namespace and saves B run.
    let id_b = h.ok(
        "ai_identify",
        json!({ "assetIds": [unnamed_id], "topK": 5 }),
    );
    assert_eq!(id_b["results"][0]["candidates"][0]["char"], json!("Beta"));
    let logs_b = request_log(&h.dir);
    let ident_b = logs_b
        .iter()
        .rev()
        .find(|e| e["cmd"] == "identify" && e["payload"]["model"]["kind"] == "ccip")
        .unwrap();
    assert_eq!(
        ident_b["payload"]["model_version"],
        json!(format!("m-{ccip_fp}"))
    );
    assert_eq!(
        PathBuf::from(ident_b["payload"]["ref"].as_str().unwrap()),
        ref_b_dir.join("ai_reference.npz")
    );
    let latest_b = h.ok("ai_latest_runs", json!({}));
    assert_eq!(
        latest_b["identify"]["results"][0]["candidates"][0]["char"],
        json!("Beta")
    );
    let run_cols: (String, String) = db
        .query_row(
            "SELECT model_version, params_json FROM ai_runs WHERE kind='identify' ORDER BY id DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(run_cols.0, ccip_fp);
    let run_params: Value = serde_json::from_str(&run_cols.1).unwrap();
    assert_eq!(run_params["model_version"], json!(ccip_fp));
    assert_eq!(run_params["model_fingerprint"], json!(ccip_fp));
    assert_eq!(run_params["model_kind"], json!("ccip"));

    // Evaluate B read-only (does not switch or apply thresholds).
    let eval_b = h.ok("ai_model_evaluate", json!({ "modelId": "ccip-test" }));
    assert_eq!(eval_b["read_only"], json!(true));
    assert_eq!(eval_b["auto_apply"], json!(false));
    assert_eq!(eval_b["model_kind"], json!("ccip"));
    assert_eq!(
        h.ok("ai_model_switch_status", json!({}))["active_id"],
        json!("ccip-test")
    );

    // Manual metadata + library files untouched by switching.
    assert_eq!(snapshot_manual(&db), manual_before);
    assert_eq!(library_files_hash(&h.lib), files_before);

    // --- 4) Failure rollback: publish failure keeps A active --------------
    // Switch back to A first.
    let _ = h.ok("ai_model_switch", json!({ "modelId": "arcface-default" }));
    let st_back = wait_switch_done(&h, Duration::from_secs(15));
    assert_eq!(st_back["active_id"], json!("arcface-default"), "{st_back}");
    assert_eq!(st_back["switch"]["state"], json!("succeeded"));
    // A's legacy reference/cache are reused unchanged (no rewrite).
    assert_eq!(sha256_of(&ref_a_path), ref_a_hash);
    assert_eq!(sha256_of(&manifest_a_path), manifest_a_hash);
    let latest_back = h.ok("ai_latest_runs", json!({}));
    assert_eq!(
        latest_back["identify"]["results"][0]["candidates"][0]["char"],
        json!("Alpha")
    );
    assert_eq!(snapshot_manual(&db), manual_before);

    // Force B publish failure: replace B's target npz with a directory so the
    // atomic rename fails; verify active stays A and A remains usable.
    let ref_b_npz = ref_b_dir.join("ai_reference.npz");
    let ref_b_manifest = ref_b_dir.join("ai_reference_manifest.json");
    let _ = fs::remove_file(&ref_b_npz);
    let _ = fs::remove_file(&ref_b_manifest);
    fs::create_dir_all(&ref_b_npz).unwrap();
    let _ = h.ok("ai_model_switch", json!({ "modelId": "ccip-test" }));
    let st_fail = wait_switch_done(&h, Duration::from_secs(15));
    assert_eq!(st_fail["active_id"], json!("arcface-default"), "{st_fail}");
    assert_eq!(st_fail["switch"]["state"], json!("failed"), "{st_fail}");
    assert!(
        st_fail["switch"]["error"]
            .as_str()
            .unwrap_or("")
            .contains("发布"),
        "{st_fail}"
    );
    // No partial target manifest is left behind by the failed publication.
    assert!(
        !ref_b_manifest.exists(),
        "failed publish must not leave a manifest"
    );
    // A remains intact and usable.
    assert_eq!(sha256_of(&ref_a_path), ref_a_hash);
    assert_eq!(
        h.ok("ai_reference_status", json!({}))["state"],
        json!("ready")
    );
    let id_a_after_fail = h.ok(
        "ai_identify",
        json!({ "assetIds": [unnamed_id], "topK": 5 }),
    );
    assert_eq!(
        id_a_after_fail["results"][0]["candidates"][0]["char"],
        json!("Alpha")
    );
    let _ = fs::remove_dir_all(&ref_b_npz);
    // Retry succeeds and B reference is rebuilt cleanly.
    let _ = h.ok("ai_model_switch", json!({ "modelId": "ccip-test" }));
    let st_retry = wait_switch_done(&h, Duration::from_secs(15));
    assert_eq!(st_retry["active_id"], json!("ccip-test"), "{st_retry}");
    assert_eq!(st_retry["switch"]["state"], json!("succeeded"));
    let _ = h.ok("ai_model_switch", json!({ "modelId": "arcface-default" }));
    assert_eq!(
        wait_switch_done(&h, Duration::from_secs(15))["active_id"],
        json!("arcface-default")
    );

    // --- 5) Interrupted switch recovery on restart -------------------------
    // Simulate a crash mid-rebuild: stale in-progress setting + temp files.
    h.ok(
        "set_setting",
        json!({
            "key": "ai_model_switch",
            "value": serde_json::to_string(&json!({
                "state": "rebuilding",
                "phase": "重建参照",
                "target_id": "ccip-test",
                "target_name": "Test ccip-test",
                "from_id": "arcface-default",
                "from_name": "ArcFace",
                "done": 1,
                "total": 5,
                "percent": 20.0,
                "started_at": 1,
                "finished_at": 0
            })).unwrap(),
        }),
    );
    fs::write(h.dir.join("reference-crash-temp.npz"), b"tmp").unwrap();
    let staging = h.dir.join("ai_models").join(".staging-crash");
    fs::create_dir_all(&staging).unwrap();
    fs::write(staging.join("partial.bin"), b"x").unwrap();
    let dir_path = h.dir.clone();
    let lib_path = h.lib.clone();
    drop(db);
    drop(h);
    // Reopen harness (simulates app restart with fresh in-process state).
    let h2 = Harness::open(&dir_path, &lib_path);
    let st_recovered = h2.ok("ai_model_switch_status", json!({}));
    assert_eq!(
        st_recovered["active_id"],
        json!("arcface-default"),
        "{st_recovered}"
    );
    assert_eq!(st_recovered["switch"]["state"], json!("failed"));
    assert_eq!(st_recovered["switch"]["phase"], json!("interrupted"));
    assert!(st_recovered["switch"]["error"]
        .as_str()
        .unwrap_or("")
        .contains("中断"));
    assert!(!dir_path.join("reference-crash-temp.npz").exists());
    assert!(!staging.exists());
    assert_eq!(sha256_of(&ref_a_path), ref_a_hash);
    assert_eq!(
        h2.ok("ai_reference_status", json!({}))["state"],
        json!("ready")
    );
    // Retry after interrupted recovery succeeds.
    let _ = h2.ok("ai_model_switch", json!({ "modelId": "ccip-test" }));
    let st_after = wait_switch_done(&h2, Duration::from_secs(15));
    assert_eq!(st_after["active_id"], json!("ccip-test"), "{st_after}");
    assert_eq!(st_after["switch"]["state"], json!("succeeded"));
    let _ = h2.ok("ai_model_switch", json!({ "modelId": "arcface-default" }));
    assert_eq!(
        wait_switch_done(&h2, Duration::from_secs(15))["active_id"],
        json!("arcface-default")
    );

    // --- 6) Model delete guard + isolation cleanup -------------------------
    assert!(h2
        .err("ai_model_delete", json!({ "modelId": "arcface-default" }))
        .contains("内置"));
    // Switch to B then try deleting active B -> refused.
    let _ = h2.ok("ai_model_switch", json!({ "modelId": "ccip-test" }));
    assert_eq!(
        wait_switch_done(&h2, Duration::from_secs(15))["active_id"],
        json!("ccip-test")
    );
    assert!(h2
        .err("ai_model_delete", json!({ "modelId": "ccip-test" }))
        .contains("当前使用"));
    let _ = h2.ok("ai_model_switch", json!({ "modelId": "arcface-default" }));
    assert_eq!(
        wait_switch_done(&h2, Duration::from_secs(15))["active_id"],
        json!("arcface-default")
    );
    let removed = h2.ok("ai_model_delete", json!({ "modelId": "ccip-test" }));
    assert_eq!(removed["removed"], json!(true));
    assert!(!dir_path
        .join("ai_models")
        .join("installed")
        .join("ccip-test")
        .exists());
    assert!(
        !ref_b_dir.exists(),
        "deleted model reference dir must be cleaned"
    );
    assert_eq!(sha256_of(&ref_a_path), ref_a_hash);
    let list_end = h2.ok("ai_models_list", json!({}));
    assert_eq!(list_end["models"].as_array().unwrap().len(), 1);
    assert_eq!(list_end["active_id"], json!("arcface-default"));
    // Manual metadata and library files still untouched after all operations.
    let db2 = h2.db();
    assert_eq!(snapshot_manual(&db2), manual_before);
    assert_eq!(library_files_hash(&lib_path), files_before);
    drop(db2);
    h2.cleanup();
    if let Some(prev) = prev_sidecar {
        std::env::set_var("AIMP_SIDECAR", prev);
    } else {
        std::env::remove_var("AIMP_SIDECAR");
    }
}
