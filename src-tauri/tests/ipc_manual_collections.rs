//! Integration tests for V3-19 manual collections (`collections` + `collection_assets`
//! from 006_tags.sql, zero new migrations) and Strategy A semantics.

mod common;

use common::{make_pattern, Harness};
use serde_json::{json, Value};

fn list_ids(res: &Value) -> Vec<i64> {
    res["items"]
        .as_array()
        .expect("items array")
        .iter()
        .map(|it| it["id"].as_i64().unwrap())
        .collect()
}

#[test]
fn manual_collections_crud_collision_multi_membership_strategy_a_and_cross_library() {
    let h = Harness::new("manual_collections_v3_19");
    let p1 = h.lib.join("Alice").join("a_01.jpg");
    let p2 = h.lib.join("Alice").join("a_02.jpg");
    let p3 = h.lib.join("Bob").join("b_01.jpg");
    make_pattern(&p1, 32, 32, 1);
    make_pattern(&p2, 32, 32, 2);
    make_pattern(&p3, 32, 32, 3);
    h.ok("scan_library", json!({ "root": h.lib.to_string_lossy() }));

    let all = h.ok("assets_list", json!({ "limit": 50, "offset": 0 }));
    let ids = list_ids(&all);
    assert_eq!(ids.len(), 3);
    let a1 = ids[0];
    let a2 = ids[1];

    // Favorite a1 & a2 (D2 guarantees kept=1 automatically).
    assert_eq!(h.ok("assets_toggle_favorite", json!({ "assetId": a1 })), 1);
    assert_eq!(h.ok("assets_toggle_favorite", json!({ "assetId": a2 })), 1);

    // 1. Bidirectional name collision protection (smart <-> manual).
    let smart_id = h
        .ok(
            "collections_create",
            json!({ "name": "智能规则集", "rulesJson": "{\"folder\":\"Alice\"}" }),
        )
        .as_i64()
        .unwrap();
    assert!(smart_id > 0);

    // Manual cannot overwrite smart
    let err_m_over_s = h.err("collections_create_manual", json!({ "name": "智能规则集" }));
    assert!(err_m_over_s.contains("智能集合"), "{err_m_over_s}");

    // Create 2 manual collections
    let c1 = h
        .ok("collections_create_manual", json!({ "name": "精选立绘" }))
        .as_i64()
        .unwrap();
    let c2 = h
        .ok("collections_create_manual", json!({ "name": "壁纸候选" }))
        .as_i64()
        .unwrap();

    // Smart cannot overwrite manual
    let err_s_over_m = h.err(
        "collections_create",
        json!({ "name": "精选立绘", "rulesJson": "{\"favorite\":true}" }),
    );
    assert!(err_s_over_m.contains("手动收藏集"), "{err_s_over_m}");

    // Duplicate manual name rejected
    let err_dup = h.err("collections_create_manual", json!({ "name": "精选立绘" }));
    assert!(err_dup.contains("手动收藏集"), "{err_dup}");

    // Rename collision against smart rejected; renaming smart rejected
    let err_ren_s = h.err(
        "collections_rename_manual",
        json!({ "collectionId": c1, "newName": "智能规则集" }),
    );
    assert!(err_ren_s.contains("智能集合"), "{err_ren_s}");
    let err_ren_kind = h.err(
        "collections_rename_manual",
        json!({ "collectionId": smart_id, "newName": "改名测试" }),
    );
    assert!(err_ren_kind.contains("手动收藏集"), "{err_ren_kind}");

    // Valid rename and rename back
    h.ok(
        "collections_rename_manual",
        json!({ "collectionId": c2, "newName": "壁纸候选_改" }),
    );
    h.ok(
        "collections_rename_manual",
        json!({ "collectionId": c2, "newName": "壁纸候选" }),
    );

    // 2. Single asset belongs to TWO manual collections; removing from one preserves the other.
    assert_eq!(
        h.ok(
            "collections_manual_add_assets",
            json!({ "collectionId": c1, "assetIds": [a1, a1, a2] }),
        ),
        2
    );
    // Idempotent repeat insert returns 0 newly inserted
    assert_eq!(
        h.ok(
            "collections_manual_add_assets",
            json!({ "collectionId": c1, "assetIds": [a1] }),
        ),
        0
    );
    assert_eq!(
        h.ok(
            "collections_manual_add_assets",
            json!({ "collectionId": c2, "assetIds": [a1] }),
        ),
        1
    );

    let a1_cols: Vec<i64> = h
        .ok("collections_for_asset", json!({ "assetId": a1 }))
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_i64().unwrap())
        .collect();
    assert_eq!(a1_cols.len(), 2);
    assert!(a1_cols.contains(&c1) && a1_cols.contains(&c2));

    // Remove a1 from c2 -> c1 still has a1 & a2; c2 becomes empty.
    assert_eq!(
        h.ok(
            "collections_manual_remove_assets",
            json!({ "collectionId": c2, "assetIds": [a1] }),
        ),
        1
    );
    assert_eq!(
        list_ids(&h.ok(
            "assets_list",
            json!({ "collectionId": c1, "limit": 50, "offset": 0 })
        )),
        vec![a1, a2]
    );
    assert_eq!(
        list_ids(&h.ok(
            "assets_list",
            json!({ "collectionId": c2, "limit": 50, "offset": 0 })
        )),
        Vec::<i64>::new()
    );

    // 3. Strategy A: Unfavoriting a1 preserves collection_assets membership & kept=1,
    // hides a1 from favorite-filtered Favorites Hall view, and re-favoriting restores it!
    assert_eq!(h.ok("assets_toggle_favorite", json!({ "assetId": a1 })), 0);

    // Favorites Hall query (`collectionId + favorite: true`) only shows a2
    let hall_c1 = h.ok(
        "assets_list",
        json!({ "collectionId": c1, "favorite": true, "limit": 50, "offset": 0 }),
    );
    assert_eq!(list_ids(&hall_c1), vec![a2]);

    // Gallery manual collection view (`collectionId` without favorite) STILL shows a1 & a2, and a1 has kept=1!
    let gal_c1 = h.ok(
        "assets_list",
        json!({ "collectionId": c1, "limit": 50, "offset": 0 }),
    );
    assert_eq!(list_ids(&gal_c1), vec![a1, a2]);
    let a1_row = gal_c1["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|it| it["id"].as_i64() == Some(a1))
        .unwrap();
    assert_eq!(a1_row["favorite"], 0);
    assert_eq!(a1_row["kept"], 1);

    // collections_list reports distinct count (2) vs favorite_count (1)
    let listed = h.ok("collections_list", json!({}));
    let c1_dto = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"].as_i64() == Some(c1))
        .unwrap();
    assert_eq!(c1_dto["kind"], "manual");
    assert_eq!(c1_dto["count"], 2);
    assert_eq!(c1_dto["favorite_count"], 1);

    // Re-favoriting a1 immediately restores it in Favorites Hall's c1 view!
    assert_eq!(h.ok("assets_toggle_favorite", json!({ "assetId": a1 })), 1);
    let hall_c1_restored = h.ok(
        "assets_list",
        json!({ "collectionId": c1, "favorite": true, "limit": 50, "offset": 0 }),
    );
    assert_eq!(list_ids(&hall_c1_restored), vec![a1, a2]);

    // 4. Cross-library isolation: switching to Library B shows 0 assets in c1 and rejects adding A's assets.
    let lib_b = h.dir.join("lib_b");
    make_pattern(&lib_b.join("Charlie").join("c_01.jpg"), 32, 32, 9);
    h.ok("scan_library", json!({ "root": lib_b.to_string_lossy() }));

    let c1_in_b = h.ok(
        "assets_list",
        json!({ "collectionId": c1, "limit": 50, "offset": 0 }),
    );
    assert_eq!(list_ids(&c1_in_b), Vec::<i64>::new());
    let listed_b = h.ok("collections_list", json!({}));
    let c1_dto_b = listed_b
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"].as_i64() == Some(c1))
        .unwrap();
    assert_eq!(c1_dto_b["count"], 0);
    assert_eq!(c1_dto_b["favorite_count"], 0);
    let err_foreign = h.err(
        "collections_manual_add_assets",
        json!({ "collectionId": c1, "assetIds": [a1] }),
    );
    assert!(err_foreign.contains("当前图库"), "{err_foreign}");

    // Switch back to Library A -> c1 memberships fully restored!
    h.ok("scan_library", json!({ "root": h.lib.to_string_lossy() }));
    assert_eq!(
        list_ids(&h.ok(
            "assets_list",
            json!({ "collectionId": c1, "limit": 50, "offset": 0 })
        )),
        vec![a1, a2]
    );

    // 5. Deleting a manual collection never deletes disk files or changes favorite/kept!
    h.ok("collections_delete", json!({ "id": c1 }));
    assert!(p1.exists() && p2.exists() && p3.exists());
    let after_del = h.ok("assets_list", json!({ "limit": 50, "offset": 0 }));
    let a1_after = after_del["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|it| it["id"].as_i64() == Some(a1))
        .unwrap();
    assert_eq!(a1_after["favorite"], 1);
    assert_eq!(a1_after["kept"], 1);
}
