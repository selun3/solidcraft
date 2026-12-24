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


FAKE = r'''#!/usr/bin/env python3
import hashlib, json, os, sys
from pathlib import Path

assert sys.argv[1] == "render" and sys.argv[4] == "test setup"
probe = Path(sys.argv[0]).name == "probe"
assert probe == (os.environ.get("SOLIDCRAFT_EXPERIMENTAL_RT") == "1")
assert os.environ["PENUMBRA_BENCH_DIAGNOSTICS"] == "1"
scene = Path(sys.argv[2]).read_text()
if probe:
    print("PERF_ROUTE,rt_query,triangles=42,pack_build_fence_us=2,setup_us=4", file=sys.stderr)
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
        env = patch.dict(os.environ, RT_WITNESS_EXCLUSIVE="1", SOLIDCRAFT_EXPERIMENTAL_RT="1")
        env.start()
        self.addCleanup(env.stop)
        self.args = SimpleNamespace(baseline=root/"baseline", probe=root/"probe",
                                    setup="test setup", scene=root/"scene", output=root/"out",
                                    gpu_busy=root/"load", lock_fd=[self.fd], max_busy=10,
                                    idle_timeout=0, rounds=1, timeout=5)
        for binary in (self.args.baseline, self.args.probe):
            binary.write_text(FAKE)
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
