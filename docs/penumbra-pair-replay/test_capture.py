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
                             0, 1, 0, -1, 1, 1, 0, 2, 0, 0, 1, 1, 0, 1, 0, 0, 0, 9, 0, 0], dtype="<f4")

    def check(self):
        self.geometry.tofile(self.root / "geometry")
        self.row.tofile(self.root / "snapshot")
        return audit(self.root / "geometry", self.root / "snapshot", self.root / "output")

    def test_exact(self):
        self.assertEqual(self.check()["agree"], 1)
        batch = self.root / "output/batch-000000"
        self.assertEqual((batch / "queries.bin").stat().st_size, 144)
        self.assertEqual((batch / "expected.bin").read_bytes(), bytes([2, 0, 0, 0]))

    def test_grazing_ring(self):
        # Frame high, pixel (405, 220), sample 2. Renumber triangles
        # 3624 and 3625 without changing the binary32 coordinates.
        a = [15.782299, 2.920553, -4.9497476]
        b = [15.4306965, 4.416359, -4.9497476]
        c = [16.50677, 4.7243376, -5.8589687]
        d = [15.964029, 6.320014, -5.8589687]
        for t, vertices in zip(self.geometry, [[a, b, c], [b, d, c]]):
            t[:12].reshape(3, 4)[:, :3] = vertices
            t[3] = 1
        self.row[:] = [-1.4415486, -120.12328, 34.544456, 0,
                       .13061269, .9444479, -.30159324, 131.97577,
                       0, 0, 0, 131.97577, 0, 1, 2, -1, 0, 1, 1, 2,
                       405, 220, 640, 400, 30, 34, 0, 1, 0, 1, 0, 0]
        data = self.check()
        self.assertEqual(data["different"], 1)
        batch = self.root / "output/batch-000000"
        self.assertEqual(int.from_bytes((batch / "expected.bin").read_bytes(), "little"), 1)
        self.assertEqual(int.from_bytes((batch / "owners.bin").read_bytes()[-4:], "little"), 2)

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

    def test_missing_interior(self):
        self.row[24:27] = [1, 2, 1]
        with self.assertRaisesRegex(ValueError, "priority"):
            self.check()

    def test_interior(self):
        self.row[3] = 9
        self.row[16:18] = 0
        self.row[31] = 1
        self.row[24:27] = [3, 5, 2]
        data = self.check()
        self.assertEqual(data["inside"], 1)
        self.assertEqual(data["events"]["interior_comparisons"], 2)

    def nested(self):
        self.geometry[2, 3] = 4
        self.geometry[:2, 17] = 4
        self.row[28:32] = [4, 9, 1, 0]
        self.row[3] = 4

    def test_nested_entry(self):
        self.nested()
        self.assertEqual(self.check()["nested_entry"], 1)

    def test_nested_exit(self):
        self.nested()
        self.row[3] = 9
        self.row[31] = 1
        self.row[16:18] = 0
        self.row[24:27] = [1, 1, 1]
        self.assertEqual(self.check()["nested_exit"], 1)

    def test_unrelated_medium(self):
        self.nested()
        self.row[3] = 3
        with self.assertRaisesRegex(ValueError, "medium"):
            self.check()

    def test_cycle(self):
        self.nested()
        self.geometry[2, 17] = 9
        with self.assertRaisesRegex(ValueError, "cyclic"):
            self.check()

    def test_disabled_nesting(self):
        self.nested()
        self.row[30] = 0
        with self.assertRaisesRegex(ValueError, "flag"):
            self.check()

    def test_empty(self):
        self.row[:] = 0
        with self.assertRaisesRegex(ValueError, "no same-shell"):
            self.check()
