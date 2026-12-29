//! Upgrade verification from an independent schema-version-13 database copy:
//! migrations 014/015 apply atomically, legacy ownership/content identity are
//! backfilled only when provable, unknown rows stay read-only, and reopening
//! the upgraded database is idempotent.

use std::fs;

use aiimage_lib::core::db;
use aiimage_lib::core::fileops;
use rusqlite::{params, Connection};

const V13_SQL: &[&str] = &[
    include_str!("../migrations/001_init.sql"),
    include_str!("../migrations/002_assets.sql"),
    include_str!("../migrations/003_ops.sql"),
    include_str!("../migrations/004_dups.sql"),
    include_str!("../migrations/005_meta.sql"),
    include_str!("../migrations/006_tags.sql"),
    include_str!("../migrations/007_ai_feedback.sql"),
    include_str!("../migrations/008_character_meta.sql"),
    include_str!("../migrations/009_fileops.sql"),
    include_str!("../migrations/010_search.sql"),
    include_str!("../migrations/011_ai_runs.sql"),
    include_str!("../migrations/012_phash_cache.sql"),
    include_str!("../migrations/013_undo_seq.sql"),
];

fn build_v13(path: &std::path::Path) -> Connection {
    let conn = Connection::open(path).unwrap();
    conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;")
        .unwrap();
    conn.execute_batch(
        "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at INTEGER NOT NULL);",
    )
    .unwrap();
    for (i, sql) in V13_SQL.iter().enumerate() {
        let tx = conn.unchecked_transaction().unwrap();
        tx.execute_batch(sql).unwrap();
        tx.execute(
            "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, 0)",
            [(i + 1) as i64],
        )
        .unwrap();
        tx.commit().unwrap();
    }
    conn
}

fn seed_v13(conn: &Connection) {
    conn.execute_batch(
        "INSERT INTO roots (id, path, label, enabled, created_at) VALUES
            (1, 'C:\\libA', '', 1, 0),
            (2, 'C:\\libB', '', 0, 0);
         INSERT INTO assets (id, root_id, rel_path, path, folder, filename, ext, size, mtime,
                             width, height, content_hash, status, added_at) VALUES
            (1, 1, 'Alice/a.png', 'C:\\libA\\Alice\\a.png', 'Alice', 'a.png', 'png', 3, 0, 1, 1, 'h1', 'active', 0),
            (2, 2, 'Bob/b.png', 'C:\\libB\\Bob\\b.png', 'Bob', 'b.png', 'png', 3, 0, 1, 1, 'h2', 'active', 0);
         INSERT INTO characters (name, next_seq, created_at, updated_at) VALUES ('Alice', 2, 0, 0);",
    )
    .unwrap();
    // op 1: assign with params.root (provable by params)
    conn.execute(
        "INSERT INTO ops (id, kind, summary, status, params_json, created_at, finished_at)
         VALUES ('op-assign', 'assign', 'legacy assign', 'done', ?1, 10, 10)",
        [r#"{"root":"C:\\libA","mode":"move","target":"Alice"}"#],
    )
    .unwrap();
    // op 2: rename without params.root (provable only by its item paths)
    conn.execute(
        "INSERT INTO ops (id, kind, summary, status, params_json, created_at, finished_at)
         VALUES ('op-rename', 'rename_char', 'legacy rename', 'done', '{\"old_name\":\"Alice\",\"new_name\":\"Alice2\"}', 11, 11)",
        [],
    )
    .unwrap();
    // op 3: no root, no root-scoped paths, no asset row -> unconfirmed
    conn.execute(
        "INSERT INTO ops (id, kind, summary, status, params_json, created_at, finished_at)
         VALUES ('op-unknown', 'assign', 'legacy unknown', 'done', '{}', 12, 12)",
        [],
    )
    .unwrap();
    // op 4: library B
    conn.execute(
        "INSERT INTO ops (id, kind, summary, status, params_json, created_at, finished_at)
         VALUES ('op-rootb', 'assign', 'legacy B', 'done', ?1, 13, 13)",
        [r#"{"root":"C:\\libB","mode":"move"}"#],
    )
    .unwrap();
    let items = [
        (
            "op-assign",
            0i64,
            Some(1i64),
            r"C:\libA\未命名\a.png",
            r"C:\libA\Alice\a.png",
            "done",
        ),
        (
            "op-rename",
            0,
            Some(1),
            r"C:\libA\Alice\a.png",
            r"C:\libA\Alice2\a.png",
            "done",
        ),
        (
            "op-unknown",
            0,
            None,
            r"C:\nowhere\x.png",
            r"C:\nowhere\y.png",
            "done",
        ),
        (
            "op-rootb",
            0,
            Some(2),
            r"C:\libB\Bob\b.png",
            r"C:\libB\Bob\c.png",
            "done",
        ),
    ];
    for (op, seq, asset, before, after, result) in items {
        conn.execute(
            "INSERT INTO op_items (op_id, seq, asset_id, before_path, after_path, before_rel, after_rel,
                                   before_folder, after_folder, before_filename, after_filename, result)
             VALUES (?1, ?2, ?3, ?4, ?5, 'x', 'y', 'f', 'g', 'x.png', 'y.png', ?6)",
            params![op, seq, asset, before, after, result],
        )
        .unwrap();
    }
    conn.execute(
        "INSERT INTO dup_runs (id, kind, params_json, stats_json, created_at) VALUES (1, 'exact', '{}', '{}', 0)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO dup_groups (id, run_id, keeper_asset_id, ignored) VALUES (1, 1, 1, 0)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO dup_items (group_id, asset_id, distance_bits) VALUES (1, 1, NULL)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO ai_runs (id, kind, params_json, result_json, created_at)
         VALUES (1, 'identify', '{}', ?1, 0)",
        [r#"{"results":[{"id":1,"face":true,"candidates":[]}],"assets":{"1":{"filename":"a.png","folder":"Alice","content_hash":"h1"}}}"#],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO ai_feedback (id, asset_id, suggested_char, accepted_char, action, score, created_at)
         VALUES (1, 1, 'Alice', 'Alice', 'accepted', 0.9, 0)",
        [],
    )
    .unwrap();
}

#[test]
fn v13_database_upgrades_backfills_and_reopens_idempotently() {
    let dir = std::env::temp_dir().join(format!("aiimage-mig13-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("app.db");
    {
        let v13 = build_v13(&path);
        seed_v13(&v13);
        let max: i64 = v13
            .query_row("SELECT MAX(version) FROM schema_migrations", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(max, 13, "fixture is schema version 13");
        assert!(
            v13.prepare("SELECT root_id FROM ops LIMIT 1").is_err(),
            "v13 has no ops.root_id column yet"
        );
    }

    // Upgrade to 17 (migrations 014 + 015 + 016 + 017 + backfill).
    let conn = db::init(&path).expect("upgrade from v13");
    let versions: Vec<i64> = conn
        .prepare("SELECT version FROM schema_migrations ORDER BY version")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .filter_map(|r| r.ok())
        .collect();
    assert_eq!(versions, (1..=17).collect::<Vec<_>>());
    let integrity: String = conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(integrity, "ok");
    // New organizing tables exist.
    for table in [
        "organize_rounds",
        "organize_groups",
        "organize_items",
        "organize_decisions",
    ] {
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                [table],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1, "table {table} created");
    }
    // Library ownership backfill: only provable rows are migrated.
    let owner = |id: &str| -> Option<i64> {
        conn.query_row("SELECT root_id FROM ops WHERE id = ?1", [id], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(owner("op-assign"), Some(1), "params.root backfill");
    assert_eq!(owner("op-rename"), Some(1), "item path backfill");
    assert_eq!(owner("op-rootb"), Some(2), "library B ownership");
    assert_eq!(
        owner("op-unknown"),
        None,
        "ambiguous legacy row left unconfirmed"
    );
    // Content identity backfill from still-indexed asset rows.
    let hash_of = |op: &str| -> Option<String> {
        conn.query_row(
            "SELECT content_hash FROM op_items WHERE op_id = ?1 AND seq = 0",
            [op],
            |r| r.get(0),
        )
        .unwrap()
    };
    assert_eq!(hash_of("op-assign").as_deref(), Some("h1"));
    assert_eq!(hash_of("op-rename").as_deref(), Some("h1"));
    assert_eq!(hash_of("op-rootb").as_deref(), Some("h2"));
    assert_eq!(hash_of("op-unknown"), None);
    assert_eq!(
        conn.query_row("SELECT root_id FROM dup_runs WHERE id = 1", [], |r| r
            .get::<_, Option<i64>>(0))
            .unwrap(),
        Some(1)
    );
    assert_eq!(
        conn.query_row("SELECT root_id FROM ai_runs WHERE id = 1", [], |r| r
            .get::<_, Option<i64>>(0))
            .unwrap(),
        Some(1)
    );
    assert_eq!(
        conn.query_row("SELECT root_id FROM ai_feedback WHERE id = 1", [], |r| {
            r.get::<_, Option<i64>>(0)
        })
        .unwrap(),
        Some(1)
    );
    // Existing data preserved.
    let counts: (i64, i64, i64, i64, i64) = conn
        .query_row(
            "SELECT (SELECT COUNT(*) FROM assets), (SELECT COUNT(*) FROM ops),
                    (SELECT COUNT(*) FROM op_items), (SELECT COUNT(*) FROM dup_items),
                    (SELECT COUNT(*) FROM ai_runs)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .unwrap();
    assert_eq!(counts, (2, 4, 4, 1, 1));
    // Unconfirmed legacy op is listed read-only and refused by undo.
    let ops = fileops::list_ops(&conn, 50).unwrap();
    let unknown = ops
        .iter()
        .find(|o| o.id == "op-unknown")
        .expect("legacy row visible");
    assert!(unknown.root_unconfirmed);
    let err = fileops::undo_op(&conn, "op-unknown", fileops::ConflictPolicy::Reject).unwrap_err();
    assert!(err.to_string().contains("无法确认"), "{err}");
    // Active library A sees only its own history (+ unconfirmed legacy rows),
    // never library B's op.
    assert!(ops.iter().any(|o| o.id == "op-assign"));
    assert!(ops.iter().any(|o| o.id == "op-rename"));
    assert!(!ops.iter().any(|o| o.id == "op-rootb"));
    drop(conn);

    // Re-open: idempotent, nothing re-applied or duplicated.
    let again = db::init(&path).expect("reopen");
    let n_mig: i64 = again
        .query_row("SELECT COUNT(*) FROM schema_migrations", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n_mig, 17);
    assert_eq!(
        again
            .query_row("SELECT root_id FROM ops WHERE id = 'op-rename'", [], |r| {
                r.get::<_, Option<i64>>(0)
            })
            .unwrap(),
        Some(1)
    );
    assert_eq!(
        again
            .query_row("SELECT COUNT(*) FROM organize_items", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    drop(again);
    let _ = fs::remove_dir_all(&dir);
}
