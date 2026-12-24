"""Compare two Penumbra Final camera sweeps against independent references.

Run python compare_motion.py DIRECTORY polymer frost-box sss-slabs --frames 17
using the naming scheme of motion_quality.py under A/ and B/ (16 and 64 spp)
and R/ (256 spp). Use matching candidate seeds and a separate reference seed.
Use step 0 through frames - 1. Keep geometry fixed in the input documents.
The caller must verify the chosen sampling routes in renderer diagnostics.
"""
import argparse
import json
import math
from pathlib import Path

import numpy as np

from motion_quality import read, residuals


def compare(directory, scene, count, candidate="B"):
    if count < 2:
        raise ValueError("need at least two camera positions")
    frames = {(arm, spp): [] for arm in "AB" for spp in (16, 64)}
    frames["R", 256] = []
    seeds = {}
    first = None
    for step in range(count):
        for (arm, spp), images in frames.items():
            stem = directory / (candidate if arm == "B" else arm) / f"{scene}-{step}-{spp}"
            settings, yaw, pixels = read(stem, spp)
            seed = settings[1].pop("seed")
            role = "reference" if arm == "R" else "candidate"
            if seeds.setdefault(role, seed) != seed:
                raise ValueError(f"{stem}: inconsistent {role} seed")
            if first is None:
                first, origin = settings, yaw
            if settings != first or not math.isclose(
                    yaw, origin + step * .006, rel_tol=0, abs_tol=1e-12):
                raise ValueError(f"{stem}: mismatched settings or camera")
            if arm == "R" and images and np.array_equal(pixels, images[-1]):
                raise ValueError(f"{stem}: static reference pair")
            images.append(pixels)
    if seeds["reference"] == seeds["candidate"]:
        raise ValueError("reference seed must differ from candidate seed")
    report = {"seeds": seeds, "frames": count}
    ref = np.stack(frames["R", 256])
    for (arm, spp), images in frames.items():
        if arm == "R":
            continue
        pixels = np.stack(images)
        scores = residuals(pixels, ref)
        if scores["alpha"]["max"]:
            raise ValueError(f"{scene} {arm} {spp}: alpha mismatch")
        delta = np.diff(pixels[..., :3] - ref[..., :3], axis=0)
        scores["transition_rgb_mae"] = np.abs(delta).mean(axis=(1, 2, 3)).tolist()
        report.setdefault(arm, {})[spp] = scores
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("scenes", nargs="+")
    parser.add_argument("--frames", type=int, required=True)
    args = parser.parse_args()
    print(json.dumps({s: compare(args.directory, s, args.frames) for s in args.scenes},
                     indent=2, allow_nan=False))
