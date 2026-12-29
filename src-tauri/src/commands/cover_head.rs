//! Automatic cover head framing service (supplement S1, item ⑥).
//!
//! Read-only command `cover_head_box(name, coverHash)`:
//!  - resolves the character cover asset inside the ACTIVE library root
//!    (never trusts a frontend path) and verifies its content hash matches the
//!    requested cover hash (so an old result can never apply to a new cover);
//!  - runs the existing local detector via the sidecar `cover_head_box`
//!    command with the backend-resolved detector file;
//!  - applies the conservative reliability gate + headroom geometry in Rust
//!    (`core::cover_head`), returning normalized geometry only;
//!  - caches non-sensitive geometry in memory keyed by
//!    `(root_id, detector_key, content_hash)` with negative caching for
//!    missing models / errors. No DB rows, files, embeddings or image copies
//!    are written, and no raw image path or feature is returned.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};

use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use serde_json::Value;
use tauri::State;

use crate::commands::ai::{cover_detector_info, sidecar_cover_head_box, CoverDetectorChoice};
use crate::core::ai::sidecar_error_code;
use crate::core::cover_head::{
    compute_auto_framing, evaluate_reliability, AutoFraming, FaceBox, LOW_CONF, PORTRAIT_ASPECT,
    RELIABLE_CONF, SQUARE_ASPECT,
};
use crate::error::AppError;
use crate::AppState;

const ACTIVE_ROOT_SQL: &str =
    "COALESCE((SELECT id FROM roots WHERE enabled = 1 ORDER BY id ASC LIMIT 1), -1)";
const CACHE_CAP: usize = 512;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AutoFramingDto {
    pub x: f64,
    pub y: f64,
    pub zoom: f64,
    pub head_box: [f64; 4],
    pub top_margin_ratio: f64,
    pub bottom_margin_ratio: f64,
    pub left_margin_ratio: f64,
    pub right_margin_ratio: f64,
}

impl From<AutoFraming> for AutoFramingDto {
    fn from(f: AutoFraming) -> Self {
        let r = |v: f64| (v * 1_000_000.0).round() / 1_000_000.0;
        Self {
            x: r(f.x),
            y: r(f.y),
            zoom: r(f.zoom),
            head_box: [
                r(f.head_box[0]),
                r(f.head_box[1]),
                r(f.head_box[2]),
                r(f.head_box[3]),
            ],
            top_margin_ratio: r(f.top_margin_ratio),
            bottom_margin_ratio: r(f.bottom_margin_ratio),
            left_margin_ratio: r(f.left_margin_ratio),
            right_margin_ratio: r(f.right_margin_ratio),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct CoverHeadResult {
    pub reliable: bool,
    pub status: String,
    pub reason_code: String,
    pub reason: String,
    pub face_count: u32,
    pub low_face_count: u32,
    pub best_box: Option<[f64; 4]>,
    pub confidence: Option<f64>,
    pub image_width: u32,
    pub image_height: u32,
    pub auto_portrait: Option<AutoFramingDto>,
    pub auto_square: Option<AutoFramingDto>,
    pub cached: bool,
}

impl CoverHeadResult {
    fn degraded(status: &str, reason_code: &str, reason: &str) -> Self {
        Self {
            reliable: false,
            status: status.to_string(),
            reason_code: reason_code.to_string(),
            reason: reason.to_string(),
            face_count: 0,
            low_face_count: 0,
            best_box: None,
            confidence: None,
            image_width: 0,
            image_height: 0,
            auto_portrait: None,
            auto_square: None,
            cached: false,
        }
    }
}

/* ---------------- in-memory geometry cache ---------------- */

struct CacheState {
    map: HashMap<String, CoverHeadResult>,
    order: VecDeque<String>,
}

static CACHE: OnceLock<Mutex<CacheState>> = OnceLock::new();

fn cache_cell() -> &'static Mutex<CacheState> {
    CACHE.get_or_init(|| {
        Mutex::new(CacheState {
            map: HashMap::new(),
            order: VecDeque::new(),
        })
    })
}

fn cache_key(root_id: i64, detector_key: &str, content_hash: &str) -> String {
    format!("{root_id}|{detector_key}|{content_hash}")
}

fn cache_get(key: &str) -> Option<CoverHeadResult> {
    let cell = cache_cell();
    let guard = cell.lock().ok()?;
    let mut hit = guard.map.get(key).cloned()?;
    hit.cached = true;
    Some(hit)
}

fn cache_put(key: String, result: CoverHeadResult) {
    let cell = cache_cell();
    let Ok(mut guard) = cell.lock() else {
        return;
    };
    let existed = guard.map.contains_key(&key);
    if !existed {
        while guard.map.len() >= CACHE_CAP {
            let Some(old) = guard.order.pop_front() else {
                break;
            };
            guard.map.remove(&old);
        }
        guard.order.push_back(key.clone());
    }
    guard.map.insert(key, result);
}

/* ---------------- active-library cover lookup ---------------- */

#[derive(Debug, Clone)]
enum AssetLookup {
    Found {
        root_id: i64,
        path: String,
        content_hash: String,
    },
    CoverChanged,
    Missing,
}

fn lookup_cover_asset(
    conn: &Connection,
    name: &str,
    cover_hash: &str,
) -> Result<AssetLookup, String> {
    let root_id: i64 = conn
        .query_row(&format!("SELECT {ACTIVE_ROOT_SQL}"), [], |r| {
            r.get::<_, i64>(0)
        })
        .map_err(|e| e.to_string())?;
    if root_id < 0 {
        return Ok(AssetLookup::Missing);
    }
    if cover_hash.trim().is_empty() {
        return Ok(AssetLookup::CoverChanged);
    }
    let pinned: Option<(String, String)> = conn
        .query_row(
            "SELECT a.path, COALESCE(a.content_hash, '')
             FROM characters c
             JOIN assets a ON a.id = c.cover_asset_id AND a.root_id = c.root_id
             WHERE c.root_id = ?1 AND c.name = ?2
               AND a.status = 'active' AND a.folder = c.name",
            rusqlite::params![root_id, name],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let row = match pinned {
        Some(row) => Some(row),
        None => conn
            .query_row(
                "SELECT path, COALESCE(content_hash, '')
                 FROM assets
                 WHERE root_id = ?1 AND folder = ?2 AND status = 'active'
                 ORDER BY filename ASC, id ASC LIMIT 1",
                rusqlite::params![root_id, name],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?,
    };
    match row {
        None => Ok(AssetLookup::Missing),
        Some((path, hash)) => {
            if hash != cover_hash {
                return Ok(AssetLookup::CoverChanged);
            }
            Ok(AssetLookup::Found {
                root_id,
                path,
                content_hash: hash,
            })
        }
    }
}

/* ---------------- response parsing / geometry ---------------- */

fn parse_sidecar_result(raw: &Value) -> Result<CoverHeadResult, String> {
    let status = raw
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("error")
        .to_string();
    let width = raw
        .get("width")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(u32::MAX as u64) as u32;
    let height = raw
        .get("height")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(u32::MAX as u64) as u32;
    let face_count = raw
        .get("face_count")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(u32::MAX as u64) as u32;
    let low_face_count = raw
        .get("low_face_count")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(u32::MAX as u64) as u32;
    let unmatched_low_count = raw
        .get("unmatched_low_count")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(u32::MAX as u64) as u32;
    let confidence = raw.get("confidence").and_then(Value::as_f64);
    let best_box = raw.get("best_box").and_then(Value::as_array).and_then(|a| {
        if a.len() != 4 {
            return None;
        }
        let vals: Vec<f64> = a.iter().filter_map(Value::as_f64).collect();
        (vals.len() == 4).then(|| FaceBox::from_array([vals[0], vals[1], vals[2], vals[3]]))
    });
    let rel = evaluate_reliability(
        face_count as usize,
        low_face_count as usize,
        unmatched_low_count as usize,
        confidence,
        best_box.as_ref(),
        width,
        height,
    );
    let mut reliable = rel.reliable;
    let mut reason_code = rel.reason_code.to_string();
    let mut reason = rel.reason;
    let mut auto_portrait = None;
    let mut auto_square = None;
    if reliable {
        let face = best_box.expect("reliable requires a box");
        let p = compute_auto_framing(&face, width as f64, height as f64, PORTRAIT_ASPECT);
        let s = compute_auto_framing(&face, width as f64, height as f64, SQUARE_ASPECT);
        if p.is_none() && s.is_none() {
            reliable = false;
            reason_code = "geometry_fallback".into();
            reason = "头部安全区无法在允许缩放下留出头顶空间，按完整显示处理".into();
        } else {
            auto_portrait = p.map(AutoFramingDto::from);
            auto_square = s.map(AutoFramingDto::from);
        }
    }
    Ok(CoverHeadResult {
        reliable,
        status,
        reason_code,
        reason,
        face_count,
        low_face_count,
        best_box: best_box.map(FaceBox::to_array),
        confidence,
        image_width: width,
        image_height: height,
        auto_portrait,
        auto_square,
        cached: false,
    })
}

fn error_result(err: &str) -> CoverHeadResult {
    use crate::core::ai::{ERR_IMAGE_DECODE, ERR_IMAGE_MISSING, ERR_IMAGE_TOO_LARGE};
    match sidecar_error_code(err) {
        Some(ERR_IMAGE_MISSING) => CoverHeadResult::degraded(
            "decode_failed",
            "image_missing",
            "封面图片不存在或无法读取，按完整显示处理",
        ),
        Some(ERR_IMAGE_TOO_LARGE) => CoverHeadResult::degraded(
            "decode_failed",
            "image_too_large",
            "封面图片尺寸过大，按完整显示处理",
        ),
        Some(ERR_IMAGE_DECODE) => CoverHeadResult::degraded(
            "decode_failed",
            "image_decode_error",
            "封面图片无法解码，按完整显示处理",
        ),
        _ if err.contains("超时") => {
            CoverHeadResult::degraded("timeout", "sidecar_timeout", "本地检测超时，按完整显示处理")
        }
        _ => CoverHeadResult::degraded(
            "error",
            "detector_error",
            "本地人脸检测暂不可用，按完整显示处理",
        ),
    }
}

/// Pure service core: cache + detector invocation from an already-resolved
/// active-library cover lookup. Split out from the DB lookup so unit tests can
/// exercise the reliability/degrade/cache logic without mounting Tauri state.
fn compute_cover_head_resolved<F>(
    lookup: Result<AssetLookup, String>,
    detector: &CoverDetectorChoice,
    detector_fn: F,
) -> CoverHeadResult
where
    F: FnOnce(&str, &str) -> Result<Value, String>,
{
    let lookup = match lookup {
        Ok(v) => v,
        Err(_) => {
            return CoverHeadResult::degraded(
                "asset_missing",
                "lookup_failed",
                "无法读取当前图库封面，按完整显示处理",
            );
        }
    };
    let (root_id, path, content_hash) = match lookup {
        AssetLookup::Found {
            root_id,
            path,
            content_hash,
        } => (root_id, path, content_hash),
        AssetLookup::CoverChanged => {
            return CoverHeadResult::degraded(
                "cover_changed",
                "cover_changed",
                "封面已更换，按完整显示处理",
            );
        }
        AssetLookup::Missing => {
            return CoverHeadResult::degraded(
                "asset_missing",
                "asset_missing",
                "当前图库未找到该人物封面",
            );
        }
    };
    let key = cache_key(root_id, &detector.key, &content_hash);
    if let Some(hit) = cache_get(&key) {
        return hit;
    }
    let result = match &detector.path {
        None => CoverHeadResult::degraded(
            "model_unavailable",
            "model_unavailable",
            "本地人脸模型不可用，按完整显示处理",
        ),
        Some(detector_path) => {
            let det_str = detector_path.to_string_lossy().to_string();
            match detector_fn(&path, &det_str) {
                Err(err) => error_result(&err),
                Ok(raw) => parse_sidecar_result(&raw).unwrap_or_else(|_| {
                    CoverHeadResult::degraded(
                        "error",
                        "invalid_result",
                        "检测结果格式无效，按完整显示处理",
                    )
                }),
            }
        }
    };
    cache_put(key, result.clone());
    result
}

pub(crate) fn compute_cover_head_core<F>(
    state: &AppState,
    name: &str,
    cover_hash: &str,
    detector: &CoverDetectorChoice,
    detector_fn: F,
) -> CoverHeadResult
where
    F: FnOnce(&str, &str) -> Result<Value, String>,
{
    let lookup = state
        .readers
        .with(|conn| lookup_cover_asset(conn, name, cover_hash).map_err(AppError::Other))
        .map_err(|e| e.to_string());
    compute_cover_head_resolved(lookup, detector, detector_fn)
}

pub(crate) fn compute_cover_head(
    state: &AppState,
    name: &str,
    cover_hash: &str,
) -> CoverHeadResult {
    let detector = cover_detector_info(state).unwrap_or_else(|_| CoverDetectorChoice {
        key: "cover-head-v1:unavailable:error".to_string(),
        path: None,
    });
    compute_cover_head_core(state, name, cover_hash, &detector, |path, det| {
        sidecar_cover_head_box(state, path, det)
    })
}

/// Read-only IPC command: automatic head framing geometry for one cover.
/// Never returns an error to the UI (degradation is expressed in the result).
#[tauri::command]
pub async fn cover_head_box(
    state: State<'_, AppState>,
    name: String,
    cover_hash: String,
) -> Result<CoverHeadResult, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || Ok(compute_cover_head(&st, &name, &cover_hash)))
        .await
        .map_err(|e| e.to_string())?
}

/// Test/diagnostic constants mirrored from the sidecar (kept public within the
/// crate so tests can assert thresholds in one place).
#[allow(dead_code)]
pub(crate) const MIRRORED_DETECT_CONF: f64 = crate::core::cover_head::DETECT_CONF;
#[allow(dead_code)]
pub(crate) const MIRRORED_RELIABLE_CONF: f64 = RELIABLE_CONF;
#[allow(dead_code)]
pub(crate) const MIRRORED_LOW_CONF: f64 = LOW_CONF;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::cover_head::{CoverFrameSource, MIN_TOP_MARGIN_RATIO, ZOOM_MAX, ZOOM_MIN};
    use serde_json::json;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn detector(key: &str) -> CoverDetectorChoice {
        CoverDetectorChoice {
            key: key.to_string(),
            path: Some(PathBuf::from("synthetic/detector.onnx")),
        }
    }

    fn found(root_id: i64, hash: &str) -> Result<AssetLookup, String> {
        Ok(AssetLookup::Found {
            root_id,
            path: "synthetic/Alice/001.jpg".to_string(),
            content_hash: hash.to_string(),
        })
    }

    fn raw_single(box_: [f64; 4], conf: f64) -> Value {
        json!({
            "status": "ok",
            "width": 2048,
            "height": 3536,
            "face_count": 1,
            "low_face_count": 1,
            "unmatched_low_count": 0,
            "best_box": box_,
            "confidence": conf,
            "reliable": true,
            "reason_code": "reliable_single",
        })
    }

    const BOX_016: [f64; 4] = [0.251912, 0.137177, 0.471932, 0.269134];
    const BOX_017: [f64; 4] = [0.332479, 0.142277, 0.592171, 0.334191];

    #[test]
    fn parse_reliable_single_produces_auto_framing_for_both_shapes() {
        let res = parse_sidecar_result(&raw_single(BOX_016, 0.848834)).unwrap();
        assert!(res.reliable, "{res:?}");
        assert_eq!(res.reason_code, "reliable_single");
        assert_eq!(res.face_count, 1);
        let p = res.auto_portrait.as_ref().expect("portrait auto");
        let s = res.auto_square.as_ref().expect("square auto");
        assert!((ZOOM_MIN..=ZOOM_MAX).contains(&p.zoom));
        assert!((ZOOM_MIN..=ZOOM_MAX).contains(&s.zoom));
        assert!(p.top_margin_ratio >= MIN_TOP_MARGIN_RATIO);
        assert!(s.top_margin_ratio >= MIN_TOP_MARGIN_RATIO);
        assert!(p.y >= 0.0 && p.y <= 1.0 && p.x >= 0.0 && p.x <= 1.0);
        assert_eq!(res.status, "ok");
    }

    #[test]
    fn parse_degradation_cases_never_enable_auto() {
        let multi = parse_sidecar_result(&json!({
            "status": "ok", "width": 1800, "height": 699, "face_count": 2,
            "low_face_count": 2, "unmatched_low_count": 0,
            "best_box": [0.662407, 0.334184, 0.79946, 0.724382], "confidence": 0.862654
        }))
        .unwrap();
        assert!(!multi.reliable);
        assert_eq!(multi.reason_code, "multiple_faces");
        assert!(multi.auto_portrait.is_none() && multi.auto_square.is_none());

        let none = parse_sidecar_result(&json!({
            "status": "no_face", "width": 1200, "height": 1500,
            "face_count": 0, "low_face_count": 0, "unmatched_low_count": 0,
            "best_box": null, "confidence": null
        }))
        .unwrap();
        assert!(!none.reliable);
        assert_eq!(none.reason_code, "no_face");

        let low = parse_sidecar_result(&raw_single(BOX_016, 0.461)).unwrap();
        assert!(!low.reliable);
        assert_eq!(low.reason_code, "low_confidence");
        assert!(low.auto_portrait.is_none());

        let edge = parse_sidecar_result(&raw_single(
            [-0.007465, 0.147584, 0.214259, 0.451038],
            0.819778,
        ))
        .unwrap();
        assert!(!edge.reliable);
        assert_eq!(edge.reason_code, "box_invalid");

        // Sidecar claiming reliable cannot bypass the Rust gate.
        let forged = parse_sidecar_result(&json!({
            "status": "ok", "width": 2048, "height": 3536, "face_count": 2,
            "low_face_count": 1, "unmatched_low_count": 0,
            "best_box": BOX_016, "confidence": 0.99, "reliable": true
        }))
        .unwrap();
        assert!(!forged.reliable);
        assert_eq!(forged.reason_code, "multiple_faces");

        // Reliable box whose head area cannot fit at 4:5 falls back per shape.
        let top_touch = parse_sidecar_result(&json!({
            "status": "ok", "width": 2048, "height": 3536, "face_count": 1,
            "low_face_count": 1, "unmatched_low_count": 0,
            "best_box": [0.4, 0.01, 0.6, 0.12], "confidence": 0.9
        }))
        .unwrap();
        assert!(!top_touch.reliable);
        assert!(top_touch.auto_portrait.is_none() && top_touch.auto_square.is_none());
        assert!(["geometry_fallback", "box_invalid"].contains(&top_touch.reason_code.as_str()));
    }

    #[test]
    fn service_reliable_single_caches_and_returns_geometry_only() {
        let tag = format!("{}", uuid::Uuid::new_v4());
        let detector_choice = detector(&format!("det-a-{tag}"));
        let hash = format!("hash-{tag}");
        let calls = AtomicUsize::new(0);
        let run = || {
            compute_cover_head_resolved(found(1, &hash), &detector_choice, |p, d| {
                calls.fetch_add(1, Ordering::SeqCst);
                assert_eq!(p, "synthetic/Alice/001.jpg");
                assert_eq!(d, "synthetic/detector.onnx");
                Ok(raw_single(BOX_016, 0.848834))
            })
        };
        let first = run();
        assert!(!first.cached);
        assert!(first.reliable);
        assert_eq!(first.reason_code, "reliable_single");
        assert!(first.auto_portrait.is_some() && first.auto_square.is_some());
        let second = run();
        assert!(second.cached, "second call must hit the geometry cache");
        assert_eq!(second.auto_portrait, first.auto_portrait);
        assert_eq!(calls.load(Ordering::SeqCst), 1, "one detector call only");
        let serialized = serde_json::to_string(&first).unwrap();
        assert!(!serialized.contains("synthetic/Alice"));
        assert!(!serialized.contains("synthetic/detector"));
    }

    #[test]
    fn service_manual_framing_priority_and_reset_rules() {
        let tag = format!("{}", uuid::Uuid::new_v4());
        let det = detector(&format!("det-manual-{tag}"));
        let res = compute_cover_head_resolved(found(1, &format!("hash-{tag}")), &det, |_, _| {
            Ok(raw_single(BOX_016, 0.85))
        });
        assert!(res.reliable, "auto geometry is still produced for reset");
        assert_eq!(
            crate::core::cover_head::select_frame_source(true, res.reliable),
            CoverFrameSource::ManualFill
        );
        assert_eq!(
            crate::core::cover_head::select_frame_source(false, res.reliable),
            CoverFrameSource::AutoHead
        );
        assert_eq!(
            crate::core::cover_head::select_frame_source(false, false),
            CoverFrameSource::Contain
        );
    }

    #[test]
    fn service_cover_change_cross_library_and_detector_invalidation() {
        let tag = format!("{}", uuid::Uuid::new_v4());
        let det_a = detector(&format!("det-a-{tag}"));
        let det_b = detector(&format!("det-b-{tag}"));
        let calls = AtomicUsize::new(0);
        let h_a1 = format!("hash-a1-{tag}");
        let h_a2 = format!("hash-a2-{tag}");
        let h_b1 = format!("hash-b1-{tag}");

        // root1 Alice cover a1 -> box 016.
        let r1 = compute_cover_head_resolved(found(1, &h_a1), &det_a, |_, _| {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(raw_single(BOX_016, 0.85))
        });
        assert!(r1.reliable && !r1.cached);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // Same cover with a different detector key (weights/model changed)
        // must miss the cache and recompute.
        let r1b = compute_cover_head_resolved(found(1, &h_a1), &det_b, |_, _| {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(raw_single(BOX_017, 0.86))
        });
        assert!(!r1b.cached);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(
            r1b.auto_portrait,
            parse_sidecar_result(&raw_single(BOX_017, 0.86))
                .unwrap()
                .auto_portrait
        );

        // Stale cover hash after a cover change never runs the detector and
        // never reuses the old geometry.
        let stale = compute_cover_head_resolved(Ok(AssetLookup::CoverChanged), &det_a, |_, _| {
            panic!("stale cover hash must not run detector")
        });
        assert!(!stale.reliable);
        assert_eq!(stale.reason_code, "cover_changed");

        // New cover hash gets new geometry.
        let r2 = compute_cover_head_resolved(found(1, &h_a2), &det_a, |_, _| {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(raw_single(BOX_017, 0.86))
        });
        assert!(r2.reliable && !r2.cached);
        assert_ne!(r2.auto_portrait, r1.auto_portrait);
        assert_eq!(calls.load(Ordering::SeqCst), 3);

        // Same name/hash namespace in another library root is isolated.
        let r3 = compute_cover_head_resolved(found(2, &h_a1), &det_a, |_, _| {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(raw_single(BOX_017, 0.86))
        });
        assert!(r3.reliable && !r3.cached);
        assert_eq!(calls.load(Ordering::SeqCst), 4);

        // Original root key is still cached.
        let cached = compute_cover_head_resolved(found(1, &h_a1), &det_a, |_, _| {
            panic!("cached hash should not re-run detector")
        });
        assert!(cached.cached && cached.reliable);
        let _ = h_b1;
    }

    #[test]
    fn service_model_missing_and_errors_degrade_with_negative_cache() {
        let tag = format!("{}", uuid::Uuid::new_v4());
        let hash = format!("hash-{tag}");
        let unavailable = CoverDetectorChoice {
            key: format!("cover-head-v1:unavailable:arcface:{tag}"),
            path: None,
        };
        let calls = AtomicUsize::new(0);
        let r = compute_cover_head_resolved(found(1, &hash), &unavailable, |_, _| {
            calls.fetch_add(1, Ordering::SeqCst);
            panic!("sidecar must not be called when the model is unavailable")
        });
        assert!(!r.reliable);
        assert_eq!(r.status, "model_unavailable");
        assert_eq!(r.reason_code, "model_unavailable");
        assert!(r.auto_portrait.is_none() && r.auto_square.is_none());
        assert!(!r.cached);
        let r2 = compute_cover_head_resolved(found(1, &hash), &unavailable, |_, _| {
            panic!("negative result must be cached")
        });
        assert!(r2.cached);
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        // Sidecar timeout: degraded + negative cached (one call only).
        let det = detector(&format!("det-timeout-{tag}"));
        let t_calls = AtomicUsize::new(0);
        let t1 = compute_cover_head_resolved(found(1, &hash), &det, |_, _| {
            t_calls.fetch_add(1, Ordering::SeqCst);
            Err("AI 边车响应超时".to_string())
        });
        assert!(!t1.reliable);
        assert_eq!(t1.status, "timeout");
        assert_eq!(t1.reason_code, "sidecar_timeout");
        let t2 = compute_cover_head_resolved(found(1, &hash), &det, |_, _| {
            panic!("timeout result must be cached")
        });
        assert!(t2.cached);
        assert_eq!(t_calls.load(Ordering::SeqCst), 1);

        // Decode failure: structured degrade without leaking raw error/path.
        let det2 = detector(&format!("det-decode-{tag}"));
        let d1 = compute_cover_head_resolved(found(1, &hash), &det2, |_, _| {
            Err("图片读取或解码失败：secret-path".to_string())
        });
        assert!(!d1.reliable);
        assert_eq!(d1.status, "decode_failed");
        assert_eq!(d1.reason_code, "image_decode_error");
        assert!(!d1.reason.contains("secret-path"));

        // Malformed payload -> never enables auto framing.
        let det3 = detector(&format!("det-bad-{tag}"));
        let b1 = compute_cover_head_resolved(found(1, &hash), &det3, |_, _| {
            Ok(json!({"unexpected": true}))
        });
        assert!(!b1.reliable);
        assert_eq!(b1.reason_code, "box_invalid");
        assert!(b1.auto_portrait.is_none() && b1.auto_square.is_none());

        // Missing asset / cover hash failures are not cached as auto.
        let missing = compute_cover_head_resolved(Ok(AssetLookup::Missing), &det, |_, _| {
            panic!("missing character must not run detector")
        });
        assert_eq!(missing.reason_code, "asset_missing");
        let changed = compute_cover_head_resolved(Ok(AssetLookup::CoverChanged), &det, |_, _| {
            panic!("changed cover must not run detector")
        });
        assert_eq!(changed.reason_code, "cover_changed");
    }

    #[test]
    fn cache_key_includes_root_detector_and_content_hash() {
        assert_ne!(cache_key(1, "det-a", "hash"), cache_key(2, "det-a", "hash"));
        assert_ne!(cache_key(1, "det-a", "hash"), cache_key(1, "det-b", "hash"));
        assert_ne!(
            cache_key(1, "det-a", "hash"),
            cache_key(1, "det-a", "hash2")
        );
    }
}
