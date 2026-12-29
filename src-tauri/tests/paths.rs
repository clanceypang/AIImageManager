//! R1/R2 safety tests: person-name validation rejects traversal/invalid names
//! and undo refuses to overwrite an existing file at the original location.

use std::fs;
use std::path::{Path, PathBuf};

use aiimage_lib::commands::characters::rename_character;
use aiimage_lib::core::{db, fileops, scan};
use image::{Rgb, RgbImage};
use rusqlite::Connection;

fn make_image(path: &Path, color: [u8; 3]) {
    let img = RgbImage::from_pixel(64, 64, Rgb(color));
    img.save(path).expect("save image");
}

fn setup() -> (Connection, PathBuf) {
    let dir = std::env::temp_dir().join(format!("aiimage-r1-paths-{}", uuid::Uuid::new_v4()));
    let lib = dir.join("library");
    fs::create_dir_all(lib.join("美杜莎")).expect("mkdir");
    make_image(&lib.join("美杜莎/美杜莎_001.jpg"), [10, 20, 30]);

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

#[test]
fn rejects_path_traversal_and_invalid_names() {
    let (conn, lib) = setup();
    for bad in [
        "../evil",
        "..\\evil",
        "C:\\evil",
        "a/b",
        "a\\b",
        "_隔离区",
        "_aim_public_trash",
        "CON",
        "未命名",
        ".",
        "..",
    ] {
        assert!(
            rename_character(&conn, &lib, "美杜莎", bad).is_err(),
            "{bad:?} must be rejected"
        );
    }
    assert!(lib.join("美杜莎/美杜莎_001.jpg").exists());
    assert!(!lib.parent().unwrap().join("evil").exists());

    let id: i64 = conn
        .query_row("SELECT id FROM assets LIMIT 1", [], |r| r.get(0))
        .expect("asset id");
    assert!(fileops::plan_assign(&conn, &lib, &[id], "../evil").is_err());
    assert!(fileops::plan_assign(&conn, &lib, &[id], "_aim_public_trash").is_err());
    assert!(fileops::plan_assign(&conn, &lib, &[id], "未命名").is_err());
}

#[test]
fn undo_does_not_overwrite_existing_before_file() {
    let (conn, lib) = setup();
    make_image(&lib.join("美杜莎/美杜莎_002.jpg"), [40, 50, 60]);
    let root_id: i64 = conn
        .query_row("SELECT id FROM roots WHERE enabled = 1 LIMIT 1", [], |r| {
            r.get(0)
        })
        .expect("root id");
    scan::scan_root(&conn, root_id, &lib).expect("rescan");

    let ids: Vec<i64> = {
        let mut stmt = conn
            .prepare("SELECT id FROM assets WHERE folder = '美杜莎' ORDER BY filename")
            .expect("prepare");
        let rows = stmt.query_map([], |r| r.get(0)).expect("query");
        rows.filter_map(|r| r.ok()).collect()
    };
    assert_eq!(ids.len(), 2);

    let outcome = fileops::assign_assets(&conn, &lib, &ids, "云韵").expect("assign");
    assert_eq!(outcome.moved, 2);
    assert_eq!(outcome.status, "done");
    assert!(lib.join("云韵/云韵_001.jpg").exists());
    assert!(lib.join("云韵/云韵_002.jpg").exists());

    // A new file appears at the original location before undo runs.
    let occupied = lib.join("美杜莎/美杜莎_001.jpg");
    fs::write(&occupied, b"new content").expect("write conflicting file");
    let res = fileops::undo_op(&conn, &outcome.op_id, fileops::ConflictPolicy::Reject)
        .expect("per-item undo reports conflicts through the outcome");
    assert!(
        !res.conflicts.is_empty(),
        "undo must report a conflict when an original location is occupied"
    );
    assert_eq!(fs::read(&occupied).expect("read"), b"new content");
    assert!(
        lib.join("云韵/云韵_001.jpg").exists(),
        "conflicting item must stay at after_path"
    );
    // The other item was still reverted (true partial undo, retry handles the
    // remaining conflict) and the op stays partial.
    assert!(lib.join("美杜莎/美杜莎_002.jpg").exists());
    let status: String = conn
        .query_row(
            "SELECT status FROM ops WHERE id = ?1",
            [&outcome.op_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(status, "partial");
}
