import unittest

import numpy as np

from motion_quality import residuals


class MotionQualityTest(unittest.TestCase):
    def test_motion_and_constant_bias_have_no_temporal_residual(self):
        ref = np.arange(48, dtype=np.float32).reshape(3, 2, 2, 4)
        scores = residuals(ref + 4, ref)
        self.assertEqual(scores["rgb"]["mae"], 4)
        self.assertEqual(scores["delta_rgb"]["max"], 0)

    def test_alternating_errors_do_not_cancel(self):
        ref = np.full((3, 2, 2, 4), 128, dtype=np.float32)
        frames = ref.copy()
        frames[1, ..., :3] -= 16
        frames[0, ..., 3] += 8
        scores = residuals(frames, ref)
        self.assertEqual(scores["delta_rgb"]["mae"], 16)
        self.assertEqual(scores["delta_alpha"]["max"], 8)
        self.assertEqual(scores["delta_alpha"]["mae"], 4)
