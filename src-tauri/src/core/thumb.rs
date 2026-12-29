//! Thumbnail pipeline.
//!
//! Serving path (`thumb://<hash>_<320|1280>.jpg`):
//! - `serve_thumb` is run on a dedicated worker pool (`dispatch`), never on the
//!   UI thread. On Windows wry's `WebResourceRequested` callback runs on the UI
//!   thread, so decoding inline there freezes the window for every cache miss.
//! - The source-path lookup takes a short-lived read connection; the decode
//!   itself never holds a DB connection.
//! - Cache hits are a plain file read.
//!
//! Generation path:
//! - JPEG: `jpeg-decoder` with DCT-scaled decoding (1/8, 1/4, 1/2, full — the
//!   smallest factor that still covers the target), so a 38 MP JPEG is never
//!   decoded at full size for a 320 px thumbnail. Falls back to `image`
//!   (zune-jpeg) for anything unusual (CMYK, 16-bit, decode errors).
//! - PNG/WebP/BMP/GIF/other: `image` via `ImageDecoder`.
//! - Resize: `fast_image_resize` (AVX2/SSE4.1) with a CatmullRom convolution
//!   filter instead of `image`'s scalar Lanczos3, which was ~70-85% of the old
//!   per-thumbnail time. Opaque RGB frames resize in the U8x3 path; RGBA frames
//!   use the alpha-aware U8x4 path.
//! - EXIF orientation is applied to the small thumbnail buffer (rotation and
//!   flipping commute with scaling), so huge frames are never rotated in full.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, OnceLock, Weak};
use std::time::Instant;

use fast_image_resize::images::{Image as FirImage, ImageRef};
use fast_image_resize::{FilterType as FirFilter, PixelType, ResizeAlg, ResizeOptions, Resizer};
use image::metadata::Orientation;
use image::{DynamicImage, GenericImageView, ImageDecoder, ImageEncoder, ImageFormat};
use rusqlite::Connection;
use zune_core::bytestream::ZCursor;
use zune_core::colorspace::ColorSpace;
use zune_core::options::{DecoderOptions, JpegScale};
use zune_jpeg::JpegDecoder as ZuneJpegDecoder;

use crate::error::{AppError, AppResult};

/// Thumbnail sizes we generate (longest edge in px). See §7.1.
pub const THUMB_GRID: u32 = 320;
pub const THUMB_PREVIEW: u32 = 1280;

/// Refuse to decode images with more pixels than this (decompression-bomb guard).
pub const MAX_PIXELS: u64 = 100_000_000;
/// Upper bound for the estimated decoded buffer (pixels × bytes/pixel) on the
/// generic `image` path; keeps 16-bit/RGBA frames from exhausting RAM.
const MAX_DECODE_BYTES: u64 = 300_000_000;
/// Source-pixel ceiling for the DCT-scaled JPEG path. Images above the 100 MP
/// full-frame guard are still supported when the reduced-IDCT output fits the
/// scaled output budget below; this only rejects absurd headers.
const JPEG_SCALED_MAX_SOURCE_PIXELS: u64 = 1_000_000_000;
/// Budget enforced on the *scaled* JPEG output (never on the full frame). The
/// smallest zune-jpeg scale is 1/8, so a 1 GP source lands at <=16 MP.
const MAX_SCALED_OUTPUT_PIXELS: u64 = MAX_PIXELS;
const MAX_SCALED_OUTPUT_BYTES: u64 = MAX_DECODE_BYTES;
/// JPEG quality for generated thumbnails.
const THUMB_JPEG_QUALITY: u8 = 85;
/// Upper bound for the thumbnail worker pool. Each worker may hold a decoded
/// 100 MP frame (~300 MB), so the pool is capped to keep peak RAM bounded.
const MAX_THUMB_WORKERS: usize = 8;

/// Cache layout: `<cache_dir>/<hash[0..2]>/<hash>_<size>.jpg`.
pub fn thumb_path(cache_dir: &Path, hash: &str, size: u32) -> PathBuf {
    let prefix = &hash[..hash.len().min(2)];
    cache_dir
        .join(prefix)
        .join(format!("{}_{}.jpg", hash, size))
}

// ---------------------------------------------------------------------------
// Worker pool
// ---------------------------------------------------------------------------

type Job = Box<dyn FnOnce() + Send + 'static>;

struct ThumbPool {
    queue: Mutex<VecDeque<Job>>,
    cv: Condvar,
}

impl ThumbPool {
    fn start(threads: usize) -> Arc<Self> {
        let pool = Arc::new(Self {
            queue: Mutex::new(VecDeque::new()),
            cv: Condvar::new(),
        });
        for i in 0..threads {
            let p = pool.clone();
            let spawned = std::thread::Builder::new()
                .name(format!("thumb-{i}"))
                .spawn(move || loop {
                    let job = {
                        let mut q = p.queue.lock().unwrap_or_else(|e| e.into_inner());
                        loop {
                            if let Some(job) = q.pop_front() {
                                break job;
                            }
                            q = p.cv.wait(q).unwrap_or_else(|e| e.into_inner());
                        }
                    };
                    job();
                });
            if let Err(e) = spawned {
                eprintln!("[thumb] 无法启动缩略图线程 {i}: {e}");
            }
        }
        pool
    }

    fn submit(&self, job: Job) {
        let mut q = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        q.push_back(job);
        self.cv.notify_one();
    }
}

/// Number of thumbnail worker threads: logical cores minus two (leave room for
/// the UI thread and the main event loop), clamped to `[2, MAX_THUMB_WORKERS]`.
/// Override with `AIMP_THUMB_THREADS`.
pub fn thumb_workers() -> usize {
    if let Some(n) = std::env::var("AIMP_THUMB_THREADS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
    {
        if n >= 1 {
            return n.min(16);
        }
    }
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .saturating_sub(2)
        .clamp(2, MAX_THUMB_WORKERS)
}

fn pool() -> &'static Arc<ThumbPool> {
    static POOL: OnceLock<Arc<ThumbPool>> = OnceLock::new();
    POOL.get_or_init(|| ThumbPool::start(thumb_workers()))
}

/// Create the worker pool eagerly (called once during app setup so the first
/// image request does not pay thread-spawn latency).
pub fn init_pool() {
    let _ = pool();
}

/// Queue a thumbnail-serving closure on the worker pool. Returns immediately,
/// so it is safe to call from the protocol callback on the UI thread.
pub fn dispatch<F: FnOnce() + Send + 'static>(f: F) {
    pool().submit(Box::new(f));
}

fn debug_enabled() -> bool {
    static DEBUG: OnceLock<bool> = OnceLock::new();
    *DEBUG.get_or_init(|| std::env::var_os("AIMP_THUMB_DEBUG").is_some())
}

// ---------------------------------------------------------------------------
// Single-flight + cache
// ---------------------------------------------------------------------------

fn single_flight(hash: &str, size: u32) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<String, Weak<Mutex<()>>>>> = OnceLock::new();
    let map = LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let key = format!("{hash}_{size}");
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = guard.get(&key).and_then(Weak::upgrade) {
        return existing;
    }
    if guard.len() > 1024 {
        // Opportunistic cleanup of keys nobody is waiting on any more.
        guard.retain(|_, w| w.strong_count() > 0);
    }
    let lock = Arc::new(Mutex::new(()));
    guard.insert(key, Arc::downgrade(&lock));
    lock
}

fn write_cache_atomic(path: &Path, bytes: &[u8]) -> AppResult<()> {
    // Atomic cache write: temp file in the same directory, then rename.
    // cache_clear may delete the shard directory / temp file between our
    // steps; retry a couple of times (recreating the directory) instead of
    // failing the image request with a 404.
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("thumb.jpg");
    let mut last_err: Option<std::io::Error> = None;
    for _ in 0..3 {
        if let Some(parent) = path.parent() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                last_err = Some(e);
                continue;
            }
        }
        let tmp = path.with_file_name(format!(".{file_name}.tmp-{}", uuid::Uuid::new_v4()));
        if let Err(e) = std::fs::write(&tmp, bytes) {
            let _ = std::fs::remove_file(&tmp);
            last_err = Some(e);
            continue;
        }
        match std::fs::rename(&tmp, path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                let retryable = matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
                );
                last_err = Some(e);
                if !retryable {
                    break;
                }
            }
        }
    }
    Err(AppError::Io(last_err.unwrap_or_else(|| {
        std::io::Error::other("缩略图缓存写入失败")
    })))
}

/// Resolve the source path for a content hash. Callers hold a read-pool
/// connection only for this single indexed query. Active rows win; recycled
/// (`deleted`) rows are also resolvable from their `_aim_public_trash` path so the
/// recycle-bin view can render thumbnails that were never cached in the
/// gallery. Several rows can share a content hash (exact duplicates, stale
/// rows from a disabled root): return the first candidate whose file still
/// exists so one dead row cannot 404 every thumbnail for that hash.
pub fn lookup_active_source(conn: &Connection, hash: &str) -> rusqlite::Result<Option<String>> {
    // Scope to the active library root (plus trashed rows belonging to it) so
    // a thumbnail can never resolve to another library's copy of the hash.
    let mut stmt = conn.prepare(
        "SELECT path FROM assets
         WHERE content_hash = ?1 AND status IN ('active', 'deleted')
           AND root_id = COALESCE((SELECT id FROM roots WHERE enabled = 1 ORDER BY id ASC LIMIT 1), -1)
         ORDER BY CASE status WHEN 'active' THEN 0 ELSE 1 END, id
         LIMIT 16",
    )?;
    let rows = stmt.query_map([hash], |r| r.get::<_, String>(0))?;
    let mut fallback: Option<String> = None;
    for row in rows {
        let path = row?;
        if std::path::Path::new(&path).exists() {
            return Ok(Some(path));
        }
        if fallback.is_none() {
            fallback = Some(path);
        }
    }
    Ok(fallback)
}

/// Validate a cached thumbnail. Cache files are written atomically, but a
/// truncated/zeroed/corrupt file (disk issue, crashed tool, manual edit) must
/// never be served as a valid image. A full decode is cheap for the 320/1280
/// px thumbnails and also catches truncated entropy data that still has a
/// JPEG header and an EOI marker.
fn validate_thumb_bytes(bytes: &[u8]) -> bool {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return false;
    }
    if bytes[bytes.len() - 2] != 0xFF || bytes[bytes.len() - 1] != 0xD9 {
        return false;
    }
    let mut dec = ZuneJpegDecoder::new(ZCursor::new(bytes));
    if dec.decode_headers().is_err() {
        return false;
    }
    let Some((w, h)) = dec.dimensions() else {
        return false;
    };
    if w == 0 || h == 0 || w > THUMB_PREVIEW as usize || h > THUMB_PREVIEW as usize {
        return false;
    }
    match dec.decode() {
        Ok(pixels) => {
            let Some((dw, dh)) = dec.output_dimensions() else {
                return false;
            };
            dw == w && dh == h && pixels.len() == w.saturating_mul(h).saturating_mul(3)
        }
        Err(_) => false,
    }
}

/// Read a cached thumbnail only when it is a valid JPEG. Returns `None` for a
/// missing or invalid cache file (the caller regenerates it under the
/// single-flight lock).
fn read_valid_cache(path: &Path) -> Option<Vec<u8>> {
    let bytes = std::fs::read(path).ok()?;
    if validate_thumb_bytes(&bytes) {
        Some(bytes)
    } else {
        None
    }
}

/// Ensure the cache file exists, generating it if necessary. `lookup` resolves
/// the source path for `hash` and must be cheap (a single indexed query); it is
/// only called on a cache miss. Returns the JPEG bytes.
pub fn ensure_thumb_bytes<F>(
    cache_dir: &Path,
    hash: &str,
    size: u32,
    lookup: F,
) -> AppResult<Vec<u8>>
where
    F: FnOnce() -> AppResult<Option<String>>,
{
    let path = thumb_path(cache_dir, hash, size);
    // Fast path: valid cache file already present.
    if let Some(bytes) = read_valid_cache(&path) {
        return Ok(bytes);
    }
    let lock = single_flight(hash, size);
    let _hold = lock.lock().unwrap_or_else(|e| e.into_inner());
    // Another worker may have produced (or repaired) the file while we waited.
    if let Some(bytes) = read_valid_cache(&path) {
        return Ok(bytes);
    }
    // The cache file exists but is invalid: remove it before regenerating so
    // a failed generation never leaves a corrupt/partial file behind.
    match std::fs::remove_file(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(AppError::Io(e));
        }
    }
    let src = lookup()?.ok_or_else(|| AppError::Other("未找到对应图片".to_string()))?;
    let bytes = make_thumb(&src, size)?;
    write_cache_atomic(&path, &bytes)?;
    Ok(bytes)
}

/// Serve a thumbnail request off the UI thread: return cached bytes or
/// generate, cache and return them. Logs per-request timing when
/// `AIMP_THUMB_DEBUG` is set.
pub fn serve_thumb<F>(cache_dir: &Path, hash: &str, size: u32, lookup: F) -> AppResult<Vec<u8>>
where
    F: FnOnce() -> AppResult<Option<String>>,
{
    let debug = debug_enabled();
    let started = Instant::now();
    let cached = thumb_path(cache_dir, hash, size).exists();
    let result = ensure_thumb_bytes(cache_dir, hash, size, lookup);
    if debug {
        let short = &hash[..hash.len().min(8)];
        match &result {
            Ok(bytes) => eprintln!(
                "[thumb] {short}_{size} {} {:.1}ms {}KB",
                if cached { "hit" } else { "gen" },
                started.elapsed().as_secs_f64() * 1000.0,
                bytes.len() / 1024
            ),
            Err(e) => eprintln!(
                "[thumb] {short}_{size} ERR {:.1}ms {e}",
                started.elapsed().as_secs_f64() * 1000.0
            ),
        }
    }
    result
}

/// Return the cached thumbnail path, generating + caching it if missing.
/// Only active assets are used as the source. Concurrent requests for the same
/// hash/size share one generation.
///
/// Note: this keeps `conn` borrowed for the caller's whole closure. UI request
/// handlers must use [`serve_thumb`] instead so the decode never holds a read
/// connection from the pool.
pub fn ensure_thumb(
    conn: &Connection,
    cache_dir: &Path,
    hash: &str,
    size: u32,
) -> AppResult<PathBuf> {
    ensure_thumb_bytes(cache_dir, hash, size, || {
        Ok(lookup_active_source(conn, hash)?)
    })?;
    Ok(thumb_path(cache_dir, hash, size))
}

// ---------------------------------------------------------------------------
// Decoding
// ---------------------------------------------------------------------------

struct Decoded {
    /// Dimensions of the pixel buffer. For DCT-scaled JPEGs this is smaller
    /// than the original frame.
    width: u32,
    height: u32,
    /// Dimensions of the original frame (used to pick the target thumbnail size).
    src_width: u32,
    src_height: u32,
    pixels: Vec<u8>,
    /// True when `pixels` is RGBA8 (4 bytes/px), false for RGB8 (3 bytes/px).
    rgba: bool,
    orientation: Orientation,
}

fn decode_for_thumb(src: &Path, size: u32) -> AppResult<Decoded> {
    let mut head = [0u8; 32];
    let n = {
        use std::io::Read;
        let mut f =
            std::fs::File::open(src).map_err(|e| AppError::Other(format!("打开图片失败: {e}")))?;
        f.read(&mut head)
            .map_err(|e| AppError::Other(format!("打开图片失败: {e}")))?
    };
    match image::guess_format(&head[..n]).ok() {
        Some(ImageFormat::Jpeg) => decode_jpeg(src, size),
        _ => decode_with_image(src),
    }
}

/// JPEG fast path: zune-jpeg with native reduced-IDCT decoding. Picks the
/// smallest ratio (1/8, 1/4, 3/8 or 1/2) whose output still covers the target
/// longest edge, so a 38 MP JPEG is never reconstructed at full size for a
/// 320 px thumbnail. Falls back to the `image` decoder for anything unusual
/// (CMYK/grayscale, lossless, decode errors).
fn decode_jpeg(src: &Path, size: u32) -> AppResult<Decoded> {
    let bytes = std::fs::read(src).map_err(|e| AppError::Other(format!("打开图片失败: {e}")))?;
    if !jpeg_has_eoi(&bytes) {
        return Err(AppError::Other(
            "图片数据不完整或已损坏（缺少 JPEG 结束标记）".to_string(),
        ));
    }
    if let Some(decoded) = try_decode_jpeg_scaled(&bytes, size)? {
        return Ok(decoded);
    }
    decode_with_image(src)
}

/// Walk JPEG segments/entropy markers to verify that an EOI marker exists
/// after the scan data. A truncated JPEG can otherwise be partially decoded
/// by tolerant decoders and cached as if it were a complete photo.
fn jpeg_has_eoi(bytes: &[u8]) -> bool {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return false;
    }
    let mut i = 2usize;
    let mut in_scan = false;
    while i + 1 < bytes.len() {
        if !in_scan {
            if bytes[i] != 0xFF {
                return false;
            }
            while i < bytes.len() && bytes[i] == 0xFF {
                i += 1;
            }
            if i >= bytes.len() {
                return false;
            }
            let marker = bytes[i];
            i += 1;
            match marker {
                0xD9 => return true,
                0xD8 | 0x01 | 0xD0..=0xD7 => continue,
                _ => {
                    if i + 2 > bytes.len() {
                        return false;
                    }
                    let len = ((bytes[i] as usize) << 8) | bytes[i + 1] as usize;
                    if len < 2 || i + len > bytes.len() {
                        return false;
                    }
                    if marker == 0xDA {
                        in_scan = true;
                    }
                    i += len;
                }
            }
        } else if bytes[i] == 0xFF {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j] == 0xFF {
                j += 1;
            }
            if j >= bytes.len() {
                return false;
            }
            let marker = bytes[j];
            if marker == 0x00 || (0xD0..=0xD7).contains(&marker) {
                i = j + 1;
            } else if marker == 0xD9 {
                return true;
            } else {
                in_scan = false;
                i = j - 1;
            }
        } else {
            i += 1;
        }
    }
    false
}

fn try_decode_jpeg_scaled(bytes: &[u8], size: u32) -> AppResult<Option<Decoded>> {
    let base = DecoderOptions::default()
        .set_strict_mode(false)
        .set_max_width(usize::MAX)
        .set_max_height(usize::MAX);
    let mut dec = ZuneJpegDecoder::new_with_options(ZCursor::new(bytes), base);
    if dec.decode_headers().is_err() {
        return Ok(None);
    }
    // Only YCbCr/RGB frames: these convert to packed RGB24 with the default
    // output colorspace. Grayscale/CMYK and friends take the generic path.
    if !matches!(
        dec.input_colorspace(),
        Some(ColorSpace::YCbCr) | Some(ColorSpace::RGB)
    ) {
        return Ok(None);
    }
    let Some((orig_w, orig_h)) = dec.dimensions() else {
        return Ok(None);
    };
    if orig_w == 0 || orig_h == 0 {
        return Ok(None);
    }
    // Source ceiling for the bounded scaled path (1 GP). The full-frame 100 MP
    // guard still applies to `decode_with_image` and to any unscaled fallback.
    let src_pixels = (orig_w as u64).saturating_mul(orig_h as u64);
    if src_pixels > JPEG_SCALED_MAX_SOURCE_PIXELS {
        return Err(AppError::Other(format!(
            "图片尺寸过大（{orig_w}x{orig_h}），超过安全读取上限，已跳过"
        )));
    }
    let target = size as u64;
    let longest = orig_w.max(orig_h) as u64;
    let mut chosen: Option<(JpegScale, u64, u64)> = None;
    if longest > target {
        for (n, s) in [
            (1u64, JpegScale::Eighth),
            (2, JpegScale::Quarter),
            (3, JpegScale::ThreeEighths),
            (4, JpegScale::Half),
        ] {
            // Output dimensions round up: ceil(longest * n / 8).
            if longest.saturating_mul(n).div_ceil(8) >= target {
                chosen = Some((s, n, 8));
                break;
            }
        }
    }
    // The memory budget applies to the scaled output, never the full frame.
    let (scale, num, den) = match chosen {
        Some((s, n, d)) => (Some(s), n, d),
        None => (None, 1, 1),
    };
    let est_w = (orig_w as u64).saturating_mul(num).div_ceil(den).max(1);
    let est_h = (orig_h as u64).saturating_mul(num).div_ceil(den).max(1);
    let est_px = est_w.saturating_mul(est_h);
    if est_px > MAX_SCALED_OUTPUT_PIXELS || est_px.saturating_mul(3) > MAX_SCALED_OUTPUT_BYTES {
        return Err(AppError::Other(format!(
            "图片尺寸过大（{orig_w}x{orig_h}），缩放后输出仍超过安全上限，已跳过"
        )));
    }
    // Above 100 MP an unscaled full-frame IDCT is never attempted; the
    // DCT-scaled path must have selected a reduced scale (or return too large).
    if scale.is_none() && src_pixels > MAX_PIXELS {
        return Err(AppError::Other(format!(
            "图片尺寸过大（{orig_w}x{orig_h}），已跳过"
        )));
    }
    if let Some(s) = scale {
        let opts = dec.options().jpeg_set_scale(Some(s));
        dec.set_options(opts);
    }
    let Ok(pixels) = dec.decode() else {
        return Ok(None);
    };
    let Some((dw, dh)) = dec.output_dimensions() else {
        return Ok(None);
    };
    let (dw, dh) = (dw as u32, dh as u32);
    if pixels.len() != dw as usize * dh as usize * 3 {
        return Ok(None);
    }
    let orientation = dec
        .exif()
        .and_then(|e| Orientation::from_exif_chunk(e))
        .unwrap_or(Orientation::NoTransforms);
    Ok(Some(Decoded {
        width: dw,
        height: dh,
        src_width: orig_w as u32,
        src_height: orig_h as u32,
        pixels,
        rgba: false,
        orientation,
    }))
}

fn decode_with_image(src: &Path) -> AppResult<Decoded> {
    let reader = image::ImageReader::open(src)
        .map_err(|e| AppError::Other(format!("打开图片失败: {e}")))?
        .with_guessed_format()
        .map_err(|e| AppError::Other(format!("识别图片格式失败: {e}")))?;
    let mut decoder = reader
        .into_decoder()
        .map_err(|e| AppError::Other(format!("解码图片失败: {e}")))?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let (w, h) = decoder.dimensions();
    if (w as u64).saturating_mul(h as u64) > MAX_PIXELS {
        return Err(AppError::Other(format!("图片尺寸过大（{w}x{h}），已跳过")));
    }
    // Budget by decoded bytes, not just pixels: a 16-bit RGBA PNG costs
    // 8 bytes/pixel (a 100 MP frame would allocate ~800 MB per worker).
    let bpp = estimated_bytes_per_pixel(decoder.color_type());
    let est = (w as u64).saturating_mul(h as u64).saturating_mul(bpp);
    if est > MAX_DECODE_BYTES {
        return Err(AppError::Other(format!(
            "图片尺寸过大（{w}x{h}，预计解码 {} MB），已跳过",
            est / (1024 * 1024)
        )));
    }
    let img = DynamicImage::from_decoder(decoder)
        .map_err(|e| AppError::Other(format!("解码图片失败: {e}")))?;
    Ok(decoded_from_dynamic(img, orientation))
}

/// Conservative decoded-buffer cost per pixel for the byte budget.
fn estimated_bytes_per_pixel(ct: image::ColorType) -> u64 {
    use image::ColorType as E;
    match ct {
        E::L8 => 1,
        E::La8 => 2,
        E::Rgb8 => 3,
        E::Rgba8 => 4,
        E::L16 => 2,
        E::La16 => 4,
        E::Rgb16 => 6,
        E::Rgba16 => 8,
        E::Rgb32F => 12,
        E::Rgba32F => 16,
        _ => 4,
    }
}

fn decoded_from_dynamic(img: DynamicImage, orientation: Orientation) -> Decoded {
    let (width, height) = img.dimensions();
    match img {
        DynamicImage::ImageRgb8(buf) => Decoded {
            width,
            height,
            src_width: width,
            src_height: height,
            pixels: buf.into_raw(),
            rgba: false,
            orientation,
        },
        DynamicImage::ImageRgba8(buf) => Decoded {
            width,
            height,
            src_width: width,
            src_height: height,
            pixels: buf.into_raw(),
            rgba: true,
            orientation,
        },
        other => {
            let buf = other.into_rgba8();
            Decoded {
                width,
                height,
                src_width: width,
                src_height: height,
                pixels: buf.into_raw(),
                rgba: true,
                orientation,
            }
        }
    }
}

/// Decode an image applying EXIF orientation, guarding against oversized
/// pixel counts before full decoding. Kept for callers that need a
/// full-resolution oriented `DynamicImage`; the thumbnail path avoids the
/// full-frame rotation and uses [`make_thumb`] instead.
pub fn decode_oriented(src: &str) -> AppResult<DynamicImage> {
    let reader = image::ImageReader::open(src)
        .map_err(|e| AppError::Other(format!("打开图片失败: {e}")))?
        .with_guessed_format()
        .map_err(|e| AppError::Other(format!("识别图片格式失败: {e}")))?;
    let mut decoder = reader
        .into_decoder()
        .map_err(|e| AppError::Other(format!("解码图片失败: {e}")))?;
    let (w, h) = decoder.dimensions();
    if (w as u64).saturating_mul(h as u64) > MAX_PIXELS {
        return Err(AppError::Other(format!("图片尺寸过大（{w}x{h}），已跳过")));
    }
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder)
        .map_err(|e| AppError::Other(format!("解码图片失败: {e}")))?;
    img.apply_orientation(orientation);
    Ok(img)
}

// ---------------------------------------------------------------------------
// Resize + orientation + encode
// ---------------------------------------------------------------------------

thread_local! {
    /// Reused per worker thread to avoid re-allocating the internal
    /// convolution buffers on every thumbnail.
    static RESIZER: std::cell::RefCell<Resizer> = std::cell::RefCell::new(Resizer::new());
}

fn resize_options() -> ResizeOptions {
    // CatmullRom (bicubic) is visually indistinguishable from Lanczos3 at
    // thumbnail sizes and ~3x faster for large downscale ratios.
    ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FirFilter::CatmullRom))
}

/// Composite RGBA over a white background (straight alpha). Done once before
/// resizing so the transparent areas render consistently for the 320 and 1280
/// sizes and hidden RGB under alpha=0 never leaks into the JPEG.
fn composite_on_white(rgba: &[u8]) -> Vec<u8> {
    let mut rgb = Vec::with_capacity(rgba.len() / 4 * 3);
    for px in rgba.chunks_exact(4) {
        let a = px[3] as u32;
        if a == 255 {
            rgb.extend_from_slice(&px[..3]);
        } else if a == 0 {
            rgb.extend_from_slice(&[255, 255, 255]);
        } else {
            for c in &px[..3] {
                let v = (*c as u32 * a + 255 * (255 - a) + 127) / 255;
                rgb.push(v as u8);
            }
        }
    }
    rgb
}

/// Apply an EXIF orientation to a small RGB8 buffer. Rotations/flips commute
/// with scaling, so this runs on the thumbnail rather than the source frame.
fn apply_orientation_rgb(
    buf: Vec<u8>,
    w: u32,
    h: u32,
    orientation: Orientation,
) -> (Vec<u8>, u32, u32) {
    if orientation == Orientation::NoTransforms {
        return (buf, w, h);
    }
    let swap = matches!(
        orientation,
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    );
    let (ow, oh) = if swap { (h, w) } else { (w, h) };
    let (wu, hu) = (w as usize, h as usize);
    let (owu, _ohu) = (ow as usize, oh as usize);
    let mut out = vec![0u8; buf.len()];
    for y in 0..hu {
        for x in 0..wu {
            let (dx, dy) = match orientation {
                Orientation::NoTransforms => (x, y),
                Orientation::Rotate90 => (hu - 1 - y, x),
                Orientation::Rotate180 => (wu - 1 - x, hu - 1 - y),
                Orientation::Rotate270 => (y, wu - 1 - x),
                Orientation::FlipHorizontal => (wu - 1 - x, y),
                Orientation::FlipVertical => (x, hu - 1 - y),
                Orientation::Rotate90FlipH => (y, x),
                Orientation::Rotate270FlipH => (hu - 1 - y, wu - 1 - x),
            };
            let si = (y * wu + x) * 3;
            let di = (dy * owu + dx) * 3;
            out[di..di + 3].copy_from_slice(&buf[si..si + 3]);
        }
    }
    (out, ow, oh)
}

fn render_thumb(decoded: Decoded, size: u32, resizer: &mut Resizer) -> AppResult<Vec<u8>> {
    // Composite alpha to opaque RGB once, before resize.
    let mut decoded = decoded;
    if decoded.rgba {
        decoded.pixels = composite_on_white(&decoded.pixels);
        decoded.rgba = false;
    }
    let (sw, sh) = (decoded.src_width, decoded.src_height);
    let (w, h) = (decoded.width, decoded.height);
    if sw == 0 || sh == 0 || w == 0 || h == 0 {
        return Err(AppError::Other("图片尺寸无效".to_string()));
    }
    // Target size is derived from the original frame, so a DCT-scaled JPEG
    // still lands on exactly the same dimensions as a full-size decode.
    let scale = (size as f32 / sw.max(sh) as f32).min(1.0);
    let nw = ((sw as f32) * scale).round().max(1.0) as u32;
    let nh = ((sh as f32) * scale).round().max(1.0) as u32;

    let (rgb, rw, rh) = if w == nw && h == nh {
        // Already at the target size (small images are never upscaled; a
        // DCT-scaled JPEG may also match exactly).
        (decoded.pixels, w, h)
    } else {
        let src = ImageRef::new(w, h, &decoded.pixels, PixelType::U8x3)
            .map_err(|e| AppError::Other(format!("无效的图片缓冲: {e}")))?;
        let mut dst = FirImage::new(nw, nh, PixelType::U8x3);
        resizer
            .resize(&src, &mut dst, &resize_options())
            .map_err(|e| AppError::Other(format!("缩放缩略图失败: {e}")))?;
        (dst.into_vec(), nw, nh)
    };

    let (rgb, fw, fh) = apply_orientation_rgb(rgb, rw, rh, decoded.orientation);
    let mut buf: Vec<u8> = Vec::new();
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, THUMB_JPEG_QUALITY);
    encoder
        .write_image(&rgb, fw, fh, image::ExtendedColorType::Rgb8)
        .map_err(|e| AppError::Other(format!("编码缩略图失败: {e}")))?;
    Ok(buf)
}

/// Decode an image, apply EXIF orientation, downscale so the longest edge is
/// at most `size` (never upscales), encode JPEG q=85.
pub fn make_thumb(src: &str, size: u32) -> AppResult<Vec<u8>> {
    let decoded = decode_for_thumb(Path::new(src), size)?;
    RESIZER.with(|cell| {
        let mut resizer = cell.borrow_mut();
        let out = render_thumb(decoded, size, &mut resizer);
        // Do not let each long-lived worker pin tens/hundreds of MB of
        // convolution buffers for the rest of the process lifetime.
        if resizer.size_of_internal_buffers() > 8 * 1024 * 1024 {
            resizer.reset_internal_buffers();
        }
        out
    })
}

/// Parse a `thumb://` request path of the form `<64-hex>_<320|1280>.jpg`.
/// Returns `(hash, size)` or `None` for anything malformed (path-traversal guard).
pub fn parse_thumb_request(path: &str) -> Option<(String, u32)> {
    let stem = path.strip_suffix(".jpg")?;
    let (hash, size_str) = stem.rsplit_once('_')?;
    if hash.len() != 64 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let size = match size_str {
        "320" => THUMB_GRID,
        "1280" => THUMB_PREVIEW,
        _ => return None,
    };
    Some((hash.to_string(), size))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn orientation_matches_image_crate_for_all_variants() {
        let w = 3u32;
        let h = 2u32;
        let pixels: Vec<u8> = (0..(w * h * 3) as u8).collect();
        let variants = [
            Orientation::NoTransforms,
            Orientation::Rotate90,
            Orientation::Rotate180,
            Orientation::Rotate270,
            Orientation::FlipHorizontal,
            Orientation::FlipVertical,
            Orientation::Rotate90FlipH,
            Orientation::Rotate270FlipH,
        ];
        for o in variants {
            let mut base = image::RgbImage::from_raw(w, h, pixels.clone()).expect("buf");
            let mut dynimg = DynamicImage::ImageRgb8(std::mem::take(&mut base));
            dynimg.apply_orientation(o);
            let (ew, eh) = dynimg.dimensions();
            let expected = dynimg.into_rgb8().into_raw();
            let (got, gw, gh) = apply_orientation_rgb(pixels.clone(), w, h, o);
            assert_eq!((gw, gh), (ew, eh), "dims for {o:?}");
            assert_eq!(got, expected, "pixels for {o:?}");
        }
    }

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("aiimage-thumb-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        dir
    }

    #[test]
    fn make_thumb_downscales_without_upscaling_and_handles_alpha() {
        let dir = temp_dir();
        // Large RGB PNG: 1000x500 -> 320x160.
        let big = dir.join("big.png");
        let img = image::RgbImage::from_fn(1000, 500, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, 128])
        });
        img.save(&big).expect("save png");
        let bytes = make_thumb(big.to_str().unwrap(), THUMB_GRID).expect("thumb");
        let out = image::load_from_memory(&bytes).expect("decode jpeg");
        assert_eq!(out.dimensions(), (320, 160));

        // RGBA PNG with transparency: 640x320 -> 320x160 RGB JPEG.
        let rgba = dir.join("alpha.png");
        let img = image::RgbaImage::from_fn(640, 320, |x, y| {
            image::Rgba([
                (x % 256) as u8,
                (y % 256) as u8,
                64,
                if x < 320 { 0 } else { 255 },
            ])
        });
        img.save(&rgba).expect("save rgba png");
        let bytes = make_thumb(rgba.to_str().unwrap(), THUMB_GRID).expect("thumb rgba");
        let out = image::load_from_memory(&bytes).expect("decode jpeg rgba");
        assert_eq!(out.dimensions(), (320, 160));
        assert_eq!(out.color(), image::ColorType::Rgb8);

        // Small PNG must not be upscaled.
        let small = dir.join("small.png");
        let img = image::RgbImage::from_pixel(64, 40, image::Rgb([10, 20, 30]));
        img.save(&small).expect("save small");
        let bytes = make_thumb(small.to_str().unwrap(), THUMB_GRID).expect("thumb small");
        let out = image::load_from_memory(&bytes).expect("decode jpeg small");
        assert_eq!(out.dimensions(), (64, 40));

        // 16-bit PNG goes through the strip-to-8bit path.
        let deep = dir.join("deep.png");
        let img = image::ImageBuffer::<image::Rgb<u16>, Vec<u16>>::from_fn(800, 400, |x, _| {
            image::Rgb([((x * 200) % 65535) as u16, 30000, 10000])
        });
        img.save(&deep).expect("save 16-bit png");
        let bytes = make_thumb(deep.to_str().unwrap(), THUMB_GRID).expect("thumb 16-bit");
        let out = image::load_from_memory(&bytes).expect("decode jpeg deep");
        assert_eq!(out.dimensions(), (320, 160));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn jpeg_scaled_path_applies_exif_orientation() {
        let dir = temp_dir();
        // 640x400 with left half red, right half blue.
        let img = image::RgbImage::from_fn(640, 400, |x, _| {
            if x < 320 {
                image::Rgb([230, 20, 20])
            } else {
                image::Rgb([20, 20, 230])
            }
        });
        let base = dir.join("base.jpg");
        img.save(&base).expect("save jpeg");
        let raw = std::fs::read(&base).expect("read jpeg");

        // Build an EXIF APP1 segment with Orientation = 6 (Rotate 90 CW).
        let mut tiff: Vec<u8> = Vec::new();
        tiff.extend_from_slice(b"II*\0");
        tiff.extend_from_slice(&8u32.to_le_bytes());
        tiff.extend_from_slice(&1u16.to_le_bytes());
        tiff.extend_from_slice(&0x0112u16.to_le_bytes()); // tag Orientation
        tiff.extend_from_slice(&3u16.to_le_bytes()); // type SHORT
        tiff.extend_from_slice(&1u32.to_le_bytes()); // count
        tiff.extend_from_slice(&6u16.to_le_bytes()); // value: Rotate90
        tiff.extend_from_slice(&[0, 0]);
        tiff.extend_from_slice(&0u32.to_le_bytes());
        let mut payload = b"Exif\0\0".to_vec();
        payload.extend_from_slice(&tiff);
        let mut with_exif = Vec::new();
        with_exif.extend_from_slice(&raw[..2]); // SOI
        with_exif.extend_from_slice(&[0xFF, 0xE1]);
        with_exif.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
        with_exif.extend_from_slice(&payload);
        with_exif.extend_from_slice(&raw[2..]);
        let exif_path = dir.join("exif.jpg");
        std::fs::write(&exif_path, &with_exif).expect("write exif jpeg");

        // The image crate parser is the reference for the EXIF orientation.
        let reference = {
            let reader = image::ImageReader::new(Cursor::new(with_exif.as_slice()))
                .with_guessed_format()
                .expect("guess");
            let mut dec = reader.into_decoder().expect("decoder");
            dec.orientation().expect("orientation")
        };
        assert_eq!(reference, Orientation::Rotate90);

        // 640x400 rotated 90° -> 200x320 thumbnail; left (red) becomes top.
        let bytes = make_thumb(exif_path.to_str().unwrap(), THUMB_GRID).expect("thumb");
        let out = image::load_from_memory(&bytes).expect("decode jpeg");
        assert_eq!(out.dimensions(), (200, 320));
        let top = out.to_rgb8().get_pixel(100, 20).0;
        let bottom = out.to_rgb8().get_pixel(100, 300).0;
        assert!(
            top[0] > 150 && top[2] < 100,
            "top should be red, got {top:?}"
        );
        assert!(
            bottom[2] > 150 && bottom[0] < 100,
            "bottom should be blue, got {bottom:?}"
        );

        // Plain JPEG (no EXIF) downscales via the DCT-scaled path.
        let bytes = make_thumb(base.to_str().unwrap(), THUMB_GRID).expect("thumb plain");
        let out = image::load_from_memory(&bytes).expect("decode plain jpeg");
        assert_eq!(out.dimensions(), (320, 200));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn serve_thumb_caches_and_deduplicates() {
        let dir = temp_dir();
        let cache = dir.join("cache");
        let src = dir.join("a.png");
        let img = image::RgbImage::from_fn(800, 400, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, 50])
        });
        img.save(&src).expect("save");

        let cache2 = cache.clone();
        let src_str = src.to_string_lossy().to_string();
        let mut handles = Vec::new();
        for _ in 0..4 {
            let cache = cache2.clone();
            let src_str = src_str.clone();
            handles.push(std::thread::spawn(move || {
                serve_thumb(&cache, "deadbeef", THUMB_GRID, move || {
                    Ok(Some(src_str.clone()))
                })
                .expect("serve")
            }));
        }
        for h in handles {
            let bytes = h.join().expect("join");
            assert!(!bytes.is_empty());
        }
        assert!(thumb_path(&cache, "deadbeef", THUMB_GRID).exists());

        // Missing source reports an error instead of panicking.
        let missing = serve_thumb(&cache, "cafebabe", THUMB_GRID, || Ok(None));
        assert!(missing.is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Build a tiny, fully valid baseline YCbCr 4:2:0 JPEG of a uniform image
    /// at arbitrary dimensions. Custom 1-bit Huffman tables make the entropy
    /// stream all zero bits, so a >100 MP fixture is only a few hundred KB and
    /// takes milliseconds to build (no 300 MB full-frame buffer in tests).
    fn mono_jpeg_bytes(w: u16, h: u16) -> Vec<u8> {
        let mut out: Vec<u8> = Vec::new();
        out.extend_from_slice(&[0xFF, 0xD8]); // SOI
                                              // DQT: one 8-bit luminance table, all ones.
        out.extend_from_slice(&[0xFF, 0xDB]);
        out.extend_from_slice(&67u16.to_be_bytes());
        out.push(0x00);
        out.extend_from_slice(&[1u8; 64]);
        // SOF0: 8-bit, 3 components, Y 2x2 + Cb/Cr 1x1 = 4:2:0.
        out.extend_from_slice(&[0xFF, 0xC0]);
        out.extend_from_slice(&17u16.to_be_bytes());
        out.push(8);
        out.extend_from_slice(&h.to_be_bytes());
        out.extend_from_slice(&w.to_be_bytes());
        out.push(3);
        out.extend_from_slice(&[1, 0x22, 0, 2, 0x11, 0, 3, 0x11, 0]);
        // DHT DC table 0: one 1-bit code for symbol 0x00 (DC category 0).
        for tc_th in [0x00u8, 0x10u8] {
            out.extend_from_slice(&[0xFF, 0xC4]);
            out.extend_from_slice(&20u16.to_be_bytes());
            out.push(tc_th);
            out.push(1); // one code of length 1
            out.extend_from_slice(&[0u8; 15]);
            out.push(0x00); // symbol 0: DC diff 0 / AC EOB
        }
        // SOS: all three components use DC/AC table 0.
        out.extend_from_slice(&[0xFF, 0xDA]);
        out.extend_from_slice(&12u16.to_be_bytes());
        out.push(3);
        out.extend_from_slice(&[1, 0x00, 2, 0x00, 3, 0x00]);
        out.extend_from_slice(&[0, 63, 0]);
        // Entropy: each MCU has 4 Y + 1 Cb + 1 Cr = 6 blocks, 2 zero bits each.
        let mcu_cols = (w as u64).div_ceil(16);
        let mcu_rows = (h as u64).div_ceil(16);
        let total_bits = mcu_cols * mcu_rows * 12;
        let full_bytes = (total_bits / 8) as usize;
        let rem = (total_bits % 8) as u32;
        out.extend(std::iter::repeat_n(0u8, full_bytes));
        if rem > 0 {
            out.push(((1u16 << (8 - rem)) - 1) as u8);
        }
        out.extend_from_slice(&[0xFF, 0xD9]); // EOI
        out
    }

    fn with_exif_orientation(jpeg: &[u8], orientation: u16) -> Vec<u8> {
        let mut tiff: Vec<u8> = Vec::new();
        tiff.extend_from_slice(b"II*\0");
        tiff.extend_from_slice(&8u32.to_le_bytes());
        tiff.extend_from_slice(&1u16.to_le_bytes());
        tiff.extend_from_slice(&0x0112u16.to_le_bytes());
        tiff.extend_from_slice(&3u16.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&orientation.to_le_bytes());
        tiff.extend_from_slice(&[0, 0]);
        tiff.extend_from_slice(&0u32.to_le_bytes());
        let mut payload = b"Exif\0\0".to_vec();
        payload.extend_from_slice(&tiff);
        let mut out = Vec::new();
        out.extend_from_slice(&jpeg[..2]);
        out.extend_from_slice(&[0xFF, 0xE1]);
        out.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
        out.extend_from_slice(&payload);
        out.extend_from_slice(&jpeg[2..]);
        out
    }

    fn minimal_png_header(w: u32, h: u32) -> Vec<u8> {
        let mut out = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        let mut push_chunk = |kind: &[u8; 4], data: &[u8]| {
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            out.extend_from_slice(kind);
            out.extend_from_slice(data);
            out.extend_from_slice(&png_crc(kind, data).to_be_bytes());
        };
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&w.to_be_bytes());
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
        push_chunk(b"IHDR", &ihdr);
        push_chunk(b"IDAT", &[0x78, 0x9c, 0x03, 0x00, 0x00, 0x00, 0x00, 0x01]);
        push_chunk(b"IEND", &[]);
        out
    }

    fn png_crc(kind: &[u8], data: &[u8]) -> u32 {
        let mut crc = 0xffff_ffffu32;
        for &b in kind.iter().chain(data.iter()) {
            crc ^= b as u32;
            for _ in 0..8 {
                if crc & 1 != 0 {
                    crc = (crc >> 1) ^ 0xedb8_8320;
                } else {
                    crc >>= 1;
                }
            }
        }
        !crc
    }

    #[test]
    fn oversized_jpeg_over_100mp_decodes_via_scaled_path_for_both_thumb_sizes() {
        let dir = temp_dir();
        // 8192 x 14144 = 115,867,648 px > 100 MP.
        let src = dir.join("huge.jpg");
        let bytes = mono_jpeg_bytes(8192, 14144);
        std::fs::write(&src, &bytes).expect("write huge jpeg");
        let src_str = src.to_string_lossy().to_string();

        let thumb320 = make_thumb(&src_str, THUMB_GRID).expect("320 thumb for >100MP jpeg");
        let img = image::load_from_memory(&thumb320).expect("valid 320 jpeg");
        assert_eq!(img.dimensions(), (185, 320));
        let px = img.to_rgb8().get_pixel(92, 160).0;
        assert!(
            px[0] > 90 && px[0] < 170 && px[1] > 90 && px[1] < 170,
            "expected mid-gray, got {px:?}"
        );

        let thumb1280 = make_thumb(&src_str, THUMB_PREVIEW).expect("1280 thumb for >100MP jpeg");
        let img = image::load_from_memory(&thumb1280).expect("valid 1280 jpeg");
        assert_eq!(img.dimensions(), (741, 1280));

        // EXIF orientation is applied to the scaled output as well.
        let exif = dir.join("huge-exif.jpg");
        std::fs::write(&exif, with_exif_orientation(&bytes, 6)).expect("write exif");
        let rotated = make_thumb(exif.to_str().unwrap(), THUMB_GRID).expect("rotated thumb");
        let img = image::load_from_memory(&rotated).expect("valid rotated jpeg");
        assert_eq!(img.dimensions(), (320, 185));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_cache_is_rebuilt_and_failed_generation_leaves_no_cache_file() {
        let dir = temp_dir();
        let cache = dir.join("cache");
        let src = dir.join("a.png");
        let img = image::RgbImage::from_fn(800, 400, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, 50])
        });
        img.save(&src).expect("save");
        let src_str = src.to_string_lossy().to_string();
        let lookup = || Ok(Some(src_str.clone()));

        let first = serve_thumb(&cache, "abc123", THUMB_GRID, lookup).expect("first");
        assert!(validate_thumb_bytes(&first));
        let path = thumb_path(&cache, "abc123", THUMB_GRID);
        assert!(validate_thumb_bytes(&std::fs::read(&path).unwrap()));

        // Zero-byte cache file.
        std::fs::write(&path, b"").unwrap();
        let rebuilt = serve_thumb(&cache, "abc123", THUMB_GRID, lookup).expect("rebuild zero");
        assert!(validate_thumb_bytes(&rebuilt));
        assert!(validate_thumb_bytes(&std::fs::read(&path).unwrap()));

        // Truncated cache file (valid SOI, missing EOI / entropy).
        let cut = &rebuilt[..rebuilt.len() / 2];
        std::fs::write(&path, cut).unwrap();
        assert!(!validate_thumb_bytes(cut));
        let rebuilt2 = serve_thumb(&cache, "abc123", THUMB_GRID, lookup).expect("rebuild cut");
        assert!(validate_thumb_bytes(&rebuilt2));
        assert!(validate_thumb_bytes(&std::fs::read(&path).unwrap()));

        // Garbage bytes.
        std::fs::write(&path, b"not a jpeg at all").unwrap();
        let rebuilt3 = serve_thumb(&cache, "abc123", THUMB_GRID, lookup).expect("rebuild garbage");
        assert!(validate_thumb_bytes(&rebuilt3));

        // Corrupt source: clear error, no partial cache file, retry still fails
        // (failure is never cached as success).
        let broken = dir.join("broken.jpg");
        std::fs::write(&broken, b"\xFF\xD8\xFF\xE0this is not a complete jpeg").unwrap();
        let broken_str = broken.to_string_lossy().to_string();
        for _ in 0..2 {
            let res = serve_thumb(&cache, "brokenhash", THUMB_GRID, || {
                Ok(Some(broken_str.clone()))
            });
            assert!(res.is_err());
            assert!(!thumb_path(&cache, "brokenhash", THUMB_GRID).exists());
        }

        // Truncated real JPEG source (valid headers, missing tail).
        let truncated = dir.join("truncated.jpg");
        let valid_jpeg = mono_jpeg_bytes(256, 256);
        std::fs::write(&truncated, &valid_jpeg[..valid_jpeg.len() / 2]).unwrap();
        let res = make_thumb(truncated.to_str().unwrap(), THUMB_GRID);
        assert!(res.is_err(), "truncated jpeg must not decode as success");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn oversized_non_jpeg_keeps_full_frame_guard() {
        let dir = temp_dir();
        // >100 MP PNG header: the generic `image` path must still refuse it
        // before allocating a full frame.
        let png = dir.join("huge.png");
        std::fs::write(&png, minimal_png_header(20_000, 20_000)).expect("write png header");
        let res = make_thumb(png.to_str().unwrap(), THUMB_GRID);
        let err = res.expect_err("huge png must stay rejected");
        let msg = err.to_string();
        assert!(
            msg.contains("过大") || msg.contains("500"),
            "unexpected error: {msg}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
