use std::collections::HashMap;
use std::sync::OnceLock;

use image::GrayImage;
use rusqlite::Connection;

use crate::error::AppResult;

/// One asset within a duplicate group, as returned to the UI.
#[derive(serde::Serialize, Debug, Clone)]
pub struct DupAsset {
    pub asset_id: i64,
    pub filename: String,
    pub folder: String,
    pub width: i64,
    pub height: i64,
    pub size: i64,
    pub content_hash: Option<String>,
    pub distance_bits: Option<i64>,
    pub is_keeper: bool,
    pub rel_path: String,
}

#[derive(serde::Serialize, Debug, Clone)]
pub struct DupGroup {
    pub id: i64,
    pub run_id: i64,
    pub keeper_asset_id: Option<i64>,
    pub assets: Vec<DupAsset>,
    /// True when the group can no longer be trusted against current state
    /// (member replaced/moved, snapshot missing). Stale groups must be
    /// re-detected before processing.
    #[serde(default)]
    pub stale: bool,
    #[serde(default)]
    pub stale_reason: Option<String>,
}

/// (id, filename, folder, width, height, size, content_hash, rel_path)
type AssetRow = (i64, String, String, i64, i64, i64, Option<String>, String);
/// AssetRow + absolute path
/// AssetRow + pHash distance to the group's first member
/// (id, filename, folder, width, height, size, content_hash, rel_path, distance)
type AssetRowDist = (
    i64,
    String,
    String,
    i64,
    i64,
    i64,
    Option<String>,
    String,
    i64,
);

/// Detect exact duplicates: group assets sharing the same BLAKE3 content hash.
pub fn find_exact(conn: &Connection) -> AppResult<Vec<DupGroup>> {
    let mut stmt = conn.prepare(
        "SELECT id, filename, folder, width, height, size, content_hash, rel_path
         FROM assets WHERE content_hash IS NOT NULL AND status = 'active'
           AND root_id = COALESCE((SELECT id FROM roots WHERE enabled = 1 ORDER BY id ASC LIMIT 1), -1)
         ORDER BY content_hash, filename",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, i64>(3)?,
            r.get::<_, i64>(4)?,
            r.get::<_, i64>(5)?,
            r.get::<_, Option<String>>(6)?,
            r.get::<_, String>(7)?,
        ))
    })?;

    let mut by_hash: HashMap<String, Vec<AssetRow>> = HashMap::new();
    for row in rows {
        let (id, filename, folder, w, h, size, hash, rel_path) = row?;
        let Some(content_hash) = hash else { continue };
        by_hash.entry(content_hash.clone()).or_default().push((
            id,
            filename,
            folder,
            w,
            h,
            size,
            Some(content_hash),
            rel_path,
        ));
    }

    let mut groups = Vec::new();
    for (_hash, items) in by_hash {
        if items.len() < 2 {
            continue;
        }
        groups.push(build_group(0, 0, items, None));
    }
    Ok(groups)
}

pub type ProgressFn<'a> = &'a (dyn Fn(usize, usize) + Sync);
pub type CancelFn<'a> = &'a (dyn Fn() -> bool + Sync);

/// Active-asset snapshot loaded through a short-lived read connection; the
/// expensive pHash decode/compare runs without holding any DB lock.
#[derive(Debug, Clone)]
pub struct NearInput {
    pub id: i64,
    pub filename: String,
    pub folder: String,
    pub width: i64,
    pub height: i64,
    pub size: i64,
    pub content_hash: Option<String>,
    pub rel_path: String,
    pub path: String,
    pub p_hash: Option<i64>,
}

pub struct NearComputed {
    pub groups: Vec<DupGroup>,
    /// (asset_id, pHash, content_hash snapshot) values computed during this
    /// run, to cache in the DB only if the asset's content is still the same.
    pub cache: Vec<(i64, u64, Option<String>)>,
}

/// Snapshot every active asset for near-duplicate detection (fast query).
pub fn load_near_inputs(conn: &Connection) -> AppResult<Vec<NearInput>> {
    let mut stmt = conn.prepare(
        "SELECT id, filename, folder, width, height, size, content_hash, rel_path, path, p_hash
         FROM assets WHERE status = 'active'
           AND root_id = COALESCE((SELECT id FROM roots WHERE enabled = 1 ORDER BY id ASC LIMIT 1), -1)
         ORDER BY id",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(NearInput {
            id: r.get(0)?,
            filename: r.get(1)?,
            folder: r.get(2)?,
            width: r.get(3)?,
            height: r.get(4)?,
            size: r.get(5)?,
            content_hash: r.get(6)?,
            rel_path: r.get(7)?,
            path: r.get(8)?,
            p_hash: r.get(9)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// Detect near duplicates from a prepared snapshot: pHash each asset (reusing
/// the cached value), union-find over pairs within `threshold_bits`, and
/// return the groups plus the newly computed hashes for caching.
#[allow(clippy::needless_range_loop)]
pub fn compute_near(
    items: Vec<NearInput>,
    threshold_bits: u32,
    progress: Option<ProgressFn<'_>>,
    cancel: Option<CancelFn<'_>>,
) -> AppResult<NearComputed> {
    let n = items.len();
    let cancelled = || cancel.map(|c| c()).unwrap_or(false);

    let mut hashes: Vec<Option<u64>> = Vec::with_capacity(n);
    let mut to_cache: Vec<(i64, u64, Option<String>)> = Vec::new();
    for (idx, item) in items.iter().enumerate() {
        if cancelled() {
            return Err(crate::error::AppError::Other("查重已取消".into()));
        }
        if let Some(cached) = item.p_hash {
            hashes.push(Some(cached as u64));
        } else {
            match phash_of(&item.path) {
                Ok(h) => {
                    to_cache.push((item.id, h, item.content_hash.clone()));
                    hashes.push(Some(h));
                }
                Err(_) => hashes.push(None),
            }
        }
        if let Some(p) = progress {
            p(idx + 1, n.max(1));
        }
    }

    // Union-find over pairs within threshold.
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(mut x: usize, parent: &mut [usize]) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }
    fn union(a: usize, b: usize, parent: &mut [usize]) {
        let ra = find(a, parent);
        let rb = find(b, parent);
        if ra != rb {
            parent[rb] = ra;
        }
    }

    for i in 0..n {
        if i % 64 == 0 && cancelled() {
            return Err(crate::error::AppError::Other("查重已取消".into()));
        }
        let hi = match hashes[i] {
            Some(h) => h,
            None => continue,
        };
        for j in (i + 1)..n {
            let hj = match hashes[j] {
                Some(h) => h,
                None => continue,
            };
            let dist = (hi ^ hj).count_ones();
            if dist <= threshold_bits {
                union(i, j, &mut parent);
            }
        }
    }

    // Group by root.
    let mut clusters: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..n {
        clusters.entry(find(i, &mut parent)).or_default().push(i);
    }

    let mut groups = Vec::new();
    for (_root, idxs) in clusters {
        if idxs.len() < 2 {
            continue;
        }
        // Per-pair distance = hamming distance to the group's first member.
        let first_hash = hashes[idxs[0]];
        let with_dist: Vec<AssetRowDist> = idxs
            .iter()
            .map(|&i| {
                let it = &items[i];
                let d = match (first_hash, hashes[i]) {
                    (Some(a), Some(b)) => (a ^ b).count_ones() as i64,
                    _ => 0,
                };
                (
                    it.id,
                    it.filename.clone(),
                    it.folder.clone(),
                    it.width,
                    it.height,
                    it.size,
                    it.content_hash.clone(),
                    it.rel_path.clone(),
                    d,
                )
            })
            .collect();
        groups.push(build_group_dist(0, 0, with_dist));
    }
    Ok(NearComputed {
        groups,
        cache: to_cache,
    })
}

/// Persist newly computed pHashes for assets that are still active with the
/// same content identity as the snapshot (a late hash never lands on a
/// replaced image whose content hash changed during detection).
pub fn apply_phash_cache(conn: &Connection, cache: &[(i64, u64, Option<String>)]) -> AppResult<()> {
    if cache.is_empty() {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    for (id, h, content_hash) in cache {
        tx.execute(
            "UPDATE assets SET p_hash = ?1
             WHERE id = ?2 AND status = 'active' AND content_hash IS ?3",
            rusqlite::params![*h as i64, *id, content_hash],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// Detect near duplicates: group assets whose pHash hamming distance is within
/// `threshold_bits`. Single-connection convenience wrapper (tests / callers
/// that already hold the writer); UI commands use the split
/// load/compute/apply path so hashing never holds the write lock.
pub fn find_near(conn: &Connection, threshold_bits: u32) -> AppResult<Vec<DupGroup>> {
    find_near_with(conn, threshold_bits, None, None)
}

pub fn find_near_with(
    conn: &Connection,
    threshold_bits: u32,
    progress: Option<ProgressFn<'_>>,
    cancel: Option<CancelFn<'_>>,
) -> AppResult<Vec<DupGroup>> {
    let inputs = load_near_inputs(conn)?;
    let computed = compute_near(inputs, threshold_bits, progress, cancel)?;
    apply_phash_cache(conn, &computed.cache)?;
    Ok(computed.groups)
}

/// Perceptual hash (pHash): grayscale → 32×32 → 2D DCT → 8×8 low-frequency
/// coefficients (excluding DC) → median threshold → 63-bit hash.
///
/// Bit `y * 8 + x` corresponds to the DCT coefficient at position `(y, x)`.
/// The *sorted* values are only used to pick the median; bits are always set
/// by coefficient position (sorting before placing bits collapses every image
/// to the same hash).
#[allow(clippy::needless_range_loop)]
pub fn phash_of(path: &str) -> AppResult<u64> {
    // Sniff the real format (extension may be wrong) and guard decompression
    // bombs from the header before decoding.
    let reader = image::ImageReader::open(path)
        .map_err(|e| crate::error::AppError::Other(format!("打开图片失败: {e}")))?
        .with_guessed_format()
        .map_err(|e| crate::error::AppError::Other(format!("识别图片格式失败: {e}")))?;
    let decoder = reader
        .into_decoder()
        .map_err(|e| crate::error::AppError::Other(format!("解码图片失败: {e}")))?;
    let (w, h) = image::ImageDecoder::dimensions(&decoder);
    if (w as u64).saturating_mul(h as u64) > crate::core::thumb::MAX_PIXELS {
        return Err(crate::error::AppError::Other(format!(
            "图片尺寸过大（{w}x{h}），已跳过"
        )));
    }
    let img = image::DynamicImage::from_decoder(decoder)
        .map_err(|e| crate::error::AppError::Other(format!("解码图片失败: {e}")))?;
    let gray = img.to_luma8();
    let small = image::imageops::resize(&gray, 32, 32, image::imageops::FilterType::Lanczos3);
    let dct = dct2d(&small);

    let mut vals: Vec<f64> = Vec::with_capacity(63);
    for y in 0..8 {
        for x in 0..8 {
            if y == 0 && x == 0 {
                continue; // exclude DC term
            }
            vals.push(dct[y][x]);
        }
    }
    vals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median = vals[vals.len() / 2];

    let mut hash: u64 = 0;
    for y in 0..8 {
        for x in 0..8 {
            if y == 0 && x == 0 {
                continue;
            }
            if dct[y][x] > median {
                hash |= 1u64 << (y * 8 + x);
            }
        }
    }
    Ok(hash)
}

/// 2D DCT-II over a 32×32 grayscale buffer (separable: row pass then column
/// pass with a precomputed cosine table).
#[allow(clippy::needless_range_loop)]
fn dct2d(img: &GrayImage) -> [[f64; 32]; 32] {
    const N: usize = 32;
    static COS: OnceLock<[[f64; N]; N]> = OnceLock::new();
    let cos = COS.get_or_init(|| {
        let mut t = [[0.0f64; N]; N];
        for u in 0..N {
            for x in 0..N {
                t[u][x] =
                    ((2 * x + 1) as f64 * u as f64 * std::f64::consts::PI / (2.0 * N as f64)).cos();
            }
        }
        t
    });

    // Row pass: rows[y][u] = sum_x img[y][x] * cos(u, x)
    let mut rows = [[0.0f64; N]; N];
    for y in 0..N {
        for u in 0..N {
            let mut s = 0.0;
            for x in 0..N {
                s += img.get_pixel(x as u32, y as u32).0[0] as f64 * cos[u][x];
            }
            rows[y][u] = s;
        }
    }

    // Column pass: out[v][u] = sum_y rows[y][u] * cos(v, y) * scale
    let mut out = [[0.0f64; N]; N];
    let scale = (2.0 / N as f64) * (2.0 / N as f64);
    let inv_sqrt2 = 1.0 / 2.0f64.sqrt();
    for v in 0..N {
        let cv = if v == 0 { inv_sqrt2 } else { 1.0 };
        for u in 0..N {
            let cu = if u == 0 { inv_sqrt2 } else { 1.0 };
            let mut s = 0.0;
            for y in 0..N {
                s += rows[y][u] * cos[v][y];
            }
            out[v][u] = s * scale * cu * cv;
        }
    }
    out
}

fn build_group(run_id: i64, group_id: i64, items: Vec<AssetRow>, _dist: Option<i64>) -> DupGroup {
    let assets = items
        .into_iter()
        .map(
            |(id, filename, folder, w, h, size, hash, rel_path)| DupAsset {
                asset_id: id,
                filename,
                folder,
                width: w,
                height: h,
                size,
                content_hash: hash,
                distance_bits: None,
                is_keeper: false,
                rel_path,
            },
        )
        .collect();
    DupGroup {
        id: group_id,
        run_id,
        keeper_asset_id: None,
        assets,
        stale: false,
        stale_reason: None,
    }
}

fn build_group_dist(run_id: i64, group_id: i64, items: Vec<AssetRowDist>) -> DupGroup {
    let assets = items
        .into_iter()
        .map(
            |(id, filename, folder, w, h, size, hash, rel_path, dist)| DupAsset {
                asset_id: id,
                filename,
                folder,
                width: w,
                height: h,
                size,
                content_hash: hash,
                distance_bits: Some(dist),
                is_keeper: false,
                rel_path,
            },
        )
        .collect();
    DupGroup {
        id: group_id,
        run_id,
        keeper_asset_id: None,
        assets,
        stale: false,
        stale_reason: None,
    }
}
