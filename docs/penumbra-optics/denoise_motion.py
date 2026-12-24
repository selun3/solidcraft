"""Measure four studio estimators with and without still denoising.

Use hdr_motion.py twice with the same map, frame count and seeds, once
with --video. Pass the still directory first and the --video directory
second. Both sets are compared to the same unfiltered 256 spp reference.
This measures Final PNG sequences before video encoding, in display levels.
"""
import argparse
import json
import math
from pathlib import Path

import numpy as np

from motion_quality import read, residuals


def matched(stem, spp, denoise, step, origin, common, seeds):
    settings, yaw, pixels = read(stem, spp)
    options = settings[1]
    if options.pop("denoise") is not denoise:
        raise ValueError(f"{stem}: wrong filter setting")
    role = "reference" if spp == 256 else "candidate"
    seed = options.pop("seed")
    if seed != seeds.setdefault(role, seed):
        raise ValueError(f"{stem}: mismatched seed")
    if common is not None and settings != common:
        raise ValueError(f"{stem}: render settings changed")
    if origin is not None and not math.isclose(yaw, origin + step * .006, rel_tol=0, abs_tol=1e-12):
        raise ValueError(f"{stem}: camera path changed")
    return settings, yaw, pixels


def compare_filters(still, raw, count):
    if not 2 <= count <= 17:
        raise ValueError("use 2 to 17 camera poses")
    common = origin = None
    seeds = {}
    refs = []
    for step in range(count):
        stem = raw / "R" / f"matte-{step}-256"
        settings, yaw, pixels = matched(stem, 256, False, step, origin, common, seeds)
        if step == 0:
            common, origin = settings, yaw
        elif np.array_equal(refs[-1], pixels):
            raise ValueError(f"{stem}: static camera pair")
        refs.append(pixels)
    reference = np.stack(refs)
    report = {"frames": count, "seeds": seeds}
    for path, filtered in [(still, True), (raw, False)]:
        table = report["still" if filtered else "unfiltered"] = {}
        for spp in (16, 64):
            by_mode = table[spp] = {}
            for mode in ("A", "B", "panels", "split"):
                frames = []
                for step in range(count):
                    stem = path / mode / f"matte-{step}-{spp}"
                    _, _, pixels = matched(stem, spp, filtered, step, origin, common, seeds)
                    if not np.array_equal(pixels[..., 3], reference[step, ..., 3]):
                        raise ValueError(f"{stem}: alpha mismatch")
                    frames.append(pixels)
                by_mode[mode] = residuals(np.stack(frames), reference)
    if seeds["reference"] == seeds["candidate"]:
        raise ValueError("use an independent reference seed")
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("still", type=Path)
    parser.add_argument("raw", type=Path)
    parser.add_argument("--frames", type=int, default=17)
    args = parser.parse_args()
    print(json.dumps(compare_filters(args.still, args.raw, args.frames), indent=2, allow_nan=False))
