#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""AI sidecar for AI 图管家 v2.

Line-delimited JSON over stdin/stdout (see docs/02 §9.2). The Rust core owns
the process lifecycle; this script only answers commands.

Commands (payload):
  hello            {}                                       -> {proto, models, device}
  build_reference  {items:[{char,path,id}], out, cache_path, model_version}
                                                            -> {chars, images, skipped}
  identify         {items:[{id,path}], ref, top_k, cache_path, model_version}
                                                            -> {results:[{id,face,candidates,status,error?}]}
  cluster          {items:[{id,path}], min_cluster_size, cache_path, model_version,
                    mode?: "hdbscan"|"conservative", min_similarity?}
                                                            -> {groups:[{items,size,similarity?}], mode,
                                                                no_face, decode_failed, doubtful?}
  calibrate        {items:[{char,path,id}], max_per_char, cache_path, model_version}
                                                            -> {total, chars, top1, top3, per_char, curve,
                                                                no_face, decode_failed}
  embed            {path}                                   -> {face, dim}

Per-image read/decode failures are reported explicitly and never collapsed
into "no face": `identify` marks each affected result with
`status: "error"` and `error: {code, message}`, while batch commands return
`decode_failed: [{id, code, reason}]` alongside `no_face: [id]`. Decode
failures are never written to the embedding cache.

Long-running commands emit progress lines interleaved on stdout:
  {"id": <request id>, "event": "progress", "done": <int>, "total": <int>}
The final line for a request is {"id": ..., "ok": true, "data": ...} or
{"id": ..., "ok": false, "error": {...}}.

Embeddings are cached in a small SQLite file (`cache_path`) keyed by
(content key, model_version) so repeated runs (reference build / identify /
cluster / calibration) do not re-decode images.
"""
import json
import os
import sqlite3
import sys
import traceback
import zipfile

import numpy as np
from PIL import Image, ImageOps, UnidentifiedImageError

try:
    from conservative_groups import (
        conservative_cluster as _conservative_cluster,
        conservative_update as _conservative_update,
    )
except Exception:  # pragma: no cover - source/packaged import fallback below
    _conservative_cluster = None
    _conservative_update = None

MODELS_DIR = os.environ.get("AIMP_MODELS", "")
DET_SIZE = 640
DET_CONF = 0.3
# Cover head framing (supplement S1). Reuses the existing detector weights
# without changing detection thresholds for identify/embed. The detector emits
# many overlapping anchors per face, so all boxes above `COVER_HEAD_CONF` are
# deduplicated with NMS before counting faces. A cover is "reliable single
# face" only when exactly one NMS box exists, its confidence is >= 0.60, no
# additional distinct box appears at the low threshold (0.15), and the box is
# sane (not degenerate, not touching the image edge, plausible face aspect).
COVER_HEAD_CONF = 0.60
COVER_HEAD_LOW_CONF = 0.15
COVER_HEAD_NMS_IOU = 0.45
COVER_HEAD_CONTAINMENT = 0.70
COVER_HEAD_MIN_EDGE_MARGIN = 0.005
COVER_HEAD_MIN_FACE_FRAC = 0.02
COVER_HEAD_MAX_FACE_FRAC = 0.90
COVER_HEAD_ASPECT_MIN = 0.35
COVER_HEAD_ASPECT_MAX = 2.80
# ArcFace crop margin 0.20 (v1 experiments: +4.7 Top-1 points over 0.35;
# see docs/08 §2). Bumping MODEL_VERSION invalidates old caches/manifests.
CROP_MARGIN = 0.20
MODEL_VERSION = "w600k_r50-f32-v2"
# Built-in adapter preprocessing versions and dimensions. These strings are
# part of the Rust-side model fingerprint: any preprocessing change must use a
# new preprocess_version so old caches/references stay isolated.
MODEL_ADAPTERS = {
    "arcface": {
        "preprocess_version": "arcface-crop112-m020-v1",
        "embed_dim": 512,
        "detection_mode": "face_box",
        "needs_detector": True,
    },
    "ccip": {
        "preprocess_version": "ccip-384-clip-v1",
        "embed_dim": 768,
        "detection_mode": "whole_image",
        "needs_detector": False,
    },
    "dinov2": {
        "preprocess_version": "dinov2-224-imagenet-v1",
        "embed_dim": 384,
        "detection_mode": "whole_image",
        "needs_detector": False,
    },
}
CLIP_MEAN = np.array([0.48145466, 0.4578275, 0.40821073], dtype=np.float32)
CLIP_STD = np.array([0.26862954, 0.26130258, 0.27577711], dtype=np.float32)
IMAGENET_MEAN = np.array([0.485, 0.456, 0.406], dtype=np.float32)
IMAGENET_STD = np.array([0.229, 0.224, 0.225], dtype=np.float32)
# Fallback cosine-similarity threshold for tiny inputs where HDBSCAN returns
# no dense cluster (e.g. the minimum 2-image selection).
CLUSTER_FALLBACK_SIM = 0.6
DEFAULT_MIN_SIMILARITY = 0.70
DEFAULT_MIN_SIZE = 2

# Safe ceilings for legitimate ultra-high-resolution images (e.g. 180-240 MP
# AI-upscaled portraits) while still rejecting genuine decompression bombs.
MAX_IMAGE_FILE_BYTES = 128 * 1024 * 1024  # 128 MiB on disk
MAX_SAFE_IMAGE_PIXELS = 400_000_000       # 400 MP hard pixel ceiling
MAX_RGB_LONG_EDGE = 4096                  # face detect uses 640px, ArcFace crop 112px

_S = {}
_MODEL_SESSIONS = {}
_CACHE_CONN = {}


class ImageDecodeError(Exception):
    """The image file could not be read/decoded.

    This is deliberately distinct from a successful read that found no face:
    callers must report the failure reason and must never cache it as a
    "no face" result.
    """

    def __init__(self, message, code="IMAGE_DECODE_ERROR"):
        super().__init__(message)
        self.code = code


def _load_conservative_module():
    """Import conservative_groups for both source and packaged (PyInstaller)
    launches; returns None when the module is unavailable."""
    try:
        import importlib.util

        here = os.path.dirname(os.path.abspath(__file__))
        if here not in sys.path:
            sys.path.insert(0, here)
        path = os.path.join(here, "conservative_groups.py")
        spec = importlib.util.spec_from_file_location("conservative_groups", path)
        if spec is not None and spec.loader is not None:
            mod = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(mod)
            return mod
    except Exception:
        pass
    return None


def _get_conservative_cluster():
    global _conservative_cluster, _conservative_update
    if _conservative_cluster is not None:
        return _conservative_cluster
    mod = _load_conservative_module()
    if mod is not None:
        _conservative_cluster = getattr(mod, "conservative_cluster", None)
        _conservative_update = getattr(mod, "conservative_update", None)
    return _conservative_cluster


def _get_conservative_update():
    global _conservative_update
    if _conservative_update is not None:
        return _conservative_update
    mod = _load_conservative_module()
    if mod is not None:
        _conservative_update = getattr(mod, "conservative_update", None)
    return _conservative_update


def _load_session(path):
    import onnxruntime as ort

    so = ort.SessionOptions()
    so.intra_op_num_threads = 4
    so.enable_cpu_mem_arena = False
    return ort.InferenceSession(
        path, sess_options=so, providers=["CPUExecutionProvider"]
    )


def normalize_model_spec(spec):
    """Normalize an explicit model spec or return the legacy default ArcFace
    spec. Raises ValueError for unsupported kind/preprocess/dimension."""
    if not spec:
        return {
            "kind": "arcface",
            "preprocess_version": MODEL_ADAPTERS["arcface"]["preprocess_version"],
            "embed_dim": 512,
            "embed_path": os.path.join(MODELS_DIR, "insight_w600k_r50.onnx"),
            "detector_path": os.path.join(MODELS_DIR, "face_detect_best_s.onnx"),
            "detection_mode": "face_box",
            "legacy": True,
        }
    kind = str(spec.get("kind") or "").strip().lower()
    adapter = MODEL_ADAPTERS.get(kind)
    if adapter is None:
        raise ValueError("不支持的模型类型：%s" % (spec.get("kind"),))
    preprocess = str(spec.get("preprocess_version") or "").strip()
    if preprocess != adapter["preprocess_version"]:
        raise ValueError(
            "不支持的预处理版本：%s（%s 需 %s）"
            % (preprocess, kind, adapter["preprocess_version"])
        )
    try:
        dim = int(spec.get("embed_dim"))
    except (TypeError, ValueError):
        raise ValueError("模型维度无效：%s" % (spec.get("embed_dim"),))
    if dim != adapter["embed_dim"]:
        raise ValueError(
            "模型维度不符：%s 需要 %d 维，实际 %d 维"
            % (kind, adapter["embed_dim"], dim)
        )
    embed_path = str(spec.get("embed_path") or "").strip()
    if not embed_path:
        raise ValueError("缺少模型权重路径（embed_path）")
    detector_path = str(spec.get("detector_path") or "").strip()
    if adapter["needs_detector"] and not detector_path:
        raise ValueError("%s 模型需要检测器权重（detector_path）" % kind)
    return {
        "kind": kind,
        "preprocess_version": preprocess,
        "embed_dim": dim,
        "embed_path": embed_path,
        "detector_path": detector_path or None,
        "detection_mode": adapter["detection_mode"],
        "legacy": False,
    }


def _get_session(spec, role):
    path = spec["embed_path"] if role == "embed" else spec["detector_path"]
    if spec.get("legacy"):
        key = "arc" if role == "embed" else "det"
        if key not in _S:
            _S[key] = _load_session(path)
        return _S[key]
    cache_key = (spec["kind"], role, path)
    sess = _MODEL_SESSIONS.get(cache_key)
    if sess is None:
        sess = _load_session(path)
        _MODEL_SESSIONS[cache_key] = sess
    return sess


def detect(im, conf=DET_CONF, size=DET_SIZE, model_spec=None):
    """Letterbox to size x size, run the detector, return the best face box in
    original-image coordinates, or None."""
    spec = model_spec or normalize_model_spec(None)
    det_session = _get_session(spec, "detect")
    w, h = im.size
    r = min(size / w, size / h)
    nw, nh = int(round(w * r)), int(round(h * r))
    canvas = Image.new("RGB", (size, size), (114, 114, 114))
    dx, dy = (size - nw) // 2, (size - nh) // 2
    canvas.paste(im.resize((nw, nh), Image.BILINEAR), (dx, dy))

    x = np.asarray(canvas, np.float32) / 255.0
    det_input = det_session.get_inputs()[0].name
    o = det_session.run(None, {det_input: x.transpose(2, 0, 1)[None]})[0][0].T
    o = o[o[:, 4] > conf]
    if len(o) == 0:
        return None
    k = int(np.argmax(o[:, 4]))
    cx, cy, bw, bh = o[k, :4]
    return (
        (cx - bw / 2 - dx) / r,
        (cy - bh / 2 - dy) / r,
        (cx + bw / 2 - dx) / r,
        (cy + bh / 2 - dy) / r,
    ), float(o[k, 4])


def _box_iou(a, b):
    ax0, ay0, ax1, ay1 = a
    bx0, by0, bx1, by1 = b
    ix0, iy0 = max(ax0, bx0), max(ay0, by0)
    ix1, iy1 = min(ax1, bx1), min(ay1, by1)
    iw, ih = ix1 - ix0, iy1 - iy0
    if iw <= 0 or ih <= 0:
        return 0.0
    inter = iw * ih
    area_a = max(0.0, ax1 - ax0) * max(0.0, ay1 - ay0)
    area_b = max(0.0, bx1 - bx0) * max(0.0, by1 - by0)
    union = area_a + area_b - inter
    return inter / union if union > 0 else 0.0


def _box_containment(a, b):
    ax0, ay0, ax1, ay1 = a
    bx0, by0, bx1, by1 = b
    ix0, iy0 = max(ax0, bx0), max(ay0, by0)
    ix1, iy1 = min(ax1, bx1), min(ay1, by1)
    iw, ih = ix1 - ix0, iy1 - iy0
    if iw <= 0 or ih <= 0:
        return 0.0
    inter = iw * ih
    area_a = max(0.0, ax1 - ax0) * max(0.0, ay1 - ay0)
    area_b = max(0.0, bx1 - bx0) * max(0.0, by1 - by0)
    smaller = min(area_a, area_b)
    return inter / smaller if smaller > 0 else 0.0


def _nms_boxes(items, iou_thr=COVER_HEAD_NMS_IOU,
               containment_thr=COVER_HEAD_CONTAINMENT):
    """Greedy class-agnostic NMS over {"box":[x0,y0,x1,y1], "score": float}.

    Suppresses boxes with IoU > iou_thr or high containment of a stronger box,
    keeping the strongest boxes first. Returns a new list."""
    ordered = sorted(items, key=lambda item: -float(item["score"]))
    kept = []
    for cand in ordered:
        duplicate = False
        for k in kept:
            if (_box_iou(cand["box"], k["box"]) > iou_thr
                    or _box_containment(cand["box"], k["box"]) > containment_thr):
                duplicate = True
                break
        if not duplicate:
            kept.append(cand)
    return kept


def _raw_detector_output(im, size=DET_SIZE, detector_path=None, model_spec=None):
    """Run the existing YOLO-style detector once and return the raw
    [anchors, 5] output plus the letterbox transform inputs. Existing `detect`
    keeps its own code path so identify/embed outputs stay bit-identical."""
    if detector_path:
        key = ("cover-detect", "detect", str(detector_path))
        sess = _MODEL_SESSIONS.get(key)
        if sess is None:
            sess = _load_session(str(detector_path))
            _MODEL_SESSIONS[key] = sess
    else:
        spec = model_spec or normalize_model_spec(None)
        sess = _get_session(spec, "detect")
    w, h = im.size
    r = min(size / w, size / h)
    nw, nh = int(round(w * r)), int(round(h * r))
    canvas = Image.new("RGB", (size, size), (114, 114, 114))
    dx, dy = (size - nw) // 2, (size - nh) // 2
    canvas.paste(im.resize((nw, nh), Image.BILINEAR), (dx, dy))
    x = np.asarray(canvas, np.float32) / 255.0
    det_input = sess.get_inputs()[0].name
    o = sess.run(None, {det_input: x.transpose(2, 0, 1)[None]})[0][0].T
    return o, r, dx, dy, w, h


def _boxes_from_raw(o, r, dx, dy, w, h, conf, nms_iou=COVER_HEAD_NMS_IOU):
    """Convert raw detector rows above `conf` to normalized boxes and NMS."""
    raw = []
    for row in o:
        score = float(row[4])
        if not np.isfinite(score) or score <= conf:
            continue
        cx, cy, bw, bh = [float(v) for v in row[:4]]
        px0 = (cx - bw / 2 - dx) / r
        py0 = (cy - bh / 2 - dy) / r
        px1 = (cx + bw / 2 - dx) / r
        py1 = (cy + bh / 2 - dy) / r
        raw.append({
            "box": [px0 / w, py0 / h, px1 / w, py1 / h],
            "pixel_box": [px0, py0, px1, py1],
            "score": score,
        })
    return _nms_boxes(raw, iou_thr=nms_iou)


def detect_all_boxes(im, conf=DET_CONF, size=DET_SIZE, model_spec=None,
                     detector_path=None, nms_iou=COVER_HEAD_NMS_IOU):
    """Return all NMS-deduplicated detector boxes above `conf` in normalized
    image coordinates. Does not alter `detect`/identify/embed behaviour."""
    o, r, dx, dy, w, h = _raw_detector_output(
        im, size=size, detector_path=detector_path, model_spec=model_spec
    )
    return _boxes_from_raw(o, r, dx, dy, w, h, conf, nms_iou=nms_iou)


def _validate_cover_head_box(box, w, h):
    """Conservative sanity gate for a single normalized face box."""
    x0, y0, x1, y1 = box
    if not all(isinstance(v, float) and np.isfinite(v) for v in (x0, y0, x1, y1)):
        return False, "box_invalid", "人脸框坐标无效"
    if x1 - x0 <= 1e-4 or y1 - y0 <= 1e-4:
        return False, "box_invalid", "人脸框退化"
    if (x0 < -0.01 or y0 < -0.01 or x1 > 1.01 or y1 > 1.01):
        return False, "box_invalid", "人脸框越出图片范围"
    eps = COVER_HEAD_MIN_EDGE_MARGIN
    if x0 <= eps or y0 <= eps or x1 >= 1.0 - eps or y1 >= 1.0 - eps:
        return False, "box_invalid", "人脸框贴近图片边缘"
    bw = max(0.0, (x1 - x0) * w)
    bh = max(0.0, (y1 - y0) * h)
    short = float(min(w, h))
    if short <= 0:
        return False, "box_invalid", "图片尺寸无效"
    aspect = bw / bh if bh > 0 else 0.0
    if aspect < COVER_HEAD_ASPECT_MIN or aspect > COVER_HEAD_ASPECT_MAX:
        return False, "box_invalid", "人脸框比例异常"
    frac = max(bw, bh) / short
    if frac < COVER_HEAD_MIN_FACE_FRAC:
        return False, "box_invalid", "人脸框过小"
    if frac > COVER_HEAD_MAX_FACE_FRAC:
        return False, "box_invalid", "人脸框过大"
    return True, "box_ok", ""


def cover_head_box(path, detector_path=None, model_spec=None, conf=DET_CONF,
                   reliable_conf=COVER_HEAD_CONF, low_conf=COVER_HEAD_LOW_CONF,
                   nms_iou=COVER_HEAD_NMS_IOU):
    """Detect all faces for automatic cover head framing.

    Returns a geometry-only result (normalized box, counts, confidence,
    reliability + reason); never embeds features or writes files. Decode
    failures raise ImageDecodeError (the Rust layer degrades to contain).
    """
    im = load_rgb(path)
    w, h = im.size
    o, r, dx, dy, iw, ih = _raw_detector_output(
        im, detector_path=detector_path, model_spec=model_spec
    )
    high = _boxes_from_raw(o, r, dx, dy, iw, ih, conf, nms_iou=nms_iou)
    low = _boxes_from_raw(o, r, dx, dy, iw, ih, low_conf, nms_iou=nms_iou)
    unmatched_low = []
    for lb in low:
        matched = False
        for hb in high:
            if (_box_iou(lb["box"], hb["box"]) >= 0.30
                    or _box_containment(lb["box"], hb["box"]) >= 0.50):
                matched = True
                break
        if not matched:
            unmatched_low.append(lb)

    result = {
        "status": "ok" if high else "no_face",
        "width": int(iw),
        "height": int(ih),
        "face_count": len(high),
        "low_face_count": len(low),
        "unmatched_low_count": len(unmatched_low),
        "best_box": None,
        "pixel_box": None,
        "confidence": None,
        "reliable": False,
        "reason_code": "no_face",
        "reason": "未检测到人脸",
        "thresholds": {
            "detect_conf": float(conf),
            "reliable_conf": float(reliable_conf),
            "low_conf": float(low_conf),
            "nms_iou": float(nms_iou),
        },
    }
    if not high:
        return result
    best = high[0]
    result["best_box"] = [round(float(v), 6) for v in best["box"]]
    result["pixel_box"] = [round(float(v), 2) for v in best["pixel_box"]]
    result["confidence"] = round(float(best["score"]), 6)
    if len(high) >= 2:
        result["reason_code"] = "multiple_faces"
        result["reason"] = "检测到 %d 张人脸" % len(high)
        return result
    if float(best["score"]) < reliable_conf:
        result["reason_code"] = "low_confidence"
        result["reason"] = "人脸置信度不足（%.2f < %.2f）" % (
            float(best["score"]), reliable_conf)
        return result
    ok, _, why = _validate_cover_head_box(best["box"], iw, ih)
    if not ok:
        result["reason_code"] = "box_invalid"
        result["reason"] = why
        return result
    if unmatched_low:
        result["reason_code"] = "multi_suspect"
        result["reason"] = "低阈值检测到额外疑似人脸"
        return result
    result["reliable"] = True
    result["reason_code"] = "reliable_single"
    result["reason"] = "可靠单人框"
    return result


def load_rgb(path):
    """Open and decode an image to RGB, turning every read/decode failure
    into an ImageDecodeError (never silently into None).

    Safely decodes legitimate ultra-high-resolution images up to
    MAX_SAFE_IMAGE_PIXELS (and MAX_IMAGE_FILE_BYTES on disk) while blocking
    decompression bombs. Large JPEGs use libjpeg DCT draft downscaling and all
    oversized images are scaled to MAX_RGB_LONG_EDGE before face detection.
    """
    try:
        st = os.stat(path)
    except FileNotFoundError as ex:
        raise ImageDecodeError("图片文件不存在：%s" % (ex,), "IMAGE_MISSING")
    except OSError as ex:
        raise ImageDecodeError("图片读取或解码失败：%s" % (ex,), "IMAGE_DECODE_ERROR")

    if st.st_size > MAX_IMAGE_FILE_BYTES:
        raise ImageDecodeError(
            "图片文件过大（%.1f MB，超出 %d MB 安全上限）"
            % (st.st_size / (1024.0 * 1024.0), MAX_IMAGE_FILE_BYTES // (1024 * 1024)),
            "IMAGE_TOO_LARGE",
        )

    prev_limit = Image.MAX_IMAGE_PIXELS
    try:
        Image.MAX_IMAGE_PIXELS = None
        with Image.open(path) as im:
            w, h = im.size
            if w <= 0 or h <= 0:
                raise ImageDecodeError("图片尺寸无效", "IMAGE_DECODE_ERROR")
            pixels = int(w) * int(h)
            if pixels > MAX_SAFE_IMAGE_PIXELS:
                raise ImageDecodeError(
                    "图片尺寸过大（%d×%d，%.1f MP，超出 %d MP 安全上限）"
                    % (w, h, pixels / 1_000_000.0, MAX_SAFE_IMAGE_PIXELS // 1_000_000),
                    "IMAGE_TOO_LARGE",
                )
            if (im.format or "").upper() == "JPEG" and max(w, h) > MAX_RGB_LONG_EDGE:
                im.draft("RGB", (2048, 2048))
            im.load()
            exif_bytes = im.info.get("exif")
            if max(im.size) > MAX_RGB_LONG_EDGE:
                if im.mode not in ("RGB", "RGBA", "L", "LA"):
                    im = im.convert("RGB")
                im.thumbnail((MAX_RGB_LONG_EDGE, MAX_RGB_LONG_EDGE), Image.BILINEAR)
                if exif_bytes and "exif" not in im.info:
                    im.info["exif"] = exif_bytes
            im = ImageOps.exif_transpose(im)
            if max(im.size) > MAX_RGB_LONG_EDGE:
                im.thumbnail((MAX_RGB_LONG_EDGE, MAX_RGB_LONG_EDGE), Image.BILINEAR)
            return im.convert("RGB")
    except ImageDecodeError:
        raise
    except FileNotFoundError as ex:
        raise ImageDecodeError("图片文件不存在：%s" % (ex,), "IMAGE_MISSING")
    except Image.DecompressionBombError as ex:
        raise ImageDecodeError(
            "图片尺寸过大，超出安全解码上限：%s" % (ex,), "IMAGE_TOO_LARGE"
        )
    except (UnidentifiedImageError, OSError, ValueError, SyntaxError) as ex:
        raise ImageDecodeError("图片读取或解码失败：%s" % (ex,), "IMAGE_DECODE_ERROR")
    finally:
        Image.MAX_IMAGE_PIXELS = prev_limit


def _normalize_vector(v, expected_dim, label):
    v = np.asarray(v, dtype=np.float32).ravel()
    if v.shape[0] != expected_dim:
        raise ValueError(
            "%s 特征维度不符：期望 %d，实际 %d" % (label, expected_dim, v.shape[0])
        )
    v = v / (np.linalg.norm(v) + 1e-8)
    return v.astype(np.float32)


def _preprocess_arcface(im, spec, margin=CROP_MARGIN):
    d = detect(im, model_spec=spec)
    if d is None:
        return None
    x0, y0, x1, y1 = d[0]
    cx, cy = (x0 + x1) / 2, (y0 + y1) / 2
    s = max(x1 - x0, y1 - y0) * (1 + 2 * margin)
    box = (int(cx - s / 2), int(cy - s / 2), int(cx + s / 2), int(cy + s / 2))
    crop = im.crop(box).resize((112, 112), Image.BICUBIC)
    a = (np.asarray(crop, np.float32) - 127.5) / 127.5
    return a.transpose(2, 0, 1)[None]


def _preprocess_ccip(im):
    resized = im.resize((384, 384), Image.BILINEAR)
    a = np.asarray(resized, np.float32) / 255.0
    a = (a - CLIP_MEAN) / CLIP_STD
    return np.ascontiguousarray(a.transpose(2, 0, 1)[None])


def _preprocess_dinov2(im):
    resized = im.resize((224, 224), Image.BICUBIC)
    a = np.asarray(resized, np.float32) / 255.0
    a = (a - IMAGENET_MEAN) / IMAGENET_STD
    return np.ascontiguousarray(a.transpose(2, 0, 1)[None])


def compute_embedding(path, model_spec=None, margin=CROP_MARGIN):
    """Return (embedding_or_none, meta) for the given adapter.

    For ArcFace a readable image with no detected face yields (None, ...) with
    detection="no_face". Whole-image models (CCIP/DINOv2) run no face box
    detector, so they always yield a feature for a readable image and report
    detection="not_run" / detection_mode="whole_image"; they never report
    "no_face". Decode failures always raise ImageDecodeError.
    """
    spec = normalize_model_spec(model_spec)
    im = load_rgb(path)
    kind = spec["kind"]
    mode = spec["detection_mode"]
    meta = {
        "kind": kind,
        "preprocess_version": spec["preprocess_version"],
        "embed_dim": spec["embed_dim"],
        "detection_mode": mode,
        "detection": "not_run",
    }
    if kind == "arcface":
        batch = _preprocess_arcface(im, spec, margin=margin)
        if batch is None:
            meta["detection"] = "no_face"
            return None, meta
        meta["detection"] = "ok"
        embed = _get_session(spec, "embed")
        out = embed.run(None, {embed.get_inputs()[0].name: batch})[0]
        vec = _normalize_vector(out, spec["embed_dim"], "ArcFace")
        return vec, meta
    if kind == "ccip":
        batch = _preprocess_ccip(im)
        embed = _get_session(spec, "embed")
        out = embed.run(None, {embed.get_inputs()[0].name: batch})[0]
        if np.asarray(out).ndim > 2:
            out = np.asarray(out)[0]
        vec = _normalize_vector(out, spec["embed_dim"], "CCIP")
        return vec, meta
    if kind == "dinov2":
        batch = _preprocess_dinov2(im)
        embed = _get_session(spec, "embed")
        out = np.asarray(
            embed.run(None, {embed.get_inputs()[0].name: batch})[0], dtype=np.float32
        )
        if out.ndim == 3:
            # [N, tokens, dim]: CLS token is the first token.
            vec = out[0, 0, :]
        elif out.ndim == 2:
            if out.shape[1] == spec["embed_dim"]:
                vec = out[0, :]
            else:
                raise ValueError(
                    "DINOv2 输出形状不符：%s" % (tuple(out.shape),)
                )
        else:
            raise ValueError("DINOv2 输出形状不符：%s" % (tuple(out.shape),))
        vec = _normalize_vector(vec, spec["embed_dim"], "DINOv2")
        return vec, meta
    raise ValueError("不支持的模型类型：%s" % (kind,))


def embed_image(path, margin=CROP_MARGIN, model_spec=None):
    """Return an L2-normalized embedding for the adapter, or None when an
    ArcFace image was read successfully but no face was detected. Raises
    ImageDecodeError when the file cannot be read/decoded."""
    e, _ = compute_embedding(path, model_spec=model_spec, margin=margin)
    return e


def _cache_conn(cache_path):
    if not cache_path:
        return None
    conn = _CACHE_CONN.get(cache_path)
    if conn is None:
        parent = os.path.dirname(cache_path)
        if parent:
            os.makedirs(parent, exist_ok=True)
        conn = sqlite3.connect(cache_path)
        conn.execute("PRAGMA journal_mode = WAL")
        conn.execute("PRAGMA synchronous = NORMAL")
        # Content-addressed cache: keyed by (content_hash, model_version), so
        # edits, purges and SQLite rowid reuse can never return a stale vector.
        # `kind` separates genuine "no_face" rows from face vectors; legacy
        # rows (kind IS NULL, dim=0) are re-verified once because old builds
        # could swallow decode errors into dim=0.
        conn.execute(
            "CREATE TABLE IF NOT EXISTS embed_cache ("
            " cache_key TEXT NOT NULL,"
            " model_version TEXT NOT NULL,"
            " dim INTEGER NOT NULL,"
            " embedding BLOB,"
            " updated_at INTEGER NOT NULL,"
            " kind TEXT,"
            " PRIMARY KEY (cache_key, model_version))"
        )
        cols = {row[1] for row in conn.execute("PRAGMA table_info(embed_cache)")}
        if "kind" not in cols:
            conn.execute("ALTER TABLE embed_cache ADD COLUMN kind TEXT")
        conn.commit()
        _CACHE_CONN[cache_path] = conn
    return conn


def _item_key(item):
    key = item.get("key")
    if key:
        return str(key)
    aid = item.get("id")
    if aid is not None:
        return "id-%s" % (aid,)
    return None


def _store_embedding(conn, key, model_version, e):
    if e is None:
        conn.execute(
            "INSERT OR REPLACE INTO embed_cache "
            "(cache_key, model_version, dim, embedding, updated_at, kind) "
            "VALUES (?, ?, 0, NULL, strftime('%s','now'), 'no_face')",
            (key, model_version),
        )
    else:
        conn.execute(
            "INSERT OR REPLACE INTO embed_cache "
            "(cache_key, model_version, dim, embedding, updated_at, kind) "
            "VALUES (?, ?, ?, ?, strftime('%s','now'), 'face')",
            (key, model_version, int(e.shape[0]), e.astype(np.float32).tobytes()),
        )
    conn.commit()


def embed_cached(item, cache_path, model_version, model_spec=None):
    """Cache-aware embedding for one item.

    Returns np.ndarray(dim, f32) for a feature, or None when an ArcFace image
    was read successfully but no face was detected. Raises ImageDecodeError
    when the file cannot be read/decoded; decode failures are never cached so
    they can be retried and are never mistaken for "no face".
    """
    spec = normalize_model_spec(model_spec)
    path = item["path"]
    key = _item_key(item)
    conn = _cache_conn(cache_path)
    if conn is not None and key is not None:
        row = conn.execute(
            "SELECT dim, embedding, kind FROM embed_cache"
            " WHERE cache_key = ? AND model_version = ?",
            (key, model_version),
        ).fetchone()
        if row is not None:
            dim, blob, kind = row
            if dim and blob is not None:
                if int(dim) != spec["embed_dim"]:
                    conn.execute(
                        "DELETE FROM embed_cache"
                        " WHERE cache_key = ? AND model_version = ?",
                        (key, model_version),
                    )
                    conn.commit()
                else:
                    return np.frombuffer(blob, dtype=np.float32)
            elif kind == "no_face" and spec["detection_mode"] == "face_box":
                return None
            elif kind is None:
                # Legacy dim=0 row: re-verify instead of trusting it, because
                # older builds cached swallowed decode errors as "no face".
                try:
                    e = embed_image(path, model_spec=spec)
                except ImageDecodeError:
                    conn.execute(
                        "DELETE FROM embed_cache"
                        " WHERE cache_key = ? AND model_version = ?",
                        (key, model_version),
                    )
                    conn.commit()
                    raise
                _store_embedding(conn, key, model_version, e)
                return e
            # Unexpected row shape or whole-image model over stale no_face:
            # drop and recompute.
            conn.execute(
                "DELETE FROM embed_cache WHERE cache_key = ? AND model_version = ?",
                (key, model_version),
            )
            conn.commit()

    e = embed_image(path, model_spec=spec)  # may raise ImageDecodeError (never cached)
    if conn is not None and key is not None:
        _store_embedding(conn, key, model_version, e)
    return e


def build_reference(items, out_path, cache_path=None, model_version=MODEL_VERSION, emit=None, max_per_char=24, reuse=None, ref_model=None, bypass_cache=False, model_spec=None):
    """items: [{char, path, id}]. Embed up to max_per_char per character and save
    an npz of (names, embeddings) atomically (temp .npz + os.replace)."""
    spec = normalize_model_spec(model_spec)
    archive_model = ref_model or model_version
    by_char = {}
    for it in items:
        by_char.setdefault(it["char"], []).append(it)

    planned = []
    for char, its in by_char.items():
        if len(its) > max_per_char:
            step = len(its) / max_per_char
            its = [its[int(i * step)] for i in range(max_per_char)]
        for it in its:
            planned.append((char, it))

    # Only reuse the exact model + content rows of a verified prior archive.
    # Always rebuild labels and ordering from today's plan, including duplicates.
    previous = {}
    if reuse:
        with np.load(reuse, allow_pickle=False) as z:
            if (
                "model" in z
                and "keys" in z
                and "no_face_keys" in z
                and str(z["model"]) == archive_model
            ):
                previous = dict(zip(z["keys"].tolist(), z["embeddings"]))
                previous.update(dict.fromkeys(z["no_face_keys"].tolist()))
    reused = 0
    total = len(planned)
    names, embs, keys, no_face_keys = [], [], [], []
    skipped = 0
    no_face = []
    decode_failed = []
    for i, (char, it) in enumerate(planned):
        key = _item_key(it) or ""
        try:
            if key and not key.startswith("id-") and key in previous:
                e = previous[key]
                reused += 1
            elif bypass_cache:
                e = embed_image(it["path"], model_spec=spec)
                if cache_path and key:
                    conn = _cache_conn(cache_path)
                    if conn is not None:
                        _store_embedding(conn, key, model_version, e)
            else:
                e = embed_cached(it, cache_path, model_version, spec)
        except ImageDecodeError as ex:
            skipped += 1
            decode_failed.append(
                {"id": it.get("id"), "char": char, "code": ex.code, "reason": str(ex)}
            )
            e = None
            failed = True
        else:
            failed = False
        if not failed:
            if e is None:
                skipped += 1
                no_face.append(it.get("id"))
                no_face_keys.append(key)
            else:
                keys.append(key)
                names.append(char)
                embs.append(e)
        if emit is not None:
            emit(i + 1, total)

    if len(names) == 0:
        if decode_failed:
            # Surface read failures as a real error instead of "no usable
            # faces", so callers can distinguish corrupt/unreadable images.
            raise ImageDecodeError(
                "未能读取图片（%d 张读取或解码失败，首条：%s），无法构建参照库"
                % (len(decode_failed), decode_failed[0]["reason"]),
                decode_failed[0]["code"],
            )
        # Never replace a working reference with an empty one: the Rust core
        # treats images==0 as a build error and keeps the previous manifest.
        return {
            "chars": 0,
            "images": 0,
            "skipped": skipped,
            "no_face": no_face,
            "decode_failed": decode_failed,
        }
    arr = np.array(embs, dtype=np.float32)
    if model_spec and (arr.ndim != 2 or arr.shape[1] != spec["embed_dim"]):
        raise ValueError(
            "参照特征维度与当前模型不匹配：期望 %d，实际 %s"
            % (spec["embed_dim"], arr.shape[1] if arr.ndim == 2 else arr.shape)
        )
    parent = os.path.dirname(out_path)
    if parent:
        os.makedirs(parent, exist_ok=True)
    tmp = out_path + ".tmp-%d.npz" % os.getpid()
    # Unicode string array (not object) so loading needs no pickle.
    np.savez(tmp, names=np.array(names, dtype=str), embeddings=arr,
             model=np.array(archive_model), keys=np.array(keys, dtype=str),
             no_face_keys=np.array(no_face_keys, dtype=str),
             kind=np.array(spec["kind"]),
             preprocess_version=np.array(spec["preprocess_version"]),
             embed_dim=np.array(int(spec["embed_dim"])))
    os.replace(tmp, out_path)
    return {
        "chars": len(set(names)),
        "reused": reused,
        "images": len(names),
        "skipped": skipped,
        "no_face": no_face,
        "decode_failed": decode_failed,
        "model_kind": spec["kind"],
        "embed_dim": spec["embed_dim"],
    }


def reference_counts(ref_path, model):
    """Read only v3 metadata, preserving duplicate image rows. No inference."""
    from collections import Counter

    with np.load(ref_path, allow_pickle=False) as z:
        names = z["names"]
        if (str(z["model"]) != model or names.ndim != 1 or names.dtype.kind != "U"
                or z["keys"].shape != names.shape or z["no_face_keys"].ndim != 1):
            raise ValueError("Inconsistent reference metadata")
        return {"used": dict(Counter(names.tolist())),
                "no_face": len(z["no_face_keys"])}


def load_reference(ref_path):
    # Our own reference file; names are stored as a unicode dtype so no pickle
    # deserialization is ever required. Always close the NpzFile handle so
    # Windows atomic replacement of ai_reference.npz is never blocked.
    with np.load(ref_path, allow_pickle=False) as z:
        names = [str(n) for n in z["names"]]
        embeddings = np.array(z["embeddings"], copy=True)
    return names, embeddings


def identify(items, ref_path, top_k=5, cache_path=None, model_version=MODEL_VERSION, emit=None, model_spec=None):
    spec = normalize_model_spec(model_spec)
    names, E = load_reference(ref_path)
    results = []
    if len(names) == 0:
        return results
    if model_spec and (E.ndim != 2 or E.shape[1] != spec["embed_dim"]):
        raise ValueError(
            "参照特征维度与当前模型不匹配：当前模型 %s 需要 %d 维，参照为 %s"
            % (spec["kind"], spec["embed_dim"], E.shape[1] if E.ndim == 2 else E.shape)
        )
    total = len(items)
    for i, it in enumerate(items):
        try:
            e = embed_cached(it, cache_path, model_version, spec)
        except ImageDecodeError as ex:
            results.append(
                {
                    "id": it.get("id"),
                    "face": False,
                    "candidates": [],
                    "status": "error",
                    "error": {"code": ex.code, "message": str(ex)},
                    "detection_mode": spec["detection_mode"],
                    "detection": "decode_error",
                }
            )
            if emit is not None:
                emit(i + 1, total)
            continue
        if e is None:
            results.append(
                {
                    "id": it.get("id"),
                    "face": False,
                    "candidates": [],
                    "status": "no_face",
                    "detection_mode": spec["detection_mode"],
                    "detection": "no_face",
                }
            )
        else:
            scores = E @ e
            agg = {}
            for n, v in zip(names, scores):
                if v > agg.get(n, -1.0):
                    agg[n] = float(v)
            ranked = sorted(agg.items(), key=lambda kv: -kv[1])[:top_k]
            results.append(
                {
                    "id": it.get("id"),
                    "face": True,
                    "candidates": [
                        {"char": c, "score": round(v, 4)} for c, v in ranked
                    ],
                    "status": "ok",
                    "detection_mode": spec["detection_mode"],
                    "detection": "ok" if spec["detection_mode"] == "face_box" else "not_run",
                }
            )
        if emit is not None:
            emit(i + 1, total)
    return results


def _threshold_groups(X, min_cluster_size, threshold):
    """Connected components of pairs with cosine similarity >= threshold.
    Used only when HDBSCAN finds no dense cluster (tiny selections)."""
    n = len(X)
    parent = list(range(n))

    def find(x):
        while parent[x] != x:
            parent[x] = parent[parent[x]]
            x = parent[x]
        return x

    sims = X @ X.T
    for i in range(n):
        for j in range(i + 1, n):
            if float(sims[i, j]) >= threshold:
                ri, rj = find(i), find(j)
                if ri != rj:
                    parent[rj] = ri
    comps = {}
    for i in range(n):
        comps.setdefault(find(i), []).append(i)
    need = max(2, int(min_cluster_size))
    return [v for v in comps.values() if len(v) >= need]


def cluster(
    items,
    min_cluster_size=DEFAULT_MIN_SIZE,
    cache_path=None,
    model_version=MODEL_VERSION,
    emit=None,
    mode="hdbscan",
    min_similarity=DEFAULT_MIN_SIMILARITY,
    max_group_size=0,
    incremental=None,
    model_spec=None,
):
    """Group faces. `mode="hdbscan"` keeps the original behaviour;
    `mode="conservative"` uses conservative_groups.conservative_cluster and
    returns complete-linkage groups plus `doubtful` items.

    Individual read/decode failures are collected into `decode_failed` (never
    treated as no-face or cached) so one corrupt file cannot abort the batch.
    """
    spec = normalize_model_spec(model_spec)
    embs, ids = [], []
    no_face = []
    decode_failed = []
    total = len(items)
    for i, it in enumerate(items):
        try:
            e = embed_cached(it, cache_path, model_version, spec)
        except ImageDecodeError as ex:
            decode_failed.append(
                {"id": it.get("id"), "code": ex.code, "reason": str(ex)}
            )
            e = None
            failed = True
        else:
            failed = False
        if not failed:
            if e is None:
                no_face.append(it.get("id"))
            else:
                embs.append(e)
                ids.append(it["id"])
        if emit is not None:
            emit(i + 1, total)

    mode = str(mode or "hdbscan").strip().lower()
    min_cluster_size = max(2, int(min_cluster_size))

    if mode == "conservative":
        fn = _get_conservative_cluster()
        if fn is None:
            raise RuntimeError("保守分组模块不可用：缺少 conservative_groups.py")
        try:
            min_similarity = float(min_similarity)
        except (TypeError, ValueError):
            min_similarity = DEFAULT_MIN_SIMILARITY
        if not np.isfinite(min_similarity) or min_similarity <= 0.0:
            min_similarity = DEFAULT_MIN_SIMILARITY
        min_similarity = min(min_similarity, 1.0)
        try:
            max_group_size = max(0, int(max_group_size or 0))
        except (TypeError, ValueError):
            max_group_size = 0
        if isinstance(incremental, dict):
            update_fn = _get_conservative_update()
            if update_fn is None:
                raise RuntimeError("保守分组模块不可用：缺少 conservative_update")
            prev_ids, prev_embs = [], []
            new_id_set = set(ids)
            seen_prev = set()
            for it in incremental.get("items") or []:
                pid = it.get("id")
                if pid is None or pid in new_id_set or pid in seen_prev:
                    continue
                seen_prev.add(pid)
                try:
                    e = embed_cached(it, cache_path, model_version, spec)
                except ImageDecodeError:
                    continue
                if e is not None:
                    prev_ids.append(pid)
                    prev_embs.append(e)
            combined_ids = ids + prev_ids
            combined_embs = (
                np.array(embs + prev_embs, dtype=np.float32)
                if combined_ids
                else np.zeros((0, 0), dtype=np.float32)
            )
            data = update_fn(
                combined_ids,
                combined_embs,
                ids,
                incremental.get("groups") or [],
                incremental.get("doubtful") or [],
                min_similarity=min_similarity,
                min_size=min_cluster_size,
                max_group_size=max_group_size,
            )
            data = dict(data)
            data["mode"] = "conservative"
            data["max_group_size"] = max_group_size
            data["no_face"] = no_face
            data["decode_failed"] = decode_failed
            data["incremental"] = True
            return data
        data = fn(
            ids,
            embs,
            min_similarity=min_similarity,
            min_size=min_cluster_size,
            max_group_size=max_group_size,
        )
        data = dict(data)
        data["mode"] = "conservative"
        data["max_group_size"] = max_group_size
        data["no_face"] = no_face
        data["decode_failed"] = decode_failed
        return data

    if mode != "hdbscan":
        raise ValueError("unknown cluster mode: %s" % (mode,))

    if len(embs) < 2:
        return {
            "groups": [],
            "mode": "hdbscan",
            "no_face": no_face,
            "decode_failed": decode_failed,
        }

    from sklearn.cluster import HDBSCAN

    X = np.array(embs, dtype=np.float32)
    labels = HDBSCAN(
        min_cluster_size=min_cluster_size, metric="cosine", copy=True
    ).fit_predict(X)

    groups = {}
    for i, lab in enumerate(labels):
        if lab < 0:
            continue
        groups.setdefault(int(lab), []).append(ids[i])
    result = [
        {"items": v, "size": len(v)}
        for v in groups.values()
        if len(v) >= min_cluster_size
    ]
    if not result:
        # HDBSCAN is density-based and returns no cluster for small inputs
        # (two similar images is the minimum selection). Fall back to a
        # similarity-threshold graph so tight pairs/groups still surface.
        comps = _threshold_groups(X, min_cluster_size, CLUSTER_FALLBACK_SIM)
        result = [
            {"items": [ids[i] for i in comp], "size": len(comp)} for comp in comps
        ]
    return {
        "groups": result,
        "mode": "hdbscan",
        "no_face": no_face,
        "decode_failed": decode_failed,
    }


def calibrate(items, max_per_char=24, cache_path=None, model_version=MODEL_VERSION, emit=None, model_spec=None):
    """Leave-one-out evaluation over the classified images.

    Returns Top-1/Top-3 accuracy, a suggested threshold per character, and a
    coverage-precision curve (threshold + margin 0.05).
    """
    spec = normalize_model_spec(model_spec)
    by_char = {}
    for it in items:
        by_char.setdefault(it["char"], []).append(it)

    planned = []
    for char, its in by_char.items():
        if len(its) > max_per_char:
            step = len(its) / max_per_char
            its = [its[int(i * step)] for i in range(max_per_char)]
        for it in its:
            planned.append((char, it))

    total = len(planned)
    names, embs = [], []
    no_face = []
    decode_failed = []
    for i, (char, it) in enumerate(planned):
        try:
            e = embed_cached(it, cache_path, model_version, spec)
        except ImageDecodeError as ex:
            decode_failed.append(
                {"id": it.get("id"), "code": ex.code, "reason": str(ex)}
            )
            e = None
            failed = True
        else:
            failed = False
        if not failed:
            if e is None:
                no_face.append(it.get("id"))
            else:
                names.append(char)
                embs.append(e)
        if emit is not None:
            emit(i + 1, total)

    n = len(embs)
    chars = sorted(set(names))
    if n < 4:
        note = "有效人脸样本不足（<4），无法评测"
        if decode_failed:
            note += "；另有 %d 张图片读取或解码失败" % len(decode_failed)
        return {
            "total": n,
            "chars": len(chars),
            "top1": 0.0,
            "top3": 0.0,
            "per_char": [],
            "curve": [],
            "note": note,
            "no_face": no_face,
            "decode_failed": decode_failed,
            "model_kind": spec["kind"],
            "preprocess_version": spec["preprocess_version"],
            "embed_dim": spec["embed_dim"],
            "detection_mode": spec["detection_mode"],
        }

    E = np.array(embs, dtype=np.float32)
    if model_spec and (E.ndim != 2 or E.shape[1] != spec["embed_dim"]):
        raise ValueError(
            "评测特征维度与当前模型不匹配：期望 %d，实际 %s"
            % (spec["embed_dim"], E.shape[1] if E.ndim == 2 else E.shape)
        )
    top1 = top3 = 0
    correct_scores = {}
    rows = []  # (top_score, correct, margin)

    for i in range(n):
        scores = E @ E[i]
        scores[i] = -1.0  # exclude self
        agg = {}
        for j, v in enumerate(scores):
            if v > agg.get(names[j], -1.0):
                agg[names[j]] = float(v)
        ranked = sorted(agg.items(), key=lambda kv: -kv[1])
        true = names[i]
        is_correct = bool(ranked) and ranked[0][0] == true
        if is_correct:
            top1 += 1
            correct_scores.setdefault(true, []).append(ranked[0][1])
        if any(c == true for c, _ in ranked[:3]):
            top3 += 1
        top_score = ranked[0][1] if ranked else 0.0
        second = ranked[1][1] if len(ranked) > 1 else 0.0
        rows.append((top_score, is_correct, top_score - second))

    per_char = []
    for char in chars:
        sc = correct_scores.get(char, [])
        thr = float(np.percentile(sc, 10)) if sc else 0.6
        per_char.append(
            {
                "char": char,
                "n": sum(1 for x in names if x == char),
                "threshold": round(min(max(thr, 0.5), 0.95), 3),
            }
        )

    curve = []
    for thr in [0.5, 0.55, 0.6, 0.65, 0.7, 0.75, 0.8, 0.85, 0.9]:
        accepted = [r for r in rows if r[0] >= thr and r[2] >= 0.05]
        if not accepted:
            curve.append({"threshold": thr, "coverage": 0.0, "precision": 0.0})
            continue
        curve.append(
            {
                "threshold": thr,
                "coverage": round(len(accepted) / n, 3),
                "precision": round(
                    sum(1 for r in accepted if r[1]) / len(accepted), 3
                ),
            }
        )

    return {
        "total": n,
        "chars": len(chars),
        "top1": round(top1 / n, 4),
        "top3": round(top3 / n, 4),
        "per_char": per_char,
        "curve": curve,
        "no_face": no_face,
        "decode_failed": decode_failed,
        "model_kind": spec["kind"],
        "preprocess_version": spec["preprocess_version"],
        "embed_dim": spec["embed_dim"],
        "detection_mode": spec["detection_mode"],
    }


def _shape_dim(shape):
    return shape[-1] if shape else None


def inspect_model(spec):
    """Lightweight ONNX validation for model package import. Loads the graph
    with onnxruntime and checks input/output shapes against the adapter."""
    norm = normalize_model_spec(spec)
    kind = norm["kind"]
    expected = norm["embed_dim"]

    def describe(sess):
        return {
            "inputs": [
                {"name": i.name, "shape": list(i.shape), "type": i.type}
                for i in sess.get_inputs()
            ],
            "outputs": [
                {"name": o.name, "shape": list(o.shape), "type": o.type}
                for o in sess.get_outputs()
            ],
        }

    embed_path = norm["embed_path"]
    if not os.path.isfile(embed_path):
        raise ValueError("模型权重文件不存在：%s" % (embed_path,))
    embed = _load_session(embed_path)
    info = describe(embed)

    def check_input(sess, size):
        inp = sess.get_inputs()[0]
        shape = list(inp.shape)
        if len(shape) != 4:
            raise ValueError("ONNX 输入应为 4 维 NCHW，实际 %s" % (shape,))
        # Accept static channels/spatial dims; reject explicit mismatch.
        ch = shape[1]
        if isinstance(ch, int) and ch != 3:
            raise ValueError("ONNX 输入通道应为 3，实际 %s" % (ch,))
        h, w = shape[2], shape[3]
        if isinstance(h, int) and h != size:
            raise ValueError("ONNX 输入高度应为 %d，实际 %s" % (size, h))
        if isinstance(w, int) and w != size:
            raise ValueError("ONNX 输入宽度应为 %d，实际 %s" % (size, w))

    def check_output_dim(sess, expected_dim):
        out = sess.get_outputs()[0]
        shape = list(out.shape)
        last = shape[-1] if shape else None
        if isinstance(last, int) and last != expected_dim:
            raise ValueError(
                "ONNX 输出维度应为 %d，实际 %s（形状 %s）"
                % (expected_dim, last, shape)
            )
        if last is None:
            raise ValueError("ONNX 输出缺少可校验的维度：%s" % (shape,))

    if kind == "arcface":
        check_input(embed, 112)
        check_output_dim(embed, expected)
        det_path = norm["detector_path"]
        if not det_path or not os.path.isfile(det_path):
            raise ValueError("ArcFace 模型包缺少可加载的检测器权重")
        det = _load_session(det_path)
        det_in = det.get_inputs()[0]
        if len(list(det_in.shape)) != 4:
            raise ValueError("检测器 ONNX 输入应为 4 维，实际 %s" % (det_in.shape,))
        det_out = det.get_outputs()[0]
        if len(list(det_out.shape)) not in (2, 3):
            raise ValueError("检测器 ONNX 输出形状不符：%s" % (det_out.shape,))
        info["detector"] = describe(det)
    elif kind == "ccip":
        check_input(embed, 384)
        check_output_dim(embed, expected)
    elif kind == "dinov2":
        check_input(embed, 224)
        out = embed.get_outputs()[0]
        shape = list(out.shape)
        if isinstance(shape[-1], int) and shape[-1] != expected:
            raise ValueError(
                "ONNX 输出维度应为 %d，实际 %s（形状 %s）"
                % (expected, shape[-1], shape)
            )
        if shape[-1] is None:
            raise ValueError("ONNX 输出缺少可校验的维度：%s" % (shape,))
    return {
        "ok": True,
        "kind": kind,
        "preprocess_version": norm["preprocess_version"],
        "embed_dim": expected,
        "detection_mode": norm["detection_mode"],
        "embed": info,
    }


def extract_model_package(zip_path, out_dir, max_total_bytes=2 * 1024 * 1024 * 1024,
                          max_files=64, max_file_bytes=1024 * 1024 * 1024):
    """Safely extract a model package zip: rejects path traversal, absolute
    paths, symlinks, oversized entry counts/sizes and extreme compression
    ratios (zip bombs)."""
    import stat

    zip_path = str(zip_path)
    out_dir = os.path.abspath(str(out_dir))
    if not os.path.isfile(zip_path):
        raise ValueError("模型包文件不存在：%s" % (zip_path,))
    if os.path.getsize(zip_path) > max_total_bytes:
        raise ValueError("模型包 zip 体积超出上限")
    os.makedirs(out_dir, exist_ok=True)
    files = []
    total = 0
    with zipfile.ZipFile(zip_path) as zf:
        infos = zf.infolist()
        if len(infos) > max_files:
            raise ValueError("模型包文件数量超出上限（最多 %d 个）" % max_files)
        for info in infos:
            name = info.filename.replace("\\", "/")
            if name.endswith("/"):
                continue
            if name.startswith("/") or (len(name) > 1 and name[1] == ":") or name.startswith("//"):
                raise ValueError("模型包包含绝对路径：%s" % name)
            parts = [p for p in name.split("/") if p not in ("", ".")]
            if any(p == ".." for p in parts):
                raise ValueError("模型包包含不安全路径（..）：%s" % name)
            mode = (info.external_attr >> 16) & 0xFFFF
            if stat.S_ISLNK(mode):
                raise ValueError("模型包禁止符号链接：%s" % name)
            if info.flag_bits & 0x1:
                raise ValueError("模型包禁止加密条目：%s" % name)
            if info.file_size > max_file_bytes:
                raise ValueError("模型包内单个文件过大：%s" % name)
            total += info.file_size
            if total > max_total_bytes:
                raise ValueError("模型包解压后总体积超出上限")
            if info.file_size > 1024 * 1024 and info.compress_size > 0:
                if info.file_size / float(info.compress_size) > 200:
                    raise ValueError("模型包压缩比异常（疑似 zip 炸弹）：%s" % name)
            target = os.path.abspath(os.path.join(out_dir, *parts))
            if not (target == out_dir or target.startswith(out_dir + os.sep)):
                raise ValueError("模型包路径越界：%s" % name)
            os.makedirs(os.path.dirname(target), exist_ok=True)
            written = 0
            with zf.open(info) as src, open(target, "wb") as dst:
                while True:
                    chunk = src.read(1024 * 1024)
                    if not chunk:
                        break
                    written += len(chunk)
                    if written > max_file_bytes:
                        raise ValueError("模型包内单个文件过大：%s" % name)
                    dst.write(chunk)
            if written != info.file_size:
                raise ValueError("模型包条目大小不符：%s" % name)
            files.append({"path": "/".join(parts), "size": written})
    return {"files": files, "total_bytes": total}


def runtime_check():
    """Exercise the packaged CPU stack without external data or trained weights."""
    import onnxruntime as ort
    from sklearn.cluster import HDBSCAN

    # ONNX ModelProto containing just Mul(X, X), scalar float input and output.
    # All fields are shorter than 128 bytes, so tags/lengths fit in one byte.
    def field(number, value):
        return bytes((number * 8 + 2, len(value))) + value

    def scalar(name):
        tensor_type = bytes((8, 1, 18, 0))
        return field(1, name) + field(2, field(1, tensor_type))

    node = field(1, b"X") * 2 + field(2, b"Y") + field(4, b"Mul")
    graph = field(1, node) + field(2, b"check") + field(11, scalar(b"X")) + field(12, scalar(b"Y"))
    program = bytes((8, 8)) + field(7, graph) + field(8, bytes((16, 13)))
    session = ort.InferenceSession(program, providers=["CPUExecutionProvider"])
    value = session.run(None, {"X": np.array(3, dtype=np.float32)})[0]
    points = np.array([[0.0], [0.01], [0.02], [1.0], [1.01], [1.02]])
    labels = HDBSCAN(min_cluster_size=2, min_samples=1, copy=True).fit_predict(points)
    if float(value) != 9 or len(set(labels)) < 2 or not np.isclose(np.linalg.norm([3, 4]), 5):
        raise RuntimeError("CPU runtime self-check failed")
    return {"numpy": np.__version__, "ort": ort.__version__, "square": float(value),
            "clusters": len(set(labels)), "device": "cpu"}


def handle(req, emit=None):
    cmd = req.get("cmd")
    p = req.get("payload") or {}
    cache_path = p.get("cache_path")
    model_version = p.get("model_version") or MODEL_VERSION
    model_spec = p.get("model")
    if cmd == "runtime_check":
        return runtime_check()
    if cmd == "hello":
        return {"proto": 1, "models": sorted(_S.keys()), "device": "cpu"}
    if cmd == "reference_counts":
        return reference_counts(p["ref"], p["ref_model"])
    if cmd == "build_reference":
        return build_reference(
            p["items"],
            p["out"],
            reuse=p.get("reuse"),
            ref_model=p.get("ref_model"),
            bypass_cache=bool(p.get("bypass_cache")),
            cache_path=cache_path,
            model_version=model_version,
            emit=emit,
            model_spec=model_spec,
            max_per_char=int(p.get("max_per_char", 24)),
        )
    if cmd == "identify":
        return {
            "results": identify(
                p["items"],
                p["ref"],
                int(p.get("top_k", 5)),
                cache_path=cache_path,
                model_version=model_version,
                emit=emit,
                model_spec=model_spec,
            )
        }
    if cmd == "cluster":
        mode = str(p.get("mode") or "hdbscan").strip().lower()
        min_size = p.get("min_cluster_size", p.get("min_size", DEFAULT_MIN_SIZE))
        min_similarity = p.get("min_similarity", DEFAULT_MIN_SIMILARITY)
        max_group_size = p.get("max_group_size", 0)
        return cluster(
            p["items"],
            int(min_size),
            cache_path=cache_path,
            model_version=model_version,
            emit=emit,
            mode=mode,
            min_similarity=min_similarity,
            max_group_size=max_group_size,
            incremental=p.get("incremental"),
            model_spec=model_spec,
        )
    if cmd == "calibrate":
        return calibrate(
            p["items"],
            int(p.get("max_per_char", 24)),
            cache_path=cache_path,
            model_version=model_version,
            emit=emit,
            model_spec=model_spec,
        )
    if cmd == "embed":
        e, meta = compute_embedding(p["path"], model_spec=model_spec)
        return {
            "face": e is not None,
            "feature": e is not None,
            "dim": int(e.shape[0]) if e is not None else 0,
            "detection_mode": meta["detection_mode"],
            "detection": meta["detection"],
            "kind": meta["kind"],
            "preprocess_version": meta["preprocess_version"],
            "embed_dim": meta["embed_dim"],
        }
    if cmd == "inspect_model":
        return inspect_model(model_spec)
    if cmd == "cover_head_box":
        return cover_head_box(
            p["path"],
            detector_path=p.get("detector_path"),
            model_spec=model_spec,
        )
    if cmd == "extract_model_package":
        return extract_model_package(p["zip"], p["out"])
    raise ValueError("unknown cmd: %s" % cmd)


def main():
    # Force UTF-8 on the stdio pipes: on Windows the default is the locale
    # code page (GBK), which would corrupt Chinese character names exchanged
    # with the Rust core.
    try:
        sys.stdin.reconfigure(encoding="utf-8")
        sys.stdout.reconfigure(encoding="utf-8")
        sys.stderr.reconfigure(encoding="utf-8", errors="replace")
    except Exception:
        pass
    # Model loading is lazy. Allow status and package validation without weights.
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            req = json.loads(line)
        except Exception:
            continue
        rid = req.get("id")

        def emit(done, total, _rid=rid):
            # Progress lines share the request id; the final response follows.
            sys.stdout.write(
                json.dumps(
                    {
                        "id": _rid,
                        "event": "progress",
                        "done": int(done),
                        "total": int(total),
                    },
                    ensure_ascii=True,
                )
                + "\n"
            )
            sys.stdout.flush()

        try:
            resp = {"id": rid, "ok": True, "data": handle(req, emit)}
        except Exception as ex:
            resp = {
                "id": rid,
                "ok": False,
                "error": {
                    "code": getattr(ex, "code", "AI_ERROR"),
                    "message": str(ex),
                    "detail": traceback.format_exc()[-600:],
                },
            }
        # ensure_ascii keeps the wire format pure ASCII (\uXXXX escapes), so it
        # survives any locale/code-page mismatch on the read side.
        sys.stdout.write(json.dumps(resp, ensure_ascii=True) + "\n")
        sys.stdout.flush()


if __name__ == "__main__":
    main()
