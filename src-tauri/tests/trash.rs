//! Integration test for the recycle bin: move → list state → restore/purge.

use std::fs;
use std::path::{Path, PathBuf};

use aiimage_lib::commands::trash::{move_to_trash, purge_batch, restore_batch};
use aiimage_lib::core::{db, scan};
use image::RgbImage;
use rusqlite::Connection;

fn make_image(path: &Path, color: [u8; 3]) {
    let img = RgbImage::from_pixel(200, 200, image::Rgb(color));
    img.save(path).expect("save image");
}

fn setup() -> (Connection, PathBuf) {
    let dir = std::env::temp_dir().join(format!("aiimage-trash-{}", uuid::Uuid::new_v4()));
    let lib = dir.join("library");
    fs::create_dir_all(lib.join("美杜莎")).expect("mkdir");
    make_image(&lib.join("美杜莎/美杜莎_001.jpg"), [10, 20, 30]);
    make_image(&lib.join("美杜莎/美杜莎_002.jpg"), [40, 50, 60]);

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
    (conn, lib)
}

fn asset_ids(conn: &Connection) -> Vec<i64> {
    let mut stmt = conn
        .prepare("SELECT id FROM assets WHERE folder = '美杜莎' ORDER BY filename")
        .expect("prepare");
    let rows = stmt.query_map([], |r| r.get::<_, i64>(0)).expect("query");
    rows.filter_map(|r| r.ok()).collect()
}

#[test]
fn trash_restore_roundtrip() {
    let (conn, lib) = setup();
    let ids = asset_ids(&conn);
    assert_eq!(ids.len(), 2);

    let op = move_to_trash(&conn, &lib, &ids).expect("trash");
    assert!(lib.join("_aim_public_trash").join(&op).exists());
    assert!(!lib.join("美杜莎/美杜莎_001.jpg").exists());
    let folder: String = conn
        .query_row("SELECT folder FROM assets WHERE id = ?1", [ids[0]], |r| {
            r.get(0)
        })
        .expect("folder");
    assert_eq!(folder, "_aim_public_trash");

    let n = restore_batch(&conn, &op).expect("restore");
    assert_eq!(n, 2);
    assert!(lib.join("美杜莎/美杜莎_001.jpg").exists());
    assert!(lib.join("美杜莎/美杜莎_002.jpg").exists());
    let folder2: String = conn
        .query_row("SELECT folder FROM assets WHERE id = ?1", [ids[0]], |r| {
            r.get(0)
        })
        .expect("folder after restore");
    assert_eq!(folder2, "美杜莎");

    let _ = fs::remove_dir_all(lib.parent().unwrap());
}

#[test]
fn purge_deletes_files_assets_and_batch() {
    let (conn, lib) = setup();
    let ids = asset_ids(&conn);
    let op = move_to_trash(&conn, &lib, &ids).expect("trash");

    let purged = purge_batch(&conn, &op).expect("purge");
    assert_eq!(purged, 2);
    assert!(!lib.join("_aim_public_trash").join(&op).exists());
    let remaining: i64 = conn
        .query_row("SELECT COUNT(*) FROM assets", [], |r| r.get(0))
        .expect("assets");
    assert_eq!(remaining, 0);
    let ops: i64 = conn
        .query_row("SELECT COUNT(*) FROM ops WHERE id = ?1", [&op], |r| {
            r.get(0)
        })
        .expect("ops");
    assert_eq!(ops, 0);

    let _ = fs::remove_dir_all(lib.parent().unwrap());
}
