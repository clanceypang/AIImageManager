//! IPC-level tests for setup, scan (incremental/move/missing), library query
//! filters/search/paging, tags, ratings/favorites, smart collections, system
//! commands (info / cache clear / backup), settings.

mod common;

use std::fs;
use std::thread::sleep;
use std::time::Duration;

use common::{make_image, make_pattern, Harness};
use serde_json::json;

#[test]
fn setup_scan_incremental_move_and_missing() {
    let h = Harness::new("scan");

    // Before any root: setup reports missing root, scanning a missing path errors.
    assert_eq!(h.ok("setup_state", json!({}))["has_root"], json!(false));
    assert!(h.ok("setup_state", json!({}))["active_root_id"].is_null());
    let err = h.err(
        "scan_library",
        json!({ "root": h.dir.join("nope").to_string_lossy() }),
    );
    assert!(err.contains("不存在"), "unexpected error: {err}");

    // Empty library scans cleanly.
    let stats = h.scan();
    assert_eq!(stats["count"], json!(0));
    assert_eq!(stats["inserted"], json!(0));

    make_image(&h.lib.join("美杜莎/美杜莎_001.jpg"), 64, 48, [200, 10, 10]);
    make_image(&h.lib.join("美杜莎/美杜莎_002.png"), 40, 30, [10, 200, 10]);
    make_image(&h.lib.join("美杜莎/extra/deep.png"), 24, 24, [10, 10, 200]);
    make_image(&h.lib.join("云韵/云韵_001.jpg"), 32, 32, [10, 10, 200]);
    make_image(&h.lib.join("loose.jpg"), 20, 20, [99, 99, 99]);
    make_image(
        &h.lib.join("_reserved_quarantine/skip.jpg"),
        20,
        20,
        [1, 2, 3],
    );
    make_image(
        &h.lib.join("_reserved_duplicates/skip2.jpg"),
        20,
        20,
        [3, 2, 1],
    );
    fs::write(h.lib.join("美杜莎/notes.txt"), b"not an image").unwrap();

    let stats = h.scan();
    assert_eq!(
        stats["count"],
        json!(5),
        "5 images, reserved/txt skipped: {stats}"
    );
    assert_eq!(stats["inserted"], json!(5));
    assert_eq!(stats["unchanged"], json!(0));
    assert_eq!(stats["missing"], json!(0));

    // Setup state + single-root visibility.
    let setup = h.ok("setup_state", json!({}));
    assert_eq!(setup["has_root"], json!(true));
    assert!(setup["active_root_id"].as_i64().is_some());
    assert_eq!(
        setup["library_root"],
        json!(std::fs::canonicalize(&h.lib).unwrap().to_string_lossy())
    );

    // Folder counts exclude reserved dirs; nested files belong to top folder.
    let folders = h.ok("folders_list", json!({}));
    let names: Vec<&str> = folders
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["云韵", "未命名", "美杜莎"]);
    let medusa = folders
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == json!("美杜莎"))
        .unwrap();
    assert_eq!(medusa["count"], json!(3));

    let deep = h.asset("美杜莎", "deep.png");
    assert_eq!(deep["width"], json!(24));

    // Characters: only real folders; loose images counted as unnamed.
    let cl = h.ok("characters_list", json!({}));
    assert_eq!(cl["unnamed"], json!(1));
    let chars = cl["characters"].as_array().unwrap();
    assert_eq!(chars.len(), 2);
    assert_eq!(chars[0]["name"], json!("美杜莎"));
    assert_eq!(chars[0]["count"], json!(3));
    assert_eq!(chars[1]["name"], json!("云韵"));

    // Idempotent rescan: all unchanged, nothing re-hashed.
    let stats = h.scan();
    assert_eq!(stats["count"], json!(5));
    assert_eq!(stats["unchanged"], json!(5));
    assert_eq!(stats["inserted"], json!(0));

    // Content change with a new mtime: hash updated and cached pHash invalidated.
    let id = h.asset_id("美杜莎", "美杜莎_001.jpg");
    h.db()
        .execute("UPDATE assets SET p_hash = 12345 WHERE id = ?1", [id])
        .unwrap();
    sleep(Duration::from_millis(1100));
    make_image(&h.lib.join("美杜莎/美杜莎_001.jpg"), 64, 48, [5, 250, 5]);
    let stats = h.scan();
    assert_eq!(
        stats["unchanged"],
        json!(4),
        "changed file re-hashed: {stats}"
    );
    assert_eq!(stats["count"], json!(5));
    let new_hash = h.asset("美杜莎", "美杜莎_001.jpg")["content_hash"].clone();
    let p_hash: Option<i64> = h
        .db()
        .query_row("SELECT p_hash FROM assets WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(
        p_hash.is_none(),
        "p_hash must be cleared when content changes"
    );

    // Delete a file externally -> marked missing, no longer listed as active.
    sleep(Duration::from_millis(1100));
    fs::remove_file(h.lib.join("云韵/云韵_001.jpg")).unwrap();
    let stats = h.scan();
    assert_eq!(stats["missing"], json!(1), "{stats}");
    assert_eq!(stats["count"], json!(4));
    assert_eq!(h.assets(json!({}))["total"], json!(4));

    // Move a file to another folder externally -> same asset row claimed by hash.
    sleep(Duration::from_millis(1100));
    let moved_id = h.asset_id("美杜莎", "美杜莎_002.png");
    h.ok(
        "assets_set_rating",
        json!({ "assetId": moved_id, "rating": 4 }),
    );
    fs::rename(
        h.lib.join("美杜莎/美杜莎_002.png"),
        h.lib.join("云韵/云韵_002.png"),
    )
    .unwrap();
    let stats = h.scan();
    assert_eq!(
        stats["claimed"],
        json!(1),
        "moved file claims its missing row: {stats}"
    );
    assert_eq!(stats["inserted"], json!(0));
    assert_eq!(stats["count"], json!(4));
    let claimed = h.asset("云韵", "云韵_002.png");
    assert_eq!(
        claimed["id"],
        json!(moved_id),
        "row identity preserved across move"
    );
    assert_eq!(claimed["rating"], json!(4), "metadata follows content");
    let _ = new_hash;

    // A file with same content at a new path while the old row is active is
    // a duplicate (new row), not a claim.
    make_image(&h.lib.join("云韵/云韵_003.jpg"), 32, 32, [1, 2, 3]);
    h.scan();
    let dup_src = h.db().query_row(
        "SELECT path FROM assets WHERE folder = '云韵' AND filename = '云韵_003.jpg' AND status = 'active'",
        [],
        |r| r.get::<_, String>(0),
    ).unwrap();
    fs::copy(&dup_src, h.lib.join("美杜莎/copy_of_003.jpg")).unwrap();
    let stats = h.scan();
    assert_eq!(
        stats["inserted"],
        json!(1),
        "duplicate copy is a new active row"
    );
    assert_eq!(stats["claimed"], json!(0));

    // Removing a directory removes its assets from the active set.
    sleep(Duration::from_millis(1100));
    fs::remove_dir_all(h.lib.join("美杜莎/extra")).unwrap();
    let stats = h.scan();
    assert_eq!(stats["missing"], json!(1));

    h.cleanup();
}

#[test]
fn library_filters_search_paging_and_escaping() {
    let h = Harness::new("filters");
    make_pattern(&h.lib.join("美杜莎/alpha_001.jpg"), 48, 48, 1);
    make_pattern(&h.lib.join("美杜莎/beta_002.jpg"), 48, 48, 2);
    make_pattern(&h.lib.join("美杜莎/gamma_003.jpg"), 48, 48, 3);
    make_pattern(&h.lib.join("云韵/delta_001.jpg"), 48, 48, 4);
    make_pattern(&h.lib.join("云韵/epsilon_002.jpg"), 48, 48, 5);
    make_image(&h.lib.join("loose100%.jpg"), 16, 16, [7, 7, 7]);
    h.scan();

    let id = |f: &str, name: &str| h.asset_id(f, name);
    let a = id("美杜莎", "alpha_001.jpg");
    let b = id("美杜莎", "beta_002.jpg");
    let c = id("美杜莎", "gamma_003.jpg");
    let d = id("云韵", "delta_001.jpg");
    let e = id("云韵", "epsilon_002.jpg");

    assert_eq!(h.assets(json!({}))["total"], json!(6));

    // Folder filter.
    assert_eq!(h.assets(json!({ "folder": "美杜莎" }))["total"], json!(3));
    assert_eq!(h.assets(json!({ "folder": "不存在" }))["total"], json!(0));

    // Ratings + clamping + batch commands.
    h.ok("assets_set_rating", json!({ "assetId": a, "rating": 5 }));
    h.ok("assets_set_rating", json!({ "assetId": b, "rating": 99 }));
    assert_eq!(
        h.asset("美杜莎", "beta_002.jpg")["rating"],
        json!(5),
        "rating clamps to 5"
    );
    h.ok("assets_set_rating", json!({ "assetId": b, "rating": -3 }));
    assert_eq!(
        h.asset("美杜莎", "beta_002.jpg")["rating"],
        json!(0),
        "rating clamps to 0"
    );
    h.ok(
        "assets_set_rating_many",
        json!({ "assetIds": [b, c], "rating": 3 }),
    );
    assert_eq!(h.asset("美杜莎", "beta_002.jpg")["rating"], json!(3));
    assert_eq!(h.asset("美杜莎", "gamma_003.jpg")["rating"], json!(3));
    assert_eq!(h.assets(json!({ "minRating": 4 }))["total"], json!(1));
    assert_eq!(h.assets(json!({ "minRating": 3 }))["total"], json!(3));

    // Favorites: toggle + batch truthy set.
    assert_eq!(
        h.ok("assets_toggle_favorite", json!({ "assetId": a })),
        json!(1)
    );
    assert_eq!(
        h.ok("assets_toggle_favorite", json!({ "assetId": d })),
        json!(1)
    );
    assert_eq!(h.assets(json!({ "favorite": true }))["total"], json!(2));
    assert_eq!(
        h.assets(json!({ "favorite": true, "folder": "美杜莎" }))["total"],
        json!(1)
    );
    assert_eq!(
        h.ok("assets_toggle_favorite", json!({ "assetId": d })),
        json!(0)
    );
    h.ok("assets_set_favorite_many", json!({ "assetIds": [d, e] }));
    assert_eq!(h.assets(json!({ "favorite": true }))["total"], json!(3));
    assert!(!h
        .err("assets_toggle_favorite", json!({ "assetId": 999999 }))
        .is_empty());

    // Tags: replace, dedupe, trim, orphan cleanup.
    h.ok(
        "asset_tags_set",
        json!({ "assetId": a, "tags": ["精选", " 红 ", "红", ""] }),
    );
    assert_eq!(
        h.ok("asset_tags_get", json!({ "assetId": a })),
        json!(["精选", "红"])
    );
    h.ok("asset_tags_set", json!({ "assetId": b, "tags": ["精选"] }));
    let tags = h.ok("tags_list", json!({}));
    assert_eq!(
        tags,
        json!([{ "name": "精选", "count": 2 }, { "name": "红", "count": 1 }])
    );
    assert_eq!(h.assets(json!({ "tag": "精选" }))["total"], json!(2));
    assert_eq!(
        h.assets(json!({ "tag": "红", "favorite": true }))["total"],
        json!(1)
    );
    // Moving one asset to another tag drops the now-orphan tag.
    h.ok(
        "asset_tags_set",
        json!({ "assetId": a, "tags": ["新标签"] }),
    );
    let tag_names: Vec<String> = h
        .db()
        .prepare("SELECT name FROM tags ORDER BY name")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .filter_map(|r| r.ok())
        .collect();
    assert_eq!(tag_names, vec!["新标签", "精选"]);
    assert_eq!(
        h.ok("tags_list", json!({})),
        json!([{ "name": "新标签", "count": 1 }, { "name": "精选", "count": 1 }])
    );
    // Clearing tags removes orphans.
    h.ok("asset_tags_set", json!({ "assetId": b, "tags": [] }));
    assert_eq!(h.ok("tags_list", json!({}))[0]["name"], json!("新标签"));

    // Search: FTS (>=3 chars), LIKE fallback (<3 chars), tags, character meta, escaping.
    assert_eq!(
        h.assets(json!({ "search": "alpha" }))["total"],
        json!(1),
        "FTS filename"
    );
    assert_eq!(
        h.assets(json!({ "search": "al" }))["total"],
        json!(1),
        "LIKE fallback (<3)"
    );
    assert_eq!(
        h.assets(json!({ "search": "美杜莎" }))["total"],
        json!(3),
        "FTS folder"
    );
    assert_eq!(
        h.assets(json!({ "search": "杜莎" }))["total"],
        json!(3),
        "LIKE folder"
    );
    assert_eq!(
        h.assets(json!({ "search": "新标签" }))["total"],
        json!(1),
        "tag search"
    );
    assert_eq!(h.assets(json!({ "search": "epsilon" }))["total"], json!(1));
    assert_eq!(
        h.assets(json!({ "search": "nothing-here" }))["total"],
        json!(0)
    );
    // LIKE wildcards in the query must be treated literally.
    assert_eq!(
        h.assets(json!({ "search": "%" }))["total"],
        json!(1),
        "'%' matches only literal '%' filename"
    );
    assert_eq!(
        h.assets(json!({ "search": "_" }))["total"],
        json!(5),
        "'_' matches only the 5 underscored filenames via fallback"
    );
    // FTS quote escaping must not error.
    let q = h.assets(json!({ "search": "alpha\" OR \"x" }));
    assert_eq!(q["total"], json!(0));
    let q = h.assets(json!({ "search": "x' OR 1=1 --" }));
    assert_eq!(q["total"], json!(0), "injection attempt matches nothing");

    // Character metadata search (source/author/display/note).
    h.ok(
        "characters_update",
        json!({ "name": "云韵", "source": "斗破苍穹", "author": "天蚕土豆", "rating": 1, "note": "云岚宗", "displayName": "云芝" }),
    );
    assert_eq!(h.assets(json!({ "search": "斗破苍穹" }))["total"], json!(2));
    assert_eq!(h.assets(json!({ "search": "云芝" }))["total"], json!(2));
    assert_eq!(h.assets(json!({ "search": "云岚宗" }))["total"], json!(2));
    assert_eq!(h.assets(json!({ "search": "天蚕" }))["total"], json!(2));
    // Search combines with other filters (AND).
    assert_eq!(
        h.assets(json!({ "search": "alpha", "favorite": true }))["total"],
        json!(1)
    );
    assert_eq!(
        h.assets(json!({ "search": "alpha", "folder": "云韵" }))["total"],
        json!(0)
    );

    // Paging: stable order across pages, filtered total, limit clamped.
    let page1 = h.assets(json!({ "limit": 2, "offset": 0 }));
    let page2 = h.assets(json!({ "limit": 2, "offset": 2 }));
    let page3 = h.assets(json!({ "limit": 2, "offset": 4 }));
    assert_eq!(page1["total"], json!(6));
    assert_eq!(page2["total"], json!(6));
    let ids: Vec<i64> = [&page1, &page2, &page3]
        .iter()
        .flat_map(|p| {
            p["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|a| a["id"].as_i64().unwrap())
        })
        .collect();
    let mut sorted = ids.clone();
    sorted.sort();
    assert_eq!(ids.len(), 6);
    let mut dedup = ids.clone();
    dedup.sort();
    dedup.dedup();
    assert_eq!(dedup.len(), 6, "no duplicates across pages");
    let paged = h.assets(json!({ "limit": 2, "offset": 0 }));
    let first_two: Vec<i64> = paged["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["id"].as_i64().unwrap())
        .collect();
    assert_eq!(first_two, ids[..2].to_vec(), "ordering stable across calls");
    assert_eq!(
        h.assets(json!({ "limit": 0, "offset": 0 }))["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        h.assets(json!({ "limit": 99999, "offset": 0 }))["items"]
            .as_array()
            .unwrap()
            .len(),
        6
    );
    assert_eq!(
        h.assets(json!({ "limit": 10, "offset": 100 }))["items"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    // Smart collections.
    let cid = h
        .ok(
            "collections_create",
            json!({ "name": "五星精选", "rulesJson": json!({ "minRating": 5 }).to_string() }),
        )
        .as_i64()
        .expect("collection id");
    assert!(h
        .err(
            "collections_create",
            json!({ "name": "bad", "rulesJson": "{" })
        )
        .contains("不正确"));
    assert!(h
        .err(
            "collections_create",
            json!({ "name": "  ", "rulesJson": "{}" })
        )
        .contains("不能为空"));
    // Same name updates rules in place (keeps id).
    let cid2 = h
        .ok(
            "collections_create",
            json!({ "name": "五星精选", "rulesJson": json!({ "folder": "云韵", "favorite": true }).to_string() }),
        )
        .as_i64()
        .unwrap();
    assert_eq!(cid, cid2, "upsert by name");
    let cols = h.ok("collections_list", json!({}));
    assert_eq!(cols.as_array().unwrap().len(), 1);
    assert_eq!(cols[0]["name"], json!("五星精选"));
    assert_eq!(cols[0]["count"], json!(2), "folder+favorite rule");
    let ca = h.ok(
        "collections_assets",
        json!({ "id": cid, "limit": 10, "offset": 0 }),
    );
    assert_eq!(ca["total"], json!(2));
    assert_eq!(h.assets(json!({ "collectionId": cid }))["total"], json!(2));
    // Combined collection rule AND query filters.
    assert_eq!(
        h.assets(json!({ "collectionId": cid, "search": "delta" }))["total"],
        json!(1)
    );
    // Missing collection id yields empty result rather than error.
    assert_eq!(
        h.assets(json!({ "collectionId": 424242 }))["total"],
        json!(0)
    );
    // Update rule to use search + tag.
    h.ok(
        "collections_create",
        json!({ "name": "五星精选", "rulesJson": json!({ "search": "alpha" }).to_string() }),
    );
    assert_eq!(h.ok("collections_list", json!({}))[0]["count"], json!(1));
    h.ok("collections_delete", json!({ "id": cid }));
    assert_eq!(
        h.ok("collections_list", json!({}))
            .as_array()
            .unwrap()
            .len(),
        0
    );

    // characters_detail for missing name -> null.
    assert!(h
        .ok("characters_detail", json!({ "name": "不存在" }))
        .is_null());

    h.cleanup();
}

#[test]
fn system_info_cache_clear_backup_and_settings() {
    let h = Harness::new("system");
    assert_eq!(h.ok("get_version", json!({})), json!("0.1.0"));
    assert!(h.ok("get_setting", json!({ "key": "missing" })).is_null());
    h.ok("set_setting", json!({ "key": "theme", "value": "dark" }));
    h.ok("set_setting", json!({ "key": "theme", "value": "light" }));
    assert_eq!(
        h.ok("get_setting", json!({ "key": "theme" })),
        json!("light")
    );

    make_image(&h.lib.join("美杜莎/美杜莎_001.jpg"), 64, 48, [200, 10, 10]);
    h.scan();
    let info = h.ok("system_info", json!({}));
    assert_eq!(info["asset_count"], json!(1));
    assert_eq!(info["thumb_count"], json!(0));
    assert!(info["db_size"].as_i64().unwrap() > 0);
    assert_eq!(info["data_dir"], json!(h.dir.to_string_lossy()));

    // cache_clear returns bytes actually freed and leaves the cache root.
    fs::create_dir_all(h.thumb_dir.join("ab")).unwrap();
    fs::write(h.thumb_dir.join("ab/x_320.jpg"), vec![1u8; 1000]).unwrap();
    fs::write(h.thumb_dir.join("ab/y_1280.jpg"), vec![2u8; 500]).unwrap();
    fs::write(h.thumb_dir.join("root.jpg"), vec![3u8; 250]).unwrap();
    let freed = h.ok("cache_clear", json!({})).as_i64().unwrap();
    assert_eq!(freed, 1750);
    assert!(h.thumb_dir.exists(), "cache root kept");
    assert!(!h.thumb_dir.join("ab").exists(), "empty subdirs removed");
    assert_eq!(h.ok("system_info", json!({}))["thumb_count"], json!(0));

    // Backups: VACUUM INTO produces a valid DB and retention keeps 5.
    let first = h.ok("db_backup", json!({}));
    let first_path = first.as_str().unwrap();
    assert!(std::path::Path::new(first_path).exists());
    {
        let bconn = rusqlite::Connection::open(first_path).unwrap();
        let n: i64 = bconn
            .query_row(
                "SELECT COUNT(*) FROM assets WHERE status = 'active'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1);
    }
    for _ in 0..6 {
        h.ok("db_backup", json!({}));
    }
    let backups: Vec<_> = fs::read_dir(h.dir.join("backup"))
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().map(|x| x == "db").unwrap_or(false))
        .collect();
    assert_eq!(backups.len(), 5, "retention keeps the latest 5 backups");

    // job_cancel records a flag for an id (does not panic for unknown ids).
    assert_eq!(
        h.ok("job_cancel", json!({ "id": "unknown-job" })),
        json!(true)
    );

    h.cleanup();
}
