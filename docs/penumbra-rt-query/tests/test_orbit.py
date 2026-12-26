"""Offline orbit fixture and telemetry checks, without a renderer or a decoder."""
import unittest

import orbit


QUERY = "PERF_ROUTE,rt_query,triangles=98304,pack_build_fence_us=2,setup_us=4,traversal=leaves"


def log(arm):
    lines = []
    for i in range(6):
        if arm == "B":
            lines.append(QUERY)
        lines.append(f"solidcraft.video frame={i} output={i} render_us=50 pipe_us=1 bytes=8")
    lines.append("solidcraft.video frames=6 setup_us=10 render_us=300 pipe_us=6 drain_us=8 wall_us=330")
    return "\n".join(lines)


class Orbit(unittest.TestCase):
    def test_commands(self):
        scene, (command, study) = orbit.fixture()
        self.assertEqual(len(scene), 48)
        self.assertEqual(scene[0][1]["center"], [-160, -96, 0])
        self.assertEqual(scene[-1][1]["bodies"], ["Ring24"])
        self.assertEqual(command, "motion.study")
        self.assertEqual([k["camera"]["yaw"] for k in study["camera_keys"]], [-.4, .12, .64])

    def test_block_order_and_medians(self):
        samples = []
        for i, arm in enumerate("ABBABAAB", 1):
            sample = orbit.timing(log(arm), arm, False)
            sample[0]["wall_us"] = i*i*1000
            samples.append(sample)
        result = orbit.summarize(samples)
        self.assertEqual(result["wall_us"]["median"], [26, 17])
        self.assertEqual(result["wall_us"]["means"], [[8.5, 6.5], [42.5, 44.5]])
        self.assertEqual(result["pack_build_fence_ms"], [.012]*4)
        with self.assertRaises(ValueError):
            orbit.summarize(samples[1:])

    def test_reject_bad_evidence(self):
        b = log("B")
        for changed in [b.replace("output=1", "output=2"), b.replace("render_us=300", "render_us=280"),
                        b.replace(QUERY, "", 1), b.replace("rt_query", "rt_fallback", 1),
                        b.replace("leaves", "triangles", 1), b.replace("98304", "4096", 1),
                        b.replace("wall_us=330", "wall_us=1 wall_us=330"),
                        "penumbra.inputs pixels=1\n" + b, b + "\n" + QUERY]:
            with self.assertRaises((ValueError, RuntimeError)):
                orbit.timing(changed, "B", False)
        with self.assertRaises(RuntimeError):
            orbit.timing(b, "A", False)
        with self.assertRaises(ValueError):
            orbit.timing(b, "B", True)

    def test_glass_commands_and_routes(self):
        actions = orbit.glass_orbit.fixture()
        self.assertEqual([cmd for cmd, _ in actions], ["solid.torus"]*2 + ["motion.study", "render.settings.set"]
                         + ["render.optics.bind"]*2)
        for i in range(2):
            self.assertEqual(actions[i+4][1]["body_name"], actions[i][1]["body_name"])
            self.assertEqual(actions[i+4][1]["expected_revision"], "$current_revision")
        b = log("B").replace("98304", "8192").replace("leaves", "triangles")
        self.assertEqual(orbit.timing(b, "B", False, glass=True)[1], [2]*6)
        for altered in [log("B"), b.replace("8192", "4096", 1), b.replace("triangles\n", "leaves\n", 1),
                        "PERF_ROUTE,mesh_fixed_meta\n"+b, "PERF_ROUTE,rt_fallback,reason\n"+b]:
            with self.assertRaises((ValueError, RuntimeError)):
                orbit.timing(altered, "B", False, glass=True)

    def test_glass_stream_must_match_each_frame(self):
        import tempfile
        from pathlib import Path
        from unittest.mock import patch

        png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x05\0\0\0\x02\xd0"
        frames = [png + bytes([i]) + b"\0\0\0\0IEND\xaeB\x60\x82" for i in range(6)]
        sizes = [len(f) for f in frames]
        raw = "".join(f"0,{i},{i},1,3686400,{i:064x}\n" for i in range(6))
        with tempfile.TemporaryDirectory() as d, patch.object(orbit.glass_orbit.subprocess, "check_output") as run:
            stream = Path(d)/"input.pngstream"
            stream.write_bytes(b"".join(frames))
            run.return_value = raw
            result = orbit.glass_orbit.pipe_frames(stream, sizes)
            self.assertEqual(len(result["rgba_sha256"]), 6)
            for lengths in (sizes[:-1], [sizes[0]+1, sizes[1]-1, *sizes[2:]]):
                with self.assertRaises(ValueError):
                    orbit.glass_orbit.pipe_frames(stream, lengths)
            run.return_value = raw.replace(f"{4:064x}", f"{3:064x}")
            with self.assertRaises(ValueError):
                orbit.glass_orbit.pipe_frames(stream, sizes)
            stream.write_bytes(b"".join([frames[0]]*6))
            run.reset_mock()
            with self.assertRaises(ValueError):
                orbit.glass_orbit.pipe_frames(stream, sizes)
            run.assert_not_called()
