import math
import unittest

import numpy as np

from guide import measure, reference, slab


class Guide(unittest.TestCase):
    def test_ray_bounds_over_entire_center_crop(self):
        # Bound continuous pixel footprints, not just quadrature points.
        cone = math.atan(math.sqrt(2) * math.tan(.27 / 2) / 4)
        lo, hi = .45 - cone, .45 + cone
        offset = 45 * math.sin(cone) / math.cos(hi)
        self.assertLess(offset, 7)
        smallest = math.asin(math.sin(lo) / 1.5)
        largest = math.asin(math.sin(hi) / 1.5)
        self.assertGreater(64 * math.tan(smallest) - offset, 14)
        self.assertLess(64 * math.tan(largest) + offset, 96)
        self.assertGreater(math.pi/2 - largest, math.asin(1/1.5))

    def test_clear_and_opaque_limits(self):
        np.testing.assert_allclose(slab(.91, [0]*3), np.ones(3))
        np.testing.assert_allclose(slab(1., [100]*3), [.04]*3)

    def test_normal_incidence_against_explicit_paths(self):
        attenuation = math.exp(-.012 * 64)
        expected = .04 + sum(.96**2 * attenuation * (.04*attenuation)**i for i in range(20))
        self.assertAlmostEqual(slab(1.)[1], expected)

    def test_crop_and_invalid_pixels(self):
        pixels = np.zeros((64, 64, 4), dtype=np.float32)
        pixels[24:40, 24:40] = [*reference(), 1]
        self.assertLess(measure(pixels)[2], 1e-6)
        for value in (0, np.nan):
            pixels[32, 32, 3] = value
            with self.assertRaises(ValueError):
                measure(pixels)
