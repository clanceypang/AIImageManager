//! Integration test for external-change reconciliation on rescan:
//! a file moved/renamed outside the app is re-claimed by content hash, so its
//! rating/tags/metadata survive.

use std::fs;
use std::path::{Path, PathBuf};

use aiimage_lib::core::{db, scan};
use image::RgbImage;
use rusqlite::Connection;

fn make_image(path: &Path, color: [u8; 3]) {
    let img = RgbImage::from_pixel(200, 200, image::Rgb(color));
    img.save(path).expect("save image");
}

fn setup() -> (Connection, i64, PathBuf) {
    let dir = std::env::temp_dir().join(format!("aiimage-reconcile-{}", uuid::Uuid::new_v4()));
    let lib = dir.join("library");
    fs::create_dir_all(lib.join("美杜莎")).expect("mkdir");
    make_image(&lib.join("美杜莎/a.jpg"), [10, 20, 30]);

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
    scan::scan_root(&conn, root_id, &lib).expect("initial scan");
    (conn, root_id, lib)
}

#[test]
fn moved_file_is_claimed_and_metadata_preserved() {
    let (conn, root_id, lib) = setup();
    let id: i64 = conn
        .query_row("SELECT id FROM assets LIMIT 1", [], |r| r.get(0))
        .expect("asset id");
    conn.execute(
        "UPDATE assets SET rating = 5, favorite = 1 WHERE id = ?1",
        [id],
    )
    .expect("set metadata");

    // External rename (same folder) — the file's hash is unchanged.
    fs::rename(lib.join("美杜莎/a.jpg"), lib.join("美杜莎/renamed.jpg")).expect("rename");

    let stats = scan::scan_root(&conn, root_id, &lib).expect("rescan");
    assert_eq!(
        stats.claimed, 1,
        "moved file should re-claim the missing asset"
    );
    assert_eq!(stats.inserted, 0);

    let total: i64 = conn
        .query_row("SELECT COUNT(*) FROM assets", [], |r| r.get(0))
        .expect("count");
    assert_eq!(total, 1, "no duplicate row should be created");

    let (filename, rating, favorite): (String, i64, i64) = conn
        .query_row(
            "SELECT filename, rating, favorite FROM assets WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .expect("asset row");
    assert_eq!(filename, "renamed.jpg");
    assert_eq!(rating, 5);
    assert_eq!(favorite, 1);

    let _ = fs::remove_dir_all(lib.parent().unwrap());
}

#[test]
fn moved_into_new_folder_claims_asset() {
    let (conn, root_id, lib) = setup();
    let id: i64 = conn
        .query_row("SELECT id FROM assets LIMIT 1", [], |r| r.get(0))
        .expect("asset id");

    fs::create_dir_all(lib.join("云韵")).expect("mkdir");
    fs::rename(lib.join("美杜莎/a.jpg"), lib.join("云韵/a.jpg")).expect("move");

    let stats = scan::scan_root(&conn, root_id, &lib).expect("rescan");
    assert_eq!(stats.claimed, 1);

    let (folder, count): (String, i64) = conn
        .query_row(
            "SELECT folder, COUNT(*) FROM assets WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("asset row");
    assert_eq!(folder, "云韵");
    assert_eq!(count, 1);

    let _ = fs::remove_dir_all(lib.parent().unwrap());
}
