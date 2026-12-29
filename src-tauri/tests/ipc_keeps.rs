//! Integration tests for ordinary keep ("普通保留") persistence, D2 favorite
//! coupling, collection manual-vs-smart collision guard, duplicate annotation
//! protection, and migration 016 -> 017 zero-backfill upgrade (docs/22 TC-01..TC-09).

mod common;

use std::fs;

use aiimage_lib::core::{db, fileops};
use common::{make_image, make_pattern, Harness};
use rusqlite::Connection;
use serde_json::{json, Value};

const V16_SQL: &[&str] = &[
    include_str!("../migrations/001_init.sql"),
    include_str!("../migrations/002_assets.sql"),
    include_str!("../migrations/003_ops.sql"),
    include_str!("../migrations/004_dups.sql"),
    include_str!("../migrations/005_meta.sql"),
    include_str!("../migrations/006_tags.sql"),
    include_str!("../migrations/007_ai_feedback.sql"),
    include_str!("../migrations/008_character_meta.sql"),
    include_str!("../migrations/009_fileops.sql"),
    include_str!("../migrations/010_search.sql"),
    include_str!("../migrations/011_ai_runs.sql"),
    include_str!("../migrations/012_phash_cache.sql"),
    include_str!("../migrations/013_undo_seq.sql"),
    include_str!("../migrations/014_ops_safety.sql"),
    include_str!("../migrations/015_organize.sql"),
    include_str!("../migrations/016_characters_scope.sql"),
];

fn list_ids(res: &Value) -> Vec<i64> {
    res["items"]
        .as_array()
        .expect("items array")
        .iter()
        .map(|it| it["id"].as_i64().unwrap())
        .collect()
}

#[test]
fn tc01_tc02_tc03_tc04_confirm_idempotent_favorite_coupling_and_explicit_revoke() {
    let h = Harness::new("keeps_core");
    for i in 1..=20 {
        make_pattern(
            &h.lib.join("Alice").join(format!("a_{i:02}.jpg")),
            32,
            32,
            i,
        );
    }
    h.ok("scan_library", json!({ "root": h.lib.to_string_lossy() }));

    let all = h.ok("assets_list", json!({ "limit": 100, "offset": 0 }));
    let items = all["items"].as_array().unwrap();
    assert_eq!(items.len(), 20);
    // Initial state: none kept, none favorited.
    assert!(items.iter().all(|a| a["kept"] == 0 && a["favorite"] == 0));

    // TC-04: empty list rejected by backend.
    let err = h.err("keeps_confirm", json!({ "items": [] }));
    assert!(err.contains("至少选择 1 张"), "{err}");

    // TC-01: confirm 15 images (including duplicate IDs in payload) -> 15 active keeps, 0 favorites.
    let mut first_15: Vec<Value> = items[0..15]
        .iter()
        .map(|a| json!({ "asset_id": a["id"], "expected_hash": a["content_hash"] }))
        .collect();
    // Add duplicate entry to verify deduplication.
    first_15.push(first_15[0].clone());

    let c1 = h.ok(
        "keeps_confirm",
        json!({
            "items": first_15,
            "scopeKey": "char:Alice|scope:all",
            "clientRequestId": "req-1"
        }),
    );
    assert_eq!(c1["requested"], 15);
    assert_eq!(c1["newly_kept"], 15);
    assert_eq!(c1["already_kept"], 0);
    assert_eq!(c1["effective_total"], 15);
    assert_eq!(c1["rejected"].as_array().unwrap().len(), 0);

    // Repeat with same clientRequestId -> idempotent same batch.
    let c1_replay = h.ok(
        "keeps_confirm",
        json!({
            "items": first_15,
            "scopeKey": "char:Alice|scope:all",
            "clientRequestId": "req-1"
        }),
    );
    assert_eq!(c1_replay["batch_id"], c1["batch_id"]);
    assert_eq!(c1_replay["effective_total"], 15);

    // Repeat with new request (no clientRequestId) -> 0 newly_kept, 15 already_kept.
    let c2 = h.ok("keeps_confirm", json!({ "items": first_15 }));
    assert_eq!(c2["newly_kept"], 0);
    assert_eq!(c2["already_kept"], 15);
    assert_eq!(c2["effective_total"], 15);

    let summary = h.ok("keeps_summary", json!({}));
    assert_eq!(summary["active_kept_count"], 15);
    assert_eq!(summary["active_favorite_count"], 0);

    let kept_only = h.ok("assets_list", json!({ "kept": true, "limit": 100 }));
    assert_eq!(kept_only["total"], 15);
    assert!(kept_only["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|a| a["kept"] == 1 && a["favorite"] == 0));

    // TC-02a: manually favorite 5 of the 15 kept images, then unfavorite all 5 -> favorite=0, kept still 15!
    let ids_15: Vec<i64> = items[0..15]
        .iter()
        .map(|a| a["id"].as_i64().unwrap())
        .collect();
    h.ok(
        "assets_set_favorite_many",
        json!({ "assetIds": &ids_15[0..5] }),
    );
    assert_eq!(h.ok("keeps_summary", json!({}))["active_favorite_count"], 5);
    for id in &ids_15[0..5] {
        let fav = h.ok("assets_toggle_favorite", json!({ "assetId": id }));
        assert_eq!(fav, 0);
    }
    let summary_after_unfav = h.ok("keeps_summary", json!({}));
    assert_eq!(summary_after_unfav["active_favorite_count"], 0);
    assert_eq!(summary_after_unfav["active_kept_count"], 15);

    // TC-02b: favoriting an unkept image (#16) automatically grants ordinary keep in the same transaction;
    // unfavoriting #16 leaves it kept!
    let id16 = items[15]["id"].as_i64().unwrap();
    assert_eq!(
        h.ok("assets_toggle_favorite", json!({ "assetId": id16 })),
        1
    );
    assert_eq!(h.ok("keeps_summary", json!({}))["active_kept_count"], 16);
    assert_eq!(
        h.ok("assets_toggle_favorite", json!({ "assetId": id16 })),
        0
    );
    assert_eq!(h.ok("keeps_summary", json!({}))["active_kept_count"], 16);
    assert_eq!(h.ok("keeps_summary", json!({}))["active_favorite_count"], 0);

    // TC-03: explicit keeps_revoke soft-revokes keep without deleting files or clearing favorite.
    // Re-favorite id16 first so we verify still_favorited_ids reporting & favorite preservation.
    assert_eq!(
        h.ok("assets_toggle_favorite", json!({ "assetId": id16 })),
        1
    );
    let rev = h.ok(
        "keeps_revoke",
        json!({ "assetIds": [ids_15[0], ids_15[1], id16] }),
    );
    assert_eq!(rev["revoked"], 3);
    assert_eq!(rev["still_favorited_ids"], json!([id16]));
    let summary_after_rev = h.ok("keeps_summary", json!({}));
    assert_eq!(summary_after_rev["active_kept_count"], 13);
    assert_eq!(summary_after_rev["active_favorite_count"], 1);
    // Original files untouched on disk.
    for i in 1..=20 {
        assert!(h.lib.join("Alice").join(format!("a_{i:02}.jpg")).exists());
    }
}

#[test]
fn tc05_tc06_rollback_content_changed_and_cross_library_isolation() {
    let h = Harness::new("keeps_iso");
    let lib_a = h.lib.clone();
    let lib_b = h.dir.join("library_b");
    fs::create_dir_all(&lib_b).unwrap();

    let a1_path = lib_a.join("Alice").join("a1.jpg");
    let a2_path = lib_a.join("Alice").join("a2.jpg");
    make_pattern(&a1_path, 24, 24, 1);
    make_pattern(&a2_path, 24, 24, 2);
    make_pattern(&lib_b.join("Bob").join("b1.jpg"), 24, 24, 99);

    h.ok("scan_library", json!({ "root": lib_a.to_string_lossy() }));
    let list_a = h.ok("assets_list", json!({ "limit": 50 }));
    let a_items = list_a["items"].as_array().unwrap();
    let a1_id = a_items[0]["id"].as_i64().unwrap();
    let a1_hash = a_items[0]["content_hash"].as_str().unwrap().to_string();
    let a2_id = a_items[1]["id"].as_i64().unwrap();
    let a2_hash = a_items[1]["content_hash"].as_str().unwrap().to_string();

    // TC-05a: invalid asset ID in batch rolls back entire transaction (zero half-write).
    let partial_bad = h.ok(
        "keeps_confirm",
        json!({
            "items": [
                { "asset_id": a1_id, "expected_hash": a1_hash },
                { "asset_id": 999999 }
            ]
        }),
    );
    assert_eq!(partial_bad["effective_total"], 0);
    assert_eq!(partial_bad["rejected"].as_array().unwrap().len(), 1);
    assert_eq!(partial_bad["rejected"][0]["reason"], "not_found");
    assert_eq!(h.ok("keeps_summary", json!({}))["active_kept_count"], 0);

    // TC-05b: in-place content replacement rejected when stale expected_hash is sent;
    // AND when already kept before replacement, query reports keep_content_changed = true!
    let ok_confirm = h.ok(
        "keeps_confirm",
        json!({
            "items": [
                { "asset_id": a1_id, "expected_hash": a1_hash },
                { "asset_id": a2_id, "expected_hash": a2_hash }
            ]
        }),
    );
    assert_eq!(ok_confirm["effective_total"], 2);

    // Overwrite a1.jpg in place with different dimensions & pixels, then rescan.
    std::thread::sleep(std::time::Duration::from_millis(20));
    make_image(&a1_path, 40, 40, [200, 10, 10]);
    h.ok("scan_library", json!({ "root": lib_a.to_string_lossy() }));

    let stale_confirm = h.ok(
        "keeps_confirm",
        json!({
            "items": [
                { "asset_id": a1_id, "expected_hash": a1_hash }
            ]
        }),
    );
    assert_eq!(stale_confirm["effective_total"], 0);
    assert_eq!(stale_confirm["rejected"][0]["reason"], "content_changed");

    let list_a_after = h.ok("assets_list", json!({ "kept": true, "limit": 50 }));
    let a1_after = list_a_after["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"].as_i64() == Some(a1_id))
        .unwrap();
    assert_eq!(a1_after["keep_content_changed"], true);

    // TC-06: switch to library B -> library A keeps are invisible and cannot be modified from B.
    let switch_res = h.ok("scan_library", json!({ "root": lib_b.to_string_lossy() }));
    assert_eq!(switch_res["switched"], true);
    assert_eq!(h.ok("keeps_summary", json!({}))["active_kept_count"], 0);
    assert_eq!(
        list_ids(&h.ok("assets_list", json!({ "kept": true }))).len(),
        0
    );

    let cross_confirm = h.ok("keeps_confirm", json!({ "items": [{ "asset_id": a1_id }] }));
    assert_eq!(cross_confirm["effective_total"], 0);
    assert_eq!(cross_confirm["rejected"][0]["reason"], "wrong_library");

    let cross_rev_err = h.err("keeps_revoke", json!({ "assetIds": [a1_id] }));
    assert!(cross_rev_err.contains("不在当前图库"), "{cross_rev_err}");

    // Switch back to library A -> keeps intact.
    h.ok("scan_library", json!({ "root": lib_a.to_string_lossy() }));
    assert_eq!(h.ok("keeps_summary", json!({}))["active_kept_count"], 2);
}

#[test]
fn tc07_migration_016_to_017_zero_backfill_legacy_favorites() {
    let dir = std::env::temp_dir().join(format!("aiimage-mig017-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("app.db");

    {
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;")
            .unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at INTEGER NOT NULL);",
        )
        .unwrap();
        for (i, sql) in V16_SQL.iter().enumerate() {
            let tx = conn.unchecked_transaction().unwrap();
            tx.execute_batch(sql).unwrap();
            tx.execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, 0)",
                [(i + 1) as i64],
            )
            .unwrap();
            tx.commit().unwrap();
        }
        conn.execute(
            "INSERT INTO roots (id, path, label, enabled, created_at) VALUES (1, 'C:\\legacy', '', 1, 0)",
            [],
        )
        .unwrap();
        for i in 1..=10 {
            conn.execute(
                "INSERT INTO assets (id, root_id, rel_path, path, folder, filename, ext, size, mtime,
                                     width, height, content_hash, status, added_at, favorite)
                 VALUES (?1, 1, ?2, ?3, 'Alice', ?4, 'jpg', 100, 1, 10, 10, ?5, 'active', 0, 1)",
                rusqlite::params![
                    i,
                    format!("Alice/old_{i}.jpg"),
                    format!(r"C:\legacy\Alice\old_{i}.jpg"),
                    format!("old_{i}.jpg"),
                    format!("oldhash_{i}")
                ],
            )
            .unwrap();
        }
    }

    // Upgrade via db::init -> applies migration 017 with ZERO backfill of legacy favorite=1.
    let conn = db::init(&db_path).expect("upgrade to 017");
    let max_ver: i64 = conn
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(max_ver, 17);
    let fav_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM assets WHERE favorite = 1", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(fav_count, 10, "legacy favorites preserved");
    let keep_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM asset_keeps", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        keep_count, 0,
        "legacy favorites must NOT be backfilled into asset_keeps"
    );
    drop(conn);

    // Reopen is idempotent.
    let again = db::init(&db_path).expect("reopen 017");
    let mig_count: i64 = again
        .query_row("SELECT COUNT(*) FROM schema_migrations", [], |r| r.get(0))
        .unwrap();
    assert_eq!(mig_count, 17);
    drop(again);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn tc08_tc09_manual_collection_protection_and_dup_annotation_guard() {
    let h = Harness::new("keeps_guards");
    // Two identical copies inside same character folder for exact duplicate test.
    make_image(
        &h.lib.join("Alice").join("copy1.jpg"),
        20,
        20,
        [10, 120, 220],
    );
    make_image(
        &h.lib.join("Alice").join("copy2.jpg"),
        20,
        20,
        [10, 120, 220],
    );
    h.ok("scan_library", json!({ "root": h.lib.to_string_lossy() }));

    let items = h.ok("assets_list", json!({ "limit": 20 }))["items"]
        .as_array()
        .unwrap()
        .clone();
    let id1 = items[0]["id"].as_i64().unwrap();
    let id2 = items[1]["id"].as_i64().unwrap();

    // TC-08: seed a manual collection directly in SQLite and verify collections_create refuses to overwrite it.
    let db_path = h.dir.join("app.db");
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.execute(
            "INSERT INTO collections (name, kind, rules_json, created_at) VALUES ('精选', 'manual', NULL, 0)",
            [],
        )
        .unwrap();
        let manual_id: i64 = conn
            .query_row(
                "SELECT id FROM collections WHERE name = '精选'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        conn.execute(
            "INSERT INTO collection_assets (collection_id, asset_id) VALUES (?1, ?2)",
            rusqlite::params![manual_id, id1],
        )
        .unwrap();
    }

    let col_err = h.err(
        "collections_create",
        json!({ "name": "精选", "rulesJson": json!({ "favorite": true }).to_string() }),
    );
    assert!(col_err.contains("手动收藏集"), "{col_err}");
    {
        let conn = Connection::open(&db_path).unwrap();
        let kind: String = conn
            .query_row(
                "SELECT kind FROM collections WHERE name = '精选'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(kind, "manual");
        let member_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM collection_assets", [], |r| r.get(0))
            .unwrap();
        assert_eq!(member_count, 1);
    }

    // TC-09: mark non-keeper copy2 as ordinary keep -> fileops::asset_unique_annotation_reason returns "普通保留"
    // and dups_process refuses to auto-clean it!
    h.ok("keeps_confirm", json!({ "items": [{ "asset_id": id2 }] }));
    {
        let conn = Connection::open(&db_path).unwrap();
        let reason = fileops::asset_unique_annotation_reason(&conn, id2);
        assert_eq!(reason.as_deref(), Some("普通保留"));
    }

    h.ok("dups_detect", json!({ "kind": "exact" }));
    let groups = h.ok("dups_list", json!({}));
    let gid = groups["groups"][0]["id"].as_i64().unwrap();
    h.ok("dups_set_keeper", json!({ "groupId": gid, "assetId": id1 }));
    let proc_res = h.ok("dups_process", json!({ "groupIds": [gid] }));
    assert_eq!(proc_res["recycled"], 0);
    assert_eq!(proc_res["skipped"], 1);
    assert!(proc_res["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m.as_str().unwrap_or("").contains("普通保留")));
    assert!(h.lib.join("Alice").join("copy2.jpg").exists());

    // After explicit keeps_revoke, ordinary-keep annotation is cleared.
    h.ok("keeps_revoke", json!({ "assetIds": [id2] }));
    {
        let conn = Connection::open(&db_path).unwrap();
        assert_eq!(fileops::asset_unique_annotation_reason(&conn, id2), None);
    }
}
