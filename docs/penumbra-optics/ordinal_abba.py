"""Measure CLI wall time with a warmed ABBA design against retained HDR controls."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import statistics
import subprocess
import time

from motion_quality import read


def bench(cli, source, root, samples, repeats):
    root.mkdir()
    tag = f"matte-8-{samples}"
    for name in ("input.hdr", tag + ".sc"):
        shutil.copyfile(source / name, root / name)
    digest = hashlib.sha256((root / "input.hdr").read_bytes()).hexdigest()
    reference = source / ("R" if samples == 256 else "A") / tag
    baseline, yaw, _ = read(reference, samples)
    expected = reference.with_suffix(".png").read_bytes()
    times = {"A": [], "B": []}
    for idx, arm in enumerate("AB" + "ABBA" * repeats):
        stem = root / f"{idx:02d}-{arm}"
        output = stem.with_suffix(".png")
        env = dict(os.environ, PENUMBRA_BENCH_DIAGNOSTICS="1",
                   SOLIDCRAFT_EXPERIMENTAL_ORDINAL_TABLE=str(int(arm == "B")))
        command = [cli, "render", tag + ".sc", "--setup", "Optics | Penumbra",
                   "--out", output, "--timeout", "150"]
        start = time.perf_counter_ns()
        proc = subprocess.run(command, cwd=root, env=env, capture_output=True, timeout=180)
        ms = (time.perf_counter_ns() - start) / 1e6
        stem.with_suffix(".log").write_bytes(proc.stderr)
        stem.with_suffix(".out").write_bytes(proc.stdout)
        proc.check_returncode()
        receipt, angle, _ = read(stem, samples)
        active = b"PERF_ROUTE,ordinal_table,2048" in proc.stderr.splitlines()
        if (active != (arm == "B") or receipt != baseline or angle != yaw
                or receipt[-1]["source_sha256"] != digest or output.read_bytes() != expected):
            raise ValueError(f"{stem}: unexpected route, scene or PNG")
        if idx >= 2:
            times[arm].append(ms)
    a, b = (statistics.median(values) for values in times.values())
    print(json.dumps(dict(samples=samples, elapsed_ms=times, median_a=a, median_b=b,
                          delta_percent=100 * (b/a - 1))), flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli", type=Path)
    parser.add_argument("source", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--repeats", type=int, default=3)
    args = parser.parse_args()
    if args.repeats < 1:
        parser.error("at least one ABBA block is required")
    args.output.mkdir()
    for spp in (16, 64, 256):
        bench(args.cli.resolve(), args.source, args.output.resolve() / str(spp), spp, args.repeats)
