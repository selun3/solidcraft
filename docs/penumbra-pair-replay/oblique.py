"""Linear radiance of two smooth nested absorbing slabs in white light."""
import argparse
from functools import lru_cache
import math
from pathlib import Path

import numpy as np

from nested import write_scene


def generate(cli, root, angle):
    if not 0 < angle <= .65:
        raise ValueError("angle out of fixture range")
    root.mkdir()
    camera = dict(target=[0, 0, 0], yaw=0, pitch=math.pi/2 - angle, distance=100, fov=.27)
    options = dict(samples=256, max_depth=16, seed=2026, denoise=False, linear_exr=True,
                   lighting=dict(environment=[1, 1, 1]))
    setup = dict(width=64, height=64, camera=camera, job=dict(method="gpu_path", options=options))
    bodies = [("Outer", "solid.cylinder", dict(base=[0, 0, -4], radius=96, height=8), 1.5),
              ("Inner", "solid.cylinder", dict(base=[0, 0, -2], radius=80, height=4), 2.4)]
    write_scene(cli, root, "Optics | Penumbra", setup, bodies, [[.07, .12, .20], [.20, .35, .50]])


def radiance(momentum, depth=15, start=0, step=1):
    index = (1., 1.5, 2.4, 1.5, 1.)
    outer = np.array([.07, .12, .20])
    inner = np.array([.20, .35, .50])
    optical_depth = (0., 2 * outer, 4 * inner, 2 * outer, 0.)

    @lru_cache(None)
    def visit(i, direction, left):
        j = i + direction
        if not 0 <= j < len(index):
            return np.ones(3)
        if left == 0:
            return np.zeros(3)
        n, m = index[i], index[j]
        ci = math.sqrt(1 - (momentum / n)**2)
        attenuation = np.exp(-optical_depth[i] / ci)
        reflected = visit(i, -direction, left - 1)
        if momentum >= m:
            return attenuation * reflected
        ct = math.sqrt(1 - (momentum / m)**2)
        rs = (n * ci - m * ct) / (n * ci + m * ct)
        rp = (m * ci - n * ct) / (m * ci + n * ct)
        f = (rs**2 + rp**2) / 2
        through = visit(j, direction, left - 1)
        return attenuation * (f * reflected + (1 - f) * (n / m)**2 * through)

    return visit(start, step, depth)


def reference(angle):
    # Midpoint quadrature over the central 16x16 of a square 64x64 film.
    uv = (np.arange(24, 40) + .5 - 32) * math.tan(.27 / 2) / 32
    x, y = np.meshgrid(uv, uv)
    cosine = (math.cos(angle) + math.sin(angle) * y) / np.sqrt(1 + x*x + y*y)
    return np.mean([radiance(p) for p in np.sqrt(1 - cosine**2).flat], axis=0)


def measure(pixels, angle):
    if pixels.shape != (64, 64, 4) or pixels.dtype != np.float32 or not np.isfinite(pixels).all():
        raise ValueError("expected finite float32 RGBA at 64x64")
    if not 0 <= angle <= .65:
        raise ValueError("angle out of fixture range")
    center = pixels[24:40, 24:40]
    if not np.all(center[:, :, 3] == 1):
        raise ValueError("unexpected transparency")
    linear = center[:, :, :3].mean(axis=(0, 1), dtype=np.float64)
    expected = reference(angle)
    return linear, expected, np.max(np.abs(linear - expected))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action", required=True)
    make = sub.add_parser("generate")
    make.add_argument("angle", type=float)
    make.add_argument("cli", type=Path)
    make.add_argument("directory", type=Path)
    check = sub.add_parser("check")
    check.add_argument("angle", type=float)
    check.add_argument("exr", type=Path)
    args = parser.parse_args()
    if args.action == "generate":
        generate(args.cli.resolve(), args.directory.resolve(), args.angle)
    else:
        import OpenEXR
        with OpenEXR.File(str(args.exr)) as image:
            got, expected, error = measure(image.channels()["RGBA"].pixels, args.angle)
        print(got, expected, error)
        if error > .005:
            raise SystemExit("absolute RGB mean error exceeds 0.005")
