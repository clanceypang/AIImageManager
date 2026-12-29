//! IPC-level tests for the detail preview commands (docs/13 §3):
//! overview, original-pixel region, cancellation token, missing asset and
//! corrupt-file status separation through the real invoke handler.

mod common;

use base64::Engine as _;
use common::{make_image, Harness};
use image::GenericImageView;
use serde_json::json;

fn decode_data(dto: &serde_json::Value) -> image::DynamicImage {
    let data = dto["data"].as_str().expect("data");
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .expect("base64");
    image::load_from_memory(&bytes).expect("decode image")
}

#[test]
fn preview_commands_overview_region_cancel_and_errors() {
    let h = Harness::new("preview");
    make_image(&h.lib.join("人物甲/人物甲_001.png"), 120, 80, [200, 40, 40]);
    h.scan();
    let id = h.asset_id("人物甲", "人物甲_001.png");

    let ov = h.ok(
        "preview_overview",
        json!({ "assetId": id, "requestToken": "ov-1" }),
    );
    assert_eq!(ov["status"], "ok", "{ov}");
    assert_eq!(ov["asset_id"], json!(id));
    assert_eq!(ov["source_width"], json!(120));
    assert_eq!(ov["source_height"], json!(80));
    assert_eq!(ov["full_detail_available"], json!(true));
    let img = decode_data(&ov);
    assert_eq!(img.dimensions(), (120, 80));

    let reg = h.ok(
        "preview_region",
        json!({
            "assetId": id,
            "x": 10,
            "y": 12,
            "width": 30,
            "height": 20,
            "requestToken": "rg-1"
        }),
    );
    assert_eq!(reg["status"], "ok", "{reg}");
    assert_eq!(reg["asset_id"], json!(id));
    assert_eq!(reg["x"], json!(10));
    assert_eq!(reg["y"], json!(12));
    assert_eq!(reg["width"], json!(30));
    assert_eq!(reg["height"], json!(20));
    assert_eq!(reg["output_width"], json!(30));
    assert_eq!(reg["output_height"], json!(20));
    assert_eq!(reg["source_width"], json!(120));
    assert_eq!(reg["source_height"], json!(80));
    let img = decode_data(&reg);
    assert_eq!(img.dimensions(), (30, 20));
    let px = img.to_rgb8().get_pixel(5, 5).0;
    assert!(px[0] > 150 && px[1] < 90, "expected red crop, got {px:?}");

    // Unknown asset id -> structured missing (never an arbitrary path read).
    let missing = h.ok(
        "preview_overview",
        json!({ "assetId": 999_999, "requestToken": null }),
    );
    assert_eq!(missing["status"], "missing");
    let missing_reg = h.ok(
        "preview_region",
        json!({
            "assetId": 999_999,
            "x": 0,
            "y": 0,
            "width": 10,
            "height": 10,
            "requestToken": null
        }),
    );
    assert_eq!(missing_reg["status"], "missing");

    // A token cancelled before the request reaches the backend starts
    // cancelled and never returns pixels.
    h.ok("preview_cancel", json!({ "token": "pre-cancel-ipc" }));
    let cancelled = h.ok(
        "preview_overview",
        json!({ "assetId": id, "requestToken": "pre-cancel-ipc" }),
    );
    assert_eq!(cancelled["status"], "cancelled");
    assert!(cancelled["data"].is_null());

    // Corrupt file at the indexed path -> corrupt for both overview and region.
    std::fs::write(h.lib.join("人物甲/人物甲_001.png"), b"broken image bytes").unwrap();
    let corrupt = h.ok(
        "preview_overview",
        json!({ "assetId": id, "requestToken": null }),
    );
    assert_eq!(corrupt["status"], "corrupt", "{corrupt}");
    assert!(corrupt["message"].as_str().unwrap_or("").contains("损坏"));
    let corrupt_reg = h.ok(
        "preview_region",
        json!({
            "assetId": id,
            "x": 0,
            "y": 0,
            "width": 10,
            "height": 10,
            "requestToken": null
        }),
    );
    assert_eq!(corrupt_reg["status"], "corrupt", "{corrupt_reg}");

    h.cleanup();
}
