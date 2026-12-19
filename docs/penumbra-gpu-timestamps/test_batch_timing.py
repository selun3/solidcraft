import unittest

from batch_timing import distribution, summarize


class BatchTiming(unittest.TestCase):
    def test_nearest_rank(self):
        self.assertEqual(distribution(range(20, 0, -1)), dict(p50=10, p95=19, max=20))

    def test_gpu_span_is_independent_and_frames_can_interleave(self):
        lines = [
            "PERF_ROUTE,opaque_trace",
            "PERF_BATCH,1,0,0,4,3,0,0,10,0,0,0,20,35,144",
            "PERF_BATCH,2,0,0,4,0,0,0,10,0,0,0,20,35,NA",
            "PERF_BATCH,1,1,0,4,3,1,50,10,20,30,40,50,155,144",
            "PERF_BATCH,2,1,0,4,0,0,50,10,0,0,0,30,45,NA",
        ]
        simple, deferred, unprofiled = summarize(lines, frames=2, tiles=2, spp=4)
        self.assertEqual(simple["nanoseconds"]["gpu"]["max"], 144)
        self.assertEqual(deferred["nanoseconds"]["previous_wait"]["p50"], 20)
        self.assertEqual(deferred["nanoseconds"]["residual"]["p95"], 50)
        self.assertEqual(unprofiled["batches"], 2)
        self.assertIsNone(unprofiled["nanoseconds"]["gpu"])

    def test_partial_batch_kept_separate(self):
        lines = [
            "PERF_BATCH,1,0,0,4,1,0,0,10,0,0,0,20,35,NA",
            "PERF_BATCH,1,0,4,1,1,0,35,10,0,0,0,22,32,NA",
        ]
        self.assertEqual([x["samples"] for x in summarize(lines, 1, 1, 5)], [1, 4])
        for expected in [(2, 1, 5), (1, 2, 5), (1, 1, 4), (1, 1, 6)]:
            with self.assertRaises(ValueError):
                summarize(lines, *expected)

    def test_rejects_bad_intervals_labels_and_gaps(self):
        initial = "PERF_BATCH,1,0,0,1,0,0,0,10,0,0,0,20,30,NA"
        for next_row in [
            initial, "PERF_BATCH,1,1",
            "PERF_BATCH,1,0,1,1,0,0,30,10,0,0,0,20,29,NA",
            "PERF_BATCH,1,0,1,1,0,0,30,10,2,0,0,20,35,NA",
            "PERF_BATCH,1,0,1,1,0,0,29,10,0,0,0,20,30,NA",
            "PERF_BATCH,1,0,1,1,0,0,30,10,0,0,0,20,30,9",
            "PERF_BATCH,1,1,0,1,0,0,30,10,0,0,0,20,30,NA",
            "PERF_BATCH,1,0,1,1,0,1,30,10,0,0,0,20,30,NA",
        ]:
            with self.subTest(row=next_row), self.assertRaises(ValueError):
                summarize([initial, next_row], spp=2)
        with self.assertRaises(ValueError):
            summarize(["PERF_TILED,1,2"])
        with self.assertRaises(ValueError):
            summarize(["PERF_BATCH,1,1,0,1,0,0,30,10,0,0,0,20,30,NA"])


if __name__ == "__main__":
    unittest.main()
