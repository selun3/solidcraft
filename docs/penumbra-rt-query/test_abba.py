"""Small analytic two-layer fixture for the shared verifier, no GPU required."""
import tempfile
import unittest
from collections import Counter
from pathlib import Path

import numpy as np

from scene import END, MISS, RAY, RESULT, audit


class SharedVerifier(unittest.TestCase):
    def compare(self, a, b, control="bvh.bin"):
        triangles = np.array([[[0., 0., z], [1., 0., z], [0., 1., z]] for z in [2., 1.]])
        files = {"rays.bin": RAY.pack(.25, .25, 0., END, 0., 0., 1., 0., MISS, 0, 0, 0)}
        with tempfile.TemporaryDirectory(dir=".") as scratch:
            work = Path(scratch)
            for name, blob in files.items():
                (work / name).write_bytes(blob)
            (work / control).write_bytes(a)
            (work / "scene.bin").write_bytes(b)
            return audit(work, files, triangles, [(1, (0., 0., 0.))], Counter())

    def test_refined_distance_keeps_the_raw_winner_and_count(self):
        good = RESULT.pack(1, 1., 2, 1)
        raw = RESULT.pack(1, 1.01, 2, 1)
        report = self.compare(raw, good, "raw_rt.bin")
        self.assertTrue(report["refinement_pass"])
        self.assertFalse(report["both_arms_pass"])
        self.assertEqual(report["raw_rt"]["distance_outside_tolerance"], 1)
        for bad in [RESULT.pack(0, 2., 2, 1), RESULT.pack(1, 1., 1, 1)]:
            self.assertFalse(self.compare(bad, good, "raw_rt.bin")["refinement_pass"])
        self.assertFalse(self.compare(good, raw, "raw_rt.bin")["refinement_pass"])

    def test_both_arms_require_independent_agreement(self):
        good = RESULT.pack(1, 1., 2, 1)
        wrong = RESULT.pack(0, 2., 2, 1)
        self.assertTrue(self.compare(good, good)["both_arms_pass"])
        self.assertFalse(self.compare(wrong, wrong)["both_arms_pass"])
        for bad in [wrong, RESULT.pack(1, 1., 1, 1), RESULT.pack(1, 1.01, 2, 1)]:
            self.assertFalse(self.compare(good, bad)["both_arms_pass"])
            self.assertFalse(self.compare(bad, good)["both_arms_pass"])
        with self.assertRaises(ValueError):
            self.compare(good, b"")


if __name__ == "__main__":
    unittest.main()
