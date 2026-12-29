//! Integration tests for tiered reference build fault tolerance, diagnostic
//! logging (`ai_reference.log`), and extended `ReferenceStatusInfo` / `AiStatus`
//! metadata fields. Uses strictly isolated temp libraries and a synthetic mock
//! sidecar (zero real library or real database access).

mod common;

use std::fs;
use std::path::{Path, PathBuf};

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

    // Copy the venv launcher isn't always portable; instead write a small batch/exe?
    // Wait: resolve_sidecar checks `<root>/.venv/Scripts/python.exe` + `ai_sidecar/main.py`.
    // Copying the real venv python.exe works because pyvenv.cfg sits one level up.
    fs::copy(&py, scripts_dir.join("python.exe")).unwrap();
    let src_pyvenv = py.parent().unwrap().parent().unwrap().join("pyvenv.cfg");
    if src_pyvenv.exists() {
        fs::copy(src_pyvenv, sidecar_dir.join(".venv").join("pyvenv.cfg")).unwrap();
    }

    // Synthetic sidecar: treats filenames containing "corrupt" as IMAGE_DECODE_ERROR
    // and writes a deterministic payload file without needing third-party libs.
    let script = r#"
import json, os, sys

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    req = json.loads(line)
    rid = req.get("id")
    cmd = req.get("cmd")
    p = req.get("payload") or {}
    if cmd == "build_reference":
        items = p.get("items") or []
        out_path = p["out"]
        names, decode_failed = [], []
        for it in items:
            path = it.get("path", "")
            fname = os.path.basename(path)
            if "corrupt" in fname:
                decode_failed.append({
                    "id": it.get("id"),
                    "char": it.get("char"),
                    "code": "IMAGE_DECODE_ERROR",
                    "reason": f"图片读取或解码失败：{path}",
                })
            else:
                names.append(it["char"])
        if names:
            with open(out_path, "wb") as f:
                f.write(("MOCK_NPZ:" + ",".join(names)).encode("utf-8"))
        resp = {
            "id": rid,
            "ok": True,
            "data": {
                "chars": len(set(names)),
                "reused": 0,
                "images": len(names),
                "skipped": len(decode_failed),
                "no_face": [],
                "decode_failed": decode_failed,
            },
        }
    else:
        resp = {"id": rid, "ok": True, "data": {"proto": 1}}
    sys.stdout.write(json.dumps(resp, ensure_ascii=True) + "\n")
    sys.stdout.flush()
"#;
    fs::write(pkg_dir.join("main.py"), script).unwrap();
    Some(sidecar_dir)
}

#[test]
fn reference_tiered_tolerance_metadata_and_log_roundtrip() {
    let h = Harness::new("ref-tolerance");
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

    // 2 characters: Alpha (5 images, 1 named corrupt -> tolerated!) and Beta (5 valid images)
    for i in 0..4 {
        make_image(
            &h.lib.join(format!("Alpha/a{i}.png")),
            32,
            32,
            [10 + i as u8, 20, 30],
        );
    }
    make_image(&h.lib.join("Alpha/corrupt_a4.png"), 32, 32, [99, 20, 30]);
    for i in 0..5 {
        make_image(
            &h.lib.join(format!("Beta/b{i}.png")),
            32,
            32,
            [40 + i as u8, 50, 60],
        );
    }
    h.scan();

    // 1) ai_status reports both model files and exact sizes
    let ai_st = h.ok("ai_status", json!({}));
    assert_eq!(ai_st["available"], json!(true), "{ai_st}");
    let mfiles = ai_st["model_files"].as_array().unwrap();
    assert_eq!(mfiles.len(), 2);
    assert_eq!(mfiles[0]["filename"], json!("face_detect_best_s.onnx"));
    assert_eq!(mfiles[0]["exists"], json!(true));
    assert_eq!(mfiles[0]["size"], json!(4096));
    assert_eq!(mfiles[1]["filename"], json!("insight_w600k_r50.onnx"));
    assert_eq!(mfiles[1]["size"], json!(8192));

    // 2) ai_reference_status before build reports planned_images, classified_images, missing file
    let before = h.ok("ai_reference_status", json!({}));
    assert_eq!(before["state"], json!("missing"), "{before}");
    assert_eq!(before["planned_images"], json!(10));
    assert_eq!(before["classified_images"], json!(10));
    assert_eq!(before["reference_file_exists"], json!(false));
    assert_eq!(before["reference_format"], json!("none"));
    assert_eq!(before["current_model_version"], json!("w600k_r50-f32-v2"));

    // 3) Build with 1/10 corrupt image (Alpha still has 4 valid) -> tolerated publish with warning!
    let built = h.ok("ai_build_reference", json!({}));
    assert_eq!(built["chars"], json!(2), "{built}");
    assert_eq!(built["images"], json!(9), "{built}");
    assert_eq!(built["decode_failed_count"], json!(1), "{built}");
    assert!(
        built["warning"]
            .as_str()
            .unwrap_or("")
            .contains("容错跳过 1 张"),
        "{built}"
    );
    let examples = built["decode_failed_examples"].as_array().unwrap();
    assert_eq!(examples.len(), 1);
    assert_eq!(examples[0]["filename"], json!("corrupt_a4.png"));
    assert_eq!(examples[0]["code"], json!("IMAGE_DECODE_ERROR"));

    let after = h.ok("ai_reference_status", json!({}));
    assert_eq!(after["state"], json!("ready"), "{after}");
    assert_eq!(after["reference_file_exists"], json!(true));
    assert!(after["reference_file_size"].as_u64().unwrap() > 0);
    assert_eq!(after["reference_format"], json!("incremental"));
    assert_eq!(after["manifest_model_version"], json!("w600k_r50-f32-v2"));
    assert_eq!(after["decode_failed_count"], json!(1));
    let detail = || h.ok("ai_reference_status", json!({"includePeople": true}));
    assert_eq!(
        detail()["people"][0]["cover_hash"],
        h.asset("Alpha", "a0.png")["content_hash"]
    );
    let cover = h.asset("Alpha", "a3.png");
    h.ok(
        "characters_set_cover",
        json!({"name":"Alpha", "assetId":cover["id"]}),
    );
    let ready = detail();
    assert_eq!(ready["state"], "ready");
    assert!(cover["content_hash"].is_string());
    assert_eq!(ready["sample_limit"], 24);
    assert_eq!(
        ready["people"][0],
        json!({
            "name":"Alpha", "library":5, "same_sample":true, "cover_hash":cover["content_hash"],
            "snapshot":{"used":4, "skipped":1, "failed":1}
        })
    );
    assert_eq!(ready["people"][1]["snapshot"]["used"], 5);
    let private = h.ok("ai_reference_status", json!({"includePeople":false}));
    assert_eq!(private["people"], json!([]));
    assert!(!private.to_string().contains("corrupt_a4"));

    let prev_npz_bytes = fs::read(h.dir.join("ai_reference.npz")).unwrap();
    let prev_manifest_raw = fs::read_to_string(h.dir.join("ai_reference_manifest.json")).unwrap();

    // 4) Add Gamma with ONLY corrupt photos -> depleted character hard-blocks & preserves old ref!
    make_image(&h.lib.join("Gamma/corrupt_g1.png"), 32, 32, [70, 80, 90]);
    make_image(&h.lib.join("Gamma/corrupt_g2.png"), 32, 32, [71, 80, 90]);
    h.scan();
    let err = h.err("ai_build_reference", json!({}));
    let stale = detail();
    assert_eq!(stale["people"][0], ready["people"][0]);
    assert_eq!(
        stale["people"][2],
        json!({
            "name":"Gamma", "library":2, "same_sample":false, "snapshot":null,
            "cover_hash":h.asset("Gamma","corrupt_g1.png")["content_hash"]
        })
    );
    assert!(
        err.contains("未替换原有参照库"),
        "expected block preserving old ref: {err}"
    );
    assert_eq!(
        fs::read(h.dir.join("ai_reference.npz")).unwrap(),
        prev_npz_bytes
    );
    assert_eq!(
        fs::read_to_string(h.dir.join("ai_reference_manifest.json")).unwrap(),
        prev_manifest_raw
    );

    // 5) Diagnostic log ai_reference.log recorded both ok_with_warnings and error
    let log_raw = fs::read_to_string(h.dir.join("ai_reference.log")).unwrap();
    let lines: Vec<Value> = log_raw
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert!(
        lines
            .iter()
            .any(|r| r["outcome"] == json!("ok_with_warnings")),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|r| r["outcome"] == json!("error")),
        "{lines:?}"
    );

    // Optional malformed detail never changes the usable flag or produces invented numbers.
    let manifest = h.dir.join("ai_reference_manifest.json");
    let mut value: Value = serde_json::from_str(&prev_manifest_raw).unwrap();
    value["person_counts"]["Alpha"]["used"] = json!(123);
    fs::write(&manifest, value.to_string()).unwrap();
    let invalid = detail();
    assert_eq!(invalid["usable"], true);
    assert_eq!(invalid["details_available"], false);
    assert!(invalid["people"][0]["snapshot"].is_null());
    value["plan"] = Value::Null;
    fs::write(&manifest, value.to_string()).unwrap();
    let legacy = detail();
    assert_eq!(legacy["reference_format"], "legacy");
    assert!(legacy["people"][0]["same_sample"].is_null());
    assert!(legacy["people"][0]["snapshot"].is_null());
    fs::write(&manifest, &prev_manifest_raw).unwrap();
    fs::write(h.dir.join("ai_reference.npz"), b"changed").unwrap();
    let mismatch = detail();
    assert_eq!(mismatch["usable"], false);
    assert!(mismatch["people"][0]["snapshot"].is_null());
    assert_eq!(mismatch["decode_failed_examples"], json!([]));

    // Restore env var
    if let Some(prev) = prev_sidecar {
        std::env::set_var("AIMP_SIDECAR", prev);
    } else {
        std::env::remove_var("AIMP_SIDECAR");
    }
    h.cleanup();
}
