"""Run from the study directory with python3 -B -m unittest discover -s tests."""
import fcntl
import json
import os
from pathlib import Path
from types import SimpleNamespace
import tempfile
import unittest
from unittest.mock import patch

import benchmark_final as bench
import build_final


FAKE = r'''#!/usr/bin/env python3
import hashlib, json, os, sys
from pathlib import Path

assert sys.argv[1] == "render" and sys.argv[4] == "test setup"
probe = Path(sys.argv[0]).name == "probe"
assert probe == (os.environ.get("SOLIDCRAFT_EXPERIMENTAL_RT") == "1")
assert os.environ["PENUMBRA_BENCH_DIAGNOSTICS"] == "1"
scene = Path(sys.argv[2]).read_text()
assert os.environ.get("SOLIDCRAFT_EXPERIMENTAL_RT_LEAVES") == ("1" if probe and scene == "leaves" else None)
if probe:
    suffix = ",traversal=" + scene if scene in ("leaves", "triangles") else ""
    print("PERF_ROUTE,rt_query,triangles=42,pack_build_fence_us=2,setup_us=4" + suffix, file=sys.stderr)
png = b"\x89PNG\r\n\x1a\n" + (b"x" if probe and scene == "changed" else b"")
Path(sys.argv[6]).write_bytes(png)
frame = dict(executor="wavefront-v2-experimental", png_sha256=hashlib.sha256(png).hexdigest())
if scene == "hash":
    frame["png_sha256"] = "wrong"
if scene == "mutate":
    Path(sys.argv[2]).write_text("different")
print(json.dumps(dict(preflight=dict(resolved=dict(profile=dict(mode="final"))),
                      export=dict(frame=frame))))
'''


class Pilot(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        lock = (root/"lock").open("w")
        self.addCleanup(lock.close)
        self.fd = lock.fileno()
        fcntl.flock(self.fd, fcntl.LOCK_EX)
        env = patch.dict(os.environ, RT_WITNESS_EXCLUSIVE="1", SOLIDCRAFT_EXPERIMENTAL_RT="1",
                         SOLIDCRAFT_EXPERIMENTAL_RT_LEAVES="1")
        env.start()
        self.addCleanup(env.stop)
        self.shaders = root / "crates/gpu/src/wavefront"
        self.shaders.mkdir(parents=True)
        (self.shaders / "rt_shader.rs").write_text('include_str!("rt_query.wgsl")')
        embedded = ""
        for name in ("wavefront.wgsl", "aging_wavefront.wgsl", "rt_query.wgsl"):
            text = f"# shader: {name}\n# end of {name}\n"
            (self.shaders / name).write_text(text)
            embedded += text
        self.args = SimpleNamespace(source=root, traversal="triangle", baseline=root/"baseline", probe=root/"probe",
                                    setup="test setup", scene=root/"scene", output=root/"out",
                                    gpu_busy=root/"load", lock_fd=[self.fd], max_busy=10,
                                    idle_timeout=0, rounds=1, timeout=5)
        for binary in (self.args.baseline, self.args.probe):
            binary.write_text(FAKE + embedded)
            binary.chmod(0o700)
        self.args.scene.write_text("test")
        self.args.gpu_busy.write_text("0")

    def test_pilot(self):
        result = bench.run(self.args)
        rows = [json.loads(row) for row in (self.args.output/"runs.jsonl").read_text().splitlines()]
        self.assertEqual("".join(row["arm"] for row in rows), "ABABBABAAB")
        self.assertEqual(len(result["cold"]), 2)
        for arm in "AB":
            self.assertEqual(result["wall_ms"][arm]["n"], 4)
        self.assertEqual(result["rt_setup_total_us"]["median"], 4)
        self.assertTrue(all(row["exact"] for row in rows))

    def leaf_build(self):
        (self.shaders / "rt_shader.rs").write_text('include_str!("rt_leaves.wgsl")')
        leaves = "# fn rt_leaf_stack() {}\n"
        (self.shaders / "rt_leaves.wgsl").write_text(leaves)
        for binary in (self.args.baseline, self.args.probe):
            binary.write_text(binary.read_text() + leaves)

    def test_leaves_pilot(self):
        self.leaf_build()
        self.args.traversal = "leaves"
        self.args.scene.write_text("leaves")
        result = bench.run(self.args)
        self.assertEqual(result["traversal"], "leaves")
        self.assertIn("rt_leaves.wgsl", result["shader_sha256"])
        self.assertEqual(result["wall_ms"]["B"]["n"], 4)
        self.assertEqual(json.loads((self.args.output/"inputs.json").read_text())["traversal"], "leaves")

    def test_triangle_on_leaf_capable_build(self):
        self.leaf_build()
        self.args.scene.write_text("triangles")
        self.assertEqual(bench.run(self.args)["traversal"], "triangle")

    def test_leaves_require_matching_checkout_and_both_binaries(self):
        self.args.traversal = "leaves"
        with self.assertRaisesRegex(ValueError, "rt_leaves.wgsl.*--source"):
            bench.run(self.args)
        self.leaf_build()
        for binary in (self.args.baseline, self.args.probe):
            original = binary.read_text()
            binary.write_text(original.replace("rt_leaf_stack", "stale"))
            with self.assertRaisesRegex(ValueError, "complete rt_leaves.wgsl.*--source"):
                bench.run(self.args)
            binary.write_text(original)
        (self.shaders / "rt_leaves.wgsl").unlink()
        with self.assertRaisesRegex(ValueError, "--source"):
            bench.run(self.args)
        self.assertFalse(self.args.output.exists())

    def test_traversal_must_match_every_query(self):
        legacy = "PERF_ROUTE,rt_query,triangles=42,pack_build_fence_us=2,setup_us=4"
        leaf = legacy + ",traversal=leaves"
        triangles = legacy + ",traversal=triangles"
        fallback = "PERF_ROUTE,rt_fallback,unsupported"
        for log in (legacy, triangles, leaf + "\n" + triangles, leaf + "\n" + fallback, leaf + ",extra"):
            with self.assertRaises(RuntimeError):
                bench.route("B", log, "leaves")
        for log in (legacy, leaf):
            with self.assertRaises(RuntimeError):
                bench.route("B", log, "triangle", tagged=True)
        with self.assertRaises(RuntimeError):
            bench.route("A", leaf, "leaves")

    def test_stale_shader_rejected_before_launch(self):
        for binary in (self.args.baseline, self.args.probe):
            original = binary.read_text()
            binary.write_text(original.replace("end of rt_query", "end of rt_stale"))
            with self.assertRaisesRegex(ValueError, "complete rt_query.wgsl"):
                bench.run(self.args)
            self.assertFalse(self.args.output.exists())
            binary.write_text(original)

    def test_leaf_variant_checks_both_directions(self):
        probe = self.args.probe
        leaves = b"fn rt_leaf_stack() {}\n"
        probe.write_bytes(probe.read_bytes() + leaves)
        with self.assertRaisesRegex(ValueError, "unexpectedly contains"):
            bench.run(self.args)
        (self.shaders / "rt_shader.rs").write_text('include_str!("rt_leaves.wgsl")')
        (self.shaders / "rt_leaves.wgsl").write_bytes(leaves)
        shaders = bench.shader_sources(self.args.source)
        with self.assertRaisesRegex(ValueError, "complete rt_leaves"):
            bench.verify_shaders([self.args.baseline], shaders)
        self.assertIn("rt_leaves.wgsl", bench.verify_shaders([probe], shaders))

    def test_empty_shader_cannot_match_every_binary(self):
        (self.shaders / "rt_query.wgsl").write_bytes(b"")
        with self.assertRaisesRegex(ValueError, "empty shader"):
            bench.run(self.args)

    def test_build_receipt_requires_all_three_images(self):
        def fake_build(args, env, mode):
            names = ["standard", "probe"] if mode == "cli" else ["native/desktop/solidcraft"]
            images = []
            for name in names:
                binary = args.out / name
                binary.parent.mkdir(parents=True, exist_ok=True)
                binary.write_bytes(b"stale" if name == bad else self.args.probe.read_bytes())
                images.append(binary)
            return images

        for i, bad in enumerate(("standard", "probe", "native/desktop/solidcraft", None)):
            out = self.args.source / f"output-{i}"
            argv = ["build_final.py", "--source", str(self.args.source), "--out", str(out)]
            with self.subTest(bad=bad), patch("sys.argv", argv), patch("builtins.print"), \
                    patch.object(build_final, "build", fake_build), \
                    patch.object(build_final, "revision", return_value=("head", "tree")):
                if bad:
                    with self.assertRaisesRegex(ValueError, "lacks the complete"):
                        build_final.main()
                    self.assertFalse((out / "build.sha").exists())
                else:
                    build_final.main()
                    manifest = out / "shaders.json"
                    self.assertIn("rt_query.wgsl", json.loads(manifest.read_text()))
                    self.assertIn(build_final.checksum(manifest) + "  shaders.json", (out / "build.sha").read_text())

    def test_lock(self):
        with patch.dict(os.environ, RT_WITNESS_EXCLUSIVE="0"):
            with self.assertRaisesRegex(RuntimeError, "reservation"):
                bench.run(self.args)
        fcntl.flock(self.fd, fcntl.LOCK_UN)
        with self.assertRaisesRegex(RuntimeError, "flock"):
            bench.run(self.args)

    def test_busy(self):
        self.args.gpu_busy.write_text("99")
        with self.assertRaisesRegex(RuntimeError, "busy"):
            bench.run(self.args)

    def test_bad_route(self):
        for arm, log in [("A", "PERF_ROUTE,rt_query,wrong"), ("B", ""),
                         ("B", "PERF_ROUTE,rt_fallback,unsupported")]:
            with self.assertRaises(RuntimeError):
                bench.route(arm, log)

    def test_png_drift(self):
        self.args.scene.write_text("changed")
        with self.assertRaisesRegex(RuntimeError, "differs"):
            bench.run(self.args)
        self.assertFalse((self.args.output/"summary.json").exists())

    def test_hash(self):
        self.args.scene.write_text("hash")
        with self.assertRaisesRegex(RuntimeError, "CLI hash"):
            bench.run(self.args)

    def test_mutation(self):
        self.args.scene.write_text("mutate")
        with self.assertRaisesRegex(RuntimeError, "input changed"):
            bench.run(self.args)
