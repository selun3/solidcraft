import unittest
from pathlib import Path
from unittest.mock import patch

import numpy as np

from denoise_motion import compare_filters


def fake(stem, spp):
    step = int(stem.name.split("-")[1])
    filtered = stem.parts[0] == "still"
    options = {"seed": 3 if spp == 256 else 7, "denoise": filtered}
    pixels = np.zeros((1, 1, 4), dtype=np.float32)
    pixels[..., :3] = 100 + step + (2 if filtered else 0)
    return ({}, options), step * .006, pixels


class DenoiseTest(unittest.TestCase):
    def test_common_reference(self):
        with patch("denoise_motion.read", fake):
            result = compare_filters(Path("still"), Path("raw"), 3)
        self.assertEqual(result["still"][16]["A"]["rgb"]["mae"], 2)
        self.assertEqual(result["still"][16]["A"]["delta_rgb"]["max"], 0)
        self.assertEqual(result["unfiltered"][64]["B"]["rgb"]["mae"], 0)

    def test_reject_mismatch(self):
        for issue in ("denoise", "seed", "settings", "alpha", "pose", "shared"):
            def invalid(stem, spp):
                cfg, yaw, pixels = fake(stem, spp)
                if issue == "shared":
                    cfg[1]["seed"] = 7
                elif stem == Path("still/split/matte-2-64"):
                    if issue == "denoise":
                        cfg[1]["denoise"] = False
                    if issue == "seed":
                        cfg[1]["seed"] += 1
                    if issue == "settings":
                        cfg[0]["map"] = "other"
                    if issue == "alpha":
                        pixels[..., 3] = 1
                    if issue == "pose":
                        yaw += .01
                return cfg, yaw, pixels

            with self.subTest(issue=issue), patch("denoise_motion.read", invalid):
                with self.assertRaises(ValueError):
                    compare_filters(Path("still"), Path("raw"), 3)
