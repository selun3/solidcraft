import unittest
from pathlib import Path
from unittest.mock import patch

import numpy as np

from compare_motion import compare


def sample(stem, spp):
    step = int(stem.name.split("-")[-2])
    pixels = np.zeros((2, 2, 4), dtype=np.float32)
    pixels[..., :3] = step
    if stem.parent.name == "B" and step == 2:
        pixels[..., :3] += 5
    return ({}, {"seed": 2 if spp == 256 else 1}), step * .006, pixels


class CompareTest(unittest.TestCase):
    def test_isolated_transition(self):
        with patch("compare_motion.read", sample):
            report = compare(Path(), "test-motion", 5)
        self.assertEqual(report["B"][16]["transition_rgb_mae"], [0, 5, 5, 0])
        self.assertEqual(report["A"][64]["delta_rgb"]["max"], 0)

    def test_reject_invalid_sequences(self):
        for issue in ("camera", "alpha", "seed", "settings", "static", "shared"):
            def invalid(stem, spp):
                cfg, yaw, pixels = sample(stem, spp)
                if issue == "shared":
                    cfg[1]["seed"] = 1
                if stem.name.endswith("-3-256"):
                    if issue == "camera":
                        yaw += .001
                    if issue == "alpha":
                        pixels[..., 3] = 1
                    if issue == "settings":
                        cfg[0]["lighting"] = "other"
                    if issue == "seed":
                        cfg[1]["seed"] += 1
                    if issue == "static":
                        pixels[..., :3] = 2
                return cfg, yaw, pixels

            with self.subTest(issue=issue), patch("compare_motion.read", invalid):
                with self.assertRaises(ValueError):
                    compare(Path(), "test-motion", 4)
