"""Generate opaque edge cases and check Final CLI receipts for exact PNG parity."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import struct

from generate import PENDING, SHOT, write


COLORS = [[205, 65, 41], [22, 136, 188], [226, 177, 70], [85, 157, 83]]
PINS = {
    "depth0": "0dd7b369e8fc73d7d100a3a442f2a462063c019f0bbf002d2396c4908d3e3af9",
    "depth1": "f562213dcf77e6831773118edc23115425d8f60aae559b7d88ce7b430bcd18eb",
    "depth2": "42134898e2ad6baa0124aacf71c7e7ca0c249b1a3b892dfa957d09b30b4bfcf4",
    "depth3": "a4ae47ee701abbc3a15c7f692d18727fd41fefca4a61b4e70f4ab78431d0f112",
    "depth4": "1f938f6c6a73fe81f0e511392ed6ec56b502f812753e4f0c291b7ad4341fc740",
    "graze-1": "05dc96ed52afa61086cdc305eedcc7104adbbd57b0cb4010e64b634560bd86d2",
    "graze1": "8d5f1adf0b651370a8611be687cbad0b6927ee631ed4ca291a5bf4a2cc0a804a",
    "limit0": "406bdc053040eb64baed80e801b6c223d93e34b07898775d0d98eedec1e0384f",
    "limit1": "8945f5958aaf52e79eeab2173064192fe06281d3c2216bd514462bd29b3db1db",
}
ARMS = ("00-A", "01-B", "02-C")


def document(name, boxes, distance, fov, yaw=0.0, pitch=0.0):
    features, bodies = [], {}
    for i, (corner, dims) in enumerate(boxes, 1):
        label = f"Layer{i}"
        features.append(dict(body_names=[label], requested_body_names=[label],
                             corner=list(map(float, corner)), length=str(dims[0]),
                             width=str(dims[1]), height=str(dims[2]), id=i, name=f"Box{i}",
                             operation="new_body", param_names=[f"d{3*i-j}" for j in (2, 1, 0)],
                             suppressed=False, type="box"))
        bodies[label] = dict(color=COLORS[(i-1) % len(COLORS)], name="Custom", opacity=1.0,
                             pbr=dict(dielectric_ior=1.48, metallic=0.0, roughness=0.54))
    camera = dict(distance=distance, fov=fov, pitch=pitch, roll=0.0, target=[0., 0., 0.],
                  up="z", yaw=yaw)
    options = dict(denoise=False, linear_exr=False, max_depth=6, nested_media=False,
                   samples=8, seed=2026, tone_map="reinhard", transmission_samples=1)
    job = dict(method="gpu_path", options=options, transparent_background=False)
    shot = dict(backend="builtin", background=[236, 240, 245], camera=camera,
                environment_intensity=1.0, environment_rotation=0.0, exposure_ev=0.0,
                format="png", height=192, width=320, job=job, mode="final")
    return dict(features=features, appearances=dict(bodies=bodies), format="solidcraft/94",
                format_pending=PENDING, name=name, next_component_color_index=0,
                next_id=len(boxes)+1, params=[], render=dict(setups={SHOT: shot}), units="mm")


def studies():
    # The fronts cross at t=18. Probe both sides of 8e-6 * 18 mm.
    for i in range(-2, 3):
        parts = [((-10, -2, -6), (20, 2, 12)), ((-6, -2+i*.00010, -4), (12, 1, 8))]
        parts += [((x, .4, z), (1, 1, 1)) for x in (-9, 7) for z in range(-5, 5, 2)]
        yield document(f"depth{i+2}", parts, 20., 0.)
    for sign in (-1, 1):
        slats = [((x*.75, -7, -5), (.002, 14, 10)) for x in range(-9, 10)]
        slats.append(((-9, 7.1, -6), (18, 1, 12)))
        yield document(f"graze{sign}", slats, 26., .48, sign*.00013, .00009)
    # Straddle the ray-origin guard at 16 times the nominal root extent.
    for i, distance in enumerate((127.99, 128.01)):
        parts = [((-8, -.4, -5), (16, .4, 10))]
        parts += [((x, -.401-j*.00020, -4), (1, .2, 8)) for j, x in enumerate(range(-7, 7, 2))]
        yield document(f"limit{i}", parts, distance, .081)


def require(ok, message):
    if not ok:
        raise ValueError(message)


def generate(directory):
    directory.mkdir(mode=0o700)
    hashes = {doc["name"]: write(directory / (doc["name"]+".sc"), doc) for doc in studies()}
    require(hashes == PINS, "unexpected input hashes")
    return hashes


def check_pins(receipts):
    inputs = receipts["inputs"]
    require(len(inputs) == len(PINS) and
            {Path(k).stem: v for k, v in inputs.items()} == PINS, "missing or changed study")
    for group in ([receipts["exe"][arm] for arm in "ABC"],
                  [receipts[arm]["rt_leaves.wgsl"] for arm in "bc"]):
        require(all(re.fullmatch("[0-9a-f]{64}", digest) for digest in group)
                and len(set(group)) == len(group), "invalid or repeated binary or shader digest")


def read(directory, arm, doc):
    prefix = directory / arm
    label = f"{doc['name']}/{arm}"
    data = json.loads(prefix.with_suffix(".json").read_bytes())
    pre, export = data["preflight"], data["export"]
    frame, shot = export["frame"], doc["render"]["setups"][SHOT]
    require(frame["executor"] == "wavefront-v2-experimental" and
            pre["resolved"]["profile"]["mode"] == "final" and
            export["format"] == "png" and frame["job"] == export["job"] and
            (frame["width"], frame["height"]) == (shot["width"], shot["height"]), f"{label} wrong output")
    require(all(pre["request"][key] == shot[key] for key in ("camera", "width", "height"))
            and all(pre["options"][k] == v for k, v in shot["job"]["options"].items()),
            f"{label} unexpected camera or options")
    triangles = 12 * len(doc["features"])
    require(pre["admission"]["triangles"] == triangles, f"{label} unexpected geometry")
    log = prefix.with_suffix(".log").read_text(encoding="utf-8", errors="replace")
    lines = [line for line in log.splitlines() if "PERF_ROUTE,rt_" in line]
    if arm == ARMS[0]:
        require(not lines, f"{label} reference entered RT")
    else:
        pattern = rf"PERF_ROUTE,rt_query,triangles={triangles},pack_build_fence_us=\d+,setup_us=\d+,traversal=leaves"
        require(len(lines) == 1 and re.fullmatch(pattern, lines[0]), f"{label} expected one leaf route")
    image = prefix.with_suffix(".png").read_bytes()
    header = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR" + struct.pack(">II", shot["width"], shot["height"])
    digest = hashlib.sha256(image).hexdigest()
    require(image.startswith(header) and image.endswith(b"IEND\xaeB\x60\x82")
            and len(image) == frame["png_bytes"] == export["bytes"]
            and digest == frame["png_sha256"], f"{label} inconsistent PNG receipt")
    return digest, {k: pre[k] for k in ("request", "options", "resolved", "environment")}


def compare(directory):
    check_pins(json.loads((directory / "receipts.json").read_bytes()))
    results = {}
    for doc in studies():
        name = doc["name"]
        rows = [read(directory / name, arm, doc) for arm in ARMS]
        require(all(meta == rows[0][1] for _, meta in rows), f"{name} different preflight")
        results[name] = {arm: row[0] for arm, row in zip(ARMS, rows)}
    require(results["depth0"]["00-A"] != results["depth4"]["00-A"], "static depth reference")
    require(all(len(set(row.values())) == 1 for row in results.values()),
            "PNG drift in " + ", ".join(name for name, row in results.items() if len(set(row.values())) > 1))
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["generate", "compare"])
    parser.add_argument("directory", type=Path)
    args = parser.parse_args()
    if args.action == "generate":
        for name, digest in generate(args.directory).items():
            print(f"{digest}  {name}.sc")
    else:
        results = compare(args.directory)
        print(json.dumps(results, indent=2))


if __name__ == "__main__":
    main()
