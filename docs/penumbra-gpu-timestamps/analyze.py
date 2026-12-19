#!/usr/bin/env python3
"""Analyze completed native profiling receipts without private output hashes."""
from collections import defaultdict
import argparse
import json
import math
from pathlib import Path
from statistics import median, mean

STAGES = ("primary", "intersect", "shade", "shadow", "sum")
BOUNCE_STAGES = ("intersect", "shade", "shadow")


def route_name(mode):
    return mode.removesuffix("-profile").removesuffix("-occupancy")


def validate_and_summarize(manifest, complete, arms):
    modes = manifest["modes"]
    frame_count = manifest["frames"]
    if not modes or modes[0] not in ("base", "threaded") or frame_count < 1:
        raise ValueError("invalid study manifest")
    if len(arms) != len(modes) or complete["completed_arms"] != len(modes):
        raise ValueError("incomplete study")
    if complete["exact_files"] != 2 * len(modes) * frame_count:
        raise ValueError("incomplete exact-file qualification")
    groups = defaultdict(list)
    for i, (arm, mode) in enumerate(zip(arms, modes), 1):
        if arm["arm"] != i or arm["mode"] != mode:
            raise ValueError("wrong order or duplicate arm")
        if any(arm[k] != manifest[k] for k in ("width", "height", "samples")):
            raise ValueError("mixed render settings")
        if arm["exact_files"] != 2 * frame_count or len(arm["frames"]) != frame_count:
            raise ValueError("frame parity or count mismatch")
        if arm["threaded_conversions"] != frame_count * route_name(mode).startswith("threaded") or arm["parallel_builds"] != 0:
            raise ValueError("route mismatch")
        for name, field in (("opaque", "opaque_conversions"), ("unroll", "unrolled_conversions")):
            expected = frame_count if name in route_name(mode) else 0
            if arm.get(field, 0) != expected:
                raise ValueError(f"{name} route receipt mismatch")
        if [f["frame"] for f in arm["frames"]] != list(range(frame_count)):
            raise ValueError("missing frame")
        for f in arm["frames"]:
            keys = ("sparse_completed_samples", "sparse_prepare_passes", "sparse_dispatches")
            if route_name(mode) == "threaded-sparse":
                samples = sum((i + 1) * n for i, n in enumerate(f["batches"]))
                if samples <= 0 or tuple(f.get(k) for k in keys) != (samples, samples * 5, samples * 10):
                    raise ValueError("sparse route receipt mismatch")
            elif any(k in f for k in keys):
                raise ValueError("unexpected sparse route receipt")
        groups[mode].append(arm)

    report = {"settings": {k: manifest[k] for k in ("width", "height", "samples", "frames")},
              "arms": len(arms), "exact_files": complete["exact_files"], "modes": {}}
    for mode, entries in groups.items():
        # One statistic per independent process: frame means first, then median.
        frames = [f for arm in entries for f in arm["frames"]]
        for f in frames:
            if not math.isfinite(f["wall_ms"]) or f["wall_ms"] <= 0:
                raise ValueError("invalid wall time")
        row = {"processes": len(entries),
               "wall_ms": median(mean(f["wall_ms"] for f in a["frames"]) for a in entries),
               "wall_range_ms": [min(mean(f["wall_ms"] for f in a["frames"]) for a in entries),
                                 max(mean(f["wall_ms"] for f in a["frames"]) for a in entries)],
               "peak_child_rss_kib": max(a["rss_kib"] for a in entries),
               "peak_device_vram_bytes": max(a["vram_peak_bytes"] for a in entries)}
        profile = mode.endswith(("-profile", "-occupancy"))
        if profile:
            for f in frames:
                if f["gpu_samples"] != sum((i + 1) * n for i, n in enumerate(f["batches"])) or f["gpu_batches"] != sum(f["batches"]):
                    raise ValueError("GPU receipt coverage mismatch")
                if len(f["gpu_bounces"]) != 8:
                    raise ValueError("missing bounce")
                for stage in BOUNCE_STAGES:
                    if not math.isclose(sum(b[stage+"_ms"] for b in f["gpu_bounces"]), f["gpu_"+stage+"_ms"], abs_tol=0.001):
                        raise ValueError("stage and bounce totals mismatch")
                if f["gpu_span_ms"] <= 0 or any(not math.isfinite(f["gpu_"+s+"_ms"]) or f["gpu_"+s+"_ms"] < 0 for s in STAGES):
                    raise ValueError("invalid GPU intervals")
                if len(f.get("gpu_queues", [])) != (8 if mode.endswith("-occupancy") else 0):
                    raise ValueError("occupancy coverage mismatch")
            avg = lambda key: mean(f[key] for f in frames)
            stages = {s: avg("gpu_"+s+"_ms") for s in STAGES}
            interval_sum = sum(stages.values())
            if interval_sum <= 0:
                raise ValueError("no positive stage intervals")
            row.update(stage_interval_ms=stages,
                       stage_share_of_interval_sum={s: v/interval_sum for s,v in stages.items()},
                       gpu_sample_span_ms=avg("gpu_span_ms"),
                       host_submit_map_ms=avg("host_submit_map_ms"), host_wait_ms=avg("host_wait_ms"),
                       host_collect_ms=avg("host_collect_ms"),
                       host_trace_wall_ms=avg("trace_wait_ms"))
            row["dominant_stage"] = max(stages, key=stages.get)
            row["bounces"] = [
                {"bounce": i, **{s+"_ms": mean(f["gpu_bounces"][i][s+"_ms"] for f in frames) for s in BOUNCE_STAGES}}
                for i in range(8)]
            if mode.endswith("-occupancy"):
                for i,b in enumerate(row["bounces"]):
                    qs=[f["gpu_queues"][i] for f in frames]
                    live=sum(q["live"] for q in qs)
                    launched=sum(q["launched"] for q in qs)
                    empty=sum(q["empty_samples"] for q in qs)
                    samples=sum(f["gpu_samples"] for f in frames)
                    if not (0 <= live <= launched and launched > 0 and 0 <= empty <= samples):
                        raise ValueError("invalid queue counters")
                    b["live_lane_fraction"]=live/launched
                    b["empty_tile_sample_fraction"]=empty/samples
                    b["share_of_stage_interval_sum"]=sum(b[s+"_ms"] for s in BOUNCE_STAGES)/interval_sum
                # Screening heuristic only. No predicted speedup, no hardware occupancy claim.
                row["sparse_expensive_bounces"]=[b["bounce"] for b in row["bounces"]
                    if b["live_lane_fraction"]<=0.25 and b["share_of_stage_interval_sum"]>=0.05]
        report["modes"][mode] = row
    for mode,row in report["modes"].items():
        if mode.endswith(("-profile","-occupancy")):
            uninstrumented=report["modes"].get(route_name(mode))
            if uninstrumented:
                row["wall_overhead_vs_uninstrumented_pct"]=100*(row["wall_ms"]/uninstrumented["wall_ms"]-1)
            if mode.endswith("-occupancy"):
                timestamps=report["modes"].get(route_name(mode)+"-profile")
                if timestamps:
                    row["extra_wall_overhead_vs_timestamp_only_pct"]=100*(row["wall_ms"]/timestamps["wall_ms"]-1)
    report["interpretation"] = [
        "GPU stage shares use sum of intervals; overlap is possible. They are not exclusive wall shares.",
        "Live queue / launched lanes is logical useful-work density, not wave occupancy or GPU utilization.",
        "The sparse-expensive rule (<=25% live, >=5% of summed pass intervals) screens targeted experiments, not predicted acceleration.",
        "Compare matching route and instrumentation state; report range and process count. Do not combine independent savings.",
        "Require exact parity and real activation; keep instrumentation off for production throughput tests."
    ]
    return report


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("study", type=Path)
    opt=parser.parse_args()
    load=lambda name: json.loads((opt.study/name).read_text())
    print(json.dumps(validate_and_summarize(load("manifest.json"),load("complete.json"),load("results.json")),indent=2))

if __name__=="__main__":
    main()
