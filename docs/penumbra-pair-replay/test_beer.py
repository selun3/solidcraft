import unittest

import numpy as np

from beer import check


class BeerTest(unittest.TestCase):
    def setUp(self):
        self.pixels = np.ones((64, 64, 4), dtype=np.float32)
        self.pixels[:, :, :3] = [.64403642, .64403642, .68386141]

    def test_reference(self):
        self.assertLess(check(self.pixels), 1e-6)

    def test_bad_channel(self):
        self.pixels[31, 32, 2] += .001
        with self.assertRaisesRegex(ValueError, "attenuation"):
            check(self.pixels)

    def test_transparency(self):
        self.pixels[32, 31, 3] = .5
        with self.assertRaisesRegex(ValueError, "coverage"):
            check(self.pixels)

    def test_nonfinite(self):
        self.pixels[0, 0, 0] = np.nan
        with self.assertRaisesRegex(ValueError, "finite"):
            check(self.pixels)
