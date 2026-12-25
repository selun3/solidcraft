"""Generate deterministic opaque torus arrays for Penumbra Final."""
import argparse
import hashlib
import itertools
import json
from pathlib import Path
from zipfile import ZipFile, ZipInfo

SHOT = "Optics | Penumbra"
LAYOUTS = {"mosaic": (6, 4, 1, 64, 62), "overlap": (4, 3, 2, 91, 82)}
PROFILES = {"standard": LAYOUTS, "large": LAYOUTS, "uhd": {"dense": (5, 3, 2, 91, 82)}}
OUTPUTS = {
    "landscape": (960, 540, True),
    "portrait": (540, 960, False),
    "square": (540, 540, True),
    "opaque": (960, 540, False),
}
COLORS = [(211, 79, 44), (31, 104, 181), (229, 173, 42),
          (30, 147, 128), (139, 76, 164), (105, 127, 148)]
PENDING = [
    "animation-camera-clips-markers", "animation-explode-track", "animation-independent-drives",
    "animation-study-camera-keys", "rectangular-pattern-total-length", "single-flange-sheet-attachment",
]


def document(name, profile="standard"):
    if profile == "outputs":
        scene = document("mosaic")
        width, height, transparent = OUTPUTS[name]
        shot = scene["render"]["setups"][SHOT]
        shot.update(width=width, height=height)
        shot["job"]["transparent_background"] = transparent
        shot["job"]["options"]["linear_exr"] = True
        return scene
    cols, rows, layers, dx, dy = PROFILES[profile][name]
    features, bodies = [], {}
    for layer, row, col in itertools.product(range(layers), range(rows), range(cols)):
        i = len(features) + 1
        label = f"Ring{i:02}"
        offset = layer - (layers - 1) / 2
        center = [(col - (cols - 1) / 2) * dx + offset * 24,
                  (row - (rows - 1) / 2) * dy + offset * 9, offset * 28]
        features.append(dict(
            id=i, name=f"Torus{i}", type="torus", center=center, major="21", minor="7",
            operation="new_body", suppressed=False, body_names=[label], requested_body_names=[label],
            param_names=[f"d{2*i-1}", f"d{2*i}"],
        ))
        color = COLORS[(col + 2 * row + 3 * layer) % len(COLORS)]
        bodies[label] = dict(name="Custom", color=color, opacity=1.0)

    camera = dict(distance=320.0, fov=0.0, target=[0.0, 0.0, 0.0], up="z", pitch=1.35, roll=0.0, yaw=0.0)
    options = dict(denoise=False, linear_exr=False, max_depth=12, nested_media=False,
                   samples=16, seed=2026, tone_map="reinhard", transmission_samples=1)
    shot = dict(backend="builtin", mode="final", format="png", width=640, height=400,
                camera=camera, background=[236, 240, 245], exposure_ev=0.0,
                environment_intensity=1.0, environment_rotation=0.0,
                job=dict(method="gpu_path", options=options, transparent_background=False))
    if profile == "large":
        shot.update(width=1600, height=1000)
        options.update(samples=32)
    elif profile == "uhd":
        shot.update(width=3840, height=2160)
        camera.update(distance=360.0)
        options.update(samples=4, max_depth=8, linear_exr=True)
    return dict(name=name, format="solidcraft/94", format_pending=PENDING, units="mm",
                features=features, params=[], next_id=len(features) + 1, next_component_color_index=0,
                appearances=dict(bodies=bodies), render=dict(setups={SHOT: shot}))


def generate(directory, profile="standard"):
    layouts = OUTPUTS if profile == "outputs" else PROFILES[profile]
    directory.mkdir(mode=0o700)
    hashes = {}
    for name in layouts:
        path = directory / f"{name}.sc"
        with ZipFile(path, "x") as archive:
            for filename, data in (("document.json", document(name, profile)),
                                   ("container.json", {"format": "solidcraft-container/1"})):
                entry = ZipInfo(filename, (1980, 1, 1, 0, 0, 0))
                entry.create_system = 3
                entry.external_attr = 0o600 << 16
                archive.writestr(entry, json.dumps(data, sort_keys=True, separators=(",", ":"), allow_nan=False))
        hashes[path.name] = hashlib.sha256(path.read_bytes()).hexdigest()
    return hashes


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="new directory for generated files")
    parser.add_argument("--profile", choices=[*PROFILES, "outputs"], default="standard")
    args = parser.parse_args()
    for filename, digest in generate(args.directory, args.profile).items():
        print(f"{digest}  {filename}")
