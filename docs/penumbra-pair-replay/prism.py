"""Smooth square guide with a side-wall transition between TIR and transmission."""
import argparse
import math
from pathlib import Path

import numpy as np

from guide import ABSORPTION
from nested import write_scene

IOR = 1.15
CRITICAL = math.asin(math.sqrt(IOR**2 - 1))


def generate(cli, root, angle):
    root.mkdir()
    camera = dict(target=[0, 0, 0], yaw=0, pitch=math.pi/2 - angle, distance=45, fov=.27)
    options = dict(samples=512, max_depth=16, seed=2026, denoise=False, linear_exr=True,
                   lighting=dict(environment=[1, 1, 1]))
    setup = dict(width=64, height=64, camera=camera, job=dict(method="gpu_path", options=options))
    bodies = [("Guide", "solid.box", dict(corner=[-14, -14, -40], length=28, width=28, height=40), IOR)]
    write_scene(cli, root, "Optics | Penumbra", setup, bodies, [ABSORPTION])


def fresnel(cosine, ratio):
    transmitted = np.sqrt(np.maximum(0., 1 - ratio**2 * (1 - cosine**2)))
    rs = (ratio * cosine - transmitted) / (ratio * cosine + transmitted)
    rp = (cosine - ratio * transmitted) / (cosine + ratio * transmitted)
    return (rs**2 + rp**2) / 2


def reference(angle, subdivisions=8):
    if not .53 <= angle <= .68:
        raise ValueError("outside fixture range")
    v = ((np.arange(16*subdivisions) + .5)/subdivisions - 8) * math.tan(.27 / 2) / 32
    x, y = np.meshgrid(v, v)
    sine, cosine = math.sin(angle), math.cos(angle)
    rays = np.stack((sine - cosine*y, x, cosine + sine*y), axis=-1)
    rays /= np.linalg.norm(rays, axis=-1, keepdims=True)
    # Coordinates increase along the central ray, with z pointing down.
    point = rays * (45*cosine/rays[..., 2:]) - [45*sine, 0, 45*cosine]
    if np.max(np.abs(point)) >= 14:
        raise ValueError("ray missed entry")
    direction = rays / IOR
    direction[..., 2] = np.sqrt(1 - (direction[..., :2]**2).sum(axis=-1))
    reflect = fresnel(rays[..., 2:], 1 / IOR)
    color = np.broadcast_to(reflect, rays.shape).copy()
    weight = 1 - reflect
    lower = np.array([-14., -14., 0.])
    upper = np.array([14., 14., 40.])
    # Each transmitted ray exits into a white environment. The two
    # radiance conversion factors cancel. Only the reflection continues.
    for _ in range(14):
        distances = (np.where(direction > 0, upper, lower) - point) / direction
        length = distances.min(axis=-1, keepdims=True)
        axis = distances.argmin(axis=-1)[..., None]
        if np.any(length < -1e-10):
            raise ValueError("negative segment")
        point += length * direction
        weight = weight * np.exp(-length * ABSORPTION)
        component = np.take_along_axis(direction, axis, axis=-1)
        reflect = fresnel(np.abs(component), IOR)
        color += weight * (1 - reflect)
        weight *= reflect
        np.put_along_axis(direction, axis, -component, axis=-1)
    return color.mean(axis=(0, 1))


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
            pixels = image.channels()["RGBA"].pixels
            if pixels.shape != (64, 64, 4) or pixels.dtype != np.float32 or not np.isfinite(pixels).all():
                raise ValueError("expected finite float32 RGBA at 64x64")
            if not np.all(pixels[24:40, 24:40, 3] == 1):
                raise ValueError("unexpected transparency")
            got = pixels[24:40, 24:40, :3].mean(axis=(0, 1), dtype=np.float64)
        expected = reference(args.angle)
        error = np.max(np.abs(got - expected))
        print(got, expected, error)
        if error > .005:
            raise SystemExit("absolute RGB mean error exceeds 0.005")
