//! IPC-level tests for the read-only recycle-bin preview commands:
//! recycle-journal identity validation, original-path decoy rejection, missing/
//! replaced/corrupt/cross-library refusal, cancellation, and zero writes.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use common::{make_image, Harness};
use serde_json::{json, Value};

fn decode_rgb(dto: &Value) -> image::RgbImage {
    let data = dto["data"].as_str().expect("preview data");
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .expect("base64");
    image::load_from_memory(&bytes)
        .expect("decode preview jpeg")
        .to_rgb8()
}

fn is_red(px: [u8; 3]) -> bool {
    px[0] > 150 && px[1] < 100 && px[2] < 100
}

fn file_tree(root: &Path) -> BTreeMap<String, (u64, u128, String)> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, (u64, u128, String)>) {
        let Ok(read) = fs::read_dir(dir) else {
            return;
        };
        for entry in read.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, out);
            } else if path.is_file() {
                let meta = fs::metadata(&path).expect("meta");
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos())
                    .unwrap_or(0);
                let bytes = fs::read(&path).expect("read file");
                let hash = blake3::hash(&bytes).to_hex().to_string();
                let rel = path
                    .strip_prefix(root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                out.insert(rel, (bytes.len() as u64, mtime, hash));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

fn db_snapshot(h: &Harness) -> (String, String, String) {
    let conn = h.db();
    let dump = |sql: &str| -> String {
        let mut stmt = conn.prepare(sql).expect("prepare snapshot query");
        let n = stmt.column_count();
        let rows = stmt
            .query_map([], |r| {
                let mut cols: Vec<String> = Vec::new();
                for i in 0..n {
                    let v: rusqlite::types::Value = r.get(i)?;
                    cols.push(format!("{v:?}"));
                }
                Ok(cols.join("|"))
            })
            .expect("query snapshot");
        rows.filter_map(|r| r.ok()).collect::<Vec<_>>().join("\n")
    };
    let assets = dump(
        "SELECT id, root_id, rel_path, path, folder, filename, ext, size, mtime,
                width, height, content_hash, status FROM assets ORDER BY id",
    );
    let ops = dump(
        "SELECT id, kind, status, root_id, created_at, finished_at, undone_at,
                params_json, error FROM ops ORDER BY id",
    );
    let items = dump(
        "SELECT op_id, seq, asset_id, before_path, after_path, before_rel, after_rel,
                before_folder, after_folder, before_filename, after_filename, result,
                content_hash, error FROM op_items ORDER BY op_id, seq",
    );
    (assets, ops, items)
}

fn setup_trashed(h: &Harness) -> (i64, String, i64, PathBuf) {
    make_image(
        &h.lib.join("人物甲/人物甲_001.png"),
        240,
        160,
        [220, 30, 30],
    );
    make_image(
        &h.lib.join("人物甲/人物甲_002.png"),
        240,
        160,
        [30, 30, 220],
    );
    h.scan();
    let id = h.asset_id("人物甲", "人物甲_001.png");
    let _other = h.asset_id("人物甲", "人物甲_002.png");
    let original = h.lib.join("人物甲/人物甲_001.png");
    let op_id = h
        .ok("trash_assets", json!({ "assetIds": [id] }))
        .as_str()
        .expect("op id")
        .to_string();
    let batches = h.ok("trash_list", json!({}));
    let batch = batches
        .as_array()
        .and_then(|b| b.iter().find(|b| b["op_id"] == json!(op_id)))
        .expect("batch in trash_list")
        .clone();
    let item = &batch["items"][0];
    assert_eq!(item["asset_id"], json!(id));
    assert_eq!(item["filename"], json!("人物甲_001.png"));
    let seq = item["seq"].as_i64().expect("seq in TrashItemDto");
    let trash_path = PathBuf::from(item["trash_path"].as_str().expect("trash_path"));
    assert!(trash_path.exists(), "trash file should exist");
    assert!(!original.exists(), "original should be moved away");
    (id, op_id, seq, original)
}

#[test]
fn trash_preview_reads_verified_trash_file_and_never_writes() {
    let h = Harness::new("trash-preview-ok");
    let (id, op_id, seq, original) = setup_trashed(&h);

    let db_before = db_snapshot(&h);
    let files_before = file_tree(&h.lib);

    let ov = h.ok(
        "trash_preview_overview",
        json!({ "opId": op_id, "seq": seq, "requestToken": "trash-ov-1" }),
    );
    assert_eq!(ov["status"], "ok", "{ov}");
    assert_eq!(ov["asset_id"], json!(id));
    assert_eq!(ov["source_width"], json!(240));
    assert_eq!(ov["source_height"], json!(160));
    let img = decode_rgb(&ov);
    assert_eq!(img.dimensions(), (240, 160));
    assert!(
        is_red(img.get_pixel(120, 80).0),
        "expected recycled red image"
    );

    let reg = h.ok(
        "trash_preview_region",
        json!({
            "opId": op_id,
            "seq": seq,
            "x": 20,
            "y": 10,
            "width": 40,
            "height": 30,
            "requestToken": "trash-rg-1"
        }),
    );
    assert_eq!(reg["status"], "ok", "{reg}");
    assert_eq!(reg["asset_id"], json!(id));
    assert_eq!(reg["output_width"], json!(40));
    assert_eq!(reg["output_height"], json!(30));
    let crop = decode_rgb(&reg);
    assert!(is_red(crop.get_pixel(10, 10).0));

    // A brand-new same-name image at the original location must never be
    // shown by the trash preview (the verified recycle file wins).
    make_image(&original, 240, 160, [20, 210, 20]);
    let ov2 = h.ok(
        "trash_preview_overview",
        json!({ "opId": op_id, "seq": seq, "requestToken": null }),
    );
    assert_eq!(ov2["status"], "ok", "{ov2}");
    let img2 = decode_rgb(&ov2);
    let px = img2.get_pixel(120, 80).0;
    assert!(
        is_red(px),
        "trash preview must keep showing the recycled file, got {px:?}"
    );

    // Cancellation: a pre-cancelled token returns `cancelled` and no data.
    h.ok("preview_cancel", json!({ "token": "trash-pre-cancel" }));
    let cancelled = h.ok(
        "trash_preview_overview",
        json!({ "opId": op_id, "seq": seq, "requestToken": "trash-pre-cancel" }),
    );
    assert_eq!(cancelled["status"], "cancelled", "{cancelled}");
    assert!(cancelled["data"].is_null());

    // No DB writes and no file bytes/mtimes changed by the preview calls.
    assert_eq!(
        db_snapshot(&h),
        db_before,
        "preview must not change DB rows"
    );
    let files_after = file_tree(&h.lib);
    // The only difference is the decoy file the test itself wrote.
    let mut expected_after = files_before.clone();
    expected_after.insert(
        "人物甲/人物甲_001.png".to_string(),
        files_after
            .get("人物甲/人物甲_001.png")
            .expect("decoy")
            .clone(),
    );
    assert_eq!(
        files_after, expected_after,
        "preview must not touch library files"
    );

    // Unknown batch / item returns a structured unavailable placeholder.
    let missing_batch = h.ok(
        "trash_preview_overview",
        json!({ "opId": "no-such-op", "seq": 0, "requestToken": null }),
    );
    assert_eq!(missing_batch["status"], "unavailable", "{missing_batch}");
    assert!(missing_batch["data"].is_null());
    assert!(missing_batch["message"]
        .as_str()
        .unwrap_or("")
        .contains("不存在"));

    h.cleanup();
}

#[test]
fn trash_preview_rejects_replaced_missing_and_inconsistent_records() {
    let h = Harness::new("trash-preview-reject");
    let (id, op_id, seq, original) = setup_trashed(&h);
    let batches = h.ok("trash_list", json!({}));
    let trash_path = PathBuf::from(
        batches[0]["items"][0]["trash_path"]
            .as_str()
            .expect("trash_path"),
    );
    let good_bytes = fs::read(&trash_path).expect("read trash file");

    // 1) Original-path decoy exists, but deleting the trash file must fail
    //    (never fall back to the original path).
    make_image(&original, 240, 160, [20, 210, 20]);
    fs::remove_file(&trash_path).expect("remove trash file");
    let missing = h.ok(
        "trash_preview_overview",
        json!({ "opId": op_id, "seq": seq, "requestToken": null }),
    );
    assert_eq!(missing["status"], "unavailable", "{missing}");
    assert!(missing["message"].as_str().unwrap_or("").contains("不存在"));
    assert!(missing["data"].is_null());
    let missing_reg = h.ok(
        "trash_preview_region",
        json!({
            "opId": op_id, "seq": seq, "x": 0, "y": 0, "width": 10, "height": 10,
            "requestToken": null
        }),
    );
    assert_eq!(missing_reg["status"], "unavailable", "{missing_reg}");

    // 2) Restore the original bytes -> valid again; replace with other image
    //    content -> hash mismatch -> unavailable.
    fs::write(&trash_path, &good_bytes).expect("restore trash bytes");
    let ok = h.ok(
        "trash_preview_overview",
        json!({ "opId": op_id, "seq": seq, "requestToken": null }),
    );
    assert_eq!(ok["status"], "ok", "{ok}");
    make_image(&trash_path, 240, 160, [30, 30, 220]);
    let replaced = h.ok(
        "trash_preview_overview",
        json!({ "opId": op_id, "seq": seq, "requestToken": null }),
    );
    assert_eq!(replaced["status"], "unavailable", "{replaced}");
    assert!(
        replaced["message"].as_str().unwrap_or("").contains("替换")
            || replaced["message"].as_str().unwrap_or("").contains("损坏")
    );
    fs::write(&trash_path, &good_bytes).expect("restore good bytes");

    // 3) Asset row missing -> unavailable.
    {
        let conn = h.db();
        conn.execute("DELETE FROM assets WHERE id = ?1", [id])
            .expect("delete asset row");
    }
    let no_row = h.ok(
        "trash_preview_overview",
        json!({ "opId": op_id, "seq": seq, "requestToken": null }),
    );
    assert_eq!(no_row["status"], "unavailable", "{no_row}");
    assert!(no_row["message"].as_str().unwrap_or("").contains("缺失"));
    {
        // Put the row back (deleted status + recycled path) so the next checks
        // exercise path/hash consistency rather than a missing row.
        let conn = h.db();
        let root_id: i64 = conn
            .query_row("SELECT id FROM roots WHERE enabled = 1 LIMIT 1", [], |r| {
                r.get(0)
            })
            .expect("root id");
        let rel = format!("_aim_public_trash/{op_id}/{}_人物甲_001.png", id);
        let hash: String = conn
            .query_row(
                "SELECT content_hash FROM op_items WHERE op_id = ?1 AND seq = ?2",
                rusqlite::params![op_id, seq],
                |r| r.get(0),
            )
            .expect("op hash");
        conn.execute(
            "INSERT INTO assets (id, root_id, rel_path, path, folder, filename, ext, size, mtime,
                                 width, height, content_hash, status, added_at)
             VALUES (?1, ?2, ?3, ?4, '_aim_public_trash', 'x.png', 'png', 1, 0, 240, 160, ?5, 'deleted', 0)",
            rusqlite::params![
                id,
                root_id,
                rel,
                trash_path.to_string_lossy().to_string(),
                hash
            ],
        )
        .expect("reinsert asset row");
    }

    // 4) Journal `after_path` pointing outside `_aim_public_trash` (e.g. at the newly
    //    created same-name original) -> rejected, even if asset row matches.
    let decoy_path = original.to_string_lossy().to_string();
    let original_after_path: String = {
        let conn = h.db();
        conn.query_row(
            "SELECT after_path FROM op_items WHERE op_id = ?1 AND seq = ?2",
            rusqlite::params![op_id, seq],
            |r| r.get(0),
        )
        .expect("after_path")
    };
    {
        let conn = h.db();
        conn.execute(
            "UPDATE op_items SET after_path = ?1 WHERE op_id = ?2 AND seq = ?3",
            rusqlite::params![decoy_path, op_id, seq],
        )
        .expect("tamper after_path");
        conn.execute(
            "UPDATE assets SET path = ?1 WHERE id = ?2",
            rusqlite::params![decoy_path, id],
        )
        .expect("tamper asset path");
    }
    let outside = h.ok(
        "trash_preview_overview",
        json!({ "opId": op_id, "seq": seq, "requestToken": null }),
    );
    assert_eq!(outside["status"], "unavailable", "{outside}");
    assert!(
        outside["message"].as_str().unwrap_or("").contains("回收站"),
        "{outside}"
    );

    // 5) Record/index path mismatch -> unavailable.
    {
        let conn = h.db();
        conn.execute(
            "UPDATE op_items SET after_path = ?1 WHERE op_id = ?2 AND seq = ?3",
            rusqlite::params![original_after_path, op_id, seq],
        )
        .expect("restore after_path");
        // assets.path stays at the decoy original -> mismatch.
    }
    let mismatch = h.ok(
        "trash_preview_overview",
        json!({ "opId": op_id, "seq": seq, "requestToken": null }),
    );
    assert_eq!(mismatch["status"], "unavailable", "{mismatch}");
    assert!(mismatch["message"]
        .as_str()
        .unwrap_or("")
        .contains("不一致"));

    // 6) Restore the asset row's path; then make op/asset hashes disagree.
    {
        let conn = h.db();
        conn.execute(
            "UPDATE assets SET path = ?1 WHERE id = ?2",
            rusqlite::params![trash_path.to_string_lossy().to_string(), id],
        )
        .expect("restore asset path");
    }
    let restored = h.ok(
        "trash_preview_overview",
        json!({ "opId": op_id, "seq": seq, "requestToken": null }),
    );
    assert_eq!(restored["status"], "ok", "{restored}");
    {
        let conn = h.db();
        conn.execute(
            "UPDATE op_items SET content_hash = 'deadbeef' WHERE op_id = ?1 AND seq = ?2",
            rusqlite::params![op_id, seq],
        )
        .expect("tamper op hash");
    }
    let hash_conflict = h.ok(
        "trash_preview_overview",
        json!({ "opId": op_id, "seq": seq, "requestToken": null }),
    );
    assert_eq!(hash_conflict["status"], "unavailable", "{hash_conflict}");
    assert!(hash_conflict["message"]
        .as_str()
        .unwrap_or("")
        .contains("不一致"));

    // 7) Cross-library: switch the active root; the old batch is refused.
    {
        let conn = h.db();
        conn.execute("UPDATE roots SET enabled = 0", [])
            .expect("disable roots");
        conn.execute(
            "INSERT INTO roots (path, label, enabled, created_at) VALUES (?1, '', 1, 0)",
            [h.dir.join("other-lib").to_string_lossy().to_string()],
        )
        .expect("insert second root");
    }
    let cross = h.ok(
        "trash_preview_overview",
        json!({ "opId": op_id, "seq": seq, "requestToken": null }),
    );
    assert_eq!(cross["status"], "unavailable", "{cross}");
    assert!(cross["message"].as_str().unwrap_or("").contains("图库"));

    h.cleanup();
}
