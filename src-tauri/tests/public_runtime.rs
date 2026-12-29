mod common;

use aiimage_lib::core::ai::{resolve_sidecar, Sidecar};
use common::{make_image, Harness};
use serde_json::json;
use std::time::Duration;

// Run this binary from a disposable directory beside the extracted ZIP.
#[test]
#[ignore = "requires the optional packaged runtime"]
fn runtime_without_weights() {
    let h = Harness::new("public-runtime");
    make_image(&h.lib.join("sample.png"), 32, 32, [21, 22, 23]);
    h.scan();
    let paths = resolve_sidecar().expect("extract the public runtime beside the test executable");
    assert!(paths.models.is_none());
    assert!(paths
        .program
        .ends_with("ai_public_runtime/ai_public_runtime.exe"));
    let status = h.ok("ai_status", json!({}));
    assert_eq!(status["available"], false);
    assert!(status["reason"].as_str().unwrap().contains("模型"));
    let mut child = Sidecar::spawn(&paths).unwrap();
    let hello = child
        .request("hello", json!({}), Duration::from_secs(45))
        .unwrap();
    assert_eq!(hello["proto"], 1);
    assert_eq!(hello["models"], json!([]));
    let result = child
        .request("runtime_check", json!({}), Duration::from_secs(45))
        .unwrap();
    assert_eq!(result["square"], 9.0);
    assert_eq!(result["clusters"], 2);
    assert_eq!(h.assets(json!({}))["items"].as_array().unwrap().len(), 1);
}
