import unittest

from lifetimes import parse, summarize


class LifetimeTests(unittest.TestCase):
    def setUp(self):
        self.lines = ['sc_mem 2 1 0 7 128 8 1', 'sc_buf 12 1 0 7 40',
                      'sc_buf 22 1 1 7 0', 'sc_buf 24 1 0 7 40']
        self.events = [dict(phase='running', before_ns=10, press_ns=20, retry_press_ns=30)]

    def test_reuse(self):
        row = summarize(parse(self.lines), self.events)[0]
        self.assertEqual(row['sc_mem']['new_live_at_press'], 0)
        self.assertIsNone(row['sc_mem']['last_release_ms'])
        self.assertEqual(row['sc_buf']['last_release_ms'], 2e-6)
        self.assertEqual(row['sc_buf']['at_retry_bytes'], 40)
        self.assertEqual(row['sc_buf']['remaining_bytes'], 0)
        self.assertEqual(row['sc_buf']['window_survivors'], 1)
        self.assertEqual(row['sc_buf']['created_after_press'], 1)

    def test_other_device_and_late_release(self):
        trace = parse(self.lines + ['sc_buf 13 2 0 7 42', 'sc_buf 31 2 1 7 0'])
        row = summarize(trace, self.events)[0]['sc_buf']
        self.assertEqual(row['remaining_bytes'], 42)
        self.assertEqual(row['new_live_at_press'], 2)
        self.assertEqual(row['new_released'], 1)

    def test_fail_closed(self):
        for bad in ['sc_buf 14 1 0 7 40', 'sc_mem 14 1 1 9 0 8 0',
                    'sc_mem 14 1 4 9 1 8 0', 'sc_buf 1 1 1 7 0', 'sc_buf partial']:
            with self.assertRaises(ValueError):
                parse(self.lines[:2] + [bad])
        with self.assertRaises(ValueError):
            parse(self.lines[:1])

    def test_invalid_window(self):
        with self.assertRaises(ValueError):
            summarize(parse(self.lines), self.events * 2)
