"""Run from the study directory with python3 -B -m unittest discover -s tests."""
import fcntl
import hashlib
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

    def automatic_build(self):
        self.leaf_build()
        self.args.traversal = "auto"
        (self.shaders / "rt_host.rs").write_text(bench.THRESHOLD)
        with self.args.probe.open("a") as stream:
            stream.write("# " + bench.THRESHOLD + "\n")

    def automatic_process(self, cmd, *, env, **kwargs):
        probe = cmd[0] == self.args.probe
        self.assertEqual(env.get("SOLIDCRAFT_EXPERIMENTAL_RT_LEAVES"), "auto" if probe else None)
        self.assertEqual(env.get("SOLIDCRAFT_EXPERIMENTAL_RT"), "1" if probe else None)
        return self.automatic_response(cmd, probe)

    def automatic_response(self, cmd, probe):
        route = self.args.expect
        count = {"triangles": 8192, "leaves": 65536, "threshold": 8191}[route]
        charge = 0
        log = ""
        if probe:
            if route == "threshold":
                log = "PERF_ROUTE,rt_fallback,below automatic RT work threshold"
            else:
                log = (f"PERF_ROUTE,rt_query,triangles={count},pack_build_fence_us=2,"
                       f"setup_us=4,traversal={route}")
                charge = 2097152 + 256 * count
        png = b"\x89PNG\r\n\x1a\n"
        cmd[6].write_bytes(png)
        image = dict(executor="wavefront-v2-experimental", width=4, height=2)
        frame = dict(**image, png_sha256=hashlib.sha256(png).hexdigest(), png_bytes=len(png))
        export = dict(format="png", bytes=len(png), frame=frame, linear_master=dict(bytes=128, sha256="a"*64))
        admission = dict(triangles=count, geometry_bytes=12, encoded_limit=100, pixel_scratch_bytes=16,
                         preparation_bytes=200+charge, estimated_total_bytes=400+charge,
                         host_memory=dict(policy="available_ram", required_bytes=400+charge))
        preflight = dict(resolved=dict(**image, profile=dict(mode="final")), options=dict(linear_exr=True),
                         request=dict(width=4, height=2), admission=admission)
        data = json.dumps(dict(preflight=preflight, export=export)).encode()
        return bench.subprocess.CompletedProcess(cmd, 0, stdout=data, stderr=log.encode())

    def token_gate(self, mutate=None):
        self.args.check_token_gate = True
        calls = []

        def process(cmd, *, env, **kwargs):
            i = len(calls)
            arm = "AUB"[i]
            calls.append(arm)
            self.assertEqual(cmd[0], self.args.probe if arm == "B" else self.args.baseline)
            self.assertEqual(cmd[6].name, f"{i:03}-control-{arm}.png")
            self.assertEqual(Path(env["HOME"]), self.args.output / f"profile-{arm}" / "HOME")
            self.assertEqual(env.get("SOLIDCRAFT_EXPERIMENTAL_RT"), None if arm == "A" else "1")
            self.assertEqual(env.get("SOLIDCRAFT_EXPERIMENTAL_RT_LEAVES"), None if arm == "A" else self.args.traversal)
            self.assertEqual(env["PENUMBRA_BENCH_DIAGNOSTICS"], "1")
            result = self.automatic_response(cmd, arm == "B")
            if arm == "U":
                result.stderr = b"PERF_ROUTE,rt_fallback,no benchmark token"
            if mutate:
                mutate(arm, result)
            return result

        with patch.object(bench.subprocess, "run", process):
            report = bench.run(self.args)
        self.assertEqual(calls, list("AUB"))
        return report

    def test_token_gate_controls_are_not_performance_samples(self):
        self.automatic_build()
        for route, count in (("leaves", 65536), ("triangles", 8192)):
            with self.subTest(route=route):
                self.args.expect = route
                self.args.output = self.args.source / route
                report = self.token_gate()
                self.assertEqual(report["control_order"], "AUB")
                self.assertEqual(report["measured_order"], "")
                self.assertNotIn("reduction_percent", report)
                self.assertEqual(report, json.loads((self.args.output / "summary.json").read_text()))
                rows = [json.loads(s) for s in (self.args.output / "runs.jsonl").read_text().splitlines()]
                self.assertEqual(rows, report["controls"])
                self.assertEqual([r["arm"] for r in rows], list("AUB"))
                self.assertEqual([r["route"] for r in rows], ["ordinary", "no benchmark token", route])
                self.assertEqual([r["rt_reserve_bytes"] for r in rows], [0, 0, (2 << 20) + 256 * count])
                self.assertEqual([len(r["rt"]) for r in rows], [0, 0, 1])
                self.assertEqual(rows[0]["admission"], rows[1]["admission"])
                for row in rows:
                    self.assertEqual(row["phase"], "control")
                    self.assertTrue(row["exact"])
                    self.assertEqual(row["linear_master"]["sha256"], "a" * 64)

    def test_token_gate_rejects_invalid_plan_before_launch(self):
        self.automatic_build()
        self.args.check_token_gate = True
        self.args.expect = "leaves"
        for traversal, expect, rounds in (("triangle", None, 1), ("leaves", None, 1),
                                          ("auto", "threshold", 1), ("auto", "leaves", 2)):
            self.args.traversal, self.args.expect, self.args.rounds = traversal, expect, rounds
            with self.subTest(traversal=traversal, expect=expect, rounds=rounds):
                with patch.object(bench.subprocess, "run") as process, self.assertRaises(RuntimeError):
                    bench.run(self.args)
                process.assert_not_called()
        self.args.rounds = 1
        self.args.baseline.write_bytes(self.args.probe.read_bytes())
        with patch.object(bench.subprocess, "run") as process, self.assertRaisesRegex(RuntimeError, "distinct executables"):
            bench.run(self.args)
        process.assert_not_called()

    def test_token_gate_requires_one_exact_refusal_and_positive_query(self):
        self.automatic_build()
        self.args.expect = "leaves"
        token = b"PERF_ROUTE,rt_fallback,no benchmark token"
        query = b"PERF_ROUTE,rt_query,triangles=65536,pack_build_fence_us=2,setup_us=4,traversal=leaves"
        for i, (target, line) in enumerate([("U", b""), ("U", token + b"!"), ("U", query),
                                             ("U", token + b"\n" + token), ("U", token + b"\n" + query),
                                             ("A", token), ("B", token)]):
            self.args.output = self.args.source / f"diagnostic-{i}"

            def change(arm, result):
                if arm == target:
                    result.stderr = line

            with self.subTest(target=target, line=line), self.assertRaises(RuntimeError):
                self.token_gate(change)

    def test_token_gate_rejects_missing_master_or_drift_on_ordinary_binary(self):
        self.automatic_build()
        self.args.expect = "triangles"
        for fault in ("no-master", "master", "charge", "png"):
            self.args.output = self.args.source / fault

            def change(arm, result):
                data = json.loads(result.stdout)
                if fault == "no-master":
                    data["preflight"]["options"]["linear_exr"] = False
                    data["export"]["linear_master"] = None
                elif arm == "U":
                    if fault == "master":
                        data["export"]["linear_master"]["sha256"] = "b" * 64
                    elif fault == "charge":
                        plan = data["preflight"]["admission"]
                        plan["preparation_bytes"] += 1
                        plan["estimated_total_bytes"] += 1
                        plan["host_memory"]["required_bytes"] += 1
                    else:
                        png = result.args[6]
                        png.write_bytes(png.read_bytes() + b"x")
                        frame = data["export"]["frame"]
                        frame["png_sha256"] = hashlib.sha256(png.read_bytes()).hexdigest()
                        frame["png_bytes"] = data["export"]["bytes"] = png.stat().st_size
                result.stdout = json.dumps(data).encode()

            with self.subTest(fault=fault), self.assertRaises(RuntimeError):
                self.token_gate(change)

    def test_film_gate_includes_exact_budget_and_fixed_replay(self):
        self.automatic_build()
        self.args.traversal = "film"
        self.args.expect = "leaves"
        for path in (self.shaders / "rt_host.rs", self.args.probe):
            with path.open("a") as stream:
                stream.write("# " + bench.FILM_GUARD + " " + bench.LEAF_META + "\n")

        def small(arm, result):
            data = json.loads(result.stdout)
            p = data["preflight"]
            p["options"]["samples"] = 12
            for item in (p["request"], p["resolved"], data["export"]["frame"]):
                item.update(width=1000, height=625)
            plan = p["admission"]
            plan["triangles"] = 4096
            if arm == "B":
                result.stderr = (bench.LEAF_META + "\n").encode() + result.stderr.replace(b"65536", b"4096")
                for k in ("preparation_bytes", "estimated_total_bytes"):
                    plan[k] -= (65536 - 4096)*256
                plan["host_memory"]["required_bytes"] = plan["estimated_total_bytes"]
            result.stdout = json.dumps(data).encode()

        report = self.token_gate(small)
        self.assertEqual([r["rt_reserve_bytes"] for r in report["controls"]], [0, 0, 3145728])
        self.assertEqual(report["traversal"], "film")

    def test_film_requires_compatible_probe_before_start(self):
        self.automatic_build()
        self.args.traversal = "film"
        self.args.expect = "leaves"
        with patch.object(bench.subprocess, "run") as process, self.assertRaisesRegex(ValueError, "full-film"):
            bench.run(self.args)
        process.assert_not_called()

    def test_film_requires_one_exact_marker_only_for_leaves(self):
        leaf = "PERF_ROUTE,rt_query,triangles=1024,pack_build_fence_us=2,setup_us=4,traversal=leaves"
        mark = bench.LEAF_META
        fallback = "PERF_ROUTE,rt_fallback," + bench.THRESHOLD
        for arm, route, log in [
            ("B", "leaves", leaf), ("B", "leaves", leaf+"\n"+mark),
            ("B", "leaves", "\n".join([mark, mark, leaf])), ("B", "threshold", mark+"\n"+fallback),
            ("B", "triangles", mark+"\n"+leaf.replace("leaves", "triangles")),
            ("A", "leaves", mark), ("U", "leaves", mark+"\nPERF_ROUTE,rt_fallback,no benchmark token"),
        ]:
            with self.subTest(arm=arm, route=route, log=log), self.assertRaises(RuntimeError):
                bench.route(arm, log, "film", expect=route)
        self.assertEqual(bench.route("B", fallback, "film", expect="threshold"), [])

    def test_film_does_not_weaken_auto_or_accept_short_or_inconsistent_jobs(self):
        for count, width, samples, film, valid in [
            (1024, 1000, 12, True, True), (1024, 1000, 12, False, False),
            (1023, 1000, 12, True, False), (1024, 999, 12, True, False),
            (1024, 1000, True, True, False), (1024, 1001, 12, True, False),
            (65536, 1000, 1, True, True),
        ]:
            settings = dict(request=dict(width=width, height=625), resolved=dict(width=min(width, 1000), height=625),
                            options=dict(samples=samples))
            plan = dict(triangles=count, preparation_bytes=0, estimated_total_bytes=10)
            base = dict(plan=plan, master={"bytes": 1}, settings=settings)
            charge = 2097152 + count*256
            actual = dict(base, plan=dict(plan, preparation_bytes=charge, estimated_total_bytes=10+charge))
            with self.subTest(count=count, width=width, samples=samples, film=film):
                args = (base, actual, "B", "leaves", [dict(triangles=count)])
                if valid:
                    self.assertEqual(bench.compare_auto(*args, film=film), charge)
                else:
                    with self.assertRaises(RuntimeError):
                        bench.compare_auto(*args, film=film)
        empty = dict(base, master=None)
        with self.assertRaisesRegex(RuntimeError, "linear master"):
            bench.compare_auto(empty, empty, "A", "leaves", [], film=True)

    def test_auto_pilots(self):
        self.automatic_build()
        for route in ("threshold", "triangles", "leaves"):
            self.args.output = self.args.source / route
            self.args.expect = route
            with self.subTest(route=route), patch.object(bench.subprocess, "run", self.automatic_process):
                report = bench.run(self.args)
                self.assertEqual(report["expect"], route)
                self.assertEqual(report["rt_setup_total_us"]["median"], 0 if route == "threshold" else 4)
                rows = [json.loads(line) for line in (self.args.output/"runs.jsonl").read_text().splitlines()]
                self.assertEqual("".join(r["arm"] for r in rows), "ABABBABAAB")
                for row in rows:
                    query = row["arm"] == "B" and route != "threshold"
                    self.assertEqual(row["route"], route if row["arm"] == "B" else "ordinary")
                    self.assertEqual(row["rt_reserve_bytes"] > 0, query)
                    self.assertEqual(row["linear_master"]["sha256"], "a"*64)

    def test_auto_rejects_mismatched_selector_or_mode_before_launch(self):
        self.args.expect = "threshold"
        with self.assertRaisesRegex(RuntimeError, "--expect"):
            bench.run(self.args)
        self.args.traversal = "auto"
        self.args.expect = None
        with self.assertRaisesRegex(RuntimeError, "--expect"):
            bench.run(self.args)
        self.args.expect = "leaves"
        self.leaf_build()
        (self.shaders / "rt_host.rs").write_text(bench.THRESHOLD)
        with self.assertRaisesRegex(ValueError, "automatic RT selection"):
            bench.run(self.args)
        self.assertFalse(self.args.output.exists())

    def test_auto_rejects_fallback_and_duplicate_decisions(self):
        refusal = "PERF_ROUTE,rt_fallback," + bench.THRESHOLD
        query = "PERF_ROUTE,rt_query,triangles=65536,pack_build_fence_us=2,setup_us=4,traversal=leaves"
        for log, want in [(query, "triangles"), (query, "threshold"), (refusal, "leaves"),
                          (refusal + "!", "threshold"), (refusal + "\n" + query, "threshold"),
                          (query + "\n" + query, "leaves")]:
            with self.subTest(log=log), self.assertRaises(RuntimeError):
                bench.route("B", log, "auto", expect=want)

    def test_auto_rejects_spurious_charge_or_master_drift(self):
        base = dict(plan=dict(triangles=40, preparation_bytes=50, estimated_total_bytes=70),
                    master=dict(sha256="a"*64), settings={})
        for altered in [dict(master=None), dict(master=dict(sha256="b"*64)), dict(settings={"changed": True}),
                        dict(plan=dict(base["plan"], preparation_bytes=51, estimated_total_bytes=71))]:
            with self.subTest(altered=altered), self.assertRaises(RuntimeError):
                bench.compare_auto(base, dict(base, **altered), "B", "threshold", [])
        with self.assertRaisesRegex(RuntimeError, "triangle count"):
            bench.compare_auto(base, base, "B", "leaves", [dict(triangles=40)])

    def test_auto_requires_matching_query_count_and_full_charge(self):
        base = dict(plan=dict(triangles=8192, preparation_bytes=50, estimated_total_bytes=70),
                    master=None, settings={})
        charge = 4194304
        charged = dict(base, plan=dict(base["plan"], preparation_bytes=50+charge, estimated_total_bytes=70+charge))
        with self.assertRaisesRegex(RuntimeError, "triangle count"):
            bench.compare_auto(base, charged, "B", "triangles", [dict(triangles=8191)])
        with self.assertRaisesRegex(RuntimeError, "charge"):
            bench.compare_auto(base, base, "B", "triangles", [dict(triangles=8192)])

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
