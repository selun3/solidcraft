"""Recheck one ordinary vs leaf-query Final benchmark per output shape."""
import hashlib
import json
import re
import statistics
import sys
import tempfile
from pathlib import Path

from dense import OUTPUTS, SHOT, document, generate


def require(value, message):
    if not value:
        raise ValueError(message)


def verify_frame(data, shot, digest):
    pre = data["preflight"]
    request = pre["request"]
    frame = data["export"]["frame"]
    alpha = shot["job"]["transparent_background"]
    require(pre["resolved"]["profile"]["mode"] == "final" and
            frame["executor"] == "wavefront-v2-experimental", "wrong executor")
    require(request["camera"] == shot["camera"] and request["background"] == shot["background"],
            "camera or background changed")
    for dim in ("width", "height"):
        require(shot[dim] == request[dim] == frame[dim], "size mismatch")
    require(request["transparent_background"] is alpha and
            pre["transparency"] == ("coverage_alpha" if alpha else "opaque_only"), "background mode")
    require(all(pre["options"][k] == v for k, v in shot["job"]["options"].items()), "quality")
    require(frame["alpha"] == "straight" and frame["png_sha256"] == digest, "PNG receipt")
    master = data["export"]["linear_master"]
    require(master["encoding"] == "scene_linear_srgb_d65" and master["alpha"] == "coverage_premultiplied"
            and master["bytes"] > 0 and re.fullmatch("[0-9a-f]{64}", master["sha256"]), "EXR receipt")
    return master


def check(directory, name, scene_hash):
    from PIL import Image

    inputs = json.loads((directory / "inputs.json").read_text())
    require(inputs["setup"] == SHOT and inputs["sha256"]["scene"] == scene_hash, "wrong study")
    require(inputs["traversal"] == "leaves" and inputs["sha256"]["A"] != inputs["sha256"]["B"], "pilot")
    shot = document(name, "outputs")["render"]["setups"][SHOT]
    rows = [json.loads(line) for line in (directory / "runs.jsonl").read_text().splitlines()]
    pairs = []
    for index, (arm, row) in enumerate(zip("ABABBABAAB", rows, strict=True)):
        phase = "cold" if index < 2 else "measured"
        require((row["index"], row["phase"], row["arm"]) == (index, phase, arm), "benchmark order")
        stem = directory / f"{index:03}-{phase}-{arm}"
        data = json.loads(stem.with_suffix(".json").read_text())
        png = stem.with_suffix(".png")
        digest = hashlib.sha256(png.read_bytes()).hexdigest()
        require(row["exact"] and digest == row["png_sha256"], "wrong PNG")
        master = verify_frame(data, shot, digest)
        count = data["preflight"]["admission"]["triangles"]
        routes = [line for line in stem.with_suffix(".log").read_text().splitlines() if "PERF_ROUTE,rt_" in line]
        if arm == "B":
            query, = row["rt"]
            require(query["triangles"] == count and routes == [
                f"PERF_ROUTE,rt_query,triangles={count},pack_build_fence_us={query['pack_build_fence_us']},"
                f"setup_us={query['setup_us']},traversal=leaves"], "leaf route")
        else:
            require(not routes and not row["rt"], "ordinary route")
        pairs.append((digest, master, count))
    require(all(value == pairs[0] for value in pairs), "PNG, EXR receipt or tessellation mismatch")
    with Image.open(png) as image:
        require(image.mode == "RGBA" and image.size == (shot["width"], shot["height"]), "PNG layout")
        histogram = image.getchannel("A").histogram()
    partial = sum(histogram[1:255])
    if shot["job"]["transparent_background"]:
        require(min(histogram[0], partial, histogram[255]) > 0, "missing coverage levels")
    else:
        require(histogram[0] + partial == 0, "nonopaque background")
    times = [statistics.median(r["wall_ms"] for r in rows[2:] if r["arm"] == arm) for arm in "AB"]
    return dict(png=digest, exr=master["sha256"], partial=partial, median_ms=times,
                binaries=[inputs["sha256"][arm] for arm in "AB"])


def verify(root):
    with tempfile.TemporaryDirectory() as tmp:
        hashes = generate(Path(tmp) / "scenes", "outputs")
    results = {name: check(root / name, name, hashes[name + ".sc"]) for name in OUTPUTS}
    require(len({tuple(r["binaries"]) for r in results.values()}) == 1, "binaries changed")
    require(len({r["png"] for r in results.values()}) == len(OUTPUTS), "repeated output")
    return results


if __name__ == "__main__":
    print(json.dumps(verify(Path(sys.argv[1])), indent=2, allow_nan=False))
