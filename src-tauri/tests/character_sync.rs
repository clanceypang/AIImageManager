//! R1 tests: scanning synchronizes the `characters` table, corrects `next_seq`,
//! skips reserved `_` folders and maps root-level files to `未命名`.

use std::fs;
use std::path::{Path, PathBuf};

use aiimage_lib::core::{db, fileops, names, paths, scan};
use image::{Rgb, RgbImage};
use rusqlite::Connection;

fn make_image(path: &Path, color: [u8; 3]) {
    let img = RgbImage::from_pixel(64, 64, Rgb(color));
    img.save(path).expect("save image");
}

fn setup() -> (Connection, PathBuf, i64) {
    let dir = std::env::temp_dir().join(format!("aiimage-r1-sync-{}", uuid::Uuid::new_v4()));
    let lib = dir.join("library");
    fs::create_dir_all(lib.join("美杜莎")).expect("mkdir");
    fs::create_dir_all(lib.join("云韵")).expect("mkdir");
    fs::create_dir_all(lib.join("_隔离区")).expect("mkdir");
    fs::create_dir_all(lib.join("_aim_public_trash")).expect("mkdir");
    fs::create_dir_all(lib.join("_aim_public_import")).expect("mkdir");
    fs::create_dir_all(lib.join("_aim_public_docs")).expect("mkdir");

    make_image(&lib.join("美杜莎/美杜莎_001.jpg"), [10, 20, 30]);
    make_image(&lib.join("美杜莎/IMG_0002.jpg"), [11, 21, 31]);
    make_image(&lib.join("云韵/photo.jpg"), [70, 80, 90]);
    make_image(&lib.join("root_scatter.jpg"), [1, 2, 3]);
    make_image(&lib.join("_隔离区/quarantine.jpg"), [100, 100, 100]);
    make_image(&lib.join("_aim_public_trash/old.jpg"), [110, 110, 110]);
    make_image(&lib.join("_aim_public_import/staging.jpg"), [120, 120, 120]);
    fs::write(lib.join("_aim_public_docs/readme.txt"), b"docs").expect("write");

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
    let stats = scan::scan_root(&conn, root_id, &lib).expect("scan");
    assert_eq!(stats.count, 4, "only non-reserved images are indexed");
    (conn, lib, root_id)
}

#[test]
fn scan_syncs_characters_and_skips_reserved() {
    let (conn, lib, root_id) = setup();

    let mut folders: Vec<String> = {
        let mut stmt = conn
            .prepare("SELECT DISTINCT folder FROM assets ORDER BY folder")
            .expect("prepare");
        let rows = stmt.query_map([], |r| r.get(0)).expect("query");
        rows.filter_map(|r| r.ok()).collect()
    };
    folders.sort();
    assert_eq!(folders, vec!["云韵", "未命名", "美杜莎"]);

    let scatter_folder: String = conn
        .query_row(
            "SELECT folder FROM assets WHERE filename = 'root_scatter.jpg'",
            [],
            |r| r.get(0),
        )
        .expect("scatter folder");
    assert_eq!(scatter_folder, paths::UNNAMED_FOLDER);

    let seq = |name: &str| -> i64 {
        conn.query_row(
            "SELECT next_seq FROM characters WHERE name = ?1",
            [name],
            |r| r.get(0),
        )
        .unwrap_or(-1)
    };
    assert_eq!(seq("美杜莎"), 3, "max file seq 2 + 1");
    assert_eq!(seq("云韵"), 1, "no numeric seq yet");
    assert!(
        conn.query_row(
            "SELECT COUNT(*) FROM characters WHERE name LIKE '\\_%' ESCAPE '\\'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap_or(-1)
            == 0,
        "reserved folders must not create characters"
    );

    let chars = names::list_char_counts(&conn).expect("list chars");
    assert_eq!(
        chars,
        vec![("美杜莎".to_string(), 2), ("云韵".to_string(), 1)]
    );

    // Assign the root-level scatter image to 美杜莎: must skip to seq 003.
    let scatter_id: i64 = conn
        .query_row(
            "SELECT id FROM assets WHERE filename = 'root_scatter.jpg'",
            [],
            |r| r.get(0),
        )
        .expect("id");
    let moves = fileops::plan_assign(&conn, &lib, &[scatter_id], "美杜莎").expect("plan");
    assert_eq!(moves[0].after_filename, "美杜莎_003.jpg");

    // Re-scan is idempotent: no duplicate rows.
    let stats = scan::scan_root(&conn, root_id, &lib).expect("rescan");
    assert_eq!(stats.inserted, 0);
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM assets", [], |r| r.get(0))
        .expect("count");
    assert_eq!(count, 4);
}

#[test]
fn rename_updates_next_seq_for_renamed_character() {
    let (conn, lib, _root_id) = setup();
    let op = aiimage_lib::commands::characters::rename_character(&conn, &lib, "美杜莎", "新名")
        .expect("rename");
    assert!(lib.join("新名/新名_001.jpg").exists());
    assert!(lib.join("新名/新名_002.jpg").exists());
    let next: i64 = conn
        .query_row(
            "SELECT next_seq FROM characters WHERE name = '新名'",
            [],
            |r| r.get(0),
        )
        .expect("next_seq");
    assert_eq!(next, 3, "renamed character keeps its sequence counter");
    // The renamed person can receive another image without collision.
    let cloud_id: i64 = conn
        .query_row("SELECT id FROM assets WHERE folder = '云韵'", [], |r| {
            r.get(0)
        })
        .expect("id");
    let moves = fileops::plan_assign(&conn, &lib, &[cloud_id], "新名").expect("plan");
    assert_eq!(moves[0].after_filename, "新名_003.jpg");
    // Undo restores files and the character row.
    aiimage_lib::commands::characters::undo_character(&conn, &op).expect("undo");
    assert!(lib.join("美杜莎/美杜莎_001.jpg").exists());
    let restored: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM characters WHERE name = '美杜莎'",
            [],
            |r| r.get(0),
        )
        .expect("restored row");
    assert_eq!(restored, 1);
}
