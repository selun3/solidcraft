"""A polished cylindrical light guide under a uniform white environment."""
import argparse
import math
from pathlib import Path

import numpy as np

from nested import write_scene

ABSORPTION = (.004, .012, .024)
RADII = (7, 14, 96)


def generate(cli, root, radius):
    root.mkdir()
    camera = dict(target=[0, 0, 0], yaw=0, pitch=math.pi/2 - .45, distance=45, fov=.27)
    options = dict(samples=512, max_depth=16, seed=2026, denoise=False, linear_exr=True,
                   lighting=dict(environment=[1, 1, 1]))
    setup = dict(width=64, height=64, camera=camera, job=dict(method="gpu_path", options=options))
    bodies = [("Guide", "solid.cylinder", dict(base=[0, 0, -64], radius=radius, height=64), 1.5)]
    write_scene(cli, root, "Optics | Penumbra", setup, bodies, [ABSORPTION])


def slab(cosine, absorption=ABSORPTION):
    n = 1.5
    inside = np.sqrt(1 - (1 - cosine**2) / n**2)
    rs = (cosine - n * inside) / (cosine + n * inside)
    rp = (n * cosine - inside) / (n * cosine + inside)
    f = (rs**2 + rp**2) / 2
    attenuation = np.exp(-64 * np.asarray(absorption) / inside)
    # The wall normal has no axial component. Each specular side
    # reflection preserves axial velocity, hence the same cap-to-cap depth.
    return f + (1 - f)**2 * attenuation / (1 - f * attenuation)


def reference():
    uv = (np.arange(24, 40) + .5 - 32) * math.tan(.27 / 2) / 32
    x, y = np.meshgrid(uv, uv)
    cosine = (math.cos(.45) + math.sin(.45) * y) / np.sqrt(1 + x*x + y*y)
    return slab(cosine[..., None]).mean(axis=(0, 1))


def measure(pixels):
    if pixels.shape != (64, 64, 4) or pixels.dtype != np.float32 or not np.isfinite(pixels).all():
        raise ValueError("expected finite float32 RGBA at 64x64")
    center = pixels[24:40, 24:40]
    if not np.all(center[:, :, 3] == 1):
        raise ValueError("unexpected transparency")
    linear = center[:, :, :3].mean(axis=(0, 1), dtype=np.float64)
    expected = reference()
    return linear, expected, np.max(np.abs(linear - expected))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action", required=True)
    make = sub.add_parser("generate")
    make.add_argument("radius", type=int, choices=RADII)
    make.add_argument("cli", type=Path)
    make.add_argument("directory", type=Path)
    check = sub.add_parser("check")
    check.add_argument("exr", type=Path)
    args = parser.parse_args()
    if args.action == "generate":
        generate(args.cli.resolve(), args.directory.resolve(), args.radius)
    else:
        import OpenEXR
        with OpenEXR.File(str(args.exr)) as image:
            got, expected, error = measure(image.channels()["RGBA"].pixels)
        print(got, expected, error)
        if error > .005:
            raise SystemExit("absolute RGB mean error exceeds 0.005")
