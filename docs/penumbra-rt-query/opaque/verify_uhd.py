"""Audit a dense UHD tile comparison offline. Never launches the renderer."""
import argparse
import hashlib
import json
import math
from pathlib import Path
import re
import statistics

from dense import document, SHOT

ORDER = "AB" "ABBA" "BAAB"
MODES = {"A": "0", "B": "auto"}
SCENE = "7f47aae854ed6b3d1fd3b2db97064b71aa57ae6564a00a0fb426180b41201aed"
MEMORY = ("triangles", "geometry_bytes", "pixel_scratch_bytes", "estimated_total_bytes", "preparation_bytes")


def require(ok, message):
    if not ok:
        raise ValueError(message)


def tile_plan(k):
    w, h = (256, 128) if k == "A" else (512, 256)
    x, y = 3840, 2160
    while x*y > w*h:
        x, y = x//2, y//2
    areas = [min(w, 3840-i)*min(h, 2160-j) for j in range(0, 2160, h) for i in range(0, 3840, w)]
    return dict(tile=[w, h], preview=[x, y], count=len(areas), areas=areas)


def trace(log, plan, tag):
    lines = [s for s in log.splitlines() if s.startswith(("penumbra.inputs", "penumbra.tile"))]
    if plan is None:
        require(not lines, tag + ": tracing during timing")
        return None
    areas = plan["areas"]
    require(len(lines) == len(areas)+2 and lines[0].startswith("penumbra.inputs "), tag + ": trace count")
    inputs = dict(field.split("=", 1) for field in lines[0].split()[1:])
    require(int(inputs["pixels"]) == areas[0], tag + ": initial tile")
    for line, pixels in zip(lines[1:], [math.prod(plan["preview"]), *areas], strict=True):
        require(re.fullmatch(rf"penumbra\.tile pixels={pixels} camera=[a-f0-9]{{64}}", line), tag + ": tile plan")
    digests = {key: inputs[key] for key in ("shader", "geometry", "bvh", "lights", "textures", "hdr", "caustics")}
    require(all(re.fullmatch("[a-f0-9]{64}", s) for s in digests.values()), tag + ": input digest")
    return digests


def verify(root):
    def read(name):
        return (root / name).read_text(encoding="utf-8", errors="replace")

    plans = {k: tile_plan(k) for k in MODES}
    plan = json.loads(read("plan.json"))
    require(plan["order"] == "AB ABBABAAB" and plan["modes"] == MODES and plan["plans"] == plans
            and plan["expected_triangles"] == 122880, "unexpected experiment")
    require(hashlib.sha256((root / "scene/dense.sc").read_bytes()).hexdigest() == plan["scene_sha256"] == SCENE,
            "wrong scene")
    require("8193 × 2160 exceeds the image limits (8192 pixels per side, 33554432 pixels in all)" in read("negative.log")
            and not read("negative.json").strip() and not (root / "negative.png").exists(), "side-limit control")
    rows = [json.loads(line) for line in read("rows.jsonl").splitlines()]
    require(len(rows) == len(ORDER), "incomplete or extra launches")
    shot = document("dense", "uhd")["render"]["setups"][SHOT]
    memory = {}
    files = 0
    for i, (row, k) in enumerate(zip(rows, ORDER, strict=True), 1):
        tag = f"{i:02}-{k}"
        require(row["tag"] == tag and row["k"] == k and row["probe"] is (i <= 2), tag + ": order")
        ms = row["ms"]
        require(type(ms) in (float, int) and math.isfinite(ms) and ms > 0, tag + ": invalid time")
        inputs = trace(read(tag+".log"), plans[k] if i <= 2 else None, tag)
        receipt = json.loads(read(tag+".json"))
        pf, export = receipt["preflight"], receipt["export"]
        resolved, frame, master = pf["resolved"], export["frame"], export["linear_master"]
        for info in (resolved, frame):
            require((info["executor"], info["width"], info["height"]) == ("wavefront-v2-experimental", 3840, 2160),
                    tag + ": executor or resolution")
        require(resolved["profile"]["mode"] == "final" and export["format"] == "png"
                and pf["request"]["camera"] == shot["camera"] and pf["request"]["background"] == shot["background"]
                and pf["options"]["exposure_ev"] == shot["exposure_ev"]
                and pf["request"]["transparent_background"] == shot["job"]["transparent_background"]
                and shot["job"]["options"].items() <= pf["options"].items(), tag + ": setup")
        adm = pf["admission"]
        sig = {key: adm[key] for key in MEMORY}
        require(adm["triangles"] == 122880 and adm["host_memory"]["policy"] == "available_ram"
                and adm["host_memory"]["required_bytes"] == sig["estimated_total_bytes"]
                and sig == row["admission"] == memory.setdefault(k, sig), tag + ": admission")
        hashes = row["hashes"]
        require(frame["png_bytes"] == export["bytes"] > 0 and row["match"] is True
                and hashes == rows[0]["hashes"] and hashes["png"] == frame["png_sha256"]
                and hashes["exr"] == master["sha256"] and master["bytes"] > 0
                and all(re.fullmatch("[a-f0-9]{64}", s) for s in hashes.values()), tag + ": output mismatch")
        if i == 1:
            baseline = inputs
        if i == 2:
            require(inputs == baseline, "different traced inputs")
        png = root / (tag+".png")
        if i <= 2 or png.exists():
            require(png.stat().st_size == frame["png_bytes"] == export["bytes"]
                    and hashlib.sha256(png.read_bytes()).hexdigest() == hashes["png"], tag + ": file mismatch")
            files += 1
    delta = {key: memory["B"][key] - memory["A"][key] for key in MEMORY}
    require(delta["geometry_bytes"] == delta["preparation_bytes"] == 0
            and delta["estimated_total_bytes"] == delta["pixel_scratch_bytes"] > 0, "unexpected memory delta")
    timings = {}
    for label, block in (("ABBA", rows[2:6]), ("BAAB", rows[6:]), ("both", rows[2:])):
        med = {k: statistics.median(r["ms"] for r in block if r["k"] == k) for k in MODES}
        timings[label] = {**med, "delta_percent": 100*(med["B"]/med["A"]-1)}
    if (root / "exit").exists():
        require(read("exit").strip() == "0", "collector failed")
    if (root / "summary.json").exists():
        require(json.loads(read("summary.json")) == timings, "saved summary mismatch")
    return dict(tiles={k: p["count"] for k, p in plans.items()}, admission=memory, estimated_extra_bytes=delta["estimated_total_bytes"],
                png_files_checked=files, hashes=rows[0]["hashes"], traced_ms=[r["ms"] for r in rows[:2]], median_ms=timings)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    try:
        print(json.dumps(verify(parser.parse_args().directory), indent=2, allow_nan=False))
    except (OSError, KeyError, TypeError, ValueError, OverflowError) as error:
        parser.error(str(error))
