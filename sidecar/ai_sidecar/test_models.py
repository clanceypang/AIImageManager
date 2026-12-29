"""Adapter, preprocessing, cache-isolation and package-extraction tests.

No local model weights are required: inference sessions are lightweight fakes
that record the preprocessed tensor and return deterministic features.
"""
import os
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

import numpy as np
from PIL import Image

import main


class FakeInput:
    name = "input"
    shape = ["batch", 3, 224, 224]


class FakeSession:
    def __init__(self, out_fn):
        self.out_fn = out_fn
        self.calls = []

    def get_inputs(self):
        return [FakeInput()]

    def run(self, _outputs, feeds):
        arr = feeds["input"]
        self.calls.append(arr.copy())
        return [self.out_fn(arr)]


def make_image(path, size=(64, 48), color=(90, 120, 150)):
    Image.new("RGB", size, color).save(path)


class AdapterTests(unittest.TestCase):
    def test_spec_validation_rejects_unknown_kind_preprocess_and_dim(self):
        with self.assertRaises(ValueError):
            main.normalize_model_spec({"kind": "x", "preprocess_version": "x", "embed_dim": 1, "embed_path": "p"})
        with self.assertRaises(ValueError):
            main.normalize_model_spec({"kind": "ccip", "preprocess_version": "bad", "embed_dim": 768, "embed_path": "p"})
        with self.assertRaises(ValueError):
            main.normalize_model_spec({"kind": "ccip", "preprocess_version": "ccip-384-clip-v1", "embed_dim": 512, "embed_path": "p"})
        with self.assertRaises(ValueError):
            main.normalize_model_spec({"kind": "arcface", "preprocess_version": "arcface-crop112-m020-v1", "embed_dim": 512, "embed_path": "p"})
        spec = main.normalize_model_spec({"kind": "dinov2", "preprocess_version": "dinov2-224-imagenet-v1", "embed_dim": 384, "embed_path": "p"})
        self.assertEqual(spec["detection_mode"], "whole_image")
        self.assertFalse(spec["legacy"])

    def test_ccip_preprocessing_is_384_clip_whole_image_and_normalized(self):
        ccip = FakeSession(lambda a: np.arange(768, dtype=np.float32).reshape(1, 768) + 1.0)
        spec = {"kind": "ccip", "preprocess_version": "ccip-384-clip-v1", "embed_dim": 768, "embed_path": "ccip.onnx"}
        with tempfile.TemporaryDirectory() as d, patch.object(main, "_get_session", return_value=ccip):
            p = os.path.join(d, "a.png")
            make_image(p)
            vec, meta = main.compute_embedding(p, spec)
            self.assertEqual(vec.shape, (768,))
            self.assertAlmostEqual(float(np.linalg.norm(vec)), 1.0, places=5)
            self.assertEqual(meta["detection_mode"], "whole_image")
            self.assertEqual(meta["detection"], "not_run")
            batch = ccip.calls[0]
            self.assertEqual(batch.shape, (1, 3, 384, 384))
            # Pixels: (120/255 - CLIP_MEAN) / CLIP_STD roughly at channel 0.
            expected0 = (90 / 255.0 - float(main.CLIP_MEAN[0])) / float(main.CLIP_STD[0])
            self.assertAlmostEqual(float(batch[0, 0, 0, 0]), expected0, places=4)

    def test_dinov2_uses_224_imagenet_and_takes_cls_token(self):
        token_out = np.zeros((1, 257, 384), dtype=np.float32)
        token_out[0, 0, :] = 2.0
        token_out[0, 1, :] = 100.0  # patch token must not be used
        dino = FakeSession(lambda _a: token_out)
        spec = {"kind": "dinov2", "preprocess_version": "dinov2-224-imagenet-v1", "embed_dim": 384, "embed_path": "dino.onnx"}
        with tempfile.TemporaryDirectory() as d, patch.object(main, "_get_session", return_value=dino):
            p = os.path.join(d, "b.png")
            make_image(p)
            vec, meta = main.compute_embedding(p, spec)
            self.assertEqual(vec.shape, (384,))
            self.assertAlmostEqual(float(vec[0]), 1.0 / 384 ** 0.5, places=5)
            self.assertEqual(meta["detection_mode"], "whole_image")
            self.assertEqual(dino.calls[0].shape, (1, 3, 224, 224))
            expected0 = (90 / 255.0 - float(main.IMAGENET_MEAN[0])) / float(main.IMAGENET_STD[0])
            self.assertAlmostEqual(float(dino.calls[0][0, 0, 0, 0]), expected0, places=4)

    def test_arcface_no_face_semantics_are_distinct_from_whole_image(self):
        spec = {"kind": "arcface", "preprocess_version": "arcface-crop112-m020-v1", "embed_dim": 512,
                "embed_path": "arc.onnx", "detector_path": "det.onnx"}
        with tempfile.TemporaryDirectory() as d:
            p = os.path.join(d, "c.png")
            make_image(p)
            with patch.object(main, "detect", return_value=None):
                vec, meta = main.compute_embedding(p, spec)
            self.assertIsNone(vec)
            self.assertEqual(meta["detection_mode"], "face_box")
            self.assertEqual(meta["detection"], "no_face")
            # A whole-image model still yields a real feature on the same image.
            ccip = FakeSession(lambda _a: np.ones((1, 768), dtype=np.float32))
            cspec = {"kind": "ccip", "preprocess_version": "ccip-384-clip-v1", "embed_dim": 768, "embed_path": "c.onnx"}
            with patch.object(main, "_get_session", return_value=ccip):
                vec2, meta2 = main.compute_embedding(p, cspec)
            self.assertIsNotNone(vec2)
            self.assertEqual(meta2["detection"], "not_run")

    def test_cache_isolation_between_model_namespaces_and_dimensions(self):
        spec_arc = {"kind": "arcface", "preprocess_version": "arcface-crop112-m020-v1", "embed_dim": 512,
                    "embed_path": "arc.onnx", "detector_path": "det.onnx"}
        spec_ccip = {"kind": "ccip", "preprocess_version": "ccip-384-clip-v1", "embed_dim": 768, "embed_path": "ccip.onnx"}
        with tempfile.TemporaryDirectory() as d:
            cache = os.path.join(d, "cache.sqlite")
            item = {"key": "hash1", "path": os.path.join(d, "x.png")}
            e_a = np.ones(512, dtype=np.float32)
            e_b = np.ones(768, dtype=np.float32) * 2
            with patch.object(main, "embed_image", side_effect=lambda path, model_spec=None, margin=None: (
                e_a if main.normalize_model_spec(model_spec)["kind"] == "arcface" else e_b
            )) as emb:
                got_a = main.embed_cached(item, cache, "ns-arc", spec_arc)
                got_b = main.embed_cached(item, cache, "ns-ccip", spec_ccip)
                self.assertEqual(got_a.shape, (512,))
                self.assertEqual(got_b.shape, (768,))
                self.assertEqual(emb.call_count, 2)
                # Second calls hit their own namespace (never cross-hit).
                np.testing.assert_array_equal(main.embed_cached(item, cache, "ns-arc", spec_arc), got_a)
                np.testing.assert_array_equal(main.embed_cached(item, cache, "ns-ccip", spec_ccip), got_b)
                self.assertEqual(emb.call_count, 2)
                # A corrupted/mismatched dimension row is recomputed, not reused.
                conn = main._cache_conn(cache)
                conn.execute("UPDATE embed_cache SET dim = 7 WHERE model_version = 'ns-arc'")
                conn.commit()
                got_a2 = main.embed_cached(item, cache, "ns-arc", spec_arc)
                self.assertEqual(got_a2.shape, (512,))
                self.assertEqual(emb.call_count, 3)
                conn.close()
                main._CACHE_CONN.pop(cache, None)

    def test_identify_rejects_reference_dimension_mismatch(self):
        spec = {"kind": "dinov2", "preprocess_version": "dinov2-224-imagenet-v1", "embed_dim": 384, "embed_path": "d.onnx"}
        with tempfile.TemporaryDirectory() as d:
            ref = Path(d) / "ref.npz"
            np.savez(ref, names=np.array(["A"], dtype=str),
                     embeddings=np.ones((1, 512), dtype=np.float32),
                     model="other", keys=np.array(["k"], dtype=str),
                     no_face_keys=np.array([], dtype=str))
            with self.assertRaises(ValueError) as ctx:
                main.identify([{"id": 1, "path": "x"}], str(ref), model_spec=spec)
            self.assertIn("维度", str(ctx.exception))


class ZipPackageTests(unittest.TestCase):
    def test_extract_rejects_traversal_and_symlink_entries(self):
        with tempfile.TemporaryDirectory() as d:
            bad = Path(d) / "bad.zip"
            with zipfile.ZipFile(bad, "w") as zf:
                zf.writestr("../escape.txt", b"x")
            with self.assertRaises(ValueError) as ctx:
                main.extract_model_package(str(bad), str(Path(d) / "out"))
            self.assertIn("..", str(ctx.exception))

            sym = Path(d) / "sym.zip"
            with zipfile.ZipFile(sym, "w") as zf:
                info = zipfile.ZipInfo("link")
                info.external_attr = (0o120777 << 16)
                zf.writestr(info, "target")
            with self.assertRaises(ValueError) as ctx:
                main.extract_model_package(str(sym), str(Path(d) / "out2"))
            self.assertIn("符号链接", str(ctx.exception))

    def test_extract_valid_package(self):
        with tempfile.TemporaryDirectory() as d:
            good = Path(d) / "good.zip"
            with zipfile.ZipFile(good, "w") as zf:
                zf.writestr("model-package.json", b"{}")
                zf.writestr("weights/w.onnx", b"abc")
            out = Path(d) / "out"
            res = main.extract_model_package(str(good), str(out))
            self.assertEqual(res["total_bytes"], 5)
            self.assertEqual((out / "weights" / "w.onnx").read_bytes(), b"abc")


if __name__ == "__main__":
    unittest.main()
