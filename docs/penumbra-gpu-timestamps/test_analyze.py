"""Synthetic analyzer checks only: no measured GPU data."""
import copy
import unittest
from analyze import validate_and_summarize


def fixture():
    modes=["base","base-profile","base-occupancy"]
    m=dict(modes=modes,width=320,height=180,samples=4,frames=1)
    c=dict(completed_arms=3,exact_files=6)
    arms=[]
    for i,mode in enumerate(modes,1):
        f=dict(frame=0,wall_ms=float(100+i*10),batches=[16,0,0,0])
        if i>1:
            f.update(gpu_samples=16,gpu_batches=16,gpu_primary_ms=4.,gpu_intersect_ms=40.,
                     gpu_shade_ms=8.,gpu_shadow_ms=16.,gpu_sum_ms=4.,gpu_span_ms=70.,
                     host_submit_map_ms=4.,host_wait_ms=75.,host_collect_ms=1.,trace_wait_ms=80.,
                     gpu_bounces=[dict(intersect_ms=5.,shade_ms=1.,shadow_ms=2.) for _ in range(8)])
        if i==3:
            f["gpu_queues"]=[dict(live=100 if j==0 else 20,launched=100,empty_samples=0) for j in range(8)]
        arms.append(dict(arm=i,mode=mode,width=320,height=180,samples=4,exact_files=2,
                         threaded_conversions=0,parallel_builds=0,rss_kib=100,vram_peak_bytes=1000,frames=[f]))
    return m,c,arms


class TestAnalysis(unittest.TestCase):
    def test_overhead_and_sparse_screen(self):
        r=validate_and_summarize(*fixture())
        p=r["modes"]["base-profile"]
        q=r["modes"]["base-occupancy"]
        self.assertEqual(p["dominant_stage"],"intersect")
        self.assertAlmostEqual(p["wall_overhead_vs_uninstrumented_pct"],100*(120/110-1))
        self.assertAlmostEqual(q["extra_wall_overhead_vs_timestamp_only_pct"],100*(130/120-1))
        self.assertEqual(q["sparse_expensive_bounces"],list(range(1,8)))
        self.assertAlmostEqual(sum(p["stage_share_of_interval_sum"].values()),1.)
        self.assertEqual(r["exact_files"],6)

    def test_threaded_reference_and_sparse_receipt(self):
        m,c,a=fixture()
        m["modes"]=["threaded","threaded-sparse"]
        c.update(completed_arms=2,exact_files=4)
        a=a[:2]
        for arm,mode in zip(a,m["modes"]):
            arm["mode"]=mode
            arm["threaded_conversions"]=1
        a[1]["frames"][0].update(sparse_completed_samples=16,sparse_prepare_passes=80,sparse_dispatches=160)
        r=validate_and_summarize(m,c,a)
        self.assertEqual(r["exact_files"],4)
        a[1]["frames"][0]["sparse_dispatches"]=159
        with self.assertRaises(ValueError):
            validate_and_summarize(m,c,a)
        a[1]["frames"][0]["sparse_dispatches"]=160
        del a[1]["frames"][0]["sparse_prepare_passes"]
        with self.assertRaises(ValueError):
            validate_and_summarize(m,c,a)

    def test_traversal_specialization_receipts(self):
        m,c,a=fixture()
        m["modes"]=["threaded","threaded-opaque","threaded-opaque-unroll"]
        for arm,mode in zip(a,m["modes"]):
            arm.update(mode=mode,threaded_conversions=1,
                       opaque_conversions=int("opaque" in mode),
                       unrolled_conversions=int("unroll" in mode))
        self.assertEqual(validate_and_summarize(m,c,a)["exact_files"],6)
        for field in ("opaque_conversions","unrolled_conversions"):
            bad=copy.deepcopy(a)
            del bad[2][field]
            with self.assertRaises(ValueError):
                validate_and_summarize(m,c,bad)
        a[0]["opaque_conversions"]=1
        with self.assertRaises(ValueError):
            validate_and_summarize(m,c,a)

    def test_reject_partial(self):
        m,c,a=fixture()
        with self.assertRaises(ValueError):
            validate_and_summarize(m,c,a[:-1])

    def test_reject_bad_totals_and_coverage(self):
        m,c,a=fixture()
        for key,value in (("gpu_samples",15),("gpu_intersect_ms",41.),("gpu_bounces",[])):
            bad=copy.deepcopy(a)
            bad[1]["frames"][0][key]=value
            with self.assertRaises(ValueError):
                validate_and_summarize(m,c,bad)

    def test_reject_wrong_order_or_route(self):
        m,c,a=fixture()
        with self.assertRaises(ValueError):
            validate_and_summarize(m,c,a[::-1])
        a[0]["threaded_conversions"]=1
        with self.assertRaises(ValueError):
            validate_and_summarize(m,c,a)

if __name__=="__main__":
    unittest.main()
