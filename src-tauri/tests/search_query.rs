//! R3 query/search tests: filtered totals, paging, FTS5 trigram search,
//! escaped LIKE fallback, character metadata search and trigger sync.

use std::fs;
use std::path::Path;

use aiimage_lib::core::db;
use aiimage_lib::core::scan;
use aiimage_lib::core::search::{query_assets, AssetQuery};
use image::{Rgb, RgbImage};
use rusqlite::Connection;

fn make_image(path: &Path, color: [u8; 3]) {
    let img = RgbImage::from_pixel(64, 64, Rgb(color));
    img.save(path).expect("save image");
}

fn setup() -> (Connection, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("aiimage-search-{}", uuid::Uuid::new_v4()));
    let lib = dir.join("library");
    fs::create_dir_all(lib.join("美杜莎")).expect("mkdir");
    fs::create_dir_all(lib.join("云韵")).expect("mkdir");
    make_image(&lib.join("美杜莎/landscape_001.jpg"), [10, 20, 30]);
    make_image(&lib.join("美杜莎/100%ok.jpg"), [40, 50, 60]);
    make_image(&lib.join("云韵/portrait_002.png"), [70, 80, 90]);

    let conn = db::init(&dir.join("test.db")).expect("init db");
    let root = lib.to_string_lossy().to_string();
    conn.execute(
        "INSERT INTO roots (path, label, enabled, created_at)
         VALUES (?1, '', 1, strftime('%s', 'now'))",
        [&root],
    )
    .expect("insert root");
    let root_id: i64 = conn
        .query_row("SELECT id FROM roots WHERE path = ?1", [&root], |r| {
            r.get(0)
        })
        .expect("root id");
    scan::scan_root(&conn, root_id, &lib).expect("scan");
    conn.execute(
        "UPDATE characters SET source = '仙侠作品', author = '张三' WHERE name = '美杜莎'",
        [],
    )
    .expect("character meta");
    (conn, dir)
}

fn search(conn: &Connection, q: &str) -> Vec<String> {
    let (items, _) = query_assets(
        conn,
        &AssetQuery {
            search: Some(q.to_string()),
            limit: 100,
            ..Default::default()
        },
    )
    .expect("search");
    items.into_iter().map(|a| a.filename).collect()
}

#[test]
fn fts_and_fallback_search_work() {
    let (conn, dir) = setup();

    // >= 3 chars: FTS5 trigram on filename (substring).
    let hits = search(&conn, "landscape");
    assert_eq!(hits, vec!["landscape_001.jpg".to_string()]);
    let hits = search(&conn, "scape_00");
    assert_eq!(hits, vec!["landscape_001.jpg".to_string()]);

    // Character metadata via short LIKE path (2 chars).
    let hits = search(&conn, "仙侠");
    assert_eq!(
        hits.len(),
        2,
        "both 美杜莎 images match by character source"
    );
    assert!(hits.iter().all(|f| f != "portrait_002.png"));

    // Author (2 chars) and note-like fields.
    assert_eq!(search(&conn, "张三").len(), 2);

    // LIKE wildcard escaping: '_' is literal, not a wildcard.
    let hits = search(&conn, "_");
    assert_eq!(hits.len(), 2, "only filenames with a literal underscore");
    assert!(!hits.iter().any(|f| f == "100%ok.jpg"));
    let pct = search(&conn, "%");
    assert_eq!(pct, vec!["100%ok.jpg".to_string()]);
    assert_eq!(search(&conn, "%ok").len(), 1);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn filtered_totals_paging_and_trigger_sync() {
    let (conn, dir) = setup();

    let (items, total) = query_assets(
        &conn,
        &AssetQuery {
            folder: Some("云韵".into()),
            limit: 10,
            offset: 0,
            ..Default::default()
        },
    )
    .expect("folder query");
    assert_eq!(total, 1, "total must reflect the folder filter");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].filename, "portrait_002.png");

    let (page1, total) = query_assets(
        &conn,
        &AssetQuery {
            limit: 2,
            offset: 0,
            ..Default::default()
        },
    )
    .expect("page 1");
    assert_eq!(total, 3);
    assert_eq!(page1.len(), 2);
    let (page2, _) = query_assets(
        &conn,
        &AssetQuery {
            limit: 2,
            offset: 2,
            ..Default::default()
        },
    )
    .expect("page 2");
    assert_eq!(page2.len(), 1);
    assert_ne!(page1[0].id, page2[0].id);

    // Renaming a filename in the DB keeps the FTS index in sync via triggers.
    conn.execute(
        "UPDATE assets SET filename = 'quantum_fox.jpg' WHERE filename = 'landscape_001.jpg'",
        [],
    )
    .expect("rename asset row");
    assert_eq!(search(&conn, "landscape").len(), 0);
    assert_eq!(search(&conn, "quantum").len(), 1);

    let _ = fs::remove_dir_all(&dir);
}
