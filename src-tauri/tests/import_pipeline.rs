//! Integration test for the M5 import pipeline: dry-run → import → undo.
//! Uses generated images in a temp dir; never touches a real library.

use std::fs;
use std::path::Path;

use aiimage_lib::core::{db, import, scan};
use image::RgbImage;
use rusqlite::Connection;

fn make_image(path: &Path, color: [u8; 3]) {
    let img = RgbImage::from_pixel(200, 200, image::Rgb(color));
    img.save(path).expect("save test image");
}

fn setup(dir: &Path) -> (Connection, i64) {
    let lib = dir.join("library");
    let src = dir.join("source");
    fs::create_dir_all(lib.join("原有")).expect("mkdir lib");
    fs::create_dir_all(&src).expect("mkdir src");

    // An existing library asset (so the source copy is a duplicate).
    make_image(&lib.join("原有/existing.jpg"), [10, 20, 30]);
    // Source: two new images + one duplicate of the existing asset.
    make_image(&src.join("new1.jpg"), [40, 50, 60]);
    make_image(&src.join("new2.jpg"), [70, 80, 90]);
    make_image(&src.join("dup.jpg"), [10, 20, 30]);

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
    (conn, root_id)
}

#[test]
fn import_preview_run_undo() {
    let dir = std::env::temp_dir().join(format!("aiimage-import-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("mkdir root");
    let (conn, _root_id) = setup(&dir);
    let lib = dir.join("library");
    let src = dir.join("source");

    let preview = import::preview(&conn, &src, "测试人物").expect("preview");
    assert_eq!(preview.total, 3);
    assert_eq!(preview.new, 2);
    assert_eq!(preview.duplicate, 1);

    let result = import::run(&conn, &lib, &src, "测试人物", true).expect("import");
    assert_eq!(result.imported, 2);
    assert_eq!(result.skipped_dup, 1);

    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM assets WHERE folder = '测试人物'",
            [],
            |r| r.get(0),
        )
        .expect("count imported");
    assert_eq!(count, 2);
    // The imported files follow the naming scheme.
    assert!(lib.join("测试人物/测试人物_001.jpg").exists());
    assert!(lib.join("测试人物/测试人物_002.jpg").exists());
    // Copy mode leaves the source files in place.
    assert!(src.join("new1.jpg").exists());
    assert!(src.join("dup.jpg").exists());

    let n = import::undo(&conn, &result.op_id).expect("undo");
    assert_eq!(n, 2);
    let count2: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM assets WHERE folder = '测试人物'",
            [],
            |r| r.get(0),
        )
        .expect("count after undo");
    assert_eq!(count2, 0);
    assert!(!lib.join("测试人物/测试人物_001.jpg").exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn import_dedups_against_existing_assets() {
    let dir = std::env::temp_dir().join(format!("aiimage-import-dup-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("mkdir root");
    let (conn, _root_id) = setup(&dir);
    let lib = dir.join("library");
    let src = dir.join("source");

    // Import once (copy), then a second dry-run must see everything as duplicate.
    import::run(&conn, &lib, &src, "测试人物", true).expect("import 1");
    let preview = import::preview(&conn, &src, "测试人物").expect("preview 2");
    assert_eq!(preview.new, 0, "all source files should now be duplicates");
    assert_eq!(preview.duplicate, 3);

    let _ = fs::remove_dir_all(&dir);
}
