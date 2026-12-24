import unittest

from replay_pairs import END, HIT, audit, decision


class QueryTest(unittest.TestCase):
    def setUp(self):
        self.tris = [((0., 0., z), (1., 0., z), (0., 1., z)) for z in (2., 1.)]
        self.row = (0.25, 0.25, 0., 0., 0., 0., 1., 2., 0., 0., 0., 1., 0, 1, 0, -1, 0, 0, 0, 2)

    def test_missing_candidate_uses_geometry(self):
        # Deliberately corrupt the recorded winner to detect a fallback that just copies it.
        counts = audit([(self.row, 0, 1, 1)], HIT.pack(1, 2., END, 1), self.tris)
        self.assertEqual(counts["fallback_missing"], 1)
        self.assertEqual(counts["result_vs_reference"], 0)
        self.assertEqual(counts["result_vs_captured"], 1)

    def test_both_candidates_do_not_guarantee_order(self):
        counts = audit([(self.row, 0, 1, 2)], HIT.pack(3, 1., 2., 1), self.tris)
        self.assertEqual(counts["result_vs_reference"], 1)
        self.assertEqual(counts["local_winner_missing"], 0)

    def test_uncertainty(self):
        self.assertEqual(decision(3, 1., 2., True, False), "origin_low")
        self.assertEqual(decision(3, 1., 1.0000001, False, False), "close")
        self.assertEqual(decision(3, 1., 2., False, True), "close")

    def test_incomplete(self):
        for result in (b"", HIT.pack(1, END, END, 1), HIT.pack(0, END, END, 0)):
            with self.assertRaises(ValueError):
                audit([(self.row, 0, 1, 2)], result, self.tris)


if __name__ == "__main__":
    unittest.main()
