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
import video_reference as reference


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


class ReferenceFrames(unittest.TestCase):
    def test_signed_transitions_and_horizontal_row_boundaries(self):
        # A has a +5 error at the top right in frame 0, then -5 in frame 1.
        # B follows the reference exactly. Each pixel has three equal channels.
        a = b"".join(bytes([v])*3 for v in (10, 15, 10, 10, 20, 15, 20, 20))
        ref = bytes([10])*12 + bytes([20])*12
        streams = dict(a=BytesIO(a), b=BytesIO(ref), ref=BytesIO(ref))
        scores = reference.measure(streams, 2, 2, 2)
        pooled = scores["pooled"]["a"]
        self.assertEqual(pooled["spatial"], dict(channels=24, mae=1.25, rms=2.5))
        self.assertEqual(pooled["temporal"], dict(channels=12, mae=2.5, rms=5))
        self.assertEqual(pooled["horizontal"]["channels"], 12)
        self.assertEqual(pooled["horizontal"]["mae"], 2.5)
        self.assertAlmostEqual(pooled["horizontal"]["rms"], 12.5**0.5)
        self.assertNotIn("temporal", scores["per_frame"][0]["a"])
        self.assertEqual(scores["per_frame"][1]["a"]["temporal"], pooled["temporal"])
        self.assertTrue(all(v["rms"] == v["mae"] == 0 for v in scores["pooled"]["b"].values()))

    def test_bad_reference_frames(self):
        frames = bytes(range(24))
        for bad in (frames[:-1], frames+b"x", frames[:12]*2):
            streams = dict(a=BytesIO(frames), b=BytesIO(frames), ref=BytesIO(bad))
            with self.assertRaises(video.InvalidClip):
                reference.measure(streams, 2, 2, 2)

    def test_bad_declarations(self):
        args = dict(width=16, height=16, frames=3, fps=24, spp=64, ref_spp=512, seed=1, ref_seed=2)
        for override in (dict(ref_spp=64), dict(spp=0), dict(seed=2), dict(ref_seed=-1), dict(ref_seed=2**32)):
            with self.subTest(override=override), self.assertRaises(video.InvalidClip):
                reference.compare(SimpleNamespace(**(args | override)))

    @unittest.skipUnless(shutil.which("ffmpeg") and shutil.which("ffprobe"), "FFmpeg suite required")
    def test_cpu_abc_and_identity(self):
        with tempfile.TemporaryDirectory() as root:
            a, b, ref, study = (Path(root)/name for name in ("a.mp4", "b.mp4", "ref.mp4", "study.json"))
            study.write_text(json.dumps(dict(studies=[dict(name="Pan", keys=[], steps=3)])))
            args = SimpleNamespace(width=16, height=16, frames=3, fps=24, spp=8, ref_spp=64, seed=1, ref_seed=2,
                                   a=a, b=b, ref=ref, a_study=study, b_study=study, ref_study=study)
            for path, last in ((a, 255), (b, 55), (ref, 245)):
                subprocess.run(["ffmpeg", "-v", "error", "-f", "rawvideo", "-pix_fmt", "rgb24",
                                "-s", "16x16", "-r", "24", "-i", "pipe:0", "-c:v", "libx264",
                                "-threads", "1", "-pix_fmt", "yuv420p", str(path)],
                               input=b"".join(bytes([v])*768 for v in (0, 120, last)), check=True)
            result = reference.compare(args)
            self.assertEqual(result["transitions"], 2)
            self.assertEqual(result["mp4_sha256"]["ref"], video.digest(ref))
            self.assertEqual(len(result["per_frame"]), 3)
            self.assertLess(result["pooled"]["a"]["spatial"]["rms"], result["pooled"]["b"]["spatial"]["rms"])
            args.ref = a
            with self.assertRaisesRegex(video.InvalidClip, "separate"):
                reference.compare(args)
            args.ref = ref
            shutil.copyfile(b, ref)
            with self.assertRaisesRegex(video.InvalidClip, "duplicate"):
                reference.compare(args)
            args.ref_study = Path(root)/"other.json"
            args.ref_study.write_text(json.dumps(dict(studies=[dict(name="Orbit", keys=[], steps=3)])))
            with self.assertRaisesRegex(video.InvalidClip, "studies"):
                reference.compare(args)
