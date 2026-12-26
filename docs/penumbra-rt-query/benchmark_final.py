"""Linux-only Final pilot with a caller-owned exclusive Radeon flock.

Pass each inherited lock descriptor with --lock-fd. Use only trusted CLI
binaries, a small local scene and an idle reserved device. Select the ICD
and device in the caller's environment. Supply its gpu_busy_percent file.
Cold denotes first use of a fresh per-arm profile, not a machine reboot.
Every sample starts a new process and includes export and startup.
"""
import argparse
import hashlib
import json
import mmap
import os
from pathlib import Path
import re
from statistics import median
import subprocess
import time

from build_final import shader_sources, verify_shaders


THRESHOLD = "below automatic RT work threshold"
FILM_GUARD = "unavailable fixed replay for film RT"
LEAF_META = "PERF_ROUTE,leaf_fixed_meta"


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def exclusive(fds):
    require(os.environ.get("RT_WITNESS_EXCLUSIVE") == "1", "exclusive reservation required")
    require(fds, "provide the inherited lock descriptor")
    for fd in fds:
        info = Path(f"/proc/self/fdinfo/{fd}").read_text()
        require(re.search(r"^lock:\s+\d+:\s+FLOCK\s+ADVISORY\s+WRITE\s+.* 0 EOF$", info, re.M),
                f"fd {fd} does not hold an exclusive flock")


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def idle(path, limit, timeout):
    start = time.monotonic()
    while True:
        busy = int(path.read_text())
        require(0 <= busy <= 100, "invalid GPU load")
        if busy <= limit:
            return dict(gpu_busy_percent=busy, idle_wait_ms=round((time.monotonic()-start)*1000, 3))
        require(time.monotonic()-start < timeout, "GPU remained busy")
        time.sleep(1)


def environment(profile, arm, traversal="triangle"):
    env = {k: v for k, v in os.environ.items()
           if not k.startswith(("SOLIDCRAFT_", "PENUMBRA_", "PAIR_CAPTURE", "MESA_SHADER_CACHE"))}
    env.update(SOLIDCRAFT_GPU="hardware", SOLIDCRAFT_REQUIRE_GPU="1",
               WGPU_BACKEND="vulkan", RAYON_NUM_THREADS="4", SOLIDCRAFT_NO_TELEMETRY="1",
               SOLIDCRAFT_UPDATE_CHECK="0", PENUMBRA_BENCH_DIAGNOSTICS="1")
    if arm in ("B", "U"):
        env["SOLIDCRAFT_EXPERIMENTAL_RT"] = "1"
        if traversal in ("leaves", "auto", "film"):
            env["SOLIDCRAFT_EXPERIMENTAL_RT_LEAVES"] = "1" if traversal == "leaves" else traversal
    for key in ("HOME", "XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_STATE_HOME",
                "XDG_CACHE_HOME", "XDG_RUNTIME_DIR"):
        folder = profile / key
        folder.mkdir(mode=0o700, parents=True, exist_ok=True)
        env[key] = str(folder)
    return env


def route(arm, log, traversal="triangle", *, tagged=False, expect=None):
    # Older triangle-only builds predate the traversal field. A leaf-capable
    # build labels both paths, even when running its triangle experiment.
    suffix = ",traversal=triangles" if tagged else ""
    if traversal == "leaves":
        suffix = ",traversal=leaves"
    lines = [line for line in log.splitlines() if "PERF_ROUTE,rt_" in line]
    if traversal == "film":
        marks = [line for line in log.splitlines() if LEAF_META in line]
        fixed = arm == "B" and expect == "leaves"
        require(marks == ([LEAF_META] if fixed else []), "unexpected fixed replay diagnostics")
        if fixed:
            require(len(lines) == 1 and log.index(LEAF_META) < log.index(lines[0]),
                    "fixed replay must precede the single leaf query")
    if arm == "U":
        require(traversal in ("auto", "film") and expect in ("triangles", "leaves")
                and lines == ["PERF_ROUTE,rt_fallback,no benchmark token"],
                "the ordinary CLI must refuse RT exactly once for lack of a token")
        return []
    if arm == "A":
        require(not lines, "baseline entered an RT route")
    else:
        require(lines, "no RT diagnostic")
    if traversal in ("auto", "film") and arm == "B":
        require(len(lines) == 1, "expected exactly one automatic RT decision")
        if expect == "threshold":
            require(lines == ["PERF_ROUTE,rt_fallback," + THRESHOLD], "wrong threshold fallback")
            return []
        require(expect in ("triangles", "leaves"), "specify the expected automatic route")
        suffix = ",traversal=" + expect
    setup = []
    for line in lines:
        match = re.fullmatch(r"PERF_ROUTE,rt_query,triangles=(\d+),pack_build_fence_us=(\d+),setup_us=(\d+)"
                             + suffix, line)
        require(match, f"fallback or wrong RT diagnostic for {traversal}: {line}")
        triangles, build, total = map(int, match.groups())
        require(triangles > 0 and total >= build, "invalid setup diagnostic")
        setup.append(dict(triangles=triangles, pack_build_fence_us=build, setup_us=total))
    return setup


def auto_receipt(data, png_size):
    preflight, export = data["preflight"], data["export"]
    frame, resolved = export["frame"], preflight["resolved"]
    require(export["format"] == "png" and frame["png_bytes"] == export["bytes"] == png_size,
            "inconsistent PNG export")
    require(all(frame[k] == resolved[k] for k in ("executor", "width", "height")),
            "preflight and frame differ")
    master = export.get("linear_master")
    require(preflight["options"]["linear_exr"] is (master is not None), "missing or unexpected master")
    if master is not None:
        require(master["bytes"] > 0 and re.fullmatch("[0-9a-f]{64}", master["sha256"]), "invalid master")
    admission = preflight["admission"]
    memory = admission["host_memory"]
    require(memory["policy"] == "available_ram" and memory["required_bytes"] == admission["estimated_total_bytes"],
            "inconsistent host memory")
    # Available RAM varies during the trial. Compare the deterministic plan.
    plan = {key: admission[key] for key in ("triangles", "geometry_bytes", "pixel_scratch_bytes",
                                           "encoded_limit", "preparation_bytes", "estimated_total_bytes")}
    require(all(type(v) is int and v >= 0 for v in plan.values()), "invalid admission")
    return dict(plan=plan, master=master, settings={k: preflight[k] for k in ("options", "request", "resolved")})


def compare_auto(baseline, actual, arm, expect, setup, *, film=False):
    require(actual["settings"] == baseline["settings"], "Final settings changed")
    require(actual["master"] == baseline["master"], "linear master changed")
    plan = baseline["plan"].copy()
    count = plan["triangles"]
    charge = 0
    if film:
        require(actual["master"] is not None, "film comparison needs a linear master")
    if arm == "U":
        require(not setup and actual["master"] is not None, "token control requires a linear master and no query")
    if arm == "B":
        if expect == "threshold":
            require(not setup and count < 65_536, "invalid threshold refusal")
        else:
            minimum = 65_536 if expect == "leaves" else 8_192
            if film and expect == "leaves" and count < minimum:
                minimum = 1024
                settings = actual["settings"]
                request, resolved = settings["request"], settings["resolved"]
                w, h, samples = request["width"], request["height"], settings["options"].get("samples")
                require(all(type(x) is int and x > 0 for x in (w, h, samples))
                        and (w, h) == (resolved["width"], resolved["height"])
                        and w*h*samples >= 7_500_000, "ineligible full-film sample count")
            require(minimum <= count <= 262_144 and len(setup) == 1 and setup[0]["triangles"] == count,
                    "ineligible or changed triangle count")
            charge = (2 << 20) + 256 * count
            for key in ("preparation_bytes", "estimated_total_bytes"):
                plan[key] += charge
    require(actual["plan"] == plan, "unexpected RT admission charge or changed plan")
    return charge


def stats(values):
    return dict(n=len(values), median=median(values), minimum=min(values), maximum=max(values))


def summarize(rows):
    measured = [r for r in rows if r["phase"] == "measured"]
    timings = {arm: stats([r["wall_ms"] for r in measured if r["arm"] == arm]) for arm in "AB"}
    return dict(cold=[r for r in rows if r["phase"] == "cold"], wall_ms=timings,
                reduction_percent=100*(1-timings["B"]["median"]/timings["A"]["median"]),
                rt_setup_total_us=stats([sum(d["setup_us"] for d in r["rt"])
                                          for r in measured if r["arm"] == "B"]))


def run(args):
    exclusive(args.lock_fd)
    require(args.rounds >= 1 and args.timeout > 0 and 0 <= args.max_busy <= 100
            and args.idle_timeout >= 0, "invalid measurement settings")
    expect = getattr(args, "expect", None)
    automatic = args.traversal in ("auto", "film")
    require((expect in ("triangles", "leaves", "threshold")) if automatic else expect is None,
            "--expect is required and only valid for --traversal auto or film")
    control = getattr(args, "check_token_gate", False)
    binaries = {"A": args.baseline.resolve(strict=True), "B": args.probe.resolve(strict=True)}
    if control:
        require(automatic and expect in ("leaves", "triangles") and args.rounds == 1,
                "token control requires one automatic round with a positive RT expectation")
        # U requests exactly what B requests but uses A's ordinary executable.
        binaries["U"] = binaries["A"]
    scene = args.scene.resolve(strict=True)
    inputs = {**binaries, "scene": scene}
    hashes = {key: sha(path) for key, path in inputs.items()}
    if control:
        require(hashes["A"] != hashes["B"], "token control needs distinct executables")
    try:
        sources = shader_sources(args.source)
        tagged = "rt_leaves.wgsl" in sources
        if args.traversal in ("leaves", "auto", "film") and not tagged:
            raise ValueError("the selected composer does not include rt_leaves.wgsl")
        shaders = verify_shaders([binaries["A"], binaries["B"]], sources)
        if automatic:
            host = args.source / "crates/gpu/src/wavefront/rt_host.rs"
            with binaries["B"].open("rb") as stream, mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as probe:
                if THRESHOLD not in host.read_text() or probe.find(THRESHOLD.encode()) < 0:
                    raise ValueError("the checkout and probe must support automatic RT selection")
                if args.traversal == "film":
                    for tag in (FILM_GUARD, LEAF_META):
                        if tag not in host.read_text() or probe.find(tag.encode()) < 0:
                            raise ValueError("the checkout and probe must support full-film selection")
    except (OSError, ValueError) as error:
        raise ValueError(f"{error}. Set --source to the exact checkout used to build both CLIs") from error
    work = args.output.resolve()
    work.mkdir(mode=0o700)
    envs = {arm: environment(work / ("profile-" + arm), arm, args.traversal) for arm in binaries}
    order = "" if control else "ABBABAAB"*args.rounds
    meta = dict(sha256=hashes, shader_sha256=shaders, setup=args.setup, traversal=args.traversal,
                cold_order="" if control else "AB", measured_order=order,
                max_busy=args.max_busy, timeout=args.timeout, idle_timeout=args.idle_timeout,
                device={k: os.environ.get(k) for k in ("MESA_VK_DEVICE_SELECT", "VK_DRIVER_FILES")})
    if automatic:
        meta["expect"] = expect
    if control:
        meta["control_order"] = "AUB"
    (work / "inputs.json").write_text(json.dumps(meta, indent=2))
    rows = []
    reference = None
    for i, arm in enumerate(meta.get("control_order", "AB"+order)):
        phase = "control" if control else ("cold" if i < 2 else "measured")
        out = work / f"{i:03}-{phase}-{arm}.png"
        binary = binaries[arm]
        cmd = [binary, "render", scene, "--setup", args.setup, "--out", out,
               "--timeout", str(args.timeout)]
        require(sha(scene) == hashes["scene"] and sha(binary) == hashes[arm], "input changed")
        load = idle(args.gpu_busy, args.max_busy, args.idle_timeout)
        exclusive(args.lock_fd)
        start = time.perf_counter_ns()
        result = subprocess.run(cmd, cwd=work, env=envs[arm], capture_output=True,
                                timeout=args.timeout+25)
        elapsed = (time.perf_counter_ns()-start)/1e6
        out.with_suffix(".json").write_bytes(result.stdout)
        out.with_suffix(".log").write_bytes(result.stderr)
        result.check_returncode()
        exclusive(args.lock_fd)
        require(sha(scene) == hashes["scene"] and sha(binary) == hashes[arm], "input changed")
        data = json.loads(result.stdout)
        frame = data["export"]["frame"]
        require(data["preflight"]["resolved"]["profile"]["mode"] == "final"
                and frame["executor"] == "wavefront-v2-experimental", "wrong Final executor")
        setup = route(arm, result.stderr.decode(errors="replace"), args.traversal, tagged=tagged, expect=expect)
        png = out.read_bytes()
        digest = hashlib.sha256(png).hexdigest()
        require(png.startswith(b"\x89PNG\r\n\x1a\n") and digest == frame["png_sha256"],
                "invalid PNG or CLI hash")
        if reference is None:
            reference = png
        row = dict(index=i, phase=phase, arm=arm, wall_ms=elapsed, rt=setup,
                   png_sha256=digest, exact=png == reference, **load)
        if automatic:
            receipt = auto_receipt(data, len(png))
            if i == 0:
                baseline = receipt
            charge = compare_auto(baseline, receipt, arm, expect, setup, film=args.traversal == "film")
            decision = {"A": "ordinary", "U": "no benchmark token", "B": expect}[arm]
            row.update(route=decision, admission=receipt["plan"],
                       rt_reserve_bytes=charge, linear_master=receipt["master"])
        rows.append(row)
        with (work / "runs.jsonl").open("a") as log:
            print(json.dumps(row), file=log)
        require(row["exact"], f"PNG differs from cold baseline at {out.name}")
    # A missing-token refusal is meaningful only if B actually ran the query.
    # This three-process control never contributes a speed estimate.
    summary = dict(**meta, png_sha256=rows[0]["png_sha256"])
    if control:
        summary["controls"] = rows
    else:
        summary.update(summarize(rows))
    (work / "summary.json").write_text(json.dumps(summary, indent=2))
    return summary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("baseline", "probe", "scene", "output", "gpu-busy"):
        parser.add_argument("--"+key, type=Path, required=True)
    parser.add_argument("--lock-fd", type=int, action="append", required=True)
    parser.add_argument("--source", type=Path, default=Path(__file__).resolve().parents[2],
                        help="checkout supplying the expected shaders (default: this script's checkout)")
    parser.add_argument("--traversal", choices=("triangle", "leaves", "auto", "film"), default="triangle",
                        help="RT probe geometry (leaves requires an AABB-capable --source and both matching CLIs)")
    parser.add_argument("--expect", choices=("triangles", "leaves", "threshold"),
                        help="required with --traversal auto or film, including for a measured threshold refusal")
    parser.add_argument("--check-token-gate", action="store_true",
                        help="replace timing with ordinary, missing-token and positive query controls (auto or film, linear EXR)")
    parser.add_argument("--setup", required=True)
    parser.add_argument("--rounds", type=int, default=1)
    parser.add_argument("--max-busy", type=int, default=12)
    parser.add_argument("--idle-timeout", type=int, default=120)
    parser.add_argument("--timeout", type=int, default=180)
    print(json.dumps(run(parser.parse_args()), indent=2))


if __name__ == "__main__":
    main()
