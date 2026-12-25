"""Generate small, synthetic Penumbra Final boundary studies without a renderer."""
import argparse
import hashlib
import json
from pathlib import Path
from zipfile import ZipFile, ZipInfo


SHOT = "Optics | Penumbra"
PENDING = [
    "animation-camera-clips-markers", "animation-explode-track", "animation-independent-drives",
    "animation-study-camera-keys", "rectangular-pattern-total-length", "single-flange-sheet-attachment",
]
# gap is the signed front-cap separation in mm. Zero and negative are refusal cases.
CASES = {
    "axial": dict(ior=1.0),
    "refract": dict(ior=1.474),
    "inner": dict(ior=1.474, edge=11.92),
    "tangent": dict(ior=1.474, edge=12.0),
    "outer": dict(ior=1.474, edge=12.08),
    "near": dict(ior=1.33, gap=0.002),
    "separated": dict(ior=1.33, gap=0.030),
    "touch": dict(ior=1.33, gap=0.0),
    "cross": dict(ior=1.33, gap=-0.025),
}


def document(name, *, ior, edge=None, gap=None, linear=False):
    nested = gap is not None
    distance, fov = (800.0, 0.010) if nested else (40.0, 0.012) if edge is not None else (16.0, 0.0)
    camera = dict(distance=distance, fov=fov, pitch=0.0, roll=0.0, target=[edge or 0.0, 0.0, 0.0], up="z", yaw=0.0)
    features, bindings = [], []
    for i in range(1, 3 if nested else 2):
        label = "Outer" if i == 1 else "Middle"
        start = -6.0 if i == 1 else round(-6.0 + gap, 6)
        height = 12.0 if i == 1 else round(4.0 - start, 6)
        axis, base = ([0.0, 1.0, 0.0], [0.0, start, 0.0]) if edge is None else ([0.0, 0.0, 1.0], [0.0, 0.0, start])
        features.append(dict(
            axis=axis, base=base, body_names=[label], height=str(height), id=i,
            name=f"Cylinder{i}", operation="new_body", param_names=[f"d{2*i-1}", f"d{2*i}"],
            radius="12" if i == 1 else "8", requested_body_names=[label], suppressed=False, type="cylinder",
        ))
        material = dict(absorption_per_mm=[0.01, 0.03, 0.025] if i == 1 else [0.02, 0.04, 0.05],
                        boundary="closed_mesh", ior=ior if i == 1 else 1.15, shadow_transmission=False,
                        subsurface=None, thickness_mm=0.0)
        bindings.append(dict(optics=material, target=dict(component=0, definition=label, feature=i, occurrence_path=[])))
    options = dict(denoise=False, lighting=dict(area_lights=[], environment=[1.0]*3, sun=None),
                   linear_exr=linear, max_depth=12, nested_media=nested, samples=8, seed=2026,
                   tone_map="reinhard", transmission_samples=1)
    shot = dict(backend="builtin", background=[236, 240, 245], camera=camera, environment_intensity=1.0,
                environment_rotation=0.0, exposure_ev=0.0, format="png", height=96,
                job=dict(method="gpu_path", options=options, transparent_background=False),
                mode="final", optics=bindings, width=96)
    return dict(features=features, format="solidcraft/94", format_pending=PENDING, name=name,
                next_component_color_index=0, next_id=len(features)+1, params=[],
                render=dict(setups={SHOT: shot}), units="mm")


def write(path, scene):
    # Fix entry order, timestamps, permissions and platform even on non-Unix hosts.
    with ZipFile(path, "x") as archive:
        for name, value in (("document.json", scene), ("container.json", {"format": "solidcraft-container/1"})):
            entry = ZipInfo(name, (1980, 1, 1, 0, 0, 0))
            entry.create_system = 3
            entry.external_attr = 0o600 << 16
            archive.writestr(entry, json.dumps(value, separators=(",", ":"), allow_nan=False))
    return hashlib.sha256(path.read_bytes()).hexdigest()


def generate(directory, linear=False):
    directory.mkdir(mode=0o700)
    hashes = {name: write(directory / (name+".sc"), document(name, **params)) for name, params in CASES.items()}
    if linear:
        hashes["axial-linear"] = write(directory / "axial-linear.sc", document("axial", ior=1.0, linear=True))
    return hashes


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="new directory for generated files")
    parser.add_argument("--linear-axial", action="store_true", help="also retain a linear master in a copy of axial")
    args = parser.parse_args()
    for key, sha in generate(args.directory, args.linear_axial).items():
        print(f"{sha}  {key}.sc")
