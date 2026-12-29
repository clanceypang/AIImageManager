//! Integration test for the M1 browse pipeline: scan → assets → thumbnail.
//! Uses generated images in a temp dir; never touches a real library.

use std::fs;
use std::path::Path;

use aiimage_lib::core::{db, scan, thumb};
use image::RgbImage;
use rusqlite::Connection;

fn make_image(path: &Path, w: u32, h: u32, color: [u8; 3]) {
    let img = RgbImage::from_pixel(w, h, image::Rgb(color));
    img.save(path).expect("save test image");
}

fn setup_lib(dir: &Path) -> (Connection, i64) {
    let folder_a = dir.join("美杜莎");
    let folder_b = dir.join("云韵");
    fs::create_dir_all(&folder_a).expect("mkdir a");
    fs::create_dir_all(&folder_b).expect("mkdir b");
    make_image(&folder_a.join("a_001.jpg"), 800, 600, [120, 140, 200]);
    make_image(&folder_a.join("a_002.jpg"), 600, 800, [200, 140, 120]);
    make_image(&folder_b.join("b_001.png"), 400, 400, [120, 200, 140]);
    fs::write(folder_a.join("notes.txt"), "not an image").expect("write txt");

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
fn scan_collects_images_and_metadata() {
    let dir = std::env::temp_dir().join(format!("aiimage-scan-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("mkdir root");
    let (conn, root_id) = setup_lib(&dir);

    let stats = scan::scan_root(&conn, root_id, &dir).expect("scan");
    assert_eq!(stats.count, 3, "should index 3 images, skip the .txt");

    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM assets", [], |r| r.get(0))
        .expect("count assets");
    assert_eq!(count, 3);

    let folder: String = conn
        .query_row(
            "SELECT folder FROM assets WHERE filename = 'a_001.jpg'",
            [],
            |r| r.get(0),
        )
        .expect("folder");
    assert_eq!(folder, "美杜莎");

    let (w, h): (i64, i64) = conn
        .query_row(
            "SELECT width, height FROM assets WHERE filename = 'a_001.jpg'",
            [],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        )
        .expect("dimensions");
    assert_eq!((w, h), (800, 600));

    let hash: String = conn
        .query_row(
            "SELECT content_hash FROM assets WHERE filename = 'a_001.jpg'",
            [],
            |r| r.get(0),
        )
        .expect("hash");
    assert_eq!(hash.len(), 64);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn thumbnails_are_generated_and_cached() {
    let dir = std::env::temp_dir().join(format!("aiimage-thumb-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("mkdir root");
    let (conn, root_id) = setup_lib(&dir);
    scan::scan_root(&conn, root_id, &dir).expect("scan");

    let hash: String = conn
        .query_row(
            "SELECT content_hash FROM assets WHERE filename = 'b_001.png'",
            [],
            |r| r.get(0),
        )
        .expect("hash");

    let thumb_dir = dir.join("thumbs");
    let path = thumb::ensure_thumb(&conn, &thumb_dir, &hash, thumb::THUMB_GRID).expect("thumb");
    assert!(path.exists(), "thumbnail file should exist");

    // second call must hit the cache (same path, no regeneration)
    let again = thumb::ensure_thumb(&conn, &thumb_dir, &hash, thumb::THUMB_GRID).expect("thumb");
    assert_eq!(path, again);

    // malformed requests are rejected
    assert!(thumb::parse_thumb_request("../etc/passwd").is_none());
    assert!(thumb::parse_thumb_request("shorthash_320.jpg").is_none());
    assert!(thumb::parse_thumb_request(&format!("{hash}_999.jpg")).is_none());

    let _ = fs::remove_dir_all(&dir);
}
