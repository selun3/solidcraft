"""Measure optical motion against a higher sample budget in display space.

Run python motion_quality.py DIRECTORY with NumPy and Pillow. Use CLI Final
renders for glass, frost and sss. For each scene move camera yaw by +0.006
radians per step at fixed seed, size 640x400. Name each PNG and corresponding
CLI JSON receipt scene-step-spp.png and scene-step-spp.out, with steps 0..2
and sample counts 16, 64 and 256. Do not change geometry or lighting.

Report errors in 8-bit display levels. The temporal residual is the error in
the change between adjacent frames. It does not penalize motion already in
the reference. Shared seeds can correlate noise. These short sequences do
not measure absolute convergence, radiance, or long-term temporal stability.
"""
import argparse
import hashlib
import io
import json
import math
from pathlib import Path

import numpy as np
from PIL import Image


def read(stem, spp):
    record = json.loads(stem.with_suffix(".out").read_text(encoding="utf-8"))
    cfg = record["preflight"]
    profile = cfg["resolved"]["profile"]
    options = dict(cfg["options"])
    request = cfg["request"]
    yaw = request["camera"].pop("yaw")
    frame = record["export"]["frame"]
    png = stem.with_suffix(".png").read_bytes()
    if (profile["mode"] != "final" or options.pop("samples") != spp
            or frame["executor"] != "wavefront-v2-experimental"
            or frame["backend"] != "builtin" or frame["encoding"] != "srgb"
            or frame["alpha"] != "straight" or not math.isfinite(yaw)
            or (frame["width"], frame["height"]) != (640, 400)
            or hashlib.sha256(png).hexdigest() != frame["png_sha256"]):
        raise ValueError(f"{stem}: invalid Penumbra receipt or digest")
    with Image.open(io.BytesIO(png)) as image:
        if image.format != "PNG" or image.size != (640, 400) or image.mode not in ("RGB", "RGBA"):
            raise ValueError(f"{stem}: unexpected image")
        pixels = np.asarray(image.convert("RGBA"), dtype=np.float32)
    return (profile, options, request, cfg["environment"]), yaw, pixels


def stats(error):
    levels = np.abs(error)
    return {"mae": float(levels.mean()), "p99": float(np.percentile(levels, 99)),
            "max": float(levels.max())}


def residuals(candidate, reference):
    error = candidate - reference
    return {"rgb": stats(error[..., :3]), "alpha": stats(error[..., 3]),
            "delta_rgb": stats(np.diff(error[..., :3], axis=0)),
            "delta_alpha": stats(np.diff(error[..., 3], axis=0))}


def measure(directory, scene):
    frames = {16: [], 64: [], 256: []}
    first = None
    for step in range(3):
        for spp, images in frames.items():
            stem = directory / f"{scene}-{step}-{spp}"
            settings, yaw, pixels = read(stem, spp)
            if first is None:
                first, origin = settings, yaw
            if settings != first or not math.isclose(yaw, origin + step * .006, rel_tol=0, abs_tol=1e-12):
                raise ValueError(f"{stem}: mismatched settings or camera")
            images.append(pixels)
    reference = np.stack(frames[256])
    if any(np.array_equal(a, b) for a, b in zip(reference, reference[1:])):
        raise ValueError(f"{scene}: static reference pair")
    return {spp: residuals(np.stack(frames[spp]), reference) for spp in (16, 64)}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    folder = parser.parse_args().directory
    print(json.dumps({s: measure(folder, s) for s in ("glass", "frost", "sss")},
                     indent=2, allow_nan=False))
