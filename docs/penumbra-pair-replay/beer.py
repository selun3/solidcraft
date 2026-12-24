"""Generate or check the three-layer Penumbra Final absorption witness."""
import argparse
import math
from pathlib import Path

import numpy as np

from nested import write_scene

ABSORPTION = [[.01, .03, .025], [.02, .04, .05], [.08, .04, .02]]


def generate(cli, root):
    root.mkdir()
    camera = dict(target=[0, 0, 0], yaw=0, pitch=math.pi/2 - 1e-6, distance=40, fov=.27)
    options = dict(samples=16, max_depth=12, seed=2026, denoise=False, linear_exr=True,
                   lighting=dict(environment=[1, 1, 1]))
    setup = dict(width=64, height=64, camera=camera, job=dict(method="gpu_path", options=options))
    bodies = [(name, "solid.cylinder", dict(base=[0, 0, -h/2], radius=h, height=h), 1.)
              for name, h in zip(("Outer", "Middle", "Inner"), (12, 8, 4))]
    write_scene(cli, root, "Optics | Penumbra", setup, bodies, ABSORPTION)


def check(pixels):
    if pixels.shape != (64, 64, 4) or pixels.dtype != np.float32 or not np.isfinite(pixels).all():
        raise ValueError("expected finite float32 RGBA at 64x64")
    center = pixels[31:33, 31:33]
    if not np.all(center[:, :, 3] == 1):
        raise ValueError("expected full center coverage")
    # Axial chord lengths in mm are 12-8, 8-4 and 4. The central 2x2
    # footprint is very slightly oblique, so allow a small angular error.
    reference = np.exp(-4 * np.sum(ABSORPTION, axis=0))
    error = np.abs(center[:, :, :3] - reference).max()
    if error > 2e-4:
        raise ValueError(f"unexpected attenuation, maximum absolute error {error}")
    return float(error)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action", required=True)
    make = sub.add_parser("generate")
    make.add_argument("cli", type=Path)
    make.add_argument("directory", type=Path)
    verify = sub.add_parser("check")
    verify.add_argument("exr", type=Path)
    args = parser.parse_args()
    if args.action == "generate":
        generate(args.cli.resolve(), args.directory.resolve())
    else:
        import OpenEXR
        with OpenEXR.File(str(args.exr)) as image:
            print(check(image.channels()["RGBA"].pixels))
