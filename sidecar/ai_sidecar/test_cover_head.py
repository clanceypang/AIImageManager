"""Automatic cover head framing detector tests (supplement S1 item 6).

No local model weights are required: detector sessions are lightweight fakes
that return deterministic YOLO-style raw rows. A real-model smoke test runs
only when AIMP_E2E_MODELS and AIMP_E2E_COVER_IMAGES are set (isolated
copies outside the repository).
"""
import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import numpy as np
from PIL import Image

import main


class FakeInput:
    name = "input"
    shape = ["batch", 3, 640, 640]


class FakeDetector:
    def __init__(self, rows):
        self.rows = rows
        self.calls = 0

    def get_inputs(self):
        return [FakeInput()]

    def run(self, _outputs, feeds):
        self.calls += 1
        arr = feeds["input"]
        assert arr.shape == (1, 3, 640, 640)
        # Real detector output: [1, 5, anchors] with columns cx,cy,bw,bh,conf.
        raw = np.asarray(self.rows, dtype=np.float32)
        if raw.size == 0:
            raw = np.zeros((0, 5), dtype=np.float32)
        out = raw.T[None, :, :]
        return [out]


# 640x640 image => letterbox r=1, dx=dy=0; boxes are in canvas pixels.
FACE = (320.0, 288.0, 128.0, 128.0, 0.848834)


def rows_single():
    cx, cy, bw, bh, conf = FACE
    return [
        [cx, cy, bw, bh, conf],
        [cx + 0.2, cy, bw - 0.4, bh + 0.3, 0.845],
        [cx - 0.3, cy + 0.1, bw + 0.2, bh - 0.5, 0.84],
        [cx, cy + 0.1, bw, bh, 0.82],
        [cx + 0.1, cy, bw, bh, 0.2657],  # same face below DET_CONF
    ]


class CoverHeadBoxTests(unittest.TestCase):
    def setUp(self):
        main._MODEL_SESSIONS.clear()
        self._tmp = tempfile.TemporaryDirectory()
        self.img_path = os.path.join(self._tmp.name, "cover.png")
        Image.new("RGB", (640, 640), (80, 90, 100)).save(self.img_path)

    def tearDown(self):
        self._tmp.cleanup()
        main._MODEL_SESSIONS.clear()

    def run_box(self, rows, detector_name="fake-det.onnx"):
        fake = FakeDetector(rows)
        with patch.object(main, "_load_session", return_value=fake):
            res = main.cover_head_box(self.img_path, detector_path=detector_name)
        return res, fake

    def test_single_face_nms_dedupes_anchors_and_matches_old_detect(self):
        res, fake = self.run_box(rows_single())
        self.assertEqual(fake.calls, 1)
        self.assertEqual(res["status"], "ok")
        self.assertEqual(res["face_count"], 1)
        self.assertEqual(res["low_face_count"], 1)
        self.assertEqual(res["unmatched_low_count"], 0)
        self.assertTrue(res["reliable"])
        self.assertEqual(res["reason_code"], "reliable_single")
        for got, exp in zip(res["best_box"], [0.4, 0.35, 0.6, 0.55]):
            self.assertAlmostEqual(got, exp, places=6)
        self.assertAlmostEqual(res["confidence"], 0.848834, places=6)
        self.assertEqual(res["width"], 640)
        self.assertEqual(res["height"], 640)

        # Existing detect() still returns the exact same best box/confidence.
        main._S.clear()
        with patch.object(main, "_get_session", return_value=FakeDetector(rows_single())):
            old_box, old_conf = main.detect(Image.new("RGB", (640, 640), (80, 90, 100)))
        px = res["pixel_box"]
        for got, exp in zip(old_box, px):
            self.assertAlmostEqual(float(got), float(exp), places=2)
        self.assertAlmostEqual(float(old_conf), res["confidence"], places=5)

    def test_multiple_faces_degrade(self):
        rows = [
            [200.0, 300.0, 100.0, 100.0, 0.86],
            [201.0, 300.0, 100.0, 101.0, 0.85],
            [440.0, 300.0, 100.0, 100.0, 0.84],
        ]
        res, _ = self.run_box(rows)
        self.assertEqual(res["status"], "ok")
        self.assertEqual(res["face_count"], 2)
        self.assertFalse(res["reliable"])
        self.assertEqual(res["reason_code"], "multiple_faces")
        self.assertAlmostEqual(res["confidence"], 0.86, places=4)

    def test_no_face_and_below_threshold_boxes(self):
        res, _ = self.run_box([], "fake-none.onnx")
        self.assertEqual(res["status"], "no_face")
        self.assertEqual(res["face_count"], 0)
        self.assertIsNone(res["best_box"])
        self.assertIsNone(res["confidence"])
        self.assertFalse(res["reliable"])
        self.assertEqual(res["reason_code"], "no_face")

        # Only a sub-DET_CONF box: counted as low suspicion, no high face.
        res2, _ = self.run_box([[320.0, 288.0, 128.0, 128.0, 0.25]], "fake-low0.onnx")
        self.assertEqual(res2["status"], "no_face")
        self.assertEqual(res2["face_count"], 0)
        self.assertEqual(res2["low_face_count"], 1)
        self.assertFalse(res2["reliable"])
        self.assertEqual(res2["reason_code"], "no_face")

    def test_low_confidence_single_box_is_not_reliable(self):
        res, _ = self.run_box([[320.0, 288.0, 128.0, 128.0, 0.45]], "fake-low.onnx")
        self.assertEqual(res["status"], "ok")
        self.assertEqual(res["face_count"], 1)
        self.assertFalse(res["reliable"])
        self.assertEqual(res["reason_code"], "low_confidence")
        self.assertAlmostEqual(res["confidence"], 0.45, places=6)

        # Exactly at/above the 0.60 gate is reliable once box sanity passes.
        res2, _ = self.run_box([[320.0, 288.0, 128.0, 128.0, 0.60]], "fake-gate.onnx")
        self.assertTrue(res2["reliable"])
        res3, _ = self.run_box([[320.0, 288.0, 128.0, 128.0, 0.5999]], "fake-gate2.onnx")
        self.assertFalse(res3["reliable"])
        self.assertEqual(res3["reason_code"], "low_confidence")

    def test_weak_additional_face_triggers_multi_suspect(self):
        rows = rows_single() + [[120.0, 300.0, 90.0, 90.0, 0.22]]
        res, _ = self.run_box(rows, "fake-suspect.onnx")
        self.assertEqual(res["face_count"], 1)
        self.assertEqual(res["low_face_count"], 2)
        self.assertEqual(res["unmatched_low_count"], 1)
        self.assertFalse(res["reliable"])
        self.assertEqual(res["reason_code"], "multi_suspect")

    def test_box_sanity_gate_rejects_edge_and_degenerate_boxes(self):
        # Touching the left/top edge (x0 < 0).
        edge, _ = self.run_box([[41.0, 288.0, 100.0, 128.0, 0.85]], "fake-edge.onnx")
        self.assertEqual(edge["face_count"], 1)
        self.assertFalse(edge["reliable"])
        self.assertEqual(edge["reason_code"], "box_invalid")

        # Degenerate zero width.
        degen, _ = self.run_box([[320.0, 288.0, 0.0, 128.0, 0.85]], "fake-degen.onnx")
        self.assertFalse(degen["reliable"])
        self.assertEqual(degen["reason_code"], "box_invalid")

        # Abnormal aspect ratio (very wide flat box).
        flat, _ = self.run_box([[320.0, 288.0, 600.0, 40.0, 0.85]], "fake-flat.onnx")
        self.assertFalse(flat["reliable"])
        self.assertEqual(flat["reason_code"], "box_invalid")

    def test_nms_helper_suppresses_duplicates_and_high_containment(self):
        boxes = [
            {"box": [0.2, 0.2, 0.5, 0.5], "score": 0.9},
            {"box": [0.21, 0.21, 0.51, 0.51], "score": 0.8},
            {"box": [0.6, 0.2, 0.9, 0.5], "score": 0.7},
            {"box": [0.22, 0.22, 0.40, 0.40], "score": 0.6},  # contained
        ]
        kept = main._nms_boxes(boxes)
        self.assertEqual([round(k["score"], 2) for k in kept], [0.9, 0.7])

    def test_handle_command_and_decode_errors(self):
        fake = FakeDetector(rows_single())
        with patch.object(main, "_load_session", return_value=fake):
            res = main.handle({
                "cmd": "cover_head_box",
                "payload": {"path": self.img_path, "detector_path": "fake-handle.onnx"},
            })
        self.assertTrue(res["reliable"])
        self.assertEqual(res["face_count"], 1)
        self.assertIn("thresholds", res)

        corrupt = os.path.join(self._tmp.name, "corrupt.jpg")
        Path(corrupt).write_bytes(b"not an image" * 40)
        with patch.object(main, "_load_session", return_value=FakeDetector([])):
            with self.assertRaises(main.ImageDecodeError) as ctx:
                main.cover_head_box(corrupt, detector_path="fake-bad.onnx")
        self.assertEqual(ctx.exception.code, "IMAGE_DECODE_ERROR")

        with self.assertRaises(main.ImageDecodeError) as ctx2:
            main.cover_head_box(os.path.join(self._tmp.name, "missing.jpg"),
                                detector_path="fake-missing.onnx")
        self.assertEqual(ctx2.exception.code, "IMAGE_MISSING")


class RealModelSmoke(unittest.TestCase):
    def test_real_detector_smoke_if_configured(self):
        models = os.environ.get("AIMP_E2E_MODELS")
        images = os.environ.get("AIMP_E2E_COVER_IMAGES")
        if not models or not images:
            self.skipTest("AIMP_E2E_MODELS / AIMP_E2E_COVER_IMAGES not set")
        det = os.path.join(models, "face_detect_best_s.onnx")
        if not os.path.isfile(det) or not os.path.isdir(images):
            self.skipTest("real model/image fixture directory missing")
        found_single = False
        found_multi = False
        for name in sorted(os.listdir(images)):
            if not name.lower().endswith((".jpg", ".jpeg", ".png")):
                continue
            path = os.path.join(images, name)
            try:
                res = main.cover_head_box(path, detector_path=det)
            except main.ImageDecodeError:
                continue
            self.assertIn("reliable", res)
            if "single" in name or "yunxi" in name:
                if res["reliable"]:
                    found_single = True
                    self.assertEqual(res["face_count"], 1)
                    self.assertGreaterEqual(res["confidence"], main.COVER_HEAD_CONF)
            if "multi" in name:
                self.assertGreaterEqual(res["face_count"], 2)
                self.assertFalse(res["reliable"])
                found_multi = True
            if "noface" in name:
                self.assertEqual(res["face_count"], 0)
                self.assertFalse(res["reliable"])
            if name.startswith("edge_"):
                self.assertFalse(res["reliable"])
                self.assertEqual(res["reason_code"], "box_invalid")
            if name.startswith("weak_") and "lowconf" in name:
                self.assertFalse(res["reliable"])
                self.assertEqual(res["reason_code"], "low_confidence")
        self.assertTrue(found_single, "expected at least one reliable single-face fixture")
        self.assertTrue(found_multi, "expected at least one multi-face fixture")


if __name__ == "__main__":
    unittest.main()
