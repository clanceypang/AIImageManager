//! Integration test for character rename / merge / undo.
//! Uses generated images in a temp dir; never touches a real library.

use std::fs;
use std::path::{Path, PathBuf};

use aiimage_lib::commands::characters::{merge_character, rename_character, undo_character};
use aiimage_lib::core::{db, scan};
use image::RgbImage;
use rusqlite::Connection;

fn make_image(path: &Path, color: [u8; 3]) {
    let img = RgbImage::from_pixel(200, 200, image::Rgb(color));
    img.save(path).expect("save image");
}

fn setup() -> (Connection, PathBuf) {
    let dir = std::env::temp_dir().join(format!("aiimage-charops-{}", uuid::Uuid::new_v4()));
    let lib = dir.join("library");
    fs::create_dir_all(lib.join("美杜莎")).expect("mkdir");
    fs::create_dir_all(lib.join("云韵")).expect("mkdir");
    make_image(&lib.join("美杜莎/美杜莎_001.jpg"), [10, 20, 30]);
    make_image(&lib.join("美杜莎/美杜莎_002.jpg"), [40, 50, 60]);
    make_image(&lib.join("云韵/云韵_001.jpg"), [70, 80, 90]);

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

    // Character rows (as assign/import would have created them).
    for name in ["美杜莎", "云韵"] {
        conn.execute(
            "INSERT INTO characters (root_id, name, next_seq, created_at, updated_at)
             VALUES (1, ?1, 1, strftime('%s','now'), strftime('%s','now'))
             ON CONFLICT(root_id, name) DO NOTHING",
            [name],
        )
        .expect("insert character");
    }
    (conn, lib)
}

#[test]
fn rename_moves_files_and_undo_restores() {
    let (conn, lib) = setup();

    let op = rename_character(&conn, &lib, "美杜莎", "新名").expect("rename");
    assert!(lib.join("新名/新名_001.jpg").exists());
    assert!(lib.join("新名/新名_002.jpg").exists());
    assert!(!lib.join("美杜莎").exists(), "old folder should be removed");

    let folder: String = conn
        .query_row(
            "SELECT folder FROM assets WHERE filename = '新名_001.jpg'",
            [],
            |r| r.get(0),
        )
        .expect("folder after rename");
    assert_eq!(folder, "新名");
    let named: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM characters WHERE name = '新名'",
            [],
            |r| r.get(0),
        )
        .expect("character renamed");
    assert_eq!(named, 1);

    let n = undo_character(&conn, &op).expect("undo");
    assert_eq!(n, 2);
    assert!(lib.join("美杜莎/美杜莎_001.jpg").exists());
    assert!(!lib.join("新名").exists());
    let folder2: String = conn
        .query_row(
            "SELECT folder FROM assets WHERE filename = '美杜莎_001.jpg'",
            [],
            |r| r.get(0),
        )
        .expect("folder after undo");
    assert_eq!(folder2, "美杜莎");
    let named2: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM characters WHERE name = '美杜莎'",
            [],
            |r| r.get(0),
        )
        .expect("character restored");
    assert_eq!(named2, 1);

    let _ = fs::remove_dir_all(lib.parent().unwrap());
}

#[test]
fn merge_moves_files_and_undo_restores() {
    let (conn, lib) = setup();

    let op = merge_character(&conn, &lib, "云韵", "美杜莎").expect("merge");
    // 美杜莎 already has 001/002, so the merged file becomes 003.
    assert!(lib.join("美杜莎/美杜莎_003.jpg").exists());
    assert!(
        !lib.join("云韵").exists(),
        "source folder should be removed"
    );
    let folder: String = conn
        .query_row(
            "SELECT folder FROM assets WHERE filename = '美杜莎_003.jpg'",
            [],
            |r| r.get(0),
        )
        .expect("merged asset folder");
    assert_eq!(folder, "美杜莎");
    let from_rows: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM characters WHERE name = '云韵'",
            [],
            |r| r.get(0),
        )
        .expect("from character removed");
    assert_eq!(from_rows, 0);

    let n = undo_character(&conn, &op).expect("undo");
    assert_eq!(n, 1);
    assert!(lib.join("云韵/云韵_001.jpg").exists());
    let folder2: String = conn
        .query_row(
            "SELECT folder FROM assets WHERE filename = '云韵_001.jpg'",
            [],
            |r| r.get(0),
        )
        .expect("restored folder");
    assert_eq!(folder2, "云韵");
    let restored: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM characters WHERE name = '云韵'",
            [],
            |r| r.get(0),
        )
        .expect("from character restored");
    assert_eq!(restored, 1);

    let _ = fs::remove_dir_all(lib.parent().unwrap());
}
