mod common;
use common::{make_image, Harness};
use serde_json::json;

#[test]
fn browse_legacy_reject_changes_and_resume_on_independent_copy() {
    let h = Harness::new("public-isolation");
    make_image(&h.lib.join("sample.png"), 30, 50, [5, 9, 13]);
    std::fs::create_dir(h.lib.join("_docs")).unwrap();
    h.scan();
    assert_eq!(h.ok("setup_state", json!({}))["read_only"], true);
    let items = h.assets(json!({}));
    let id = items["items"][0]["id"].as_i64().unwrap();
    assert_eq!(h.ok("ai_status", json!({}))["available"], false);
    for action in [
        "assets_set_rating",
        "assets_toggle_favorite",
        "set_setting",
        "characters_create",
        "ops_assign",
        "trash_assets",
        "trash_purge",
        "organize_start",
        "organize_confirm",
        "import_run",
        "ai_build_reference",
        "ai_model_import",
        "ai_identify",
        "db_backup",
        "screening_draft_save",
    ] {
        let err = h.err(action, json!({"assetId":id,"rating":4}));
        assert!(err.contains("只允许浏览"), "{action}: {err}");
    }
    assert_eq!(std::fs::read_dir(&h.lib).unwrap().count(), 2);
    let copy = h.dir.join("copy");
    make_image(&copy.join("a.png"), 23, 37, [1, 2, 3]);
    h.ok("scan_library", json!({"root":copy}));
    assert_eq!(h.ok("setup_state", json!({}))["read_only"], false);
    let id = h.assets(json!({}))["items"][0]["id"].as_i64().unwrap();
    h.ok("assets_set_rating", json!({"assetId":id,"rating":4}));
    assert_eq!(h.assets(json!({}))["items"][0]["rating"], 4);
    std::fs::create_dir(copy.join("_回收站")).unwrap();
    assert!(h
        .err("assets_toggle_favorite", json!({"assetId":id}))
        .contains("只允许浏览"));
}
