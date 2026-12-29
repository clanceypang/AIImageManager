//! On-demand detail preview decoding (docs/13 §3).
//!
//! Two operations back the right-hand detail preview:
//! - `overview_for_path`: a quick fit-to-window JPEG (longest edge ≤
//!   [`OVERVIEW_MAX_EDGE`]). JPEGs use zune-jpeg's reduced-IDCT path so even a
//!   180 MP photo is decoded at 1/8 scale without ever allocating the full
//!   frame. Other formats go through the generic `image` decoder under the
//!   same pixel / decoded-byte guards as the thumbnail pipeline.
//! - `region_for_path`: original-pixel detail for the currently visible
//!   region. The full frame is decoded once (serialized through a single
//!   decode gate, bounded cache) and sampled directly into the requested crop
//!   so a large visible region never allocates a second full-size buffer.
//!
//! Safety limits:
//! - Full-frame decoding is refused above [`MAX_FULL_PIXELS`] (100 MP) or
//!   [`MAX_FULL_DECODE_BYTES`] (300 MB estimated decoded buffer), matching the
//!   thumbnail pipeline.
//! - Oversized PNG/JPEG files (e.g. the 180,879,360 px baseline images) are
//!   served by bounded scanline streaming instead of raising those limits:
//!   only one row (or a small chunk of rows) plus the ≤2048 px output buffer
//!   is held in memory, and rows outside the requested region are skipped.
//! - Only one decode (full or streaming) runs at a time; decoded frames are
//!   cached in a bounded LRU (128 MB total, items over 96 MB are not cached).
//! - Overview results are cached in a small bounded LRU (32 MB).
//! - Requests carry an optional cancellation token; abandoning a preview
//!   (switching images quickly) cancels its decode between rows/stripes and
//!   releases the decode gate promptly.
//!
//! Failure statuses are explicit and never confused with "no face detected"
//! (which is an AI-side result): `missing`, `corrupt`, `decode_failed`,
//! `too_large`, `cancelled`.

use std::collections::{HashMap, VecDeque};
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, TryLockError};
use std::time::{Duration, UNIX_EPOCH};

use base64::Engine as _;
use fast_image_resize::images::{Image as FirImage, ImageRef};
use fast_image_resize::{FilterType as FirFilter, PixelType, ResizeAlg, ResizeOptions, Resizer};
use image::metadata::Orientation;
use image::{DynamicImage, GenericImageView, ImageDecoder, ImageEncoder, ImageError, ImageFormat};
use serde::Serialize;
use zune_core::colorspace::ColorSpace;
use zune_core::options::{DecoderOptions, JpegScale};
use zune_jpeg::{JpegDecoder as ZuneJpegDecoder, ScanlineReadStatus, ScanlineStatus};

/// Longest edge of the generated fit-to-window overview (px).
pub const OVERVIEW_MAX_EDGE: u32 = 2048;
/// Longest edge of a returned original-pixel detail region (px).
pub const REGION_MAX_EDGE: u32 = 2048;
/// Full-frame decode guards (same numbers as the thumbnail pipeline).
pub const MAX_FULL_PIXELS: u64 = 100_000_000;
pub const MAX_FULL_DECODE_BYTES: u64 = 300_000_000;
/// Source-pixel ceiling for the bounded streaming paths (headers only; the
/// real memory guard is the row/chunk/output budget below).
const STREAM_MAX_SOURCE_PIXELS: u64 = 1_000_000_000;
/// Maximum bytes for one source row in streaming mode (8 MB).
const STREAM_MAX_ROW_BYTES: u64 = 8 * 1024 * 1024;
/// Maximum bytes for the streaming row chunk buffer (1 MB).
const STREAM_CHUNK_BYTES: usize = 1024 * 1024;
/// Internal allocation cap handed to the `png` crate (row/decoder buffers).
const PNG_STREAM_ALLOC_LIMIT: usize = 32 * 1024 * 1024;
/// Source-pixel ceiling for the scaled-JPEG overview path. The actual memory
/// guard is on the *scaled* output below; this only rejects absurd headers.
const JPEG_SCALED_MAX_SOURCE_PIXELS: u64 = 1_000_000_000;

const JPEG_QUALITY: u8 = 88;
const IMAGE_CACHE_BUDGET_BYTES: usize = 128 * 1024 * 1024;
const IMAGE_CACHE_MAX_ITEM_BYTES: usize = 96 * 1024 * 1024;
const OVERVIEW_CACHE_BUDGET_BYTES: usize = 32 * 1024 * 1024;
const OVERVIEW_CACHE_MAX_ENTRIES: usize = 24;

pub const STATUS_OK: &str = "ok";
pub const STATUS_MISSING: &str = "missing";
pub const STATUS_CORRUPT: &str = "corrupt";
pub const STATUS_DECODE_FAILED: &str = "decode_failed";
pub const STATUS_TOO_LARGE: &str = "too_large";
pub const STATUS_CANCELLED: &str = "cancelled";
/// Recycle-bin preview refusal: the recycle record, index row or actual file
/// failed identity validation (missing / replaced / inconsistent / other library).
pub const STATUS_UNAVAILABLE: &str = "unavailable";

/// Overview response sent to the detail preview component.
#[derive(Debug, Clone, Serialize)]
pub struct PreviewOverviewDto {
    pub asset_id: i64,
    /// `ok` | `missing` | `corrupt` | `decode_failed` | `too_large`
    pub status: String,
    pub message: Option<String>,
    pub mime: Option<String>,
    /// Base64-encoded JPEG when `status == "ok"`.
    pub data: Option<String>,
    /// Overview image dimensions (EXIF orientation applied).
    pub width: u32,
    pub height: u32,
    /// Oriented source image dimensions (used for zoom/pan coordinate mapping).
    pub source_width: u32,
    pub source_height: u32,
    /// Whether 1:1 original-pixel region decoding is allowed under the guards.
    pub full_detail_available: bool,
    pub full_detail_reason: Option<String>,
}

/// Region response sent to the detail preview component.
#[derive(Debug, Clone, Serialize)]
pub struct PreviewRegionDto {
    pub asset_id: i64,
    pub status: String,
    pub message: Option<String>,
    pub mime: Option<String>,
    pub data: Option<String>,
    /// Clamped region rect in oriented source coordinates (pixels).
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub output_width: u32,
    pub output_height: u32,
    pub source_width: u32,
    pub source_height: u32,
    /// Output-to-source scale factor (`<= 1`; 1.0 means true 1:1 pixels).
    pub scale: f64,
}

#[derive(Debug, Clone)]
struct PreviewError {
    status: &'static str,
    message: String,
}

impl PreviewError {
    fn missing(message: impl Into<String>) -> Self {
        Self {
            status: STATUS_MISSING,
            message: message.into(),
        }
    }
    fn corrupt(message: impl Into<String>) -> Self {
        Self {
            status: STATUS_CORRUPT,
            message: message.into(),
        }
    }
    fn decode_failed(message: impl Into<String>) -> Self {
        Self {
            status: STATUS_DECODE_FAILED,
            message: message.into(),
        }
    }
    fn too_large(message: impl Into<String>) -> Self {
        Self {
            status: STATUS_TOO_LARGE,
            message: message.into(),
        }
    }
    fn cancelled() -> Self {
        Self {
            status: STATUS_CANCELLED,
            message: "已取消".to_string(),
        }
    }
}

// ---------------------------------------------------------------------------
// Request cancellation
// ---------------------------------------------------------------------------

fn token_registry() -> &'static Mutex<HashMap<String, Arc<AtomicBool>>> {
    static TOKENS: OnceLock<Mutex<HashMap<String, Arc<AtomicBool>>>> = OnceLock::new();
    TOKENS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Cancellation handle for one preview request. Dropping it removes the token
/// from the registry (the decode flag itself is still observed by any worker
/// that already cloned it).
pub struct RequestGuard {
    token: Option<String>,
    flag: Arc<AtomicBool>,
}

impl RequestGuard {
    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::Relaxed)
    }

    fn flag(&self) -> Arc<AtomicBool> {
        self.flag.clone()
    }
}

impl Drop for RequestGuard {
    fn drop(&mut self) {
        if let Some(token) = &self.token {
            if let Ok(mut map) = token_registry().lock() {
                map.remove(token);
            }
        }
    }
}

/// Register a request token. A token cancelled before the request reached the
/// backend starts out already cancelled.
pub fn begin_request(token: Option<&str>) -> RequestGuard {
    let flag = match token {
        Some(t) => {
            let mut map = token_registry().lock().unwrap_or_else(|e| e.into_inner());
            if map.len() > 512 {
                // Drop stale tombstones (cancelled tokens with no live request).
                map.retain(|_, f| Arc::strong_count(f) > 1);
            }
            map.entry(t.to_string())
                .or_insert_with(|| Arc::new(AtomicBool::new(false)))
                .clone()
        }
        None => Arc::new(AtomicBool::new(false)),
    };
    RequestGuard {
        token: token.map(str::to_string),
        flag,
    }
}

/// Mark a request token cancelled. Safe to call before the request starts or
/// after it finished (tombstones are pruned lazily).
pub fn cancel_request(token: &str) {
    let mut map = token_registry().lock().unwrap_or_else(|e| e.into_inner());
    if map.len() > 1024 {
        map.retain(|_, f| Arc::strong_count(f) > 1);
    }
    let flag = map
        .entry(token.to_string())
        .or_insert_with(|| Arc::new(AtomicBool::new(false)))
        .clone();
    flag.store(true, Ordering::SeqCst);
}

/// Decoded RGB8 frame in its stored (unoriented) layout. Orientation is
/// applied when sampling/rendering, so the full frame is never rotated in
/// memory.
struct RawImage {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    orientation: Orientation,
}

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// Build a `missing` overview response (asset not in DB / file gone).
pub fn missing_overview(asset_id: i64, message: &str) -> PreviewOverviewDto {
    PreviewOverviewDto {
        asset_id,
        status: STATUS_MISSING.to_string(),
        message: Some(message.to_string()),
        mime: None,
        data: None,
        width: 0,
        height: 0,
        source_width: 0,
        source_height: 0,
        full_detail_available: false,
        full_detail_reason: Some(message.to_string()),
    }
}

/// Build a `missing` region response.
pub fn missing_region(asset_id: i64, message: &str) -> PreviewRegionDto {
    PreviewRegionDto {
        asset_id,
        status: STATUS_MISSING.to_string(),
        message: Some(message.to_string()),
        mime: None,
        data: None,
        x: 0,
        y: 0,
        width: 0,
        height: 0,
        output_width: 0,
        output_height: 0,
        source_width: 0,
        source_height: 0,
        scale: 0.0,
    }
}

/// Generate (or reuse) the fit-to-window overview for `path`.
pub fn overview_for_path(path: &Path, asset_id: i64) -> PreviewOverviewDto {
    overview_for_path_with(path, asset_id, None)
}

/// Cancellable variant used by the IPC layer (see [`begin_request`]).
pub fn overview_for_path_with(
    path: &Path,
    asset_id: i64,
    token: Option<&str>,
) -> PreviewOverviewDto {
    let guard = begin_request(token);
    if guard.is_cancelled() {
        return overview_error(asset_id, &PreviewError::cancelled());
    }
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) => {
            let err = map_io_error(e, "读取图片文件信息失败");
            return overview_error(asset_id, &err);
        }
    };
    let fingerprint = fingerprint(path, &meta);
    let cache_key = format!("{fingerprint}\0{OVERVIEW_MAX_EDGE}");

    if let Some(cached) = overview_cache_get(&cache_key) {
        let mut dto = (*cached).clone();
        dto.asset_id = asset_id;
        return dto;
    }
    let _gate = match lock_decode_gate(&guard) {
        Ok(g) => g,
        Err(err) => return overview_error(asset_id, &err),
    };
    if let Some(cached) = overview_cache_get(&cache_key) {
        let mut dto = (*cached).clone();
        dto.asset_id = asset_id;
        return dto;
    }
    match build_overview(path, asset_id, &guard) {
        Ok(dto) => {
            overview_cache_put(cache_key, &dto);
            dto
        }
        Err(err) => overview_error(asset_id, &err),
    }
}

/// Decode original-pixel detail for the requested oriented source rect.
pub fn region_for_path(
    path: &Path,
    asset_id: i64,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
) -> PreviewRegionDto {
    region_for_path_with(path, asset_id, x, y, width, height, None)
}

/// Cancellable variant used by the IPC layer.
pub fn region_for_path_with(
    path: &Path,
    asset_id: i64,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    token: Option<&str>,
) -> PreviewRegionDto {
    let guard = begin_request(token);
    if guard.is_cancelled() {
        return region_error(asset_id, &PreviewError::cancelled());
    }
    if width == 0 || height == 0 {
        return region_error(
            asset_id,
            &PreviewError::decode_failed("无效的预览区域：宽高必须大于 0"),
        );
    }
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) => {
            let err = map_io_error(e, "读取图片文件信息失败");
            return region_error(asset_id, &err);
        }
    };
    if peek_format(path).ok().flatten() == Some(ImageFormat::Jpeg) {
        match jpeg_file_has_eoi(path) {
            Ok(true) => {}
            Ok(false) => {
                return region_error(
                    asset_id,
                    &PreviewError::corrupt("图片数据不完整或已损坏（缺少 JPEG 结束标记）"),
                );
            }
            Err(err) => return region_error(asset_id, &err),
        }
    }
    let fingerprint = fingerprint(path, &meta);
    match load_full_cached(path, &fingerprint, &guard) {
        Ok(raw) => {
            let (sw, sh) = oriented_dims(raw.width, raw.height, raw.orientation);
            if sw == 0 || sh == 0 {
                return region_error(asset_id, &PreviewError::corrupt("图片尺寸无效"));
            }
            if x >= sw || y >= sh {
                return region_error(
                    asset_id,
                    &PreviewError::decode_failed("预览区域超出图片范围"),
                );
            }
            let rx = x;
            let ry = y;
            let rw = width.min(sw - rx).max(1);
            let rh = height.min(sh - ry).max(1);

            let max_edge = REGION_MAX_EDGE as f64;
            let scale = (max_edge / rw.max(rh) as f64).min(1.0);
            let ow = ((rw as f64 * scale).round().max(1.0)) as u32;
            let oh = ((rh as f64 * scale).round().max(1.0)) as u32;
            let pixels = sample_region(&raw, rx, ry, rw, rh, ow, oh);
            match finish_region(asset_id, rx, ry, rw, rh, ow, oh, sw, sh, &pixels) {
                Ok(dto) => dto,
                Err(err) => region_error(asset_id, &err),
            }
        }
        Err(err) if err.status == STATUS_TOO_LARGE => {
            // Bounded scanline path: decode only rows needed for the region,
            // never a full-size frame (covers the 180 MP baseline images).
            let _gate = match lock_decode_gate(&guard) {
                Ok(g) => g,
                Err(e) => return region_error(asset_id, &e),
            };
            match peek_format(path) {
                Ok(Some(ImageFormat::Png)) => {
                    png_stream_region(path, asset_id, x, y, width, height, &guard)
                }
                Ok(Some(ImageFormat::Jpeg)) => {
                    jpeg_stream_region(path, asset_id, x, y, width, height, &guard)
                }
                _ => region_error(asset_id, &err),
            }
        }
        Err(err) => region_error(asset_id, &err),
    }
}

fn finish_region(
    asset_id: i64,
    rx: u32,
    ry: u32,
    rw: u32,
    rh: u32,
    ow: u32,
    oh: u32,
    sw: u32,
    sh: u32,
    pixels: &[u8],
) -> Result<PreviewRegionDto, PreviewError> {
    let jpeg = encode_jpeg(pixels, ow, oh)?;
    let data = base64::engine::general_purpose::STANDARD.encode(&jpeg);
    Ok(PreviewRegionDto {
        asset_id,
        status: STATUS_OK.to_string(),
        message: None,
        mime: Some("image/jpeg".to_string()),
        data: Some(data),
        x: rx,
        y: ry,
        width: rw,
        height: rh,
        output_width: ow,
        output_height: oh,
        source_width: sw,
        source_height: sh,
        scale: ow as f64 / rw as f64,
    })
}

fn peek_format(path: &Path) -> Result<Option<ImageFormat>, PreviewError> {
    let mut head = [0u8; 32];
    let n = {
        let mut f = std::fs::File::open(path).map_err(|e| map_io_error(e, "打开图片失败"))?;
        f.read(&mut head)
            .map_err(|e| PreviewError::decode_failed(format!("读取图片失败：{e}")))?
    };
    Ok(image::guess_format(&head[..n]).ok())
}

fn overview_error(asset_id: i64, err: &PreviewError) -> PreviewOverviewDto {
    PreviewOverviewDto {
        asset_id,
        status: err.status.to_string(),
        message: Some(err.message.clone()),
        mime: None,
        data: None,
        width: 0,
        height: 0,
        source_width: 0,
        source_height: 0,
        full_detail_available: false,
        full_detail_reason: Some(err.message.clone()),
    }
}

fn region_error(asset_id: i64, err: &PreviewError) -> PreviewRegionDto {
    PreviewRegionDto {
        asset_id,
        status: err.status.to_string(),
        message: Some(err.message.clone()),
        mime: None,
        data: None,
        x: 0,
        y: 0,
        width: 0,
        height: 0,
        output_width: 0,
        output_height: 0,
        source_width: 0,
        source_height: 0,
        scale: 0.0,
    }
}

// ---------------------------------------------------------------------------
// Overview decoding
// ---------------------------------------------------------------------------

/// Cheap tail check for the JPEG EOI marker (0xFFD9). Tolerant decoders can
/// return a partial frame for a truncated JPEG; treating a missing EOI as
/// corrupt gives the UI an explicit error instead of a half-grey image.
fn jpeg_file_has_eoi(path: &Path) -> Result<bool, PreviewError> {
    let mut file = std::fs::File::open(path).map_err(|e| map_io_error(e, "打开图片失败"))?;
    let len = file
        .metadata()
        .map_err(|e| map_io_error(e, "读取图片文件信息失败"))?
        .len();
    if len < 4 {
        return Ok(false);
    }
    let tail_len = len.min(64 * 1024);
    file.seek(SeekFrom::End(-(tail_len as i64)))
        .map_err(|e| map_io_error(e, "读取图片失败"))?;
    let mut tail = vec![0u8; tail_len as usize];
    file.read_exact(&mut tail)
        .map_err(|e| map_io_error(e, "读取图片失败"))?;
    Ok(tail.windows(2).any(|w| w == [0xFF, 0xD9]))
}

fn build_overview(
    path: &Path,
    asset_id: i64,
    guard: &RequestGuard,
) -> Result<PreviewOverviewDto, PreviewError> {
    let format = peek_format(path)?;
    if format == Some(ImageFormat::Jpeg) {
        if !jpeg_file_has_eoi(path)? {
            return Err(PreviewError::corrupt(
                "图片数据不完整或已损坏（缺少 JPEG 结束标记）",
            ));
        }
        if let Some(dto) = try_jpeg_scaled_overview(path, OVERVIEW_MAX_EDGE, asset_id, guard)? {
            return Ok(dto);
        }
    }
    match decode_generic_overview(path, asset_id) {
        Ok(dto) => Ok(dto),
        Err(err) if err.status == STATUS_TOO_LARGE => match format {
            Some(ImageFormat::Png) => png_stream_overview(path, asset_id, guard),
            Some(ImageFormat::Jpeg) => jpeg_stream_overview(path, asset_id, guard),
            _ => Err(err),
        },
        Err(err) => Err(err),
    }
}

/// JPEG fast path: zune-jpeg with reduced-IDCT decoding so oversized photos
/// never need a full-size buffer just to show a fit-to-window overview.
/// `Ok(None)` falls back to the generic decoder (unusual JPEG variants or
/// corrupt data — the fallback produces the user-facing error status).
fn try_jpeg_scaled_overview(
    path: &Path,
    max_edge: u32,
    asset_id: i64,
    guard: &RequestGuard,
) -> Result<Option<PreviewOverviewDto>, PreviewError> {
    let file = std::fs::File::open(path).map_err(|e| map_io_error(e, "打开图片失败"))?;
    let base = DecoderOptions::default()
        .set_strict_mode(false)
        .set_max_width(usize::MAX)
        .set_max_height(usize::MAX);
    let mut dec = ZuneJpegDecoder::new_with_options(BufReader::new(file), base);
    let flag = guard.flag();
    dec.set_cancel(move || flag.load(Ordering::Relaxed));
    if dec.decode_headers().is_err() {
        if guard.is_cancelled() {
            return Err(PreviewError::cancelled());
        }
        return Ok(None);
    }
    if guard.is_cancelled() {
        return Err(PreviewError::cancelled());
    }
    if !matches!(
        dec.input_colorspace(),
        Some(ColorSpace::YCbCr) | Some(ColorSpace::RGB)
    ) {
        return Ok(None);
    }
    let Some((orig_w, orig_h)) = dec.dimensions() else {
        return Ok(None);
    };
    let (ow, oh) = (orig_w as u64, orig_h as u64);
    if ow == 0 || oh == 0 {
        return Ok(None);
    }
    let src_pixels = ow.saturating_mul(oh);
    if src_pixels > JPEG_SCALED_MAX_SOURCE_PIXELS {
        return Err(PreviewError::too_large(format!(
            "图片尺寸过大（{orig_w}x{orig_h}），超过安全读取上限，无法生成预览"
        )));
    }

    // Pick the largest reduced scale whose output fits max_edge (and the
    // decoded-buffer guard). `None` means full-scale IDCT.
    let choices: [(Option<JpegScale>, u64, u64); 8] = [
        (None, 1, 1),
        (Some(JpegScale::SevenEighths), 7, 8),
        (Some(JpegScale::ThreeQuarters), 3, 4),
        (Some(JpegScale::FiveEighths), 5, 8),
        (Some(JpegScale::Half), 1, 2),
        (Some(JpegScale::ThreeEighths), 3, 8),
        (Some(JpegScale::Quarter), 1, 4),
        (Some(JpegScale::Eighth), 1, 8),
    ];
    let max_e = max_edge as u64;
    let mut chosen: Option<(Option<JpegScale>, u64, u64)> = None;
    for &(scale, num, den) in &choices {
        let out_w = ow.saturating_mul(num).div_ceil(den).max(1);
        let out_h = oh.saturating_mul(num).div_ceil(den).max(1);
        let out_px = out_w.saturating_mul(out_h);
        if out_w <= max_e
            && out_h <= max_e
            && out_px <= MAX_FULL_PIXELS
            && out_px.saturating_mul(3) <= MAX_FULL_DECODE_BYTES
        {
            chosen = Some((scale, num, den));
            break;
        }
    }
    let (scale, num, den) = chosen.unwrap_or((Some(JpegScale::Eighth), 1, 8));
    let est_w = ow.saturating_mul(num).div_ceil(den).max(1);
    let est_h = oh.saturating_mul(num).div_ceil(den).max(1);
    let est_px = est_w.saturating_mul(est_h);
    if est_px > MAX_FULL_PIXELS || est_px.saturating_mul(3) > MAX_FULL_DECODE_BYTES {
        return Err(PreviewError::too_large(format!(
            "图片尺寸过大（{orig_w}x{orig_h}），缩小解码后仍超过安全上限，无法生成预览"
        )));
    }
    if let Some(s) = scale {
        let opts = dec.options().jpeg_set_scale(Some(s));
        dec.set_options(opts);
    }
    let Ok(pixels) = dec.decode() else {
        if guard.is_cancelled() {
            return Err(PreviewError::cancelled());
        }
        return Ok(None);
    };
    if guard.is_cancelled() {
        return Err(PreviewError::cancelled());
    }
    let Some((dw, dh)) = dec.output_dimensions() else {
        return Ok(None);
    };
    let (dw, dh) = (dw as u32, dh as u32);
    if dw == 0 || dh == 0 || pixels.len() != dw as usize * dh as usize * 3 {
        return Ok(None);
    }
    let orientation = dec
        .exif()
        .and_then(|e| Orientation::from_exif_chunk(e))
        .unwrap_or(Orientation::NoTransforms);
    let raw = RawImage {
        width: dw,
        height: dh,
        pixels,
        orientation,
    };
    let (full_available, full_reason) = detail_availability(
        src_pixels,
        src_pixels.saturating_mul(3),
        StreamKind::Jpeg,
        orig_w as u32,
        orig_h as u32,
    );
    let dto = render_overview(
        raw,
        orig_w as u32,
        orig_h as u32,
        max_edge,
        asset_id,
        full_available,
        full_reason,
    )?;
    Ok(Some(dto))
}

fn decode_generic_overview(path: &Path, asset_id: i64) -> Result<PreviewOverviewDto, PreviewError> {
    let (raw, est_bytes, pixels) = decode_generic_full(path)?;
    let format = peek_format(path).ok().flatten();
    let kind = match format {
        Some(ImageFormat::Png) => StreamKind::Png,
        Some(ImageFormat::Jpeg) => StreamKind::Jpeg,
        _ => StreamKind::Other,
    };
    let (full_available, full_reason) =
        detail_availability(pixels, est_bytes, kind, raw.width, raw.height);
    let (w, h) = (raw.width, raw.height);
    render_overview(
        raw,
        w,
        h,
        OVERVIEW_MAX_EDGE,
        asset_id,
        full_available,
        full_reason,
    )
}

fn render_overview(
    raw: RawImage,
    src_w: u32,
    src_h: u32,
    max_edge: u32,
    asset_id: i64,
    full_available: bool,
    full_reason: Option<String>,
) -> Result<PreviewOverviewDto, PreviewError> {
    if src_w == 0 || src_h == 0 || raw.width == 0 || raw.height == 0 {
        return Err(PreviewError::corrupt("图片尺寸无效"));
    }
    let scale = (max_edge as f64 / src_w.max(src_h) as f64).min(1.0);
    let nw = ((src_w as f64 * scale).round().max(1.0)) as u32;
    let nh = ((src_h as f64 * scale).round().max(1.0)) as u32;
    let (rgb, rw, rh) = if raw.width <= nw && raw.height <= nh {
        // Reduced-IDCT output may already be at (or just under) target size;
        // never upscale it.
        (raw.pixels, raw.width, raw.height)
    } else if raw.width == nw && raw.height == nh {
        (raw.pixels, raw.width, raw.height)
    } else {
        resize_rgb(&raw.pixels, raw.width, raw.height, nw, nh)?
    };
    let (oriented, fw, fh) = apply_orientation_rgb(rgb, rw, rh, raw.orientation);
    let (sw, sh) = oriented_dims(src_w, src_h, raw.orientation);
    let jpeg = encode_jpeg(&oriented, fw, fh)?;
    let data = base64::engine::general_purpose::STANDARD.encode(&jpeg);
    Ok(PreviewOverviewDto {
        asset_id,
        status: STATUS_OK.to_string(),
        message: None,
        mime: Some("image/jpeg".to_string()),
        data: Some(data),
        width: fw,
        height: fh,
        source_width: sw,
        source_height: sh,
        full_detail_available: full_available,
        full_detail_reason: full_reason,
    })
}

// ---------------------------------------------------------------------------
// Full-frame decoding + guards
// ---------------------------------------------------------------------------

/// Check the full-frame decode budget before allocating pixels.
fn full_detail_budget(pixels: u64, est_bytes: u64) -> Result<(), PreviewError> {
    if pixels > MAX_FULL_PIXELS {
        let mp = pixels as f64 / 1_000_000.0;
        return Err(PreviewError::too_large(format!(
            "图片过大（{mp:.1} MP），超出原图像素细节的安全解码上限（100 MP / 300 MB）"
        )));
    }
    if est_bytes > MAX_FULL_DECODE_BYTES {
        return Err(PreviewError::too_large(format!(
            "图片过大（预计解码 {} MB），超出原图像素细节的安全解码上限（100 MP / 300 MB）",
            est_bytes / (1024 * 1024)
        )));
    }
    Ok(())
}

fn decode_generic_full(path: &Path) -> Result<(RawImage, u64, u64), PreviewError> {
    let reader = image::ImageReader::open(path).map_err(|e| map_io_error(e, "打开图片失败"))?;
    let reader = reader
        .with_guessed_format()
        .map_err(|e| map_io_error(e, "读取图片失败"))?;
    let mut decoder = reader.into_decoder().map_err(map_image_error)?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let (w, h) = decoder.dimensions();
    if w == 0 || h == 0 {
        return Err(PreviewError::corrupt("图片尺寸无效"));
    }
    let pixels = (w as u64).saturating_mul(h as u64);
    let bpp = estimated_bytes_per_pixel(decoder.color_type());
    let est = pixels.saturating_mul(bpp);
    if pixels > MAX_FULL_PIXELS {
        return Err(PreviewError::too_large(format!(
            "图片尺寸过大（{w}x{h}，约 {:.1} MP），超过安全上限（100 MP），无法解码",
            pixels as f64 / 1_000_000.0
        )));
    }
    if est > MAX_FULL_DECODE_BYTES {
        return Err(PreviewError::too_large(format!(
            "图片尺寸过大（{w}x{h}，预计解码 {} MB），超过安全上限（300 MB），无法解码",
            est / (1024 * 1024)
        )));
    }
    let img = DynamicImage::from_decoder(decoder).map_err(map_image_error)?;
    let raw = raw_from_dynamic(img, orientation)?;
    Ok((raw, est, pixels))
}

fn raw_from_dynamic(img: DynamicImage, orientation: Orientation) -> Result<RawImage, PreviewError> {
    let (width, height) = img.dimensions();
    match img {
        DynamicImage::ImageRgb8(buf) => Ok(RawImage {
            width,
            height,
            pixels: buf.into_raw(),
            orientation,
        }),
        DynamicImage::ImageRgba8(buf) => Ok(RawImage {
            width,
            height,
            pixels: composite_on_white(buf.as_raw()),
            orientation,
        }),
        other => {
            let rgba = other.into_rgba8();
            Ok(RawImage {
                width,
                height,
                pixels: composite_on_white(rgba.as_raw()),
                orientation,
            })
        }
    }
}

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

fn map_io_error(e: std::io::Error, context: &str) -> PreviewError {
    if e.kind() == std::io::ErrorKind::NotFound {
        PreviewError::missing("图片文件不存在或已被移动")
    } else {
        PreviewError::decode_failed(format!("{context}：{e}"))
    }
}

fn map_image_error(e: ImageError) -> PreviewError {
    match e {
        ImageError::IoError(io) => map_io_error(io, "读取图片失败"),
        ImageError::Unsupported(u) => PreviewError::corrupt(format!("无法识别的图片格式：{u}")),
        ImageError::Decoding(d) => PreviewError::corrupt(format!("图片已损坏，无法解码：{d}")),
        ImageError::Limits(l) => PreviewError::too_large(format!("图片超出安全解码上限：{l}")),
        other => PreviewError::decode_failed(format!("解码图片失败：{other}")),
    }
}

// ---------------------------------------------------------------------------
// Region sampling
// ---------------------------------------------------------------------------

fn oriented_dims(w: u32, h: u32, orientation: Orientation) -> (u32, u32) {
    let swap = matches!(
        orientation,
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    );
    if swap {
        (h, w)
    } else {
        (w, h)
    }
}

/// Map a continuous oriented coordinate to the stored raw coordinate.
fn oriented_to_raw(ox: f64, oy: f64, raw_w: f64, raw_h: f64, o: Orientation) -> (f64, f64) {
    match o {
        Orientation::NoTransforms => (ox, oy),
        Orientation::Rotate90 => (oy, raw_h - ox),
        Orientation::Rotate180 => (raw_w - ox, raw_h - oy),
        Orientation::Rotate270 => (raw_w - oy, ox),
        Orientation::FlipHorizontal => (raw_w - ox, oy),
        Orientation::FlipVertical => (ox, raw_h - oy),
        Orientation::Rotate90FlipH => (oy, ox),
        Orientation::Rotate270FlipH => (raw_w - oy, raw_h - ox),
    }
}

/// Sample `ow x oh` pixels for the oriented source rect
/// (`rx, ry, rw, rh`) directly from the raw frame. Bilinear in oriented
/// space; exact 1:1 copy when no transform and no scaling is needed.
fn sample_region(raw: &RawImage, rx: u32, ry: u32, rw: u32, rh: u32, ow: u32, oh: u32) -> Vec<u8> {
    let mut out = vec![0u8; ow as usize * oh as usize * 3];
    if ow == 0 || oh == 0 || rw == 0 || rh == 0 {
        return out;
    }
    let raw_w = raw.width as usize;
    let raw_h = raw.height as usize;
    if raw.orientation == Orientation::NoTransforms && ow == rw && oh == rh {
        let row_bytes = rw as usize * 3;
        for row in 0..rh as usize {
            let si = ((ry as usize + row) * raw_w + rx as usize) * 3;
            let di = row * row_bytes;
            out[di..di + row_bytes].copy_from_slice(&raw.pixels[si..si + row_bytes]);
        }
        return out;
    }
    let sx = rw as f64 / ow as f64;
    let sy = rh as f64 / oh as f64;
    let (wf, hf) = (raw_w as f64, raw_h as f64);
    for oy_i in 0..oh {
        let oy = ry as f64 + (oy_i as f64 + 0.5) * sy;
        for ox_i in 0..ow {
            let ox = rx as f64 + (ox_i as f64 + 0.5) * sx;
            let (rxf, ryf) = oriented_to_raw(ox, oy, wf, hf, raw.orientation);
            let (r, g, b) = bilinear(raw, raw_w, raw_h, rxf - 0.5, ryf - 0.5);
            let di = (oy_i as usize * ow as usize + ox_i as usize) * 3;
            out[di] = r;
            out[di + 1] = g;
            out[di + 2] = b;
        }
    }
    out
}

fn bilinear(raw: &RawImage, raw_w: usize, raw_h: usize, u: f64, v: f64) -> (u8, u8, u8) {
    let max_u = (raw_w - 1) as f64;
    let max_v = (raw_h - 1) as f64;
    let u = u.clamp(0.0, max_u);
    let v = v.clamp(0.0, max_v);
    let x0 = u.floor() as usize;
    let y0 = v.floor() as usize;
    let x1 = (x0 + 1).min(raw_w - 1);
    let y1 = (y0 + 1).min(raw_h - 1);
    let fx = u - x0 as f64;
    let fy = v - y0 as f64;
    let idx = |x: usize, y: usize| (y * raw_w + x) * 3;
    let (i00, i10, i01, i11) = (idx(x0, y0), idx(x1, y0), idx(x0, y1), idx(x1, y1));
    let p = &raw.pixels;
    let mut out = [0u8; 3];
    for c in 0..3 {
        let top = p[i00 + c] as f64 * (1.0 - fx) + p[i10 + c] as f64 * fx;
        let bottom = p[i01 + c] as f64 * (1.0 - fx) + p[i11 + c] as f64 * fx;
        let val = top * (1.0 - fy) + bottom * fy;
        out[c] = val.round().clamp(0.0, 255.0) as u8;
    }
    (out[0], out[1], out[2])
}

// ---------------------------------------------------------------------------
// Resize / orientation / encode helpers
// ---------------------------------------------------------------------------

fn resize_options() -> ResizeOptions {
    ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FirFilter::CatmullRom))
}

fn resize_rgb(
    pixels: &[u8],
    w: u32,
    h: u32,
    nw: u32,
    nh: u32,
) -> Result<(Vec<u8>, u32, u32), PreviewError> {
    let mut resizer = Resizer::new();
    let src = ImageRef::new(w, h, pixels, PixelType::U8x3)
        .map_err(|e| PreviewError::decode_failed(format!("无效的图片缓冲：{e}")))?;
    let mut dst = FirImage::new(nw, nh, PixelType::U8x3);
    resizer
        .resize(&src, &mut dst, &resize_options())
        .map_err(|e| PreviewError::decode_failed(format!("缩放预览图失败：{e}")))?;
    Ok((dst.into_vec(), nw, nh))
}

/// Composite RGBA over a white background (straight alpha), matching the
/// thumbnail pipeline so transparent areas render consistently.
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

/// Apply an EXIF orientation to an RGB8 buffer (same mapping as thumb.rs).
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
    let owu = ow as usize;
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

fn encode_jpeg(rgb: &[u8], w: u32, h: u32) -> Result<Vec<u8>, PreviewError> {
    if w == 0 || h == 0 {
        return Err(PreviewError::corrupt("图片尺寸无效"));
    }
    let mut buf: Vec<u8> = Vec::new();
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, JPEG_QUALITY);
    encoder
        .write_image(rgb, w, h, image::ExtendedColorType::Rgb8)
        .map_err(|e| PreviewError::decode_failed(format!("编码预览图失败：{e}")))?;
    Ok(buf)
}

// ---------------------------------------------------------------------------
// Bounded scanline streaming (oversized PNG / JPEG)
// ---------------------------------------------------------------------------

#[cfg(test)]
thread_local! {
    /// Peak estimated working bytes (output + row/chunk buffers) reached by a
    /// streaming decode on this thread; used by the memory-bound tests.
    static STREAM_PEAK_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn track_stream_work(bytes: usize) {
    STREAM_PEAK_BYTES.with(|c| {
        if bytes > c.get() {
            c.set(bytes);
        }
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StreamKind {
    Png,
    Jpeg,
    Other,
}

/// Decide whether original-pixel region decoding is available. Full-frame
/// decode is preferred when within budget; oversized PNG/JPEG remain
/// available through bounded scanline streaming as long as the source/row
/// guards hold.
fn detail_availability(
    pixels: u64,
    est_bytes: u64,
    kind: StreamKind,
    raw_w: u32,
    raw_h: u32,
) -> (bool, Option<String>) {
    if full_detail_budget(pixels, est_bytes).is_ok() {
        return (true, None);
    }
    if kind == StreamKind::Other {
        return (
            false,
            Some(format!(
                "图片过大（{raw_w}x{raw_h}，约 {:.1} MP），超出原图像素细节的安全解码上限（100 MP / 300 MB），且该格式不支持按行读取",
                pixels as f64 / 1_000_000.0
            )),
        );
    }
    if pixels > STREAM_MAX_SOURCE_PIXELS {
        return (
            false,
            Some(format!(
                "图片过大（{raw_w}x{raw_h}），超过按行读取的安全上限（1000 MP）"
            )),
        );
    }
    if raw_w as u64 * 4 > STREAM_MAX_ROW_BYTES {
        return (
            false,
            Some(format!(
                "图片过宽（{raw_w} px），单行数据超过按行读取的安全上限"
            )),
        );
    }
    (true, None)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PixelFormat {
    Gray,
    GrayAlpha,
    Rgb,
    Rgba,
}

impl PixelFormat {
    fn bytes(self) -> usize {
        match self {
            PixelFormat::Gray => 1,
            PixelFormat::GrayAlpha => 2,
            PixelFormat::Rgb => 3,
            PixelFormat::Rgba => 4,
        }
    }

    fn from_png(ct: png::ColorType, depth: png::BitDepth) -> Result<Self, PreviewError> {
        if depth != png::BitDepth::Eight {
            return Err(PreviewError::corrupt(format!(
                "不支持的 PNG 位深：{depth:?}"
            )));
        }
        match ct {
            png::ColorType::Grayscale => Ok(PixelFormat::Gray),
            png::ColorType::GrayscaleAlpha => Ok(PixelFormat::GrayAlpha),
            png::ColorType::Rgb => Ok(PixelFormat::Rgb),
            png::ColorType::Rgba => Ok(PixelFormat::Rgba),
            other => Err(PreviewError::corrupt(format!(
                "不支持的 PNG 颜色类型：{other:?}"
            ))),
        }
    }

    fn from_row_bytes(width: u32, row_bytes: usize) -> Result<Self, PreviewError> {
        if width == 0 || row_bytes % width as usize != 0 {
            return Err(PreviewError::decode_failed("无法识别的 JPEG 输出行格式"));
        }
        match row_bytes / width as usize {
            1 => Ok(PixelFormat::Gray),
            2 => Ok(PixelFormat::GrayAlpha),
            3 => Ok(PixelFormat::Rgb),
            4 => Ok(PixelFormat::Rgba),
            n => Err(PreviewError::decode_failed(format!(
                "不支持的 JPEG 输出通道数：{n}"
            ))),
        }
    }

    /// One pixel as RGB8; alpha is composited over white (matches thumbnails).
    #[inline]
    fn pixel(self, row: &[u8], idx: usize) -> [u8; 3] {
        match self {
            PixelFormat::Gray => {
                let g = row[idx];
                [g, g, g]
            }
            PixelFormat::GrayAlpha => {
                let g = row[idx * 2] as u32;
                let a = row[idx * 2 + 1] as u32;
                let v = ((g * a + 255 * (255 - a) + 127) / 255) as u8;
                [v, v, v]
            }
            PixelFormat::Rgb => {
                let i = idx * 3;
                [row[i], row[i + 1], row[i + 2]]
            }
            PixelFormat::Rgba => {
                let i = idx * 4;
                let a = row[i + 3] as u32;
                let f = |c: u8| ((c as u32 * a + 255 * (255 - a) + 127) / 255) as u8;
                [f(row[i]), f(row[i + 1]), f(row[i + 2])]
            }
        }
    }

    /// Bilinear horizontal sample at continuous raw x (pixel centres at x+0.5).
    fn sample(self, row: &[u8], width: u32, raw_x: f64) -> [u8; 3] {
        if width == 0 {
            return [0, 0, 0];
        }
        let u = (raw_x - 0.5).clamp(0.0, (width - 1) as f64);
        let x0 = u.floor() as u32;
        let x1 = (x0 + 1).min(width - 1);
        let fx = u - x0 as f64;
        let a = self.pixel(row, x0 as usize);
        if x1 == x0 || fx <= 0.0 {
            return a;
        }
        let b = self.pixel(row, x1 as usize);
        let mix = |p: u8, q: u8| -> u8 {
            (p as f64 * (1.0 - fx) + q as f64 * fx)
                .round()
                .clamp(0.0, 255.0) as u8
        };
        [mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2])]
    }
}

fn is_transpose(o: Orientation) -> bool {
    matches!(
        o,
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    )
}

/// Continuous mapping from raw coordinates to oriented coordinates (inverse
/// of [`oriented_to_raw`]).
fn raw_to_oriented_cont(rx: f64, ry: f64, raw_w: f64, raw_h: f64, o: Orientation) -> (f64, f64) {
    match o {
        Orientation::NoTransforms => (rx, ry),
        Orientation::Rotate90 => (raw_h - ry, rx),
        Orientation::Rotate180 => (raw_w - rx, raw_h - ry),
        Orientation::Rotate270 => (ry, raw_w - rx),
        Orientation::FlipHorizontal => (raw_w - rx, ry),
        Orientation::FlipVertical => (rx, raw_h - ry),
        Orientation::Rotate90FlipH => (ry, rx),
        Orientation::Rotate270FlipH => (raw_h - ry, raw_w - rx),
    }
}

/// Row-to-output sampling plan for non-interlaced scanline streams.
///
/// For non-transpose orientations each raw row feeds one output row and each
/// output column samples the raw row horizontally. For transpose orientations
/// each raw row feeds one output column and each output row samples the raw
/// row horizontally. Memory: one target per output row/column plus one raw-x
/// sample per output column/row (O(output edge)).
struct StreamPlan {
    out_w: u32,
    raw_w: u32,
    format: PixelFormat,
    /// Sorted by the second raw row: (y1, output row/column index, fy) where
    /// fy interpolates between raw rows y1-1 and y1 (fy == 0 uses y1-1 only,
    /// i.e. the exact pixel for 1:1 sampling).
    targets: Vec<(u32, u32, f32)>,
    /// Raw-x sample coordinate for each output column (non-transpose) or
    /// output row (transpose).
    samples: Vec<f64>,
    transpose: bool,
    next_target: usize,
}

fn build_stream_plan(
    raw_w: u32,
    raw_h: u32,
    orientation: Orientation,
    format: PixelFormat,
    rx: u32,
    ry: u32,
    rw: u32,
    rh: u32,
    ow: u32,
    oh: u32,
) -> StreamPlan {
    let transpose = is_transpose(orientation);
    let (raw_wf, raw_hf) = (raw_w as f64, raw_h as f64);
    let max_row = (raw_h.saturating_sub(1)) as f64;
    // Convert a continuous raw row coordinate into a bilinear pair
    // (y1 = row that triggers evaluation, fy = weight of y1 vs y1-1).
    let row_target = |raw_y: f64| -> (u32, f32) {
        let u = (raw_y - 0.5).clamp(0.0, max_row);
        let y0 = u.floor();
        let fy = (u - y0) as f32;
        let y0 = y0 as u32;
        let y1 = (y0 + 1).min(raw_h - 1);
        if fy <= 0.0 || y1 == y0 {
            // Exact row sample: evaluate as soon as row y0 arrives.
            (y0, 0.0)
        } else {
            // Interpolate between rows y0 (previous) and y1 (current).
            (y1, fy)
        }
    };
    let mut targets = Vec::new();
    let mut samples = Vec::new();
    if !transpose {
        targets.reserve(oh as usize);
        for jy in 0..oh {
            let oy = ry as f64 + (jy as f64 + 0.5) * (rh as f64 / oh as f64);
            let (_, raw_y) = oriented_to_raw(0.0, oy, raw_wf, raw_hf, orientation);
            let (y1, fy) = row_target(raw_y);
            targets.push((y1, jy, fy));
        }
        samples.reserve(ow as usize);
        for jx in 0..ow {
            let ox = rx as f64 + (jx as f64 + 0.5) * (rw as f64 / ow as f64);
            let (raw_x, _) = oriented_to_raw(ox, 0.0, raw_wf, raw_hf, orientation);
            samples.push(raw_x);
        }
    } else {
        targets.reserve(ow as usize);
        for jx in 0..ow {
            let ox = rx as f64 + (jx as f64 + 0.5) * (rw as f64 / ow as f64);
            let (_, raw_y) = oriented_to_raw(ox, 0.0, raw_wf, raw_hf, orientation);
            let (y1, fy) = row_target(raw_y);
            targets.push((y1, jx, fy));
        }
        samples.reserve(oh as usize);
        for jy in 0..oh {
            let oy = ry as f64 + (jy as f64 + 0.5) * (rh as f64 / oh as f64);
            let (raw_x, _) = oriented_to_raw(0.0, oy, raw_wf, raw_hf, orientation);
            samples.push(raw_x);
        }
    }
    targets.sort_by_key(|&(y, _, _)| y);
    StreamPlan {
        out_w: ow,
        raw_w,
        format,
        targets,
        samples,
        transpose,
        next_target: 0,
    }
}

impl StreamPlan {
    #[inline]
    fn wants(&self, raw_y: u32) -> bool {
        self.next_target < self.targets.len() && self.targets[self.next_target].0 == raw_y
    }

    #[inline]
    fn is_finished(&self) -> bool {
        self.next_target >= self.targets.len()
    }

    /// Feed raw row `raw_y`; `prev_row` must hold row `raw_y - 1` when the
    /// plan needs vertical interpolation for this row.
    fn feed_row(&mut self, raw_y: u32, prev_row: Option<&[u8]>, row: &[u8], out: &mut [u8]) {
        while self.next_target < self.targets.len() && self.targets[self.next_target].0 < raw_y {
            self.next_target += 1;
        }
        while self.next_target < self.targets.len() && self.targets[self.next_target].0 == raw_y {
            let (_, idx, fy) = self.targets[self.next_target];
            self.next_target += 1;
            let mix = |p: [u8; 3], q: [u8; 3]| -> [u8; 3] {
                if fy <= 0.0 {
                    return p;
                }
                let f = fy as f64;
                [
                    (p[0] as f64 * (1.0 - f) + q[0] as f64 * f)
                        .round()
                        .clamp(0.0, 255.0) as u8,
                    (p[1] as f64 * (1.0 - f) + q[1] as f64 * f)
                        .round()
                        .clamp(0.0, 255.0) as u8,
                    (p[2] as f64 * (1.0 - f) + q[2] as f64 * f)
                        .round()
                        .clamp(0.0, 255.0) as u8,
                ]
            };
            if !self.transpose {
                let base = idx as usize * self.out_w as usize * 3;
                for (jx, &raw_x) in self.samples.iter().enumerate() {
                    let cur = self.format.sample(row, self.raw_w, raw_x);
                    let rgb = match prev_row {
                        Some(prev) if fy > 0.0 => {
                            let p = self.format.sample(prev, self.raw_w, raw_x);
                            mix(p, cur)
                        }
                        _ => cur,
                    };
                    let di = base + jx * 3;
                    out[di..di + 3].copy_from_slice(&rgb);
                }
            } else {
                for (jy, &raw_x) in self.samples.iter().enumerate() {
                    let cur = self.format.sample(row, self.raw_w, raw_x);
                    let rgb = match prev_row {
                        Some(prev) if fy > 0.0 => {
                            let p = self.format.sample(prev, self.raw_w, raw_x);
                            mix(p, cur)
                        }
                        _ => cur,
                    };
                    let di = (jy * self.out_w as usize + idx as usize) * 3;
                    out[di..di + 3].copy_from_slice(&rgb);
                }
            }
        }
    }
}

struct PngStreamInfo {
    raw_w: u32,
    raw_h: u32,
    interlaced: bool,
    format: PixelFormat,
}

fn map_png_error(e: png::DecodingError) -> PreviewError {
    match e {
        png::DecodingError::IoError(io) => map_io_error(io, "读取图片失败"),
        png::DecodingError::LimitsExceeded => {
            PreviewError::too_large("图片超出按行解码的安全内存上限")
        }
        png::DecodingError::Format(f) => {
            PreviewError::corrupt(format!("图片已损坏，无法解码：{f}"))
        }
        png::DecodingError::Parameter(p) => {
            PreviewError::decode_failed(format!("解码图片失败：{p}"))
        }
    }
}

fn open_png_stream(
    path: &Path,
) -> Result<(png::Reader<BufReader<std::fs::File>>, PngStreamInfo), PreviewError> {
    let file = std::fs::File::open(path).map_err(|e| map_io_error(e, "打开图片失败"))?;
    let mut decoder = png::Decoder::new_with_limits(
        BufReader::new(file),
        png::Limits {
            bytes: PNG_STREAM_ALLOC_LIMIT,
        },
    );
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let reader = decoder.read_info().map_err(map_png_error)?;
    let (raw_w, raw_h, interlaced) = {
        let info = reader.info();
        (info.width, info.height, info.interlaced)
    };
    if raw_w == 0 || raw_h == 0 {
        return Err(PreviewError::corrupt("图片尺寸无效"));
    }
    let pixels = raw_w as u64 * raw_h as u64;
    if pixels > STREAM_MAX_SOURCE_PIXELS {
        return Err(PreviewError::too_large(format!(
            "图片过大（{raw_w}x{raw_h}），超过按行读取的安全上限"
        )));
    }
    let (ct, depth) = reader.output_color_type();
    let format = PixelFormat::from_png(ct, depth)?;
    if raw_w as u64 * format.bytes() as u64 > STREAM_MAX_ROW_BYTES {
        return Err(PreviewError::too_large(format!(
            "图片过宽（{raw_w} px），单行数据超过按行读取的安全上限"
        )));
    }
    Ok((
        reader,
        PngStreamInfo {
            raw_w,
            raw_h,
            interlaced,
            format,
        },
    ))
}

enum InterlacedSink<'a> {
    Overview {
        out_w: u32,
        out_h: u32,
        sw: u32,
        sh: u32,
        out: &'a mut [u8],
    },
    Region {
        rx: u32,
        ry: u32,
        rw: u32,
        rh: u32,
        ow: u32,
        oh: u32,
        out: &'a mut [u8],
    },
}

impl InterlacedSink<'_> {
    fn write(&mut self, ox: f64, oy: f64, rgb: [u8; 3]) {
        match self {
            InterlacedSink::Overview {
                out_w,
                out_h,
                sw,
                sh,
                out,
            } => {
                let (out_w, out_h, sw, sh) = (*out_w, *out_h, *sw, *sh);
                let jx = (ox / sw as f64 * out_w as f64).floor();
                let jy = (oy / sh as f64 * out_h as f64).floor();
                if jx < 0.0 || jy < 0.0 || jx >= out_w as f64 || jy >= out_h as f64 {
                    return;
                }
                let di = ((jy as u32 * out_w + jx as u32) as usize) * 3;
                out[di..di + 3].copy_from_slice(&rgb);
            }
            InterlacedSink::Region {
                rx,
                ry,
                rw,
                rh,
                ow,
                oh,
                out,
            } => {
                let (rx, ry, rw, rh, ow, oh) = (*rx, *ry, *rw, *rh, *ow, *oh);
                let relx = ox - rx as f64;
                let rely = oy - ry as f64;
                if relx < 0.0 || rely < 0.0 || relx >= rw as f64 || rely >= rh as f64 {
                    return;
                }
                let jx = (relx / rw as f64 * ow as f64)
                    .floor()
                    .clamp(0.0, (ow - 1) as f64) as u32;
                let jy = (rely / rh as f64 * oh as f64)
                    .floor()
                    .clamp(0.0, (oh - 1) as f64) as u32;
                let di = ((jy * ow + jx) as usize) * 3;
                out[di..di + 3].copy_from_slice(&rgb);
            }
        }
    }
}

/// Stream an Adam7-interlaced PNG, writing only samples inside the target
/// (overview or region) via nearest mapping. Memory stays at one decoded row.
fn stream_interlaced_png<R: std::io::BufRead + Seek>(
    reader: &mut png::Reader<R>,
    info: &PngStreamInfo,
    orientation: Orientation,
    guard: &RequestGuard,
    mut sink: InterlacedSink<'_>,
) -> Result<(), PreviewError> {
    // (x_offset, x_step, y_offset, y_step) for Adam7 passes 1..7.
    let passes: [(u32, u32, u32, u32); 7] = [
        (0, 8, 0, 8),
        (4, 8, 0, 8),
        (0, 4, 4, 8),
        (2, 4, 0, 4),
        (0, 2, 2, 4),
        (1, 2, 0, 2),
        (0, 1, 1, 2),
    ];
    let mut pass_plan: Vec<(usize, u32)> = Vec::new();
    for (i, &(_, _, y_off, y_step)) in passes.iter().enumerate() {
        let lines = if info.raw_h <= y_off {
            0
        } else {
            (info.raw_h - y_off + y_step - 1) / y_step
        };
        if lines > 0 {
            pass_plan.push((i, lines));
        }
    }
    let bytes_pp = info.format.bytes();
    let (rwf, rhf) = (info.raw_w as f64, info.raw_h as f64);
    let mut plan_idx = 0usize;
    let mut line = 0u32;
    while let Some(row) = reader.next_interlaced_row().map_err(map_png_error)? {
        if guard.is_cancelled() {
            return Err(PreviewError::cancelled());
        }
        if plan_idx >= pass_plan.len() {
            break;
        }
        let (pass, lines) = pass_plan[plan_idx];
        let (x_off, x_step, y_off, y_step) = passes[pass];
        let y = y_off + line * y_step;
        let data = row.data();
        let samples = data.len() / bytes_pp;
        for i in 0..samples {
            let x = x_off + i as u32 * x_step;
            if x >= info.raw_w || y >= info.raw_h {
                continue;
            }
            let rgb = info.format.pixel(data, i);
            let (ox, oy) =
                raw_to_oriented_cont(x as f64 + 0.5, y as f64 + 0.5, rwf, rhf, orientation);
            sink.write(ox, oy, rgb);
        }
        line += 1;
        if line >= lines {
            plan_idx += 1;
            line = 0;
        }
    }
    Ok(())
}

/// Overview for oversized PNGs via bounded scanline decoding.
fn png_stream_overview(
    path: &Path,
    asset_id: i64,
    guard: &RequestGuard,
) -> Result<PreviewOverviewDto, PreviewError> {
    let (mut reader, info) = open_png_stream(path)?;
    let orientation = Orientation::NoTransforms;
    let (sw, sh) = oriented_dims(info.raw_w, info.raw_h, orientation);
    let scale = (OVERVIEW_MAX_EDGE as f64 / sw.max(sh) as f64).min(1.0);
    let out_w = ((sw as f64 * scale).round().max(1.0)) as u32;
    let out_h = ((sh as f64 * scale).round().max(1.0)) as u32;
    let mut out = vec![0u8; out_w as usize * out_h as usize * 3];
    #[cfg(test)]
    track_stream_work(out.len() + info.raw_w as usize * info.format.bytes() * 5);
    if info.interlaced {
        stream_interlaced_png(
            &mut reader,
            &info,
            orientation,
            guard,
            InterlacedSink::Overview {
                out_w,
                out_h,
                sw,
                sh,
                out: &mut out,
            },
        )?;
    } else {
        let mut plan = build_stream_plan(
            info.raw_w,
            info.raw_h,
            orientation,
            info.format,
            0,
            0,
            sw,
            sh,
            out_w,
            out_h,
        );
        let row_bytes = info.raw_w as usize * info.format.bytes();
        let mut prev_row = vec![0u8; row_bytes];
        let mut have_prev = false;
        let mut y = 0u32;
        while let Some(row) = reader.next_row().map_err(map_png_error)? {
            if guard.is_cancelled() {
                return Err(PreviewError::cancelled());
            }
            if plan.wants(y) {
                plan.feed_row(
                    y,
                    have_prev.then_some(prev_row.as_slice()),
                    row.data(),
                    &mut out,
                );
            }
            y += 1;
            if plan.is_finished() {
                break;
            }
            if row.data().len() == row_bytes {
                prev_row.copy_from_slice(row.data());
                have_prev = true;
            }
        }
        if !plan.is_finished() {
            return Err(PreviewError::corrupt("图片数据不完整，无法解码"));
        }
    }
    let jpeg = encode_jpeg(&out, out_w, out_h)?;
    let data = base64::engine::general_purpose::STANDARD.encode(&jpeg);
    Ok(PreviewOverviewDto {
        asset_id,
        status: STATUS_OK.to_string(),
        message: None,
        mime: Some("image/jpeg".to_string()),
        data: Some(data),
        width: out_w,
        height: out_h,
        source_width: sw,
        source_height: sh,
        full_detail_available: true,
        full_detail_reason: None,
    })
}

/// Region detail for oversized PNGs: only the requested rows are sampled and
/// decoding stops after the last needed row.
fn png_stream_region(
    path: &Path,
    asset_id: i64,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    guard: &RequestGuard,
) -> PreviewRegionDto {
    match png_stream_region_inner(path, asset_id, x, y, width, height, guard) {
        Ok(dto) => dto,
        Err(err) => region_error(asset_id, &err),
    }
}

fn png_stream_region_inner(
    path: &Path,
    asset_id: i64,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    guard: &RequestGuard,
) -> Result<PreviewRegionDto, PreviewError> {
    let (mut reader, info) = open_png_stream(path)?;
    let orientation = Orientation::NoTransforms;
    let (sw, sh) = oriented_dims(info.raw_w, info.raw_h, orientation);
    if x >= sw || y >= sh {
        return Err(PreviewError::decode_failed("预览区域超出图片范围"));
    }
    let rx = x;
    let ry = y;
    let rw = width.min(sw - rx).max(1);
    let rh = height.min(sh - ry).max(1);
    let max_edge = REGION_MAX_EDGE as f64;
    let scale = (max_edge / rw.max(rh) as f64).min(1.0);
    let ow = ((rw as f64 * scale).round().max(1.0)) as u32;
    let oh = ((rh as f64 * scale).round().max(1.0)) as u32;
    let mut out = vec![0u8; ow as usize * oh as usize * 3];
    #[cfg(test)]
    track_stream_work(out.len() + info.raw_w as usize * info.format.bytes() * 5);
    if info.interlaced {
        stream_interlaced_png(
            &mut reader,
            &info,
            orientation,
            guard,
            InterlacedSink::Region {
                rx,
                ry,
                rw,
                rh,
                ow,
                oh,
                out: &mut out,
            },
        )?;
    } else {
        let mut plan = build_stream_plan(
            info.raw_w,
            info.raw_h,
            orientation,
            info.format,
            rx,
            ry,
            rw,
            rh,
            ow,
            oh,
        );
        let row_bytes = info.raw_w as usize * info.format.bytes();
        let mut prev_row = vec![0u8; row_bytes];
        let mut have_prev = false;
        let mut row_y = 0u32;
        while let Some(row) = reader.next_row().map_err(map_png_error)? {
            if guard.is_cancelled() {
                return Err(PreviewError::cancelled());
            }
            if plan.wants(row_y) {
                plan.feed_row(
                    row_y,
                    have_prev.then_some(prev_row.as_slice()),
                    row.data(),
                    &mut out,
                );
            }
            row_y += 1;
            if plan.is_finished() {
                break;
            }
            if row.data().len() == row_bytes {
                prev_row.copy_from_slice(row.data());
                have_prev = true;
            }
        }
        if !plan.is_finished() {
            return Err(PreviewError::corrupt("图片数据不完整，无法解码"));
        }
    }
    finish_region(asset_id, rx, ry, rw, rh, ow, oh, sw, sh, &out)
}

struct JpegStreamInfo {
    raw_w: u32,
    raw_h: u32,
    orientation: Orientation,
}

fn open_jpeg_stream(
    path: &Path,
    guard: &RequestGuard,
) -> Result<(ZuneJpegDecoder<BufReader<std::fs::File>>, JpegStreamInfo), PreviewError> {
    let file = std::fs::File::open(path).map_err(|e| map_io_error(e, "打开图片失败"))?;
    let base = DecoderOptions::default()
        .set_strict_mode(false)
        .set_max_width(usize::MAX)
        .set_max_height(usize::MAX)
        .jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut dec = ZuneJpegDecoder::new_with_options(BufReader::new(file), base);
    let flag = guard.flag();
    dec.set_cancel(move || flag.load(Ordering::Relaxed));
    if let Err(e) = dec.decode_headers() {
        if guard.is_cancelled() {
            return Err(PreviewError::cancelled());
        }
        return Err(PreviewError::corrupt(format!("图片已损坏，无法解码：{e}")));
    }
    if guard.is_cancelled() {
        return Err(PreviewError::cancelled());
    }
    let Some((w, h)) = dec.dimensions() else {
        return Err(PreviewError::corrupt("图片尺寸无效"));
    };
    if w == 0 || h == 0 {
        return Err(PreviewError::corrupt("图片尺寸无效"));
    }
    let pixels = w as u64 * h as u64;
    if pixels > STREAM_MAX_SOURCE_PIXELS {
        return Err(PreviewError::too_large(format!(
            "图片过大（{w}x{h}），超过按行读取的安全上限"
        )));
    }
    if w as u64 * 4 > STREAM_MAX_ROW_BYTES {
        return Err(PreviewError::too_large(format!(
            "图片过宽（{w} px），单行数据超过按行读取的安全上限"
        )));
    }
    let orientation = dec
        .exif()
        .and_then(|e| Orientation::from_exif_chunk(e))
        .unwrap_or(Orientation::NoTransforms);
    Ok((
        dec,
        JpegStreamInfo {
            raw_w: w as u32,
            raw_h: h as u32,
            orientation,
        },
    ))
}

fn map_jpeg_stream_error(e: zune_jpeg::errors::DecodeErrors, guard: &RequestGuard) -> PreviewError {
    if guard.is_cancelled() {
        return PreviewError::cancelled();
    }
    match e {
        zune_jpeg::errors::DecodeErrors::Cancelled => PreviewError::cancelled(),
        zune_jpeg::errors::DecodeErrors::IoErrors(io) => {
            PreviewError::decode_failed(format!("读取图片失败：{io:?}"))
        }
        other => PreviewError::corrupt(format!("图片已损坏，无法解码：{other}")),
    }
}

enum StreamMode {
    Overview {
        out_w: u32,
        out_h: u32,
    },
    Region {
        rx: u32,
        ry: u32,
        rw: u32,
        rh: u32,
        ow: u32,
        oh: u32,
    },
}

/// Run a bounded JPEG scanline decode into the planned output buffer. Only a
/// small row chunk plus the output buffer are allocated; decoding stops as
/// soon as the last needed row has been produced.
fn run_jpeg_plan(
    dec: &mut ZuneJpegDecoder<BufReader<std::fs::File>>,
    info: &JpegStreamInfo,
    guard: &RequestGuard,
    mode: StreamMode,
) -> Result<Vec<u8>, PreviewError> {
    let mut session = dec.scanline_output();
    match session
        .start()
        .map_err(|e| map_jpeg_stream_error(e, guard))?
    {
        ScanlineStatus::Ready => {}
        ScanlineStatus::NeedMoreInput => {
            return Err(PreviewError::corrupt("图片数据不完整，无法解码"))
        }
        ScanlineStatus::Complete => return Err(PreviewError::corrupt("图片数据不完整，无法解码")),
        _ => return Err(PreviewError::decode_failed("JPEG 流式解码返回未知状态")),
    }
    if guard.is_cancelled() {
        return Err(PreviewError::cancelled());
    }
    let row_bytes = session
        .output_row_bytes()
        .filter(|n| *n > 0)
        .ok_or_else(|| PreviewError::decode_failed("无法确定 JPEG 输出行大小"))?;
    if row_bytes as u64 > STREAM_MAX_ROW_BYTES {
        return Err(PreviewError::too_large(
            "图片过宽，单行数据超过按行读取的安全上限",
        ));
    }
    let format = PixelFormat::from_row_bytes(info.raw_w, row_bytes)?;
    let (sw, sh) = oriented_dims(info.raw_w, info.raw_h, info.orientation);
    let (out_w, out_h, mut plan) = match mode {
        StreamMode::Overview { out_w, out_h } => {
            let plan = build_stream_plan(
                info.raw_w,
                info.raw_h,
                info.orientation,
                format,
                0,
                0,
                sw,
                sh,
                out_w,
                out_h,
            );
            (out_w, out_h, plan)
        }
        StreamMode::Region {
            rx,
            ry,
            rw,
            rh,
            ow,
            oh,
        } => {
            let plan = build_stream_plan(
                info.raw_w,
                info.raw_h,
                info.orientation,
                format,
                rx,
                ry,
                rw,
                rh,
                ow,
                oh,
            );
            (ow, oh, plan)
        }
    };
    let mut out = vec![0u8; out_w as usize * out_h as usize * 3];
    let rows_per_chunk = (STREAM_CHUNK_BYTES / row_bytes).clamp(1, 64);
    let mut buf = vec![0u8; row_bytes * rows_per_chunk];
    let mut prev_row = vec![0u8; row_bytes];
    let mut have_prev = false;
    #[cfg(test)]
    track_stream_work(out.len() + buf.len() + prev_row.len() + row_bytes * 24);
    let mut y = 0u32;
    loop {
        if guard.is_cancelled() {
            return Err(PreviewError::cancelled());
        }
        let status = session
            .read_scanlines(&mut buf, row_bytes)
            .map_err(|e| map_jpeg_stream_error(e, guard))?;
        match status {
            ScanlineReadStatus::RowsProcessed { rows } => {
                if rows == 0 {
                    return Err(PreviewError::decode_failed("JPEG 解码未产生数据行"));
                }
                for i in 0..rows {
                    let row = &buf[i * row_bytes..(i + 1) * row_bytes];
                    if plan.wants(y) {
                        plan.feed_row(y, have_prev.then_some(prev_row.as_slice()), row, &mut out);
                    }
                    y += 1;
                    if plan.is_finished() || y >= info.raw_h {
                        return Ok(out);
                    }
                    prev_row.copy_from_slice(row);
                    have_prev = true;
                }
            }
            ScanlineReadStatus::Complete => break,
            ScanlineReadStatus::NeedMoreInput => {
                return Err(PreviewError::corrupt("图片数据不完整，无法解码"))
            }
            _ => return Err(PreviewError::decode_failed("JPEG 流式解码返回未知状态")),
        }
    }
    if !plan.is_finished() {
        return Err(PreviewError::corrupt("图片数据不完整，无法解码"));
    }
    Ok(out)
}

fn jpeg_stream_overview(
    path: &Path,
    asset_id: i64,
    guard: &RequestGuard,
) -> Result<PreviewOverviewDto, PreviewError> {
    let (mut dec, info) = open_jpeg_stream(path, guard)?;
    let (sw, sh) = oriented_dims(info.raw_w, info.raw_h, info.orientation);
    let scale = (OVERVIEW_MAX_EDGE as f64 / sw.max(sh) as f64).min(1.0);
    let out_w = ((sw as f64 * scale).round().max(1.0)) as u32;
    let out_h = ((sh as f64 * scale).round().max(1.0)) as u32;
    let out = run_jpeg_plan(
        &mut dec,
        &info,
        guard,
        StreamMode::Overview { out_w, out_h },
    )?;
    let jpeg = encode_jpeg(&out, out_w, out_h)?;
    let data = base64::engine::general_purpose::STANDARD.encode(&jpeg);
    Ok(PreviewOverviewDto {
        asset_id,
        status: STATUS_OK.to_string(),
        message: None,
        mime: Some("image/jpeg".to_string()),
        data: Some(data),
        width: out_w,
        height: out_h,
        source_width: sw,
        source_height: sh,
        full_detail_available: true,
        full_detail_reason: None,
    })
}

fn jpeg_stream_region(
    path: &Path,
    asset_id: i64,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    guard: &RequestGuard,
) -> PreviewRegionDto {
    match jpeg_stream_region_inner(path, asset_id, x, y, width, height, guard) {
        Ok(dto) => dto,
        Err(err) => region_error(asset_id, &err),
    }
}

fn jpeg_stream_region_inner(
    path: &Path,
    asset_id: i64,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    guard: &RequestGuard,
) -> Result<PreviewRegionDto, PreviewError> {
    let (mut dec, info) = open_jpeg_stream(path, guard)?;
    let (sw, sh) = oriented_dims(info.raw_w, info.raw_h, info.orientation);
    if x >= sw || y >= sh {
        return Err(PreviewError::decode_failed("预览区域超出图片范围"));
    }
    let rx = x;
    let ry = y;
    let rw = width.min(sw - rx).max(1);
    let rh = height.min(sh - ry).max(1);
    let max_edge = REGION_MAX_EDGE as f64;
    let scale = (max_edge / rw.max(rh) as f64).min(1.0);
    let ow = ((rw as f64 * scale).round().max(1.0)) as u32;
    let oh = ((rh as f64 * scale).round().max(1.0)) as u32;
    let out = run_jpeg_plan(
        &mut dec,
        &info,
        guard,
        StreamMode::Region {
            rx,
            ry,
            rw,
            rh,
            ow,
            oh,
        },
    )?;
    finish_region(asset_id, rx, ry, rw, rh, ow, oh, sw, sh, &out)
}

// ---------------------------------------------------------------------------
// Bounded caches + decode gate
// ---------------------------------------------------------------------------

fn decode_gate() -> &'static Mutex<()> {
    static GATE: OnceLock<Mutex<()>> = OnceLock::new();
    GATE.get_or_init(|| Mutex::new(()))
}

/// Acquire the global decode gate while honouring cancellation: a request
/// abandoned while waiting for another decode exits instead of queueing.
fn lock_decode_gate(guard: &RequestGuard) -> Result<MutexGuard<'static, ()>, PreviewError> {
    let gate = decode_gate();
    loop {
        if guard.is_cancelled() {
            return Err(PreviewError::cancelled());
        }
        match gate.try_lock() {
            Ok(g) => {
                if guard.is_cancelled() {
                    drop(g);
                    return Err(PreviewError::cancelled());
                }
                return Ok(g);
            }
            Err(TryLockError::Poisoned(p)) => return Ok(p.into_inner()),
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(2)),
        }
    }
}

fn fingerprint(path: &Path, meta: &std::fs::Metadata) -> String {
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{}\0{}\0{}", path.to_string_lossy(), meta.len(), mtime)
}

struct ImageCache {
    entries: VecDeque<(String, Arc<RawImage>, usize)>,
    bytes: usize,
}

fn image_cache() -> &'static Mutex<ImageCache> {
    static CACHE: OnceLock<Mutex<ImageCache>> = OnceLock::new();
    CACHE.get_or_init(|| {
        Mutex::new(ImageCache {
            entries: VecDeque::new(),
            bytes: 0,
        })
    })
}

fn image_cache_get(key: &str) -> Option<Arc<RawImage>> {
    let mut cache = image_cache().lock().unwrap_or_else(|e| e.into_inner());
    let pos = cache.entries.iter().position(|(k, _, _)| k == key)?;
    let entry = cache.entries.remove(pos)?;
    let out = entry.1.clone();
    cache.entries.push_back(entry);
    Some(out)
}

fn image_cache_put(key: String, raw: Arc<RawImage>) {
    let item_bytes = raw.pixels.len();
    if item_bytes > IMAGE_CACHE_MAX_ITEM_BYTES || item_bytes > IMAGE_CACHE_BUDGET_BYTES {
        return;
    }
    let mut cache = image_cache().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(pos) = cache.entries.iter().position(|(k, _, _)| *k == key) {
        if let Some((_, _, old_bytes)) = cache.entries.remove(pos) {
            cache.bytes = cache.bytes.saturating_sub(old_bytes);
        }
    }
    while cache.bytes + item_bytes > IMAGE_CACHE_BUDGET_BYTES {
        let Some((_, _, old_bytes)) = cache.entries.pop_front() else {
            break;
        };
        cache.bytes = cache.bytes.saturating_sub(old_bytes);
    }
    cache.bytes += item_bytes;
    cache.entries.push_back((key, raw, item_bytes));
}

fn load_full_cached(
    path: &Path,
    fingerprint: &str,
    guard: &RequestGuard,
) -> Result<Arc<RawImage>, PreviewError> {
    if let Some(hit) = image_cache_get(fingerprint) {
        return Ok(hit);
    }
    let _gate = lock_decode_gate(guard)?;
    if let Some(hit) = image_cache_get(fingerprint) {
        return Ok(hit);
    }
    let (raw, _est, _pixels) = decode_generic_full(path)?;
    let raw = Arc::new(raw);
    image_cache_put(fingerprint.to_string(), raw.clone());
    Ok(raw)
}

fn overview_cache() -> &'static Mutex<VecDeque<(String, Arc<PreviewOverviewDto>, usize)>> {
    static CACHE: OnceLock<Mutex<VecDeque<(String, Arc<PreviewOverviewDto>, usize)>>> =
        OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn overview_cache_get(key: &str) -> Option<Arc<PreviewOverviewDto>> {
    let mut cache = overview_cache().lock().unwrap_or_else(|e| e.into_inner());
    let pos = cache.iter().position(|(k, _, _)| k == key)?;
    let entry = cache.remove(pos)?;
    let out = entry.1.clone();
    cache.push_back(entry);
    Some(out)
}

fn overview_cache_put(key: String, dto: &PreviewOverviewDto) {
    let item_bytes = dto.data.as_ref().map(|s| s.len()).unwrap_or(0);
    if item_bytes > OVERVIEW_CACHE_BUDGET_BYTES {
        return;
    }
    let mut cache = overview_cache().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(pos) = cache.iter().position(|(k, _, _)| *k == key) {
        cache.remove(pos);
    }
    while cache.iter().map(|(_, _, b)| *b).sum::<usize>() + item_bytes > OVERVIEW_CACHE_BUDGET_BYTES
        || cache.len() >= OVERVIEW_CACHE_MAX_ENTRIES
    {
        if cache.pop_front().is_none() {
            break;
        }
    }
    cache.push_back((key, Arc::new(dto.clone()), item_bytes));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};
    use std::path::PathBuf;

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("aiimage-preview-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        dir
    }

    fn decode_b64(dto: &PreviewOverviewDto) -> Vec<u8> {
        let data = dto.data.as_deref().expect("overview data");
        base64::engine::general_purpose::STANDARD
            .decode(data)
            .expect("base64")
    }

    #[test]
    fn overview_resizes_and_reports_oriented_source_dims() {
        let dir = temp_dir();
        let src = dir.join("big.jpg");
        let img = image::RgbImage::from_fn(3000, 2000, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, 120])
        });
        img.save(&src).expect("save jpeg");

        let dto = overview_for_path(&src, 7);
        assert_eq!(dto.asset_id, 7);
        assert_eq!(dto.status, STATUS_OK, "{:?}", dto.message);
        assert_eq!((dto.source_width, dto.source_height), (3000, 2000));
        assert!(dto.width.max(dto.height) <= OVERVIEW_MAX_EDGE);
        assert!(dto.width > 0 && dto.height > 0);
        assert!(dto.full_detail_available);
        assert!(dto.full_detail_reason.is_none());
        let bytes = decode_b64(&dto);
        let out = image::load_from_memory(&bytes).expect("decode overview");
        assert_eq!(out.dimensions(), (dto.width, dto.height));

        // Cached call returns the same bytes without re-decoding.
        let again = overview_for_path(&src, 8);
        assert_eq!(again.asset_id, 8);
        assert_eq!(again.data, dto.data);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn region_returns_exact_original_pixels_for_requested_rect() {
        let dir = temp_dir();
        let src = dir.join("quad.png");
        // 200x100: left half red, right half blue; top half green overlay is
        // avoided so the rect colors are unambiguous.
        let img = image::RgbImage::from_fn(200, 100, |x, _| {
            if x < 100 {
                image::Rgb([230, 20, 20])
            } else {
                image::Rgb([20, 20, 230])
            }
        });
        img.save(&src).expect("save png");

        // 1:1 region fully inside the red half.
        let dto = region_for_path(&src, 1, 20, 10, 60, 40);
        assert_eq!(dto.status, STATUS_OK, "{:?}", dto.message);
        assert_eq!((dto.x, dto.y, dto.width, dto.height), (20, 10, 60, 40));
        assert_eq!((dto.output_width, dto.output_height), (60, 40));
        assert_eq!((dto.source_width, dto.source_height), (200, 100));
        assert!((dto.scale - 1.0).abs() < 1e-9);
        let out = image::load_from_memory(
            &base64::engine::general_purpose::STANDARD
                .decode(dto.data.as_deref().unwrap())
                .unwrap(),
        )
        .expect("decode region");
        assert_eq!(out.dimensions(), (60, 40));
        let rgb = out.to_rgb8();
        let p = rgb.get_pixel(10, 10).0;
        assert!(p[0] > 190 && p[2] < 80, "expected red, got {p:?}");

        // Region crossing the boundary and clamped at the image edge.
        let dto = region_for_path(&src, 1, 80, 80, 500, 500);
        assert_eq!(dto.status, STATUS_OK);
        assert_eq!((dto.x, dto.y, dto.width, dto.height), (80, 80, 120, 20));
        assert_eq!((dto.output_width, dto.output_height), (120, 20));
        let out = image::load_from_memory(
            &base64::engine::general_purpose::STANDARD
                .decode(dto.data.as_deref().unwrap())
                .unwrap(),
        )
        .expect("decode clamped region");
        let rgb = out.to_rgb8();
        let left = rgb.get_pixel(5, 5).0;
        let right = rgb.get_pixel(100, 5).0;
        assert!(
            left[0] > 180 && left[2] < 90,
            "left should be red: {left:?}"
        );
        assert!(
            right[2] > 180 && right[0] < 90,
            "right should be blue: {right:?}"
        );

        // Out-of-bounds region is rejected.
        let bad = region_for_path(&src, 1, 200, 0, 10, 10);
        assert_ne!(bad.status, STATUS_OK);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn region_downscales_large_crops_safely() {
        let dir = temp_dir();
        let src = dir.join("wide.png");
        let img = image::RgbImage::from_fn(3000, 1500, |x, _| {
            if x < 1500 {
                image::Rgb([20, 200, 20])
            } else {
                image::Rgb([200, 20, 200])
            }
        });
        img.save(&src).expect("save png");
        let dto = region_for_path(&src, 1, 0, 0, 3000, 1500);
        assert_eq!(dto.status, STATUS_OK, "{:?}", dto.message);
        assert_eq!(dto.output_width, REGION_MAX_EDGE);
        assert_eq!(dto.output_height, 1024);
        assert!((dto.scale - (REGION_MAX_EDGE as f64 / 3000.0)).abs() < 1e-6);
        let out = image::load_from_memory(
            &base64::engine::general_purpose::STANDARD
                .decode(dto.data.as_deref().unwrap())
                .unwrap(),
        )
        .expect("decode downscaled region");
        assert_eq!(out.dimensions(), (REGION_MAX_EDGE, 1024));
        let rgb = out.to_rgb8();
        let left = rgb.get_pixel(100, 500).0;
        let right = rgb.get_pixel(1900, 500).0;
        assert!(left[1] > 150 && left[0] < 90, "left green: {left:?}");
        assert!(right[0] > 150 && right[1] < 90, "right magenta: {right:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn exif_orientation_swaps_overview_and_maps_region_coordinates() {
        let dir = temp_dir();
        // 640x400: left half red, right half blue, no orientation.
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
        // EXIF APP1 with Orientation = 6 (Rotate 90 CW).
        let mut tiff: Vec<u8> = Vec::new();
        tiff.extend_from_slice(b"II*\0");
        tiff.extend_from_slice(&8u32.to_le_bytes());
        tiff.extend_from_slice(&1u16.to_le_bytes());
        tiff.extend_from_slice(&0x0112u16.to_le_bytes());
        tiff.extend_from_slice(&3u16.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&6u16.to_le_bytes());
        tiff.extend_from_slice(&[0, 0]);
        tiff.extend_from_slice(&0u32.to_le_bytes());
        let mut payload = b"Exif\0\0".to_vec();
        payload.extend_from_slice(&tiff);
        let mut with_exif = Vec::new();
        with_exif.extend_from_slice(&raw[..2]);
        with_exif.extend_from_slice(&[0xFF, 0xE1]);
        with_exif.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
        with_exif.extend_from_slice(&payload);
        with_exif.extend_from_slice(&raw[2..]);
        let exif_path = dir.join("exif.jpg");
        std::fs::write(&exif_path, &with_exif).expect("write exif jpeg");

        let dto = overview_for_path(&exif_path, 1);
        assert_eq!(dto.status, STATUS_OK, "{:?}", dto.message);
        // Rotated 90°: 640x400 -> oriented 400x640.
        assert_eq!((dto.source_width, dto.source_height), (400, 640));
        assert_eq!((dto.width, dto.height), (400, 640));
        let out = image::load_from_memory(&decode_b64(&dto)).expect("decode overview");
        assert_eq!(out.dimensions(), (400, 640));
        let rgb = out.to_rgb8();
        let top = rgb.get_pixel(200, 40).0;
        let bottom = rgb.get_pixel(200, 600).0;
        assert!(top[0] > 150 && top[2] < 100, "top should be red: {top:?}");
        assert!(
            bottom[2] > 150 && bottom[0] < 100,
            "bottom should be blue: {bottom:?}"
        );

        // Region in oriented coordinates: top area (red).
        let reg = region_for_path(&exif_path, 1, 100, 0, 100, 100);
        assert_eq!(reg.status, STATUS_OK, "{:?}", reg.message);
        assert_eq!((reg.source_width, reg.source_height), (400, 640));
        let out = image::load_from_memory(
            &base64::engine::general_purpose::STANDARD
                .decode(reg.data.as_deref().unwrap())
                .unwrap(),
        )
        .expect("decode oriented region");
        assert_eq!(out.dimensions(), (100, 100));
        let p = out.to_rgb8().get_pixel(50, 50).0;
        assert!(
            p[0] > 170 && p[2] < 90,
            "oriented top region should be red: {p:?}"
        );

        // Reference check: image crate's own orientation transform agrees.
        let reference = {
            let reader = image::ImageReader::new(Cursor::new(with_exif.as_slice()))
                .with_guessed_format()
                .expect("guess");
            let mut dec = reader.into_decoder().expect("decoder");
            dec.orientation().expect("orientation")
        };
        assert_eq!(reference, Orientation::Rotate90);

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn reset_stream_peak() {
        STREAM_PEAK_BYTES.with(|c| c.set(0));
    }

    fn stream_peak() -> usize {
        STREAM_PEAK_BYTES.with(|c| c.get())
    }

    fn decode_region_jpeg(dto: &PreviewRegionDto) -> image::RgbImage {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(dto.data.as_deref().expect("region data"))
            .expect("base64");
        image::load_from_memory(&bytes)
            .expect("decode region jpeg")
            .to_rgb8()
    }

    fn decode_region_pixels(dto: &PreviewRegionDto) -> Vec<u8> {
        decode_region_jpeg(dto).into_raw()
    }

    fn write_checker_png(path: &Path, w: u32, h: u32, block: u32) -> std::io::Result<()> {
        let file = std::fs::File::create(path)?;
        let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), w, h);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fastest);
        encoder.set_filter(png::Filter::NoFilter);
        let mut writer = encoder.write_header()?;
        let mut stream = writer.stream_writer()?;
        let mut row = vec![0u8; w as usize];
        for y in 0..h {
            let yb = y / block;
            for (x, px) in row.iter_mut().enumerate() {
                let xb = x as u32 / block;
                *px = if (xb + yb) % 2 == 0 { 30 } else { 220 };
            }
            stream.write_all(&row)?;
        }
        stream.finish()?;
        Ok(())
    }

    /// Build a JPEG with an EXIF APP1 Orientation segment inserted after SOI.
    fn write_exif_jpeg(src: &Path, orientation: u16) -> PathBuf {
        let raw = std::fs::read(src).expect("read jpeg");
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
        let mut with_exif = Vec::new();
        with_exif.extend_from_slice(&raw[..2]);
        with_exif.extend_from_slice(&[0xFF, 0xE1]);
        with_exif.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
        with_exif.extend_from_slice(&payload);
        with_exif.extend_from_slice(&raw[2..]);
        let out = src.with_file_name(format!("exif-{}-{}.jpg", orientation, uuid::Uuid::new_v4()));
        std::fs::write(&out, &with_exif).expect("write exif jpeg");
        out
    }

    #[test]
    fn distinguishes_missing_corrupt_and_too_large() {
        let dir = temp_dir();
        let missing = overview_for_path(&dir.join("nope.jpg"), 1);
        assert_eq!(missing.status, STATUS_MISSING);
        assert!(missing.message.is_some());

        let corrupt_path = dir.join("broken.jpg");
        std::fs::write(&corrupt_path, b"not an image at all").expect("write");
        let corrupt = overview_for_path(&corrupt_path, 2);
        assert_eq!(corrupt.status, STATUS_CORRUPT, "{:?}", corrupt.message);
        let corrupt_region = region_for_path(&corrupt_path, 2, 0, 0, 10, 10);
        assert_eq!(corrupt_region.status, STATUS_CORRUPT);

        // Guard arithmetic: 100 MP limit and 300 MB decoded-byte budget.
        assert!(full_detail_budget(MAX_FULL_PIXELS, MAX_FULL_PIXELS * 3).is_ok());
        let too_many = full_detail_budget(MAX_FULL_PIXELS + 1, 1).unwrap_err();
        assert_eq!(too_many.status, STATUS_TOO_LARGE);
        let too_big = full_detail_budget(50_000_000, MAX_FULL_DECODE_BYTES + 1).unwrap_err();
        assert_eq!(too_big.status, STATUS_TOO_LARGE);
        assert!(too_big.message.contains("安全解码上限"));

        // A structurally invalid huge PNG enters the bounded scanline path and
        // fails as corrupt data (its IDAT cannot produce 20k rows) — a
        // damaged-image status, not a budget rejection.
        let huge = dir.join("huge.png");
        std::fs::write(&huge, minimal_png_header(20_000, 20_000)).expect("write png header");
        let huge_dto = overview_for_path(&huge, 3);
        assert_eq!(huge_dto.status, STATUS_CORRUPT, "{:?}", huge_dto.message);
        assert!(!huge_dto.full_detail_available);
        let huge_region = region_for_path(&huge, 3, 0, 0, 64, 64);
        assert_eq!(
            huge_region.status, STATUS_CORRUPT,
            "{:?}",
            huge_region.message
        );

        // True streaming-budget violations stay explicit `too_large`:
        // non-streamable formats, too-wide rows and >1000 MP sources.
        let (avail, reason) = detail_availability(
            MAX_FULL_PIXELS + 1,
            (MAX_FULL_PIXELS + 1) * 3,
            StreamKind::Other,
            10_000,
            10_001,
        );
        assert!(!avail);
        assert!(reason.unwrap_or_default().contains("不支持按行读取"));
        let (avail, reason) = detail_availability(
            MAX_FULL_PIXELS + 1,
            (MAX_FULL_PIXELS + 1) * 3,
            StreamKind::Png,
            3_000_000,
            40,
        );
        assert!(!avail);
        assert!(reason.unwrap_or_default().contains("单行数据"));
        let (avail, reason) = detail_availability(
            STREAM_MAX_SOURCE_PIXELS + 1,
            (STREAM_MAX_SOURCE_PIXELS + 1) * 3,
            StreamKind::Jpeg,
            40_000,
            40_001,
        );
        assert!(!avail);
        assert!(reason.unwrap_or_default().contains("1000 MP"));
        // The 180 MP baseline geometry is streamable for both formats.
        for kind in [StreamKind::Png, StreamKind::Jpeg] {
            let (avail, reason) =
                detail_availability(180_879_360, 180_879_360 * 3, kind, 16_384, 11_040);
            assert!(avail);
            assert!(reason.is_none());
        }

        // A PNG wider than the 8 MB row budget is rejected as too_large before
        // any row is decoded.
        let wide = dir.join("wide.png");
        std::fs::write(&wide, minimal_png_header(3_000_000, 40)).expect("write wide png");
        let wide_dto = overview_for_path(&wide, 4);
        assert_eq!(wide_dto.status, STATUS_TOO_LARGE, "{:?}", wide_dto.message);
        assert!(wide_dto.message.unwrap_or_default().contains("单行数据"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn raw_to_oriented_matches_apply_orientation_for_all_variants() {
        let (w, h) = (5u32, 3u32);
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
            let (oriented, ow, oh) = apply_orientation_rgb(pixels.clone(), w, h, o);
            for y in 0..h {
                for x in 0..w {
                    let (ox, oy) =
                        raw_to_oriented_cont(x as f64 + 0.5, y as f64 + 0.5, w as f64, h as f64, o);
                    let dx = ox.floor() as u32;
                    let dy = oy.floor() as u32;
                    assert!(dx < ow && dy < oh, "{o:?} ({x},{y}) -> ({dx},{dy})");
                    let si = ((y * w + x) * 3) as usize;
                    let di = ((dy * ow + dx) * 3) as usize;
                    assert_eq!(
                        &oriented[di..di + 3],
                        &pixels[si..si + 3],
                        "mapping mismatch for {o:?} at raw ({x},{y})"
                    );
                    // Round-trip through oriented_to_raw lands back on the pixel.
                    let (rx, ry) = oriented_to_raw(ox, oy, w as f64, h as f64, o);
                    assert!((rx - (x as f64 + 0.5)).abs() < 1e-9, "{o:?}");
                    assert!((ry - (y as f64 + 0.5)).abs() < 1e-9, "{o:?}");
                }
            }
        }
    }

    #[test]
    fn png_streaming_aligns_with_full_decode_and_clamps_rects() {
        let dir = temp_dir();
        let src = dir.join("pattern.png");
        // 2600x200 RGB gradient with a wide edge (>2048) to exercise scaling.
        let img = image::RgbImage::from_fn(2600, 200, |x, y| {
            image::Rgb([if x < 1300 { 20 } else { 220 }, (y % 256) as u8, 90])
        });
        img.save(&src).expect("save png");
        let guard = begin_request(None);

        // 1:1 region must be pixel-identical to the full-decode path (both
        // sample exact source pixels and encode with the same JPEG encoder).
        let rect = (37u32, 21u32, 64u32, 48u32);
        let full = region_for_path(&src, 1, rect.0, rect.1, rect.2, rect.3);
        let streamed = png_stream_region_inner(&src, 1, rect.0, rect.1, rect.2, rect.3, &guard)
            .expect("streamed region");
        assert_eq!(full.status, STATUS_OK, "{:?}", full.message);
        assert_eq!(streamed.status, STATUS_OK, "{:?}", streamed.message);
        assert_eq!(
            (streamed.x, streamed.y, streamed.width, streamed.height),
            (37, 21, 64, 48)
        );
        assert_eq!((streamed.output_width, streamed.output_height), (64, 48));
        assert_eq!((streamed.source_width, streamed.source_height), (2600, 200));
        assert_eq!(
            streamed.data, full.data,
            "1:1 streaming must match full path"
        );

        // Clamped at the right/bottom edge.
        let clamped =
            png_stream_region_inner(&src, 1, 2590, 190, 100, 100, &guard).expect("clamped region");
        assert_eq!(
            (clamped.x, clamped.y, clamped.width, clamped.height),
            (2590, 190, 10, 10)
        );
        assert_eq!((clamped.output_width, clamped.output_height), (10, 10));

        // Wide region downscales to the 2048 edge and keeps left/right colors.
        reset_stream_peak();
        let wide = png_stream_region_inner(&src, 1, 0, 0, 2600, 200, &guard).expect("wide region");
        assert_eq!((wide.output_width, wide.output_height), (2048, 158));
        assert!(wide.scale < 1.0 && wide.scale > 0.78);
        assert!(
            stream_peak() <= 4 * 1024 * 1024,
            "streaming region working set too large: {}",
            stream_peak()
        );
        let out = decode_region_jpeg(&wide);
        let left = out.get_pixel(0, 80).0;
        let right = out.get_pixel(2047, 80).0;
        assert!(left[0] < 60 && right[0] > 180, "ends: {left:?} {right:?}");

        // Streaming overview uses the same geometry as the generic path.
        reset_stream_peak();
        let ov = png_stream_overview(&src, 1, &guard).expect("stream overview");
        assert_eq!(ov.status, STATUS_OK);
        assert_eq!((ov.source_width, ov.source_height), (2600, 200));
        assert_eq!((ov.width, ov.height), (2048, 158));
        assert!(ov.full_detail_available);
        assert!(stream_peak() <= 4 * 1024 * 1024);
        let full_ov = overview_for_path(&src, 1);
        assert_eq!((full_ov.width, full_ov.height), (ov.width, ov.height));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn png_streaming_overview_interpolates_rows() {
        let dir = temp_dir();
        let src = dir.join("stripes.png");
        // 16x3000 alternating black/white rows; streaming overview downscales
        // vertically (2048 px) and must interpolate between adjacent rows.
        let img = image::RgbImage::from_fn(16, 3000, |_, y| {
            let v = if y % 2 == 0 { 20u8 } else { 230u8 };
            image::Rgb([v, v, v])
        });
        img.save(&src).expect("save png");
        let guard = begin_request(None);
        let ov = png_stream_overview(&src, 1, &guard).expect("stream overview");
        assert_eq!(ov.status, STATUS_OK);
        assert_eq!((ov.width, ov.height), (11, 2048));
        let out = image::load_from_memory(&decode_b64(&ov))
            .expect("decode overview")
            .to_rgb8();
        let mut bilinear_err = 0f64;
        let mut nearest_err = 0f64;
        for j in [10u32, 100, 500, 1000, 1500, 2000] {
            let oy = (j as f64 + 0.5) * 3000.0 / 2048.0;
            let u = (oy - 0.5).clamp(0.0, 2999.0);
            let y0 = u.floor() as u32;
            let fy = u - y0 as f64;
            let y1 = (y0 + 1).min(2999);
            let v = |y: u32| if y % 2 == 0 { 20.0 } else { 230.0 };
            let expected = v(y0) * (1.0 - fy) + v(y1) * fy;
            let got = out.get_pixel(5, j).0[0] as f64;
            bilinear_err += (got - expected).abs();
            nearest_err += (got - v(y0)).abs();
        }
        assert!(
            bilinear_err < nearest_err,
            "expected bilinear sampling (err {bilinear_err}) to beat nearest ({nearest_err})"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn adler32(data: &[u8]) -> u32 {
        let (mut a, mut b) = (1u32, 0u32);
        for &byte in data {
            a = (a + byte as u32) % 65521;
            b = (b + a) % 65521;
        }
        (b << 16) | a
    }

    /// Write an Adam7-interlaced 8-bit RGB PNG using stored (uncompressed)
    /// deflate blocks, enough to exercise the streaming interlace path.
    fn write_interlaced_png(path: &Path, w: u32, h: u32, rgb: &[u8]) {
        let passes: [(u32, u32, u32, u32); 7] = [
            (0, 8, 0, 8),
            (4, 8, 0, 8),
            (0, 4, 4, 8),
            (2, 4, 0, 4),
            (0, 2, 2, 4),
            (1, 2, 0, 2),
            (0, 1, 1, 2),
        ];
        let mut raw: Vec<u8> = Vec::new();
        for &(x_off, x_step, y_off, y_step) in &passes {
            let mut y = y_off;
            while y < h {
                raw.push(0); // filter: None
                let mut x = x_off;
                while x < w {
                    let i = ((y * w + x) * 3) as usize;
                    raw.extend_from_slice(&rgb[i..i + 3]);
                    x += x_step;
                }
                y += y_step;
            }
        }
        let mut z: Vec<u8> = vec![0x78, 0x01];
        let mut pos = 0usize;
        while pos < raw.len() {
            let n = (raw.len() - pos).min(65535);
            let last = pos + n == raw.len();
            z.push(if last { 1 } else { 0 });
            z.extend_from_slice(&(n as u16).to_le_bytes());
            z.extend_from_slice(&(!(n as u16)).to_le_bytes());
            z.extend_from_slice(&raw[pos..pos + n]);
            pos += n;
        }
        z.extend_from_slice(&adler32(&raw).to_be_bytes());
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
        ihdr.extend_from_slice(&[8, 2, 0, 0, 1]); // 8-bit RGB, interlaced
        push_chunk(b"IHDR", &ihdr);
        push_chunk(b"IDAT", &z);
        push_chunk(b"IEND", &[]);
        std::fs::write(path, out).expect("write interlaced png");
    }

    #[test]
    fn interlaced_png_streaming_matches_full_decode() {
        let dir = temp_dir();
        let src = dir.join("interlaced.png");
        let (w, h) = (8u32, 8u32);
        let rgb: Vec<u8> = (0..(w * h) as usize)
            .flat_map(|i| {
                let x = (i as u32) % w;
                let y = (i as u32) / w;
                [(x * 30) as u8, (y * 30) as u8, ((x + y) * 15) as u8]
            })
            .collect();
        write_interlaced_png(&src, w, h, &rgb);
        // The generic decoder confirms the fixture is a valid interlaced PNG.
        let full = region_for_path(&src, 1, 0, 0, w, h);
        assert_eq!(full.status, STATUS_OK, "{:?}", full.message);

        let guard = begin_request(None);
        let streamed = png_stream_region_inner(&src, 1, 0, 0, w, h, &guard)
            .expect("streamed interlaced region");
        assert_eq!(streamed.status, STATUS_OK, "{:?}", streamed.message);
        assert_eq!((streamed.output_width, streamed.output_height), (w, h));
        let got = decode_region_jpeg(&streamed);
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 3) as usize;
                let expect = [rgb[i], rgb[i + 1], rgb[i + 2]];
                let p = got.get_pixel(x, y).0;
                for c in 0..3 {
                    assert!(
                        (p[c] as i32 - expect[c] as i32).abs() <= 12,
                        "interlaced pixel ({x},{y}) c{c}: got {p:?}, expected {expect:?}"
                    );
                }
            }
        }
        let full_rgb = decode_region_jpeg(&full);
        for y in 0..h {
            for x in 0..w {
                let a = got.get_pixel(x, y).0;
                let b = full_rgb.get_pixel(x, y).0;
                for c in 0..3 {
                    assert!((a[c] as i32 - b[c] as i32).abs() <= 4);
                }
            }
        }
        let ov = png_stream_overview(&src, 1, &guard).expect("interlaced overview");
        assert_eq!(ov.status, STATUS_OK);
        assert_eq!((ov.width, ov.height), (w, h));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn png_streaming_handles_rgba_and_palette_expansion() {
        let dir = temp_dir();
        // RGBA with transparent left half and opaque red right half.
        let rgba = dir.join("alpha.png");
        let img = image::RgbaImage::from_fn(32, 16, |x, _| {
            if x < 16 {
                image::Rgba([0, 0, 0, 0])
            } else {
                image::Rgba([220, 20, 20, 255])
            }
        });
        img.save(&rgba).expect("save rgba");
        let guard = begin_request(None);
        let dto = png_stream_region_inner(&rgba, 1, 0, 0, 32, 16, &guard).expect("rgba stream");
        assert_eq!(dto.status, STATUS_OK, "{:?}", dto.message);
        let out = decode_region_jpeg(&dto);
        let left = out.get_pixel(4, 8).0;
        let right = out.get_pixel(28, 8).0;
        assert!(
            left[0] > 230 && left[1] > 230 && left[2] > 230,
            "alpha over white: {left:?}"
        );
        assert!(right[0] > 180 && right[2] < 80, "opaque red: {right:?}");

        // Palette PNG expands to RGB in streaming mode.
        let pal = dir.join("palette.png");
        {
            let file = std::fs::File::create(&pal).expect("create pal");
            let mut enc = png::Encoder::new(std::io::BufWriter::new(file), 16, 8);
            enc.set_color(png::ColorType::Indexed);
            enc.set_depth(png::BitDepth::Eight);
            enc.set_palette(vec![10, 200, 10, 200, 10, 200]);
            let mut wtr = enc.write_header().expect("header");
            let mut data = vec![0u8; 16 * 8];
            for y in 0..8 {
                for x in 0..16 {
                    data[y * 16 + x] = if x < 8 { 0 } else { 1 };
                }
            }
            wtr.write_image_data(&data).expect("write");
        }
        let dto = png_stream_region_inner(&pal, 1, 0, 0, 16, 8, &guard).expect("palette stream");
        assert_eq!(dto.status, STATUS_OK, "{:?}", dto.message);
        let out = decode_region_jpeg(&dto);
        let left = out.get_pixel(2, 4).0;
        let right = out.get_pixel(12, 4).0;
        assert!(left[1] > 150 && left[0] < 90, "palette green: {left:?}");
        assert!(
            right[0] > 150 && right[1] < 90,
            "palette magenta: {right:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn jpeg_streaming_aligns_with_full_decode_and_orientation() {
        let dir = temp_dir();
        let src = dir.join("quad.jpg");
        // 640x400: left red, right blue, top half slightly darker for alignment.
        let img = image::RgbImage::from_fn(640, 400, |x, _| {
            if x < 320 {
                image::Rgb([230, 30, 30])
            } else {
                image::Rgb([30, 30, 230])
            }
        });
        img.save(&src).expect("save jpeg");
        let guard = begin_request(None);

        // 1:1 region inside the red half: streaming and full decode agree.
        let full = region_for_path(&src, 1, 100, 80, 64, 48);
        let streamed = jpeg_stream_region_inner(&src, 1, 100, 80, 64, 48, &guard)
            .expect("streamed jpeg region");
        assert_eq!(full.status, STATUS_OK, "{:?}", full.message);
        assert_eq!(streamed.status, STATUS_OK, "{:?}", streamed.message);
        assert_eq!(
            (streamed.x, streamed.y, streamed.width, streamed.height),
            (100, 80, 64, 48)
        );
        assert_eq!((streamed.output_width, streamed.output_height), (64, 48));
        assert_eq!((streamed.source_width, streamed.source_height), (640, 400));
        let a = decode_region_pixels(&full);
        let b = decode_region_pixels(&streamed);
        assert_eq!(a.len(), b.len());
        for (i, (p, q)) in a.iter().zip(b.iter()).enumerate() {
            assert!(
                (*p as i32 - *q as i32).abs() <= 8,
                "pixel byte {i} differs: full={p} streamed={q}"
            );
        }
        let red = decode_region_jpeg(&streamed).get_pixel(10, 10).0;
        assert!(red[0] > 170 && red[2] < 90, "expected red, got {red:?}");

        // Streaming overview matches the full-decode overview dimensions.
        reset_stream_peak();
        let ov = jpeg_stream_overview(&src, 1, &guard).expect("stream overview");
        assert_eq!(ov.status, STATUS_OK);
        assert_eq!((ov.source_width, ov.source_height), (640, 400));
        assert_eq!((ov.width, ov.height), (640, 400));
        assert!(stream_peak() <= 4 * 1024 * 1024);

        // EXIF Rotate 90: oriented coordinates (400x640) transpose the raw
        // rows; the top region must sample the raw red half.
        let exif = write_exif_jpeg(&src, 6);
        let full_rot = region_for_path(&exif, 1, 80, 20, 80, 60);
        let stream_rot = jpeg_stream_region_inner(&exif, 1, 80, 20, 80, 60, &guard)
            .expect("streamed rotated region");
        assert_eq!(full_rot.status, STATUS_OK, "{:?}", full_rot.message);
        assert_eq!(stream_rot.status, STATUS_OK, "{:?}", stream_rot.message);
        assert_eq!(
            (stream_rot.source_width, stream_rot.source_height),
            (400, 640)
        );
        assert_eq!(
            (
                stream_rot.x,
                stream_rot.y,
                stream_rot.width,
                stream_rot.height
            ),
            (80, 20, 80, 60)
        );
        let rot_px = decode_region_jpeg(&stream_rot).get_pixel(40, 30).0;
        assert!(
            rot_px[0] > 160 && rot_px[2] < 100,
            "top should be red: {rot_px:?}"
        );
        let full_px = decode_region_jpeg(&full_rot).get_pixel(40, 30).0;
        assert!(
            (rot_px[0] as i32 - full_px[0] as i32).abs() <= 10
                && (rot_px[2] as i32 - full_px[2] as i32).abs() <= 10,
            "streamed vs full oriented pixels differ: {rot_px:?} vs {full_px:?}"
        );
        // Bottom oriented region samples the raw blue half.
        let bottom = jpeg_stream_region_inner(&exif, 1, 80, 560, 80, 60, &guard)
            .expect("streamed bottom region");
        let bot_px = decode_region_jpeg(&bottom).get_pixel(40, 30).0;
        assert!(
            bot_px[2] > 150 && bot_px[0] < 100,
            "bottom should be blue: {bot_px:?}"
        );

        // Streaming overview for the rotated JPEG reports swapped dimensions.
        let rot_ov = jpeg_stream_overview(&exif, 1, &guard).expect("stream rotated overview");
        assert_eq!((rot_ov.source_width, rot_ov.source_height), (400, 640));
        assert_eq!((rot_ov.width, rot_ov.height), (400, 640));
        let out = image::load_from_memory(&decode_b64(&rot_ov)).expect("decode rotated overview");
        let rgb = out.to_rgb8();
        assert!(rgb.get_pixel(200, 30).0[0] > 150, "top red");
        assert!(rgb.get_pixel(200, 600).0[2] > 150, "bottom blue");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn oversized_png_streams_overview_region_and_cancels_cleanly() {
        let dir = temp_dir();
        let src = dir.join("oversized.png");
        // 11000x9200 = 101.2 MP: above the 100 MP full-decode guard, so this
        // exercises the bounded scanline route end to end.
        let (w, h) = (11_000u32, 9_200u32);
        write_checker_png(&src, w, h, 64).expect("write oversized png");

        // Overview: fit-to-window works and stays within a bounded working set.
        reset_stream_peak();
        let ov = overview_for_path(&src, 9);
        assert_eq!(ov.status, STATUS_OK, "{:?}", ov.message);
        assert_eq!((ov.source_width, ov.source_height), (w, h));
        assert_eq!((ov.width, ov.height), (2048, 1713));
        assert!(ov.full_detail_available);
        let out = image::load_from_memory(&decode_b64(&ov)).expect("decode overview");
        assert_eq!(out.dimensions(), (2048, 1713));
        assert!(
            stream_peak() <= 12 * 1024 * 1024,
            "overview working set too large: {}",
            stream_peak()
        );

        // Region near the top: true 1:1 pixels from the known checkerboard.
        // (x=100,y=100) is inside the white (220) 64px block at block (1,1).
        reset_stream_peak();
        let reg = region_for_path(&src, 9, 100, 100, 64, 48);
        assert_eq!(reg.status, STATUS_OK, "{:?}", reg.message);
        assert_eq!((reg.x, reg.y, reg.width, reg.height), (100, 100, 64, 48));
        assert_eq!((reg.output_width, reg.output_height), (64, 48));
        assert!((reg.scale - 1.0).abs() < 1e-9);
        assert_eq!((reg.source_width, reg.source_height), (w, h));
        let rgb = decode_region_jpeg(&reg);
        let px = rgb.get_pixel(32, 24).0;
        assert!(
            (px[0] as i32 - 220).abs() < 25 && px[0] == px[1] && px[1] == px[2],
            "expected white checker cell, got {px:?}"
        );
        assert!(
            stream_peak() <= 4 * 1024 * 1024,
            "region working set too large: {}",
            stream_peak()
        );

        // Region in a dark cell further right confirms coordinate alignment.
        let reg2 = region_for_path(&src, 9, 228, 100, 64, 48);
        assert_eq!(reg2.status, STATUS_OK);
        let px2 = decode_region_jpeg(&reg2).get_pixel(10, 10).0;
        assert!(
            (px2[0] as i32 - 30).abs() < 25,
            "expected dark cell, got {px2:?}"
        );

        // A pre-cancelled token never starts decoding.
        cancel_request("pre-cancel-test");
        let cancelled = overview_for_path_with(&src, 9, Some("pre-cancel-test"));
        assert_eq!(cancelled.status, STATUS_CANCELLED);

        // Cancelling a running large decode releases the gate promptly so a
        // new image started immediately afterwards is not blocked behind the
        // abandoned request.
        // Fresh copy so the overview cache cannot satisfy the request before
        // the cancellation arrives.
        let uncached = dir.join("oversized-uncached.png");
        std::fs::copy(&src, &uncached).expect("copy oversized png");
        let src_clone = uncached.clone();
        let handle = std::thread::spawn(move || {
            overview_for_path_with(&src_clone, 9, Some("cancel-running-test"))
        });
        std::thread::sleep(Duration::from_millis(5));
        cancel_request("cancel-running-test");

        let small = dir.join("small.png");
        image::RgbImage::from_pixel(64, 48, image::Rgb([10, 20, 30]))
            .save(&small)
            .expect("save small");
        let started = std::time::Instant::now();
        let next = overview_for_path_with(&small, 10, Some("after-cancel-test"));
        let next_elapsed = started.elapsed();
        assert_eq!(next.status, STATUS_OK, "{:?}", next.message);
        assert!(
            next_elapsed < Duration::from_secs(3),
            "new overview was blocked by abandoned decode: {next_elapsed:?}"
        );
        let first = handle.join().expect("join cancelled overview");
        eprintln!(
            "[preview-test] png cancel: new overview {:?}, old status {}",
            next_elapsed, first.status
        );
        assert!(
            first.status == STATUS_CANCELLED || first.status == STATUS_OK,
            "unexpected status: {:?}",
            first.status
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn maybe_dump_overview(name: &str, dto: &PreviewOverviewDto) {
        let Ok(dir) = std::env::var("AIMP_PREVIEW_PROBE_DIR") else {
            return;
        };
        let dir = PathBuf::from(dir);
        let _ = std::fs::create_dir_all(&dir);
        if let Some(data) = &dto.data {
            if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data) {
                let _ = std::fs::write(dir.join(format!("{name}.jpg")), bytes);
                let _ = std::fs::write(
                    dir.join(format!("{name}.json")),
                    format!(
                        "{{\"width\":{},\"height\":{},\"source_width\":{},\"source_height\":{}}}",
                        dto.width, dto.height, dto.source_width, dto.source_height
                    ),
                );
            }
        }
    }

    /// When AIMP_PREVIEW_PROBE_DIR is set, dump ROI JPEGs for the external
    /// pixel-consistency check (never prints image content).
    fn maybe_dump_probe(name: &str, dto: &PreviewRegionDto) {
        let Ok(dir) = std::env::var("AIMP_PREVIEW_PROBE_DIR") else {
            return;
        };
        let dir = PathBuf::from(dir);
        let _ = std::fs::create_dir_all(&dir);
        if let Some(data) = &dto.data {
            if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data) {
                let _ = std::fs::write(dir.join(format!("{name}.jpg")), bytes);
                let _ = std::fs::write(
                    dir.join(format!("{name}.json")),
                    format!(
                        "{{\"x\":{},\"y\":{},\"width\":{},\"height\":{},\"output_width\":{},\"output_height\":{},\"scale\":{},\"source_width\":{},\"source_height\":{}}}",
                        dto.x, dto.y, dto.width, dto.height, dto.output_width, dto.output_height, dto.scale, dto.source_width, dto.source_height
                    ),
                );
            }
        }
    }

    fn fixture_large_png() -> Option<PathBuf> {
        std::env::var_os("AIMP_TEST_PNG")
            .map(PathBuf::from)
            .filter(|p| p.is_file())
    }

    fn fixture_large_jpeg() -> Option<PathBuf> {
        std::env::var_os("AIMP_TEST_JPEG")
            .map(PathBuf::from)
            .filter(|p| p.is_file())
    }

    #[test]
    #[ignore = "requires opt-in large synthetic fixture"]
    fn large_png_fixture_overview_region_memory_and_cancel() {
        let Some(src) = fixture_large_png() else {
            return;
        };
        // 16384x11040 = 180,879,360 px grayscale PNG.
        reset_stream_peak();
        let ov = overview_for_path(&src, 89);
        maybe_dump_overview("png-overview", &ov);
        assert_eq!(ov.status, STATUS_OK, "{:?}", ov.message);
        assert_eq!((ov.source_width, ov.source_height), (16384, 11040));
        assert_eq!((ov.width, ov.height), (2048, 1380));
        assert!(ov.full_detail_available);
        let out = image::load_from_memory(&decode_b64(&ov)).expect("decode overview");
        assert_eq!(out.dimensions(), (2048, 1380));
        assert!(
            stream_peak() <= 16 * 1024 * 1024,
            "large png overview working set: {}",
            stream_peak()
        );

        reset_stream_peak();
        let reg = region_for_path(&src, 89, 4096, 2048, 512, 384);
        maybe_dump_probe("png-roi-mid", &reg);
        assert_eq!(reg.status, STATUS_OK, "{:?}", reg.message);
        assert_eq!(
            (reg.x, reg.y, reg.width, reg.height),
            (4096, 2048, 512, 384)
        );
        assert_eq!((reg.output_width, reg.output_height), (512, 384));
        assert_eq!((reg.source_width, reg.source_height), (16384, 11040));
        assert!((reg.scale - 1.0).abs() < 1e-9);
        assert!(
            stream_peak() <= 4 * 1024 * 1024,
            "large png region working set: {}",
            stream_peak()
        );

        // Bottom-right corner: streaming must decode through to the last rows.
        let corner = region_for_path(&src, 89, 16320, 11000, 64, 40);
        maybe_dump_probe("png-roi-corner", &corner);
        assert_eq!(corner.status, STATUS_OK, "{:?}", corner.message);
        assert_eq!((corner.output_width, corner.output_height), (64, 40));
        assert_eq!((corner.source_width, corner.source_height), (16384, 11040));

        // Wide region downscales to the 2048 edge within the memory budget.
        reset_stream_peak();
        let big = region_for_path(&src, 89, 0, 0, 4096, 2048);
        assert_eq!(big.status, STATUS_OK, "{:?}", big.message);
        assert_eq!((big.output_width, big.output_height), (2048, 1024));
        assert!(
            stream_peak() <= 16 * 1024 * 1024,
            "large png wide region working set: {}",
            stream_peak()
        );
    }

    #[test]
    #[ignore = "requires opt-in large synthetic fixture"]
    fn large_jpeg_fixture_overview_region_memory_and_cancel() {
        let Some(src) = fixture_large_jpeg() else {
            return;
        };
        // 10240x17664 = 180,879,360 px baseline JPEG.
        let ov = overview_for_path(&src, 89);
        maybe_dump_overview("jpeg-overview", &ov);
        assert_eq!(ov.status, STATUS_OK, "{:?}", ov.message);
        assert_eq!((ov.source_width, ov.source_height), (10240, 17664));
        assert!(ov.height <= OVERVIEW_MAX_EDGE && ov.width <= OVERVIEW_MAX_EDGE);
        assert!(ov.full_detail_available);
        let out = image::load_from_memory(&decode_b64(&ov)).expect("decode overview");
        assert_eq!(out.dimensions(), (ov.width, ov.height));

        // Streaming overview fallback path also stays bounded.
        reset_stream_peak();
        let guard = begin_request(None);
        let stream_ov = jpeg_stream_overview(&src, 89, &guard).expect("stream overview");
        assert_eq!(stream_ov.status, STATUS_OK);
        assert_eq!(
            (stream_ov.source_width, stream_ov.source_height),
            (10240, 17664)
        );
        assert!(
            stream_peak() <= 16 * 1024 * 1024,
            "large jpeg stream overview working set: {}",
            stream_peak()
        );

        reset_stream_peak();
        let reg = region_for_path(&src, 89, 4096, 8192, 512, 384);
        maybe_dump_probe("jpeg-roi-mid", &reg);
        assert_eq!(reg.status, STATUS_OK, "{:?}", reg.message);
        assert_eq!(
            (reg.x, reg.y, reg.width, reg.height),
            (4096, 8192, 512, 384)
        );
        assert_eq!((reg.output_width, reg.output_height), (512, 384));
        assert_eq!((reg.source_width, reg.source_height), (10240, 17664));
        assert!((reg.scale - 1.0).abs() < 1e-9);
        assert!(
            stream_peak() <= 8 * 1024 * 1024,
            "large jpeg region working set: {}",
            stream_peak()
        );

        let corner = region_for_path(&src, 89, 9500, 17000, 256, 256);
        maybe_dump_probe("jpeg-roi-corner", &corner);
        assert_eq!(corner.status, STATUS_OK, "{:?}", corner.message);

        // Cancelling a bottom-row region stops early and does not block the
        // next image.
        let src_clone = src.clone();
        let handle = std::thread::spawn(move || {
            region_for_path_with(
                &src_clone,
                89,
                4096,
                17000,
                512,
                384,
                Some("cancel-large-jpeg"),
            )
        });
        std::thread::sleep(Duration::from_millis(20));
        let cancel_at = std::time::Instant::now();
        cancel_request("cancel-large-jpeg");
        let first = handle.join().expect("join region");
        eprintln!(
            "[preview-test] jpeg cancel: next after cancel {:?}, old status {}",
            cancel_at.elapsed(),
            first.status
        );
        assert!(
            first.status == STATUS_CANCELLED || first.status == STATUS_OK,
            "unexpected status: {:?}",
            first.status
        );
        assert!(
            cancel_at.elapsed() < Duration::from_secs(10),
            "jpeg cancel took {:?}",
            cancel_at.elapsed()
        );
        let small = temp_dir().join("small.png");
        image::RgbImage::from_pixel(32, 32, image::Rgb([1, 2, 3]))
            .save(&small)
            .expect("save small");
        let started = std::time::Instant::now();
        let next = overview_for_path_with(&small, 1, Some("after-large-jpeg"));
        assert_eq!(next.status, STATUS_OK);
        assert!(started.elapsed() < Duration::from_secs(5));
        let _ = std::fs::remove_dir_all(small.parent().unwrap());
    }

    #[test]
    fn truncated_jpeg_is_reported_corrupt_for_overview_and_region() {
        let dir = temp_dir();
        let full = dir.join("full.jpg");
        image::RgbImage::from_fn(640, 480, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, 80])
        })
        .save(&full)
        .expect("save jpeg");
        let bytes = std::fs::read(&full).expect("read jpeg");
        let ok = overview_for_path(&full, 1);
        assert_eq!(ok.status, STATUS_OK, "{:?}", ok.message);

        let truncated = dir.join("truncated.jpg");
        std::fs::write(&truncated, &bytes[..bytes.len() * 2 / 3]).expect("write truncated");
        let ov = overview_for_path(&truncated, 2);
        assert_eq!(ov.status, STATUS_CORRUPT, "{:?}", ov.message);
        assert!(ov.data.is_none());
        let reg = region_for_path(&truncated, 2, 0, 0, 32, 32);
        assert_eq!(reg.status, STATUS_CORRUPT, "{:?}", reg.message);
        assert!(reg.data.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_region_requests_return_error_status() {
        let dir = temp_dir();
        let src = dir.join("small.png");
        image::RgbImage::from_pixel(10, 10, image::Rgb([1, 2, 3]))
            .save(&src)
            .expect("save");
        let zero = region_for_path(&src, 1, 0, 0, 0, 5);
        assert_ne!(zero.status, STATUS_OK);
        let outside = region_for_path(&src, 1, 10, 0, 5, 5);
        assert_ne!(outside.status, STATUS_OK);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Minimal PNG with a valid header chunk, a tiny IDAT and IEND: enough for
    /// the decoder to report dimensions before any pixel allocation.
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
        ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8-bit RGB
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
}
