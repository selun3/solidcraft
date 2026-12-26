"""Generate the orbit command fixture or audit trusted desktop exports offline."""
import argparse
from fractions import Fraction
import json
from pathlib import Path
import re
from statistics import mean, median
import subprocess
from types import SimpleNamespace

import glass_orbit
from benchmark_final import route
from compare_video import compare, require

ORDER = "ABBABAAB"
NAMES = ["warm-A", "warm-B"] + [f"{i}-{arm}" for i, arm in enumerate(ORDER, 1)]
METRICS = ("wall_us", "render_us", "pipe_us", "drain_us", "setup_us")


def fixture():
    scene = []
    for row in range(4):
        for col in range(6):
            name = f"Ring{1+row*6+col:02d}"
            parity = (row+col) % 2
            center = [(col-2.5)*64, (row-1.5)*64, 10*parity]
            scene.append(["solid.torus", dict(major=21, minor=7, center=center,
                                             operation="new", body_name=name)])
            scene.append(["appearance.assign", dict(bodies=[name], opacity=1.0,
                                                     color=("#277ABD", "#EA7024")[parity])])
    keys = [dict(at=t, camera=dict(target=[0, 0, 0], distance=640., yaw=yaw, pitch=.55, fov=.74))
            for t, yaw in [(0., -.4), (.5, .12), (1., .64)]]
    return scene, ["motion.study", dict(name="Orbit", steps=6, keys=[], camera_keys=keys)]


def check_scene(folder):
    scene, (_, study) = fixture()
    require(json.loads((folder/"scene.json").read_bytes()) == scene, "different scene commands")
    bodies = json.loads((folder/"render-scene.json").read_bytes())["bodies"]
    require(len(bodies) == 24 and all(b["triangles"] == 4096 for b in bodies)
            and {b["name"] for b in bodies} == {p["body_name"] for _, p in scene[::2]},
            "wrong mesh population")
    actual, = json.loads((folder/"study.json").read_bytes())["studies"]
    for key in study["camera_keys"]:
        key["camera"].update(up="z", roll=0.)
    require(all(actual[k] == v for k, v in study.items()), "wrong orbit")


def timing(log, arm, warm, *, glass=False):
    """Bind each route to its own frame, rather than counting a whole log."""
    rows, inputs, shaders, builds = [], [], set(), []
    pending = []
    for line in log.splitlines():
        if glass and "PERF_ROUTE," in line:
            require(line.startswith("PERF_ROUTE,rt_query,"), "unexpected optional optical route")
        if not line.startswith("solidcraft.video "):
            if "PERF_ROUTE,rt_" in line or line.startswith(("penumbra.inputs ", "penumbra.tile ")):
                pending.append(line)
            continue
        tokens = line.split()[1:]
        data = dict(pair.split("=") for pair in tokens)
        require(len(data) == len(tokens), "duplicate timing field")
        require(all(v.isdecimal() for v in data.values()), "invalid telemetry")
        fields = {k: int(v) for k, v in data.items()}
        if len(rows) < 6:
            require(fields["frame"] == fields["output"] == len(rows)
                    and fields["bytes"] > 0 and fields["render_us"] > 0, "frame order or payload")
            setup = route(arm, "\n".join(pending), "auto", expect="triangles" if glass else "leaves")
            for item in setup:
                require(item["triangles"] == (8192 if glass else 98304), "wrong triangle count")
                builds.append(item["pack_build_fence_us"])
            traces = [s for s in pending if s.startswith("penumbra.")]
            if warm:
                require(traces and traces[0].startswith("penumbra.inputs "), "missing input trace")
                values = dict(pair.split("=") for pair in traces[0].split()[1:])
                for key in "shader camera geometry bvh lights caustics textures hdr".split():
                    require(re.fullmatch("[0-9a-f]{64}", values[key]), "bad input digest")
                require(values["pixels"] == "131072", "unexpected tile capacity")
                shaders.add(values.pop("shader"))
                tiles = [re.fullmatch(r"penumbra.tile pixels=(\d+) camera=[0-9a-f]{64}", s)
                         for s in traces[1:]]
                require(all(tiles) and [int(t[1]) for t in tiles] ==
                        [57600, 131072, 131072, 65536, 131072, 131072, 65536, 106496, 106496, 53248],
                        "unexpected preview or tile layout")
                inputs.append((values, traces[1:]))
            else:
                require(not traces, "instrumentation in timed export")
        else:
            require(not pending and len(rows) == 6 and fields["frames"] == 6, "unexpected summary")
        rows.append(fields)
        pending.clear()
    require(len(rows) == 7 and not pending, "incomplete video telemetry")
    if warm:
        require(len(shaders) == 1 and len({x["camera"] for x, _ in inputs}) == 6
                and len({x["geometry"] for x, _ in inputs}) == 1, "wrong camera or geometry")
    total = rows.pop()
    for key in ("render_us", "pipe_us"):
        # Frame values and accumulated durations are rounded independently.
        require(abs(sum(r[key] for r in rows)-total[key]) <= 6, "inconsistent frame totals")
    require(total["wall_us"] >= total["render_us"] > 0 and set(total) == {"frames", *METRICS},
            "invalid summary")
    return total, builds, shaders, inputs


def summarize(rows):
    require(len(rows) == 8, "expected two complete blocks")
    report = {}
    for key in METRICS:
        series = [r[0][key]/1000 for r in rows]
        arms = list(zip(ORDER, series))
        report[key] = dict(ms=series, median=[median(t for a, t in arms if a == k) for k in "AB"],
                           means=[[mean(t for a, t in arms[i:i+4] if a == k) for k in "AB"]
                                  for i in (0, 4)])
    report["pack_build_fence_ms"] = [sum(r[1])/1000 for r in rows if r[1]]
    return report


def audit(root, *, glass=False):
    folders = [root/name for name in NAMES]
    samples, movies, pipes, captures = [], [], [], []
    for i, folder in enumerate(folders):
        (glass_orbit.check_scene if glass else check_scene)(folder)
        movie = folder/"rt/smoke.mp4"
        require(not any(movie.samefile(m) for m in movies), "reused movie")
        movies.append(movie)
        log = (folder/"solidcraft.log").read_text(errors="replace")
        samples.append(timing(log, folder.name[-1], i < 2, glass=glass))
        path = folder/"rt/input.pngstream"
        if glass:
            require(not any(path.samefile(p) for p in pipes), "reused input stream")
            pipes.append(path)
            sizes = [int(dict(t.split("=") for t in line.split()[1:])["bytes"])
                     for line in log.splitlines() if line.startswith("solidcraft.video frame=")]
            captures.append(glass_orbit.pipe_frames(path, sizes))
            require(captures[-1] == captures[0], "pre-encoder frame mismatch")
        else:
            require(i < 2 or not path.exists(), "PNG tap in timed export")
    require(samples[0][2] != samples[1][2] and samples[0][3] == samples[1][3], "warm input mismatch")
    pairs = []
    for i in range(0, 10, 2):
        a, b = sorted((i, i+1), key=lambda j: NAMES[j][-1])
        result = compare(SimpleNamespace(baseline=movies[a], probe=movies[b],
                                         baseline_study=folders[a]/"study.json", probe_study=folders[b]/"study.json",
                                         width=1280, height=720, frames=6, fps=Fraction(24)))
        require(result["exact"], "decoded frames differ")
        pairs.append(result)
    require(len({p["study_sha256"] for p in pairs}) == 1, "study drift")
    require(len({p[k] for p in pairs for k in ("baseline_mp4_sha256", "probe_mp4_sha256")}) == 1,
            "non-identical MP4 bytes")
    report = dict(order=NAMES, timing=summarize(samples[2:]), comparisons=pairs)
    if glass:
        report.update(fixture="glass", tap="all exports", pre_encoder=captures[0])
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--audit", type=Path, help="directory containing warm-A through 8-B")
    parser.add_argument("--glass", action="store_true", help="two tinted rings and pre-encoder capture in every run")
    args = parser.parse_args()
    if args.audit:
        try:
            output = audit(args.audit, glass=args.glass)
        except (ValueError, KeyError, TypeError, OSError, RuntimeError, subprocess.SubprocessError):
            parser.error("invalid orbit evidence or decoder failure")
    elif args.glass:
        output = glass_orbit.fixture()
    else:
        scene, study = fixture()
        output = scene + [study]
    print(json.dumps(output, indent=2))
