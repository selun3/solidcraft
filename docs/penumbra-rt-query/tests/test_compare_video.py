"""Run from the study directory with python3 -B -m unittest discover -s tests."""
from io import BytesIO
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
from types import SimpleNamespace
import unittest

import compare_video as video


class Frames(unittest.TestCase):
    def test_pixel_counts_and_peak(self):
        a = bytes(range(12))
        b = a[:6]+bytes([8, 7, 5, 9, 10, 255])
        rows = video.compare_frames(BytesIO(a), BytesIO(b), 6, 2)
        self.assertEqual([(r["changed_pixels"], r["max_channel_error"]) for r in rows], [(0, 0), (2, 244)])

    def test_short_extra_and_repeated(self):
        a = bytes(range(9))
        for b in (a[:-1], a+b"x", a[:6]+a[:3], a[:3]*3):
            with self.subTest(b=b), self.assertRaises(video.InvalidClip):
                video.compare_frames(BytesIO(a), BytesIO(b), 3, 3)

    def test_metadata(self):
        spec = dict(codec_name="h264", pix_fmt="yuv420p", width=16, height=8, nb_frames="2",
                    avg_frame_rate="24/1", r_frame_rate="24/1", time_base="1/48")
        meta = dict(streams=[spec], frames=[dict(pts=0), dict(pts=2)])
        video.validate(meta, 16, 8, 2, 24)
        for key, value in (("pix_fmt", "yuv444p"), ("codec_name", "hevc"), ("width", 32),
                           ("height", 16), ("avg_frame_rate", "25/1"), ("nb_frames", "3"), ("time_base", "1/47")):
            with self.subTest(key=key), self.assertRaises(video.InvalidClip):
                video.validate(dict(meta, streams=[dict(spec, **{key:value})]), 16, 8, 2, 24)

    def test_study_required_before_decode(self):
        with tempfile.TemporaryDirectory() as root:
            a, b = Path(root)/"a", Path(root)/"b"
            data = dict(studies=[dict(name="Orbit", keys=[], steps=3)])
            a.write_text(json.dumps(data))
            b.write_text(json.dumps(data, indent=2))
            self.assertEqual(video.study_hash(a, 3), video.study_hash(b, 3))
            with self.assertRaisesRegex(video.InvalidClip, "length"):
                video.study_hash(a, 4)
            data["studies"][0]["name"] = "Other"
            b.write_text(json.dumps(data))
            args = SimpleNamespace(width=16, height=16, frames=3, fps=24,
                                   baseline=a, probe=b, baseline_study=a, probe_study=b)
            with self.assertRaisesRegex(video.InvalidClip, "different motion studies"):
                video.compare(args)


@unittest.skipUnless(shutil.which("ffmpeg") and shutil.which("ffprobe"), "FFmpeg suite required")
class Clips(unittest.TestCase):
    def test_cpu_roundtrip_and_drift(self):
        with tempfile.TemporaryDirectory() as root:
            a, b, study = (Path(root)/name for name in ("a.mp4", "b.mp4", "study.json"))
            study.write_text(json.dumps(dict(studies=[dict(name="Orbit", keys=[], steps=3)])))
            args = SimpleNamespace(width=16, height=16, frames=3, fps=24,
                                   baseline=a, probe=b, baseline_study=study, probe_study=study)

            def encode(path, last):
                subprocess.run(["ffmpeg", "-v", "error", "-f", "rawvideo", "-pix_fmt", "rgb24",
                                "-s", "16x16", "-r", "24", "-i", "pipe:0", "-c:v", "libx264",
                                "-threads", "1", "-pix_fmt", "yuv420p", str(path)],
                               input=b"".join(bytes([v])*768 for v in (0, 120, last)), check=True)

            encode(a, 255)
            shutil.copyfile(a, b)
            self.assertTrue(video.compare(args)["exact"])
            b.unlink()
            encode(b, 55)
            report = video.compare(args)
            self.assertFalse(report["exact"])
            self.assertIn(2, report["different_frames"])
            self.assertGreaterEqual(report["changed_pixels"], 256)
