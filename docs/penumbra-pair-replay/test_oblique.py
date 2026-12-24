import math
import unittest

import numpy as np

from oblique import radiance, measure, reference


class ObliqueTest(unittest.TestCase):
    def test_normal(self):
        self.assertAlmostEqual(radiance(0)[0], .3691305815762256, places=12)

    def test_oblique(self):
        self.assertAlmostEqual(radiance(math.sin(.35))[0], .3642474170713081, places=12)

    def test_trapped(self):
        np.testing.assert_array_equal(radiance(1.6, start=2), np.zeros(3))

    def test_wrong_angle(self):
        image = np.ones((64, 64, 4), dtype=np.float32)
        image[:, :, :3] = reference(.001)
        self.assertGreater(measure(image, .65)[2], .005)

    def test_transparent(self):
        with self.assertRaisesRegex(ValueError, "transparency"):
            measure(np.zeros((64, 64, 4), dtype=np.float32), .35)
