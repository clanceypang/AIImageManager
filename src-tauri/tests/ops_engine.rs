//! Integration tests for the unified fileops engine: assign → undo → redo,
//! crash recovery from on-disk facts. Uses generated images in a temp dir.

use std::fs;
use std::path::Path;

use aiimage_lib::core::{db, fileops, scan};
use image::RgbImage;
use rusqlite::Connection;

fn make_image(path: &Path, w: u32, h: u32, color: [u8; 3]) {
    let img = RgbImage::from_pixel(w, h, image::Rgb(color));
    img.save(path).expect("save image");
}

fn setup_lib(dir: &Path) -> (Connection, i64) {
    let folder_a = dir.join("美杜莎");
    let folder_b = dir.join("云韵");
    fs::create_dir_all(&folder_a).expect("mkdir a");
    fs::create_dir_all(&folder_b).expect("mkdir b");
    make_image(&folder_a.join("a_001.jpg"), 80, 60, [120, 140, 200]);
    make_image(&folder_a.join("a_002.jpg"), 60, 80, [200, 140, 120]);
    make_image(&folder_b.join("b_001.png"), 40, 40, [120, 200, 140]);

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

fn assets_in_folder(conn: &Connection, folder: &str) -> Vec<i64> {
    let mut stmt = conn
        .prepare("SELECT id FROM assets WHERE folder = ?1 ORDER BY filename")
        .expect("prepare");
    let rows = stmt
        .query_map([folder], |r| r.get::<_, i64>(0))
        .expect("query");
    rows.filter_map(|r| r.ok()).collect()
}

fn folder_of(conn: &Connection, id: i64) -> String {
    conn.query_row("SELECT folder FROM assets WHERE id = ?1", [id], |r| {
        r.get(0)
    })
    .expect("folder")
}

fn names_in(conn: &Connection, folder: &str) -> Vec<String> {
    let mut stmt = conn
        .prepare("SELECT filename FROM assets WHERE folder = ?1 ORDER BY filename")
        .expect("prepare");
    let rows = stmt.query_map([folder], |r| r.get(0)).expect("query");
    rows.filter_map(|r| r.ok()).collect()
}

#[test]
fn assign_undo_redo_roundtrip() {
    let dir = std::env::temp_dir().join(format!("aiimage-ops-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("mkdir root");
    let (conn, root_id) = setup_lib(&dir);
    scan::scan_root(&conn, root_id, &dir).expect("scan");

    let ids = assets_in_folder(&conn, "美杜莎");
    assert_eq!(ids.len(), 2);

    let outcome = fileops::assign_assets(&conn, &dir, &ids, "云韵").expect("assign");
    assert_eq!(outcome.status, "done");
    assert_eq!(outcome.moved, 2);
    assert_eq!(outcome.skipped, 0);
    assert_eq!(outcome.failed, 0);
    // 云韵 already has b_001.png, so next_seq is 2.
    assert_eq!(
        names_in(&conn, "云韵"),
        vec![
            "b_001.png".to_string(),
            "云韵_002.jpg".to_string(),
            "云韵_003.jpg".to_string()
        ]
    );
    assert!(dir.join("云韵/云韵_002.jpg").exists());
    assert!(dir.join("云韵/云韵_003.jpg").exists());
    assert!(!dir.join("美杜莎/a_001.jpg").exists());
    assert_eq!(folder_of(&conn, ids[0]), "云韵");

    // Undo
    let undone =
        fileops::undo_op(&conn, &outcome.op_id, fileops::ConflictPolicy::Reject).expect("undo");
    assert_eq!(undone.reverted, 2);
    assert!(dir.join("美杜莎/a_001.jpg").exists());
    assert!(dir.join("美杜莎/a_002.jpg").exists());
    assert!(!dir.join("云韵/云韵_002.jpg").exists());
    assert_eq!(folder_of(&conn, ids[0]), "美杜莎");

    // Redo
    let redone = fileops::redo_op(&conn, &outcome.op_id).expect("redo");
    assert_eq!(redone, 2);
    assert!(dir.join("云韵/云韵_002.jpg").exists());
    assert_eq!(folder_of(&conn, ids[0]), "云韵");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn recover_rolls_back_incomplete_op() {
    let dir = std::env::temp_dir().join(format!("aiimage-recover-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("mkdir root");
    let (conn, root_id) = setup_lib(&dir);
    scan::scan_root(&conn, root_id, &dir).expect("scan");

    let ids = assets_in_folder(&conn, "美杜莎");
    let outcome = fileops::assign_assets(&conn, &dir, &ids, "云韵").expect("assign");
    assert!(dir.join("云韵/云韵_002.jpg").exists());

    // Simulate a crash after the files moved + per-item intent was persisted
    // (`running`), while asset rows were not updated yet (still at before).
    conn.execute(
        "UPDATE ops SET status = 'running', finished_at = NULL, undone_at = NULL WHERE id = ?1",
        [&outcome.op_id],
    )
    .expect("ops update");
    conn.execute(
        "UPDATE op_items SET result = 'running' WHERE op_id = ?1",
        [&outcome.op_id],
    )
    .expect("items update");
    for id in &ids {
        conn.execute(
            "UPDATE assets SET
                path = (SELECT before_path FROM op_items WHERE op_id = ?1 AND asset_id = ?2),
                rel_path = (SELECT before_rel FROM op_items WHERE op_id = ?1 AND asset_id = ?2),
                folder = (SELECT before_folder FROM op_items WHERE op_id = ?1 AND asset_id = ?2),
                filename = (SELECT before_filename FROM op_items WHERE op_id = ?1 AND asset_id = ?2)
             WHERE id = ?2",
            rusqlite::params![outcome.op_id, id],
        )
        .expect("asset revert");
    }

    let report = fileops::recover_all(&conn);
    assert_eq!(report.recovered, 1, "report: {:?}", report.messages);
    assert!(
        dir.join("美杜莎/a_001.jpg").exists(),
        "recover restores source files"
    );
    assert!(dir.join("美杜莎/a_002.jpg").exists());
    assert!(!dir.join("云韵/云韵_002.jpg").exists());
    let status: String = conn
        .query_row(
            "SELECT status FROM ops WHERE id = ?1",
            [&outcome.op_id],
            |r| r.get(0),
        )
        .expect("op status");
    assert_eq!(status, "undone");
    assert_eq!(folder_of(&conn, ids[0]), "美杜莎");

    let _ = fs::remove_dir_all(&dir);
}
