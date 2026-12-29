//! Regression tests for the perceptual hash: distinct images must get
//! distinct hashes (the old code sorted the coefficients before setting bits,
//! collapsing every image to the same constant hash).

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use aiimage_lib::core::{db, dup, scan};
use image::{Rgb, RgbImage};

fn save(path: &Path, img: &RgbImage) {
    img.save(path).expect("save image");
}

/// Vertical gradient with a bright disc in the centre.
fn gradient_disc() -> RgbImage {
    let mut img = RgbImage::new(128, 128);
    for y in 0..128u32 {
        for x in 0..128u32 {
            let base = (x * 2).min(255) as u8;
            let dx = x as i32 - 64;
            let dy = y as i32 - 64;
            let disc = dx * dx + dy * dy < 30 * 30;
            let v = if disc { 250 } else { base };
            img.put_pixel(x, y, Rgb([v, v.saturating_sub(20), 255 - v / 2]));
        }
    }
    img
}

/// Same content with a small uniform brightness shift (near duplicate).
fn brightness_shift(base: &RgbImage, delta: i32) -> RgbImage {
    let mut img = base.clone();
    for p in img.pixels_mut() {
        for c in &mut p.0 {
            *c = (*c as i32 + delta).clamp(0, 255) as u8;
        }
    }
    img
}

/// Strongly different structure: bold vertical stripes.
fn stripes() -> RgbImage {
    let mut img = RgbImage::new(128, 128);
    for y in 0..128u32 {
        for x in 0..128u32 {
            let v = if (x / 16) % 2 == 0 { 20 } else { 235 } as u8;
            img.put_pixel(x, y, Rgb([v, 255 - v, v / 2]));
        }
    }
    img
}

fn noise() -> RgbImage {
    let mut img = RgbImage::new(128, 128);
    let mut state: u32 = 0x1234_5678;
    for p in img.pixels_mut() {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let v = (state >> 24) as u8;
        *p = Rgb([v, v.wrapping_mul(3), v.wrapping_add(97)]);
    }
    img
}

fn solid() -> RgbImage {
    RgbImage::from_pixel(128, 128, Rgb([18, 18, 18]))
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("aiimage-phash-{name}-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("mkdir");
    dir
}

fn hamming(a: u64, b: u64) -> u32 {
    (a ^ b).count_ones()
}

#[test]
fn distinct_images_get_distinct_hashes() {
    let dir = temp_dir("distinct");
    let base = gradient_disc();
    let near = brightness_shift(&base, 4);
    for (name, img) in [
        ("base.png", &base),
        ("near.png", &near),
        ("stripes.png", &stripes()),
        ("noise.png", &noise()),
        ("solid.png", &solid()),
    ] {
        save(&dir.join(name), img);
    }
    let h = |n: &str| dup::phash_of(dir.join(n).to_str().unwrap()).expect("phash");

    let h_base = h("base.png");
    let h_near = h("near.png");
    let h_stripes = h("stripes.png");
    let h_noise = h("noise.png");
    let h_solid = h("solid.png");

    let unique: HashSet<u64> = [h_base, h_near, h_stripes, h_noise, h_solid]
        .into_iter()
        .collect();
    assert!(
        unique.len() >= 3,
        "pHash collapsed distinct images: base={h_base:#x} near={h_near:#x} stripes={h_stripes:#x} noise={h_noise:#x} solid={h_solid:#x}"
    );
    assert!(
        hamming(h_base, h_near) <= 6,
        "brightness-shifted copy should stay near: dist={}",
        hamming(h_base, h_near)
    );
    assert!(
        hamming(h_base, h_stripes) > 6,
        "stripes must not be near the gradient disc: dist={}",
        hamming(h_base, h_stripes)
    );
    assert!(
        hamming(h_base, h_noise) > 6,
        "noise must not be near the gradient disc: dist={}",
        hamming(h_base, h_noise)
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn near_duplicates_only_group_similar_images() {
    let dir = temp_dir("near");
    let lib = dir.join("library");
    fs::create_dir_all(lib.join("美杜莎")).expect("mkdir");
    let base = gradient_disc();
    save(&lib.join("美杜莎/base.png"), &base);
    save(&lib.join("美杜莎/bright.png"), &brightness_shift(&base, 4));
    save(&lib.join("美杜莎/stripes.png"), &stripes());
    save(&lib.join("美杜莎/noise.png"), &noise());

    let conn = db::init(&dir.join("test.db")).expect("init");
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

    let groups = dup::find_near(&conn, 6).expect("find near");
    assert_eq!(
        groups.len(),
        1,
        "only the base/bright pair should group, got {} groups",
        groups.len()
    );
    let names: HashSet<&str> = groups[0]
        .assets
        .iter()
        .map(|a| a.filename.as_str())
        .collect();
    assert!(names.contains("base.png"));
    assert!(names.contains("bright.png"));
    assert!(!names.contains("stripes.png"));
    assert!(!names.contains("noise.png"));

    // pHash values are persisted to assets.p_hash and reused by later runs.
    let cached: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM assets WHERE p_hash IS NOT NULL AND status = 'active'",
            [],
            |r| r.get(0),
        )
        .expect("cached count");
    assert_eq!(cached, 4, "all active assets should have a cached pHash");
    let groups2 = dup::find_near(&conn, 6).expect("second find near");
    assert_eq!(groups2.len(), 1);
    let names2: HashSet<&str> = groups2[0]
        .assets
        .iter()
        .map(|a| a.filename.as_str())
        .collect();
    assert!(names2.contains("base.png"));
    assert!(names2.contains("bright.png"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rescan_resets_phash_when_content_changes() {
    let dir = temp_dir("phash-reset");
    let lib = dir.join("library");
    fs::create_dir_all(lib.join("美杜莎")).expect("mkdir");
    let path = lib.join("美杜莎/a.png");
    save(&path, &gradient_disc());

    let conn = db::init(&dir.join("test.db")).expect("init");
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
    let _ = dup::find_near(&conn, 6).expect("detect");
    let hashed: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM assets WHERE p_hash IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .expect("hashed");
    assert_eq!(hashed, 1);

    // Replace the file with a different-sized image -> scan must reset p_hash.
    save(&path, &RgbImage::from_pixel(160, 160, Rgb([1, 2, 3])));
    scan::scan_root(&conn, root_id, &lib).expect("rescan");
    let still: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM assets WHERE p_hash IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .expect("still hashed");
    assert_eq!(still, 0, "changed content invalidates the cached pHash");

    let _ = fs::remove_dir_all(&dir);
}
