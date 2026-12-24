import json
from pathlib import Path
import unittest

from selector import ARMS, SUITES, qualify


class SelectorTest(unittest.TestCase):
    def setUp(self):
        self.data = json.loads(Path(__file__).with_name("results.json").read_text())

    def test_synthetic_receipts_keep_control(self):
        for suite in SUITES:
            self.assertEqual(qualify(self.data, suite)["decision"], "control")

    def make_winner(self):
        # Fabricated positive case, independent of the historical timings.
        for arm in ARMS[:4]:
            for row in self.data["c" + arm]["rows"].values():
                row.update(prepare=0.1, render=8 if arm.startswith("R") else 10,
                           gpu=800 if arm.startswith("R") else 1000)

    def test_repeatable_gain_and_view_veto(self):
        self.make_winner()
        self.assertEqual(qualify(self.data, "c")["decision"], "candidate")
        self.data["cR2"]["rows"]["edge"]["render"] = 11
        self.assertEqual(qualify(self.data, "c")["veto"], ["edge"])

    def test_setup_counts_once_and_five_percent_is_insufficient(self):
        self.make_winner()
        for row in self.data["cR1"]["rows"].values():
            row.update(render=9.5, prepare=9)
        self.assertEqual(qualify(self.data, "c")["veto"], ["render1"])

    def test_incomplete_or_corrupt_evidence_aborts(self):
        del self.data["oA1"]["rows"]["tie4"]
        with self.assertRaises(ValueError):
            qualify(self.data, "o")
        for arm, field, value in [("O1", "sha", "a" * 64), ("R2", "sha", ""),
                                  ("R1", "gpu", float("nan")), ("A2", "render", 0),
                                  ("D1", "marked", 1), ("R2", "prepare", 100)]:
            with self.subTest(arm=arm, field=field):
                row = self.data["t" + arm]["rows"]["tie0"]
                old = row[field]
                row[field] = value
                with self.assertRaises(ValueError):
                    qualify(self.data, "t")
                row[field] = old


if __name__ == "__main__":
    unittest.main()
