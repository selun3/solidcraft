import math
import unittest

import numpy as np

from prism import ABSORPTION, CRITICAL, IOR, fresnel, reference


class Prism(unittest.TestCase):
    def test_side_transition(self):
        def side(angle):
            return fresnel(math.sin(angle)/IOR, IOR)
        self.assertAlmostEqual(side(CRITICAL - 1e-6), 1)
        self.assertLess(side(CRITICAL + 1e-6), 1)
        self.assertGreater(side(CRITICAL + 1e-6), .95)
        incident = math.acos(math.sin(.68) / IOR)
        transmitted = math.asin(IOR * math.sin(incident))
        expected = sum((fn(incident - transmitted) / fn(incident + transmitted))**2
                       for fn in (math.sin, math.tan)) / 2
        self.assertAlmostEqual(side(.68), expected)

    def test_tir_side_matches_cap_series(self):
        # Below the side transition only the end faces transmit.
        v = (np.arange(16) + .5 - 8) * math.tan(.27 / 2) / 32
        x, y = np.meshgrid(v, v)
        cosine = (math.cos(.53) + math.sin(.53)*y) / np.sqrt(1 + x*x + y*y)
        inside = np.sqrt(1 - (1 - cosine**2) / IOR**2)
        attenuation = np.exp(-40 * np.array(ABSORPTION) / inside[..., None])
        f = fresnel(cosine[..., None], 1/IOR)
        expected = f + (1 - f)**2 * attenuation / (1 - f * attenuation)
        np.testing.assert_allclose(reference(.53, 1), expected.mean(axis=(0, 1)), atol=1e-9)

    def test_critical_quadrature(self):
        np.testing.assert_allclose(reference(.604), reference(.604, 16), atol=.0002)

    def test_side_exit_reduces_absorption(self):
        self.assertTrue(np.all(reference(.68) > reference(.53)))

    def test_range(self):
        for angle in (.51, .69, math.nan):
            with self.assertRaises(ValueError):
                reference(angle)
