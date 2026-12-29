"""Synthetic vectors and images only. Run with python -m unittest from this directory."""
import os
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

import numpy as np
from PIL import Image
import main


class ReferenceTest(unittest.TestCase):
    def test_archive_metadata_counts_image_rows_without_inference(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "old-v3.npz"
            np.savez(path, names=["甲", "甲", "乙"], keys=["k", "k", "x"],
                     no_face_keys=["y"], model="test")
            with patch.object(main, "embed_image", side_effect=AssertionError):
                self.assertEqual(main.handle({"cmd": "reference_counts", "payload": {
                    "ref": path, "ref_model": "test"}}),
                    {"used": {"甲": 2, "乙": 1}, "no_face": 1})
                with self.assertRaises(ValueError):
                    main.reference_counts(path, "other")
            path.unlink()

    def test_reuse_matches_fresh_after_rename_move_delete_and_change(self):
        def vector(item, *_):
            if item["key"] == "none":
                return None
            return np.array([ord(item["key"]), 1.0], dtype=np.float32)

        def row(name, key):
            return {"char": name, "key": key, "path": key}

        with tempfile.TemporaryDirectory() as folder, patch.object(
            main, "embed_cached", side_effect=vector
        ) as embed:
            prev, updated, fresh = (str(Path(folder) / (n + ".npz"))
                                    for n in ("prev", "updated", "fresh"))
            main.build_reference([row("A", "a"), row("A", "b"), row("B", "c"),
                                  row("C", "none")], prev)
            new = [row("B", "a"), row("D", "c"), row("D", "d"), row("E", "none")]
            embed.reset_mock()
            stats = main.build_reference(new, updated, reuse=prev)
            self.assertEqual(stats["reused"], 3)
            self.assertEqual(embed.call_count, 1)
            main.build_reference(new, fresh)
            names, vectors = main.load_reference(updated)
            full_names, full_vectors = main.load_reference(fresh)
            self.assertEqual(names, ["B", "D", "D"])
            self.assertEqual(names, full_names)
            np.testing.assert_array_equal(vectors, full_vectors)
            self.assertEqual(main.build_reference(new, fresh, reuse=prev,
                                                 model_version="other")["reused"], 0)

    def test_load_rgb_decodes_ultra_high_res_jpeg_safely(self):
        # 14000x13000 = 182 MP > Pillow default 178.96 MP DecompressionBombError
        with tempfile.TemporaryDirectory() as folder:
            jpg = Path(folder) / "huge_portrait.jpg"
            prev = Image.MAX_IMAGE_PIXELS
            try:
                Image.MAX_IMAGE_PIXELS = None
                im = Image.new("RGB", (14000, 13000), (120, 150, 180))
                im.save(jpg, format="JPEG", quality=40)
            finally:
                Image.MAX_IMAGE_PIXELS = prev
            rgb = main.load_rgb(str(jpg))
            self.assertEqual(rgb.mode, "RGB")
            self.assertLessEqual(max(rgb.size), main.MAX_RGB_LONG_EDGE)
            self.assertGreater(min(rgb.size), 0)
            # Global Pillow limit must be restored after load_rgb returns.
            self.assertEqual(Image.MAX_IMAGE_PIXELS, prev)

    def test_load_rgb_blocks_true_pixel_and_file_size_bombs(self):
        with tempfile.TemporaryDirectory() as folder:
            sample = Path(folder) / "normal.jpg"
            Image.new("RGB", (64, 64), (10, 20, 30)).save(sample, format="JPEG")

            # 1) Exceeds MAX_SAFE_IMAGE_PIXELS (500 MP > 400 MP)
            class FakeHugeImage:
                size = (25000, 20000)
                format = "JPEG"
                mode = "RGB"
                info = {}

                def __enter__(self):
                    return self

                def __exit__(self, *args):
                    return False

            with patch.object(Image, "open", return_value=FakeHugeImage()):
                with self.assertRaises(main.ImageDecodeError) as ctx:
                    main.load_rgb(str(sample))
                self.assertEqual(ctx.exception.code, "IMAGE_TOO_LARGE")

            # 2) Exceeds MAX_IMAGE_FILE_BYTES (> 128 MiB)
            with patch.object(
                os, "stat", return_value=SimpleNamespace(st_size=main.MAX_IMAGE_FILE_BYTES + 1)
            ):
                with self.assertRaises(main.ImageDecodeError) as ctx:
                    main.load_rgb(str(sample))
                self.assertEqual(ctx.exception.code, "IMAGE_TOO_LARGE")

    def test_load_reference_closes_handle_for_windows_replace(self):
        with tempfile.TemporaryDirectory() as folder:
            target = Path(folder) / "ai_reference.npz"
            replacement = Path(folder) / "replacement.npz"
            np.savez(
                target,
                names=np.array(["Alice"], dtype=str),
                embeddings=np.ones((1, 4), dtype=np.float32),
            )
            np.savez(
                replacement,
                names=np.array(["Bob"], dtype=str),
                embeddings=np.zeros((1, 4), dtype=np.float32),
            )
            names, embs = main.load_reference(str(target))
            self.assertEqual(names, ["Alice"])
            self.assertEqual(embs.shape, (1, 4))
            # On Windows an unclosed NpzFile would raise PermissionError here.
            os.replace(str(replacement), str(target))
            names2, _ = main.load_reference(str(target))
            self.assertEqual(names2, ["Bob"])
