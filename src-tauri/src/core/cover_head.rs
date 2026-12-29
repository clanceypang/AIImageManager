//! Automatic cover head framing geometry (supplement S1, item ⑥).
//!
//! Pure, model-agnostic logic: validates a sidecar single-face result
//! (`reliable` gate mirrors the conservative Python thresholds), expands the
//! face box into a head-safe box (hair / head-dress headroom), and computes a
//! bounded uniform cover framing (focal point + zoom 1.00–1.60×) that keeps
//! the whole head-safe box inside the 4:5 / 1:1 viewport with top headroom.
//! When the safe box cannot satisfy the margins at any allowed zoom the
//! function returns `None` so the frontend falls back to full `contain`.
//!
//! No image data, embeddings or paths are persisted here: only normalized
//! geometry crosses this module.

use serde::{Deserialize, Serialize};

/// Detection collection threshold used by the sidecar (`detect()` default).
pub const DETECT_CONF: f64 = 0.30;
/// Conservative single-face confidence gate for automatic framing.
pub const RELIABLE_CONF: f64 = 0.60;
/// Second, lower threshold used to spot weak additional faces.
pub const LOW_CONF: f64 = 0.15;

/// Head-safe box expansion relative to the face box (conservative: generous
/// top padding for hair/head-dress, side padding, small chin/neck margin).
pub const PAD_X: f64 = 0.50;
pub const PAD_TOP: f64 = 0.60;
pub const PAD_BOTTOM: f64 = 0.15;

/// Auto framing targets & hard safety margins (fractions of container size).
pub const TARGET_HEAD_HEIGHT_RATIO: f64 = 0.42;
pub const TARGET_HEAD_CENTER_Y: f64 = 0.40;
pub const MIN_TOP_MARGIN_RATIO: f64 = 0.03;
pub const MIN_BOTTOM_MARGIN_RATIO: f64 = 0.03;
pub const MIN_SIDE_MARGIN_RATIO: f64 = 0.02;

pub const ZOOM_MIN: f64 = 1.0;
pub const ZOOM_MAX: f64 = 1.60;

pub const PORTRAIT_ASPECT: f64 = 4.0 / 5.0;
pub const SQUARE_ASPECT: f64 = 1.0;

/// Box sanity gates matching the sidecar `_validate_cover_head_box`.
pub const MIN_EDGE_MARGIN: f64 = 0.005;
pub const MIN_FACE_FRAC: f64 = 0.02;
pub const MAX_FACE_FRAC: f64 = 0.90;
pub const FACE_ASPECT_MIN: f64 = 0.35;
pub const FACE_ASPECT_MAX: f64 = 2.80;

/// Normalized face box in oriented/decoded image coordinates (0..1).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FaceBox {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl FaceBox {
    pub fn from_array(v: [f64; 4]) -> Self {
        Self {
            x0: v[0],
            y0: v[1],
            x1: v[2],
            y1: v[3],
        }
    }

    pub fn to_array(self) -> [f64; 4] {
        [self.x0, self.y0, self.x1, self.y1]
    }

    pub fn width(&self) -> f64 {
        self.x1 - self.x0
    }

    pub fn height(&self) -> f64 {
        self.y1 - self.y0
    }

    pub fn finite(&self) -> bool {
        [self.x0, self.y0, self.x1, self.y1]
            .iter()
            .all(|v| v.is_finite())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Reliability {
    pub reliable: bool,
    pub reason_code: &'static str,
    pub reason: String,
}

impl Reliability {
    fn failed(reason_code: &'static str, reason: impl Into<String>) -> Self {
        Self {
            reliable: false,
            reason_code,
            reason: reason.into(),
        }
    }
}

/// Validate a face box for automatic framing (not degenerate, not touching
/// the image border, plausible pixel aspect / size). Returns a user-facing
/// reason on failure.
pub fn validate_face_box(face: &FaceBox, image_w: u32, image_h: u32) -> Result<(), String> {
    if image_w == 0 || image_h == 0 {
        return Err("图片尺寸无效".into());
    }
    if !face.finite() {
        return Err("人脸框坐标无效".into());
    }
    if face.width() <= 1e-4 || face.height() <= 1e-4 {
        return Err("人脸框退化".into());
    }
    if face.x0 < -0.01 || face.y0 < -0.01 || face.x1 > 1.01 || face.y1 > 1.01 {
        return Err("人脸框越出图片范围".into());
    }
    let eps = MIN_EDGE_MARGIN;
    if face.x0 <= eps || face.y0 <= eps || face.x1 >= 1.0 - eps || face.y1 >= 1.0 - eps {
        return Err("人脸框贴近图片边缘".into());
    }
    let w = image_w as f64;
    let h = image_h as f64;
    let bw = face.width() * w;
    let bh = face.height() * h;
    if bh <= 0.0 {
        return Err("人脸框退化".into());
    }
    let aspect = bw / bh;
    if !(FACE_ASPECT_MIN..=FACE_ASPECT_MAX).contains(&aspect) {
        return Err("人脸框比例异常".into());
    }
    let short = w.min(h);
    if short <= 0.0 {
        return Err("图片尺寸无效".into());
    }
    let frac = bw.max(bh) / short;
    if frac < MIN_FACE_FRAC {
        return Err("人脸框过小".into());
    }
    if frac > MAX_FACE_FRAC {
        return Err("人脸框过大".into());
    }
    Ok(())
}

/// Authoritative Rust-side reliability gate. Mirrors the sidecar rule and is
/// applied again to the parsed payload so malformed results can never enable
/// automatic cropping.
pub fn evaluate_reliability(
    face_count: usize,
    low_face_count: usize,
    unmatched_low_count: usize,
    confidence: Option<f64>,
    best: Option<&FaceBox>,
    image_w: u32,
    image_h: u32,
) -> Reliability {
    if image_w == 0 || image_h == 0 {
        return Reliability::failed("box_invalid", "图片尺寸无效");
    }
    if face_count == 0 {
        return Reliability::failed("no_face", "未检测到人脸");
    }
    if face_count >= 2 {
        return Reliability::failed(
            "multiple_faces",
            format!("检测到 {face_count} 张人脸，自动构图仅用于可靠单人封面"),
        );
    }
    if low_face_count > 1 || unmatched_low_count > 0 {
        return Reliability::failed("multi_suspect", "低阈值检测到额外疑似人脸");
    }
    let Some(box_) = best else {
        return Reliability::failed("box_invalid", "缺少人脸框");
    };
    let conf = confidence.unwrap_or(0.0);
    if !conf.is_finite() {
        return Reliability::failed("box_invalid", "人脸置信度无效");
    }
    if conf < RELIABLE_CONF {
        return Reliability::failed(
            "low_confidence",
            format!("人脸置信度不足（{conf:.2} < {RELIABLE_CONF:.2}）"),
        );
    }
    if let Err(reason) = validate_face_box(box_, image_w, image_h) {
        return Reliability::failed("box_invalid", reason);
    }
    Reliability {
        reliable: true,
        reason_code: "reliable_single",
        reason: "可靠单人框".into(),
    }
}

/// Expand the detected face box upward (hair/head-dress headroom), sideways
/// and slightly below (chin/neck) into the normalized head-safe box.
pub fn head_safe_box(face: &FaceBox) -> FaceBox {
    let fw = face.width().max(0.0);
    let fh = face.height().max(0.0);
    FaceBox {
        x0: (face.x0 - PAD_X * fw).clamp(0.0, 1.0),
        y0: (face.y0 - PAD_TOP * fh).clamp(0.0, 1.0),
        x1: (face.x1 + PAD_X * fw).clamp(0.0, 1.0),
        y1: (face.y1 + PAD_BOTTOM * fh).clamp(0.0, 1.0),
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AutoFraming {
    /// Focal point in normalized image coordinates (object-position).
    pub x: f64,
    pub y: f64,
    /// Uniform zoom on top of object-fit: cover (1.00–1.60).
    pub zoom: f64,
    /// Normalized head-safe box used for the calculation.
    pub head_box: [f64; 4],
    /// Resulting margins as fractions of the container (height=1).
    pub top_margin_ratio: f64,
    pub bottom_margin_ratio: f64,
    pub left_margin_ratio: f64,
    pub right_margin_ratio: f64,
}

/// Compute automatic head framing for a container with `container_aspect`
/// (width / height; 4:5 = 0.8, square = 1.0). Returns `None` when the head-safe
/// box cannot be kept fully inside with the minimum margins at any zoom in
/// `[ZOOM_MIN, ZOOM_MAX]` — the caller then falls back to `contain`.
pub fn compute_auto_framing(
    face: &FaceBox,
    image_w: f64,
    image_h: f64,
    container_aspect: f64,
) -> Option<AutoFraming> {
    if !face.finite()
        || !image_w.is_finite()
        || !image_h.is_finite()
        || image_w <= 0.0
        || image_h <= 0.0
        || !container_aspect.is_finite()
        || container_aspect <= 0.0
    {
        return None;
    }
    let a = container_aspect; // container width with container height = 1
    let head = head_safe_box(face);
    let hw = head.width();
    let hh = head.height();
    if !hw.is_finite() || !hh.is_finite() || hw <= 1e-6 || hh <= 1e-6 {
        return None;
    }

    // object-fit: cover base scale in normalized container space.
    let s0 = (a / image_w).max(1.0 / image_h);
    let pw0 = image_w * s0; // >= a
    let ph0 = image_h * s0; // >= 1

    let m_top = MIN_TOP_MARGIN_RATIO;
    let m_bottom = MIN_BOTTOM_MARGIN_RATIO;
    let m_side = MIN_SIDE_MARGIN_RATIO;

    // Desired zoom makes the head-safe box occupy TARGET_HEAD_HEIGHT_RATIO.
    let z_target = TARGET_HEAD_HEIGHT_RATIO / (hh * ph0);
    let max_z_v = (1.0 - m_top - m_bottom) / (hh * ph0);
    let max_z_h = (a * (1.0 - 2.0 * m_side)) / (hw * pw0);
    let max_fit = max_z_v.min(max_z_h).min(ZOOM_MAX);
    if !max_fit.is_finite() || max_fit < ZOOM_MIN {
        return None;
    }
    let zoom = z_target.clamp(ZOOM_MIN, ZOOM_MAX).min(max_fit);
    let zoom = zoom.clamp(ZOOM_MIN, ZOOM_MAX);
    let pw = pw0 * zoom;
    let ph = ph0 * zoom;

    // Horizontal focal point: place the head center at container center when
    // there is horizontal crop; otherwise this only verifies the box fits.
    let cx = (head.x0 + head.x1) / 2.0;
    let x = if pw > a + 1e-9 {
        let denom = pw - a;
        let x_des = (cx * pw - a / 2.0) / denom;
        // X(point) = px * pw - x * (pw - a)
        let x_lo = (head.x1 * pw - (1.0 - m_side) * a) / denom;
        let x_hi = (head.x0 * pw - m_side * a) / denom;
        let lo = x_lo.max(0.0);
        let hi = x_hi.min(1.0);
        if lo > hi + 1e-9 {
            return None;
        }
        x_des.clamp(lo, hi)
    } else {
        cx.clamp(0.0, 1.0)
    };

    // Vertical focal point: center the head-safe box slightly above center,
    // then clamp into the feasible interval that guarantees top headroom.
    let cy = (head.y0 + head.y1) / 2.0;
    let y = if ph > 1.0 + 1e-9 {
        let denom = ph - 1.0;
        let y_des = (cy * ph - TARGET_HEAD_CENTER_Y) / denom;
        // Y(point) = py * ph - y * (ph - 1)
        let y_lo = (head.y1 * ph - (1.0 - m_bottom)) / denom;
        let y_hi = (head.y0 * ph - m_top) / denom;
        let lo = y_lo.max(0.0);
        let hi = y_hi.min(1.0);
        if lo > hi + 1e-9 {
            return None;
        }
        y_des.clamp(lo, hi)
    } else {
        cy.clamp(0.0, 1.0)
    };

    // Final verification in container space (height = 1, width = a).
    let map_x = |px: f64| px * pw - x * (pw - a);
    let map_y = |py: f64| py * ph - y * (ph - 1.0);
    let left = map_x(head.x0);
    let right = map_x(head.x1);
    let top = map_y(head.y0);
    let bottom = map_y(head.y1);
    let eps = 1e-6;
    if left < m_side * a - eps
        || right > (1.0 - m_side) * a + eps
        || top < m_top - eps
        || bottom > 1.0 - m_bottom + eps
    {
        return None;
    }
    if !(ZOOM_MIN - eps..=ZOOM_MAX + eps).contains(&zoom)
        || !(0.0 - eps..=1.0 + eps).contains(&x)
        || !(0.0 - eps..=1.0 + eps).contains(&y)
    {
        return None;
    }

    Some(AutoFraming {
        x: x.clamp(0.0, 1.0),
        y: y.clamp(0.0, 1.0),
        zoom: zoom.clamp(ZOOM_MIN, ZOOM_MAX),
        head_box: head.to_array(),
        top_margin_ratio: top,
        bottom_margin_ratio: 1.0 - bottom,
        left_margin_ratio: left / a,
        right_margin_ratio: (a - right) / a,
    })
}

/// Priority rule: matching manual fill > reliable automatic head framing >
/// safe contain default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoverFrameSource {
    ManualFill,
    AutoHead,
    Contain,
}

pub fn select_frame_source(
    manual_matches_cover_hash: bool,
    auto_reliable: bool,
) -> CoverFrameSource {
    if manual_matches_cover_hash {
        CoverFrameSource::ManualFill
    } else if auto_reliable {
        CoverFrameSource::AutoHead
    } else {
        CoverFrameSource::Contain
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const YUNXI_016: FaceBox = FaceBox {
        x0: 0.251912,
        y0: 0.137177,
        x1: 0.471932,
        y1: 0.269134,
    };
    const YUNXI_017: FaceBox = FaceBox {
        x0: 0.332479,
        y0: 0.142277,
        x1: 0.592171,
        y1: 0.334191,
    };

    fn map_point(frame: &AutoFraming, iw: f64, ih: f64, a: f64, px: f64, py: f64) -> (f64, f64) {
        let s0 = (a / iw).max(1.0 / ih);
        let pw = iw * s0 * frame.zoom;
        let ph = ih * s0 * frame.zoom;
        (px * pw - frame.x * (pw - a), py * ph - frame.y * (ph - 1.0))
    }

    #[test]
    fn head_safe_box_expands_upward_for_hair_and_head_dress() {
        let head = head_safe_box(&YUNXI_016);
        let fw = YUNXI_016.width();
        let fh = YUNXI_016.height();
        assert!((YUNXI_016.y0 - head.y0 - PAD_TOP * fh).abs() < 1e-9);
        assert!((head.x0 - (YUNXI_016.x0 - PAD_X * fw)).abs() < 1e-9);
        assert!((head.x1 - (YUNXI_016.x1 + PAD_X * fw)).abs() < 1e-9);
        assert!((head.y1 - (YUNXI_016.y1 + PAD_BOTTOM * fh)).abs() < 1e-9);
        // Clamped at image edges for a box near the top/left border.
        let edge = FaceBox {
            x0: 0.01,
            y0: 0.05,
            x1: 0.11,
            y1: 0.15,
        };
        let eh = head_safe_box(&edge);
        assert_eq!(eh.x0, 0.0);
        assert!(eh.y0 >= 0.0);
    }

    #[test]
    fn reliability_accepts_only_high_confidence_sane_single_box() {
        let ok = evaluate_reliability(1, 1, 0, Some(0.848834), Some(&YUNXI_016), 2048, 3536);
        assert!(ok.reliable);
        assert_eq!(ok.reason_code, "reliable_single");

        let multi = evaluate_reliability(2, 2, 0, Some(0.86), Some(&YUNXI_016), 1800, 699);
        assert!(!multi.reliable);
        assert_eq!(multi.reason_code, "multiple_faces");

        let none = evaluate_reliability(0, 0, 0, None, None, 1200, 1500);
        assert!(!none.reliable);
        assert_eq!(none.reason_code, "no_face");

        let low = evaluate_reliability(1, 1, 0, Some(0.461), Some(&YUNXI_016), 2048, 3536);
        assert!(!low.reliable);
        assert_eq!(low.reason_code, "low_confidence");
        let edge_conf = evaluate_reliability(1, 1, 0, Some(0.5999), Some(&YUNXI_016), 2048, 3536);
        assert_eq!(edge_conf.reason_code, "low_confidence");

        let suspect = evaluate_reliability(1, 2, 1, Some(0.84), Some(&YUNXI_016), 2048, 3536);
        assert!(!suspect.reliable);
        assert_eq!(suspect.reason_code, "multi_suspect");

        let bad_box = FaceBox {
            x0: -0.007465,
            y0: 0.147584,
            x1: 0.214259,
            y1: 0.451038,
        };
        let invalid = evaluate_reliability(1, 1, 0, Some(0.819778), Some(&bad_box), 1348, 1400);
        assert!(!invalid.reliable);
        assert_eq!(invalid.reason_code, "box_invalid");
        assert!(invalid.reason.contains("越出") || invalid.reason.contains("边缘"));

        let degenerate = FaceBox {
            x0: 0.2,
            y0: 0.2,
            x1: 0.2,
            y1: 0.3,
        };
        let deg = evaluate_reliability(1, 1, 0, Some(0.9), Some(&degenerate), 2048, 3536);
        assert_eq!(deg.reason_code, "box_invalid");

        // Image size zero never enables framing.
        let zero = evaluate_reliability(1, 1, 0, Some(0.9), Some(&YUNXI_016), 0, 0);
        assert!(!zero.reliable);
        assert_eq!(zero.reason_code, "box_invalid");
    }

    #[test]
    fn geometry_keeps_head_safe_box_inside_4x5_and_square_with_top_headroom() {
        for (label, face, iw, ih) in [
            ("yunxi016", YUNXI_016, 2048.0, 3536.0),
            ("yunxi017", YUNXI_017, 2048.0, 3536.0),
            (
                "landscape",
                FaceBox {
                    x0: 0.43,
                    y0: 0.25,
                    x1: 0.57,
                    y1: 0.55,
                },
                2048.0,
                1152.0,
            ),
            (
                "square-face",
                FaceBox {
                    x0: 0.42,
                    y0: 0.28,
                    x1: 0.58,
                    y1: 0.48,
                },
                2000.0,
                2000.0,
            ),
        ] {
            for (shape, aspect) in [("4x5", PORTRAIT_ASPECT), ("1x1", SQUARE_ASPECT)] {
                let f = compute_auto_framing(&face, iw, ih, aspect)
                    .unwrap_or_else(|| panic!("{label}/{shape} should be auto"));
                assert!(
                    (1.0..=1.6).contains(&f.zoom),
                    "{label}/{shape} zoom {}",
                    f.zoom
                );
                assert!((0.0..=1.0).contains(&f.x), "{label}/{shape} x {}", f.x);
                assert!((0.0..=1.0).contains(&f.y), "{label}/{shape} y {}", f.y);
                let head = head_safe_box(&face);
                let (l, t) = map_point(&f, iw, ih, aspect, head.x0, head.y0);
                let (r, b) = map_point(&f, iw, ih, aspect, head.x1, head.y1);
                assert!(
                    l >= MIN_SIDE_MARGIN_RATIO * aspect - 1e-6,
                    "{label}/{shape} left {l}"
                );
                assert!(
                    r <= (1.0 - MIN_SIDE_MARGIN_RATIO) * aspect + 1e-6,
                    "{label}/{shape} right {r}"
                );
                assert!(t >= MIN_TOP_MARGIN_RATIO - 1e-6, "{label}/{shape} top {t}");
                assert!(
                    b <= 1.0 - MIN_BOTTOM_MARGIN_RATIO + 1e-6,
                    "{label}/{shape} bottom {b}"
                );
                assert!((t - f.top_margin_ratio).abs() < 1e-6);
                assert!((1.0 - b - f.bottom_margin_ratio).abs() < 1e-6);
                // Head center stays in the upper half (never below center).
                let (_, cy) = map_point(
                    &f,
                    iw,
                    ih,
                    aspect,
                    (head.x0 + head.x1) / 2.0,
                    (head.y0 + head.y1) / 2.0,
                );
                assert!(cy <= 0.55, "{label}/{shape} head center {cy}");
            }
        }
    }

    #[test]
    fn geometry_specific_yunxi_values_and_headroom_measurements() {
        let p = compute_auto_framing(&YUNXI_016, 2048.0, 3536.0, PORTRAIT_ASPECT).unwrap();
        assert!((p.zoom - 1.31676).abs() < 1e-4, "portrait zoom {}", p.zoom);
        assert!(p.y < 0.05);
        assert!(
            p.top_margin_ratio >= 0.10,
            "top headroom {}",
            p.top_margin_ratio
        );
        let s = compute_auto_framing(&YUNXI_016, 2048.0, 3536.0, SQUARE_ASPECT).unwrap();
        assert!((s.zoom - 1.05341).abs() < 1e-4, "square zoom {}", s.zoom);
        assert!(s.top_margin_ratio >= 0.10);

        let p17 = compute_auto_framing(&YUNXI_017, 2048.0, 3536.0, PORTRAIT_ASPECT).unwrap();
        assert!((p17.zoom - 1.0).abs() < 1e-9);
        assert!((p17.top_margin_ratio - 0.03747).abs() < 1e-4);
        let s17 = compute_auto_framing(&YUNXI_017, 2048.0, 3536.0, SQUARE_ASPECT).unwrap();
        assert!((s17.zoom - 1.0).abs() < 1e-9);
        assert!((s17.top_margin_ratio - 0.04684).abs() < 1e-4);

        // The real landscape fixture (wide crop where the face occupies ~23%
        // of the image width) cannot keep the expanded head-safe box inside
        // the 4:5 safe margins at zoom 1 -> conservative contain fallback; the
        // square viewport can still fit it horizontally.
        let landscape = FaceBox {
            x0: 0.247039,
            y0: 0.452238,
            x1: 0.478109,
            y1: 0.799893,
        };
        assert!(compute_auto_framing(&landscape, 2048.0, 1152.0, PORTRAIT_ASPECT).is_none());
        let ls = compute_auto_framing(&landscape, 2048.0, 1152.0, SQUARE_ASPECT).unwrap();
        assert!(ls.top_margin_ratio >= MIN_TOP_MARGIN_RATIO);
    }

    #[test]
    fn geometry_falls_back_when_head_cannot_fit_or_is_too_large() {
        // Huge face filling most of the viewport cannot keep side margins.
        let huge = FaceBox {
            x0: 0.05,
            y0: 0.2,
            x1: 0.95,
            y1: 0.85,
        };
        let head = head_safe_box(&huge);
        assert!(head.width() >= 0.999);
        assert!(compute_auto_framing(&huge, 1000.0, 1000.0, PORTRAIT_ASPECT).is_none());

        // Face very near the top edge: safe top sits at y=0 with no headroom.
        let top_touch = FaceBox {
            x0: 0.4,
            y0: 0.01,
            x1: 0.6,
            y1: 0.12,
        };
        assert!(compute_auto_framing(&top_touch, 2048.0, 3536.0, PORTRAIT_ASPECT).is_none());
        assert!(compute_auto_framing(&top_touch, 2048.0, 3536.0, SQUARE_ASPECT).is_none());

        // Degenerate inputs never produce a framing.
        assert!(compute_auto_framing(&YUNXI_016, 0.0, 3536.0, PORTRAIT_ASPECT).is_none());
        assert!(compute_auto_framing(&YUNXI_016, 2048.0, 3536.0, 0.0).is_none());
        let zero = FaceBox {
            x0: 0.5,
            y0: 0.5,
            x1: 0.5,
            y1: 0.5,
        };
        assert!(compute_auto_framing(&zero, 2048.0, 3536.0, PORTRAIT_ASPECT).is_none());
    }

    #[test]
    fn priority_manual_beats_auto_beats_contain() {
        assert_eq!(
            select_frame_source(true, true),
            CoverFrameSource::ManualFill
        );
        assert_eq!(
            select_frame_source(true, false),
            CoverFrameSource::ManualFill
        );
        assert_eq!(select_frame_source(false, true), CoverFrameSource::AutoHead);
        assert_eq!(select_frame_source(false, false), CoverFrameSource::Contain);
    }
}
