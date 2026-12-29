//! Integration test for M3 duplicate detection: exact (BLAKE3) + near (pHash).
//! Uses generated images in a temp dir; never touches a real library.

use std::fs;
use std::path::Path;

use aiimage_lib::core::{db, dup, scan};
use image::{Rgb, RgbImage};
use rusqlite::Connection;

fn make_image(path: &Path, color: [u8; 3]) {
    let img = RgbImage::from_pixel(256, 256, Rgb(color));
    img.save(path).expect("save test image");
}

fn setup_db(dir: &Path) -> (Connection, i64) {
    let conn = db::init(&dir.join("test.db")).expect("init db");
    let root = dir.to_string_lossy().to_string();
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
    (conn, root_id)
}

#[test]
fn exact_duplicates_group_by_content_hash() {
    let dir = std::env::temp_dir().join(format!("aiimage-dup-exact-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(dir.join("美杜莎")).expect("mkdir");
    make_image(&dir.join("美杜莎/dup_a.jpg"), [120, 130, 140]);
    make_image(&dir.join("美杜莎/dup_b.jpg"), [120, 130, 140]);
    make_image(&dir.join("美杜莎/unique.jpg"), [200, 10, 10]);

    let (conn, root_id) = setup_db(&dir);
    scan::scan_root(&conn, root_id, &dir).expect("scan");

    let groups = dup::find_exact(&conn).expect("find exact");
    assert_eq!(groups.len(), 1, "only the identical pair should group");
    assert_eq!(groups[0].assets.len(), 2);
    let names: Vec<&str> = groups[0]
        .assets
        .iter()
        .map(|a| a.filename.as_str())
        .collect();
    assert!(names.contains(&"dup_a.jpg"));
    assert!(names.contains(&"dup_b.jpg"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn near_duplicates_group_by_phash() {
    let dir = std::env::temp_dir().join(format!("aiimage-dup-near-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(dir.join("美杜莎")).expect("mkdir");
    // Two identical images → identical pHash (distance 0) → one 2-asset group
    // at any threshold. This exercises the pHash + union-find path.
    make_image(&dir.join("美杜莎/near_a.jpg"), [120, 130, 140]);
    make_image(&dir.join("美杜莎/near_b.jpg"), [120, 130, 140]);

    let (conn, root_id) = setup_db(&dir);
    scan::scan_root(&conn, root_id, &dir).expect("scan");

    let groups = dup::find_near(&conn, 6).expect("find near");
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].assets.len(), 2);
    let names: Vec<&str> = groups[0]
        .assets
        .iter()
        .map(|a| a.filename.as_str())
        .collect();
    assert!(names.contains(&"near_a.jpg"));
    assert!(names.contains(&"near_b.jpg"));

    let _ = fs::remove_dir_all(&dir);
}
