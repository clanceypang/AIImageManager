//! Integration test for the smart-collection query layer (rating / favorite /
//! tag / folder / search / collection rules). Inserts rows directly into a
//! temp DB.

use aiimage_lib::core::db;
use aiimage_lib::core::search::{query_assets, AssetDto, AssetQuery};
use rusqlite::Connection;

fn insert_asset(
    conn: &Connection,
    root_id: i64,
    folder: &str,
    filename: &str,
    rating: i64,
    favorite: i64,
) -> i64 {
    conn.execute(
        "INSERT INTO assets
            (root_id, rel_path, path, folder, filename, ext, size, mtime,
             width, height, content_hash, rating, favorite, status, added_at)
         VALUES (?1, ?2, ?3, ?4, ?5, 'jpg', 1, 0, 100, 100, ?6, ?7, ?8, 'active',
                 strftime('%s', 'now'))",
        rusqlite::params![
            root_id,
            format!("{folder}/{filename}"),
            format!("C:/lib/{folder}/{filename}"),
            folder,
            filename,
            format!("hash_{filename}"),
            rating,
            favorite,
        ],
    )
    .expect("insert asset");
    conn.last_insert_rowid()
}

fn setup() -> (Connection, i64, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("aiimage-col-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).expect("mkdir");
    let conn = db::init(&dir.join("test.db")).expect("init db");
    conn.execute(
        "INSERT INTO roots (path, label, enabled, created_at)
         VALUES (?1, '', 1, strftime('%s', 'now'))",
        [dir.to_string_lossy().to_string()],
    )
    .expect("insert root");
    let root_id: i64 = conn
        .query_row("SELECT id FROM roots LIMIT 1", [], |r| r.get(0))
        .expect("root id");
    (conn, root_id, dir)
}

fn run(conn: &Connection, q: AssetQuery) -> Vec<AssetDto> {
    query_assets(conn, &q).expect("query").0
}

#[test]
fn smart_collection_rules_filter_correctly() {
    let (conn, root_id, dir) = setup();
    let a = insert_asset(&conn, root_id, "美杜莎", "a.jpg", 5, 1);
    let _b = insert_asset(&conn, root_id, "美杜莎", "b.jpg", 3, 0);
    let c = insert_asset(&conn, root_id, "云韵", "c.jpg", 4, 1);

    conn.execute(
        "INSERT INTO tags (name, created_at) VALUES ('风景', strftime('%s', 'now'))",
        [],
    )
    .expect("insert tag");
    let tag_id: i64 = conn
        .query_row("SELECT id FROM tags WHERE name = '风景'", [], |r| {
            r.get(0)
        })
        .expect("tag id");
    conn.execute(
        "INSERT INTO asset_tags (asset_id, tag_id) VALUES (?1, ?2)",
        rusqlite::params![a, tag_id],
    )
    .expect("tag asset");

    let by_rating = run(
        &conn,
        AssetQuery {
            min_rating: Some(4),
            ..Default::default()
        },
    );
    assert_eq!(by_rating.len(), 2);
    assert!(by_rating.iter().any(|x| x.id == a));
    assert!(by_rating.iter().any(|x| x.id == c));

    let by_fav = run(
        &conn,
        AssetQuery {
            favorite: Some(true),
            ..Default::default()
        },
    );
    assert_eq!(by_fav.len(), 2);

    let by_folder = run(
        &conn,
        AssetQuery {
            folder: Some("美杜莎".into()),
            ..Default::default()
        },
    );
    assert_eq!(by_folder.len(), 2);

    let by_tag = run(
        &conn,
        AssetQuery {
            tag: Some("风景".into()),
            ..Default::default()
        },
    );
    assert_eq!(by_tag.len(), 1);
    assert_eq!(by_tag[0].id, a);

    // Combined conditions are ANDed.
    let combined = run(
        &conn,
        AssetQuery {
            folder: Some("美杜莎".into()),
            min_rating: Some(4),
            ..Default::default()
        },
    );
    assert_eq!(combined.len(), 1);
    assert_eq!(combined[0].id, a);

    let by_search = run(
        &conn,
        AssetQuery {
            search: Some("c".into()),
            ..Default::default()
        },
    );
    assert!(by_search.iter().any(|x| x.filename == "c.jpg"));

    // Saved smart collections resolve through the same query layer.
    conn.execute(
        "INSERT INTO collections (name, kind, rules_json, created_at)
         VALUES ('高分美杜莎', 'smart', '{\"folder\":\"美杜莎\",\"min_rating\":4}', strftime('%s','now'))",
        [],
    )
    .expect("insert collection");
    let cid: i64 = conn
        .query_row(
            "SELECT id FROM collections WHERE name = '高分美杜莎'",
            [],
            |r| r.get(0),
        )
        .expect("collection id");
    let by_collection = query_assets(
        &conn,
        &AssetQuery {
            collection_id: Some(cid),
            ..Default::default()
        },
    )
    .expect("collection query");
    assert_eq!(by_collection.1, 1, "filtered total");
    assert_eq!(by_collection.0[0].id, a);

    // Tag keyword search through collection rules (short query -> LIKE path).
    conn.execute(
        "INSERT INTO collections (name, kind, rules_json, created_at)
         VALUES ('风景集', 'smart', '{\"search\":\"风景\"}', strftime('%s','now'))",
        [],
    )
    .expect("insert tag collection");
    let cid2: i64 = conn
        .query_row(
            "SELECT id FROM collections WHERE name = '风景集'",
            [],
            |r| r.get(0),
        )
        .expect("collection id 2");
    let by_tag_collection = query_assets(
        &conn,
        &AssetQuery {
            collection_id: Some(cid2),
            ..Default::default()
        },
    )
    .expect("tag collection");
    assert_eq!(by_tag_collection.1, 1);
    assert_eq!(by_tag_collection.0[0].id, a);

    let _ = std::fs::remove_dir_all(&dir);
}
