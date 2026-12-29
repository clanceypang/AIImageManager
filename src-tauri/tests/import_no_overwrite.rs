//! R1 tests: importing never overwrites an existing file, deduplicates inside
//! the source batch, and undo removes only the imported copies.

use std::fs;
use std::path::{Path, PathBuf};

use aiimage_lib::core::{db, import, scan};
use image::{Rgb, RgbImage};
use rusqlite::Connection;

fn make_image(path: &Path, color: [u8; 3]) {
    let img = RgbImage::from_pixel(64, 64, Rgb(color));
    img.save(path).expect("save image");
}

fn setup() -> (Connection, PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("aiimage-r1-import-{}", uuid::Uuid::new_v4()));
    let lib = dir.join("library");
    let src = dir.join("source");
    fs::create_dir_all(lib.join("美杜莎")).expect("mkdir lib");
    fs::create_dir_all(&src).expect("mkdir src");
    make_image(&lib.join("美杜莎/美杜莎_001.jpg"), [10, 20, 30]);
    // Same target filename, different content -> must not overwrite.
    make_image(&src.join("美杜莎_001.jpg"), [200, 10, 10]);
    // Two identical files inside the batch -> one new, one skipped duplicate.
    make_image(&src.join("copy1.png"), [50, 60, 70]);
    make_image(&src.join("copy2.png"), [50, 60, 70]);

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
    (conn, lib, src)
}

fn filenames(conn: &Connection, folder: &str) -> Vec<String> {
    let mut stmt = conn
        .prepare(
            "SELECT filename FROM assets WHERE folder = ?1 AND status = 'active' ORDER BY filename",
        )
        .expect("prepare");
    let rows = stmt.query_map([folder], |r| r.get(0)).expect("query");
    rows.filter_map(|r| r.ok()).collect()
}

#[test]
fn import_preview_dedups_batch_and_run_never_overwrites() {
    let (conn, lib, src) = setup();
    let original = lib.join("美杜莎/美杜莎_001.jpg");
    let original_bytes = fs::read(&original).expect("read original");

    let preview = import::preview(&conn, &src, "美杜莎").expect("preview");
    assert_eq!(preview.total, 3);
    assert_eq!(preview.new, 2);
    assert_eq!(preview.duplicate, 1, "one duplicate inside the batch");

    let result = import::run(&conn, &lib, &src, "美杜莎", true).expect("import");
    assert_eq!(result.imported, 2);
    assert_eq!(result.skipped_dup, 1);
    assert!(!result.op_id.is_empty());

    assert_eq!(
        fs::read(&original).expect("read original"),
        original_bytes,
        "existing 美杜莎_001.jpg must never be overwritten"
    );
    let names = filenames(&conn, "美杜莎");
    assert_eq!(
        names,
        vec![
            "美杜莎_001.jpg".to_string(),
            "美杜莎_002.png".to_string(),
            "美杜莎_003.jpg".to_string()
        ]
    );
    assert!(
        src.join("美杜莎_001.jpg").exists(),
        "copy mode keeps source"
    );
    assert!(lib.join("美杜莎/美杜莎_002.png").exists());
    assert!(lib.join("美杜莎/美杜莎_003.jpg").exists());

    let undone = import::undo(&conn, &result.op_id).expect("undo");
    assert_eq!(undone, 2);
    assert_eq!(
        filenames(&conn, "美杜莎"),
        vec!["美杜莎_001.jpg".to_string()]
    );
    assert_eq!(fs::read(&original).expect("read original"), original_bytes);
    assert!(!lib.join("美杜莎/美杜莎_002.png").exists());
    assert!(!lib.join("美杜莎/美杜莎_003.jpg").exists());
    assert!(src.join("美杜莎_001.jpg").exists());

    // Undoing twice is rejected.
    assert!(import::undo(&conn, &result.op_id).is_err());
}

#[test]
fn import_rejects_invalid_target() {
    let (conn, lib, src) = setup();
    assert!(import::preview(&conn, &src, "../evil").is_err());
    assert!(import::run(&conn, &lib, &src, "../evil", true).is_err());
    assert!(!lib.parent().unwrap().join("evil").exists());
}
