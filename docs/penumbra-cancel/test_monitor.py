import unittest

from monitor import clients
from report import analyze


class Residency(unittest.TestCase):
    def setUp(self):
        self.rows = [dict(observed_ns=i*10**7, clients={'7': {
            'drm-resident-vram': 101 if 100 <= i < 123 else 100}})
                     for i in range(301)]
        self.events = [dict(before_ns=10**9, press_ns=1200000000, retry_press_ns=3000000000)]

    def observed(self):
        return analyze(self.rows, self.events)['events'][0]['sampled_return_ms']

    def test_duplicates(self):
        record = 'drm-driver: amdgpu\ndrm-pdev: A\ndrm-client-id: 7\ndrm-resident-vram: 100 KiB'
        self.assertEqual(clients([record]*2, 'A'), {'7': {'drm-resident-vram': 100}})
        with self.assertRaises(ValueError):
            clients([record], 'B')
        with self.assertRaises(ValueError):
            clients([record.replace('KiB', 'MiB')], 'A')

    def test_rebound(self):
        self.assertEqual(self.observed(), 30)
        self.rows[140]['clients']['7']['drm-resident-vram'] = 101
        self.assertEqual(self.observed(), 210)
        self.rows[299]['clients']['7']['drm-resident-vram'] = 101
        self.assertIsNone(self.observed())

    def test_no_rise(self):
        self.rows[119]['clients']['7']['drm-resident-vram'] = 100
        self.assertIsNone(self.observed())

    def test_gap(self):
        del self.rows[120:130]
        with self.assertRaises(ValueError):
            self.observed()

    def test_churn(self):
        self.rows[130]['clients'] = {}
        with self.assertRaises(ValueError):
            self.observed()

    def test_short(self):
        self.rows.pop()
        with self.assertRaises(ValueError):
            self.observed()
