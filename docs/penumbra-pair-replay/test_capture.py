from pathlib import Path
import tempfile
import unittest

import numpy as np

from capture import audit


class CaptureTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.geometry = np.zeros((3, 36), dtype="<f4")
        for i, t in enumerate(self.geometry):
            t[:12] = [0, 0, 2-i, 9, 0, 1, 2-i, 0, 1, 0, 2-i, 0]
            t[16], t[35] = i+1, 1
        self.row = np.array([.25, .25, 0, 0, 0, 0, 1, 2, 0, 0, 0, 1,
                             0, 1, 0, -1, 1, 1, 0, 2, 0, 0, 1, 1], dtype="<f4")

    def check(self):
        self.geometry.tofile(self.root / "geometry")
        self.row.tofile(self.root / "snapshot")
        return audit(self.root / "geometry", self.root / "snapshot", self.root / "output")

    def test_exact(self):
        self.assertEqual(self.check()["agree"], 1)
        batch = self.root / "output/batch-000000"
        self.assertEqual((batch / "queries.bin").stat().st_size, 144)
        self.assertEqual((batch / "expected.bin").read_bytes(), bytes([2, 0, 0, 0]))

    def test_wrong_owner(self):
        self.geometry[1, 3] = 4
        with self.assertRaisesRegex(ValueError, "shell"):
            self.check()

    def test_excluded_plane(self):
        self.row[15] = 2
        self.geometry[2, 16] = self.geometry[1, 16]
        with self.assertRaisesRegex(ValueError, "plane"):
            self.check()

    def test_wrong_choice(self):
        self.row[19] = 1
        with self.assertRaisesRegex(ValueError, "winner"):
            self.check()

    def test_orientation(self):
        self.row[16] = 0
        with self.assertRaisesRegex(ValueError, "orientation"):
            self.check()

    def test_duplicate_pixel(self):
        self.row = np.tile(self.row, 2)
        with self.assertRaisesRegex(ValueError, "film location"):
            self.check()

    def test_empty(self):
        self.row[:] = 0
        with self.assertRaisesRegex(ValueError, "no same-shell"):
            self.check()
