import unittest

from report import read


SETUP = "penumbra.setup triangles=12 triangle_bytes=1728 bvh_bytes=224 pack_us=4 pipeline_us=10 pipeline_hit=0 init_us=5 setup_us=28"
FRAME = "solidcraft.video frame=12 output=0 render_us=38 pipe_us=12 bytes=2034"
CLIP = "solidcraft.video frames=1 setup_us=102 render_us=38 pipe_us=12 drain_us=4 wall_us=160"


class SetupTest(unittest.TestCase):
    def test_selected_range_with_unrelated_messages(self):
        rows = read([SETUP, "log", FRAME, SETUP, FRAME.replace("12 output=0", "16 output=1"),
                     CLIP.replace("frames=1", "frames=2").replace("render_us=38", "render_us=77")])
        self.assertEqual([r["frame"] for r in rows], [12, 16])
        self.assertEqual([r["setup_us"] for r in rows], [28, 28])

    def test_incomplete_or_ambiguous(self):
        for log in ([FRAME, CLIP], [SETUP, FRAME], [SETUP, SETUP, FRAME, CLIP], [SETUP, FRAME, CLIP, SETUP],
                    [SETUP, FRAME.replace("output=0", "output=1"), CLIP], [SETUP, FRAME, CLIP.replace("38", "42")]):
            with self.subTest(log=log), self.assertRaises(ValueError):
                read(log)

    def test_invalid_details(self):
        for bad in ("triangle_bytes=0", "bvh_bytes=1", "pipeline_hit=2", "init_us=-1", "pack_us=900", "setup_us=2.1"):
            name = bad.split("=")[0]
            line = " ".join(bad if s.startswith(name + "=") else s for s in SETUP.split())
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                read([line, FRAME, CLIP])
