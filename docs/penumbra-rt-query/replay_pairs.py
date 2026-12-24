"""Measure hardware enumeration of two known candidates, never a global nearest hit."""
import argparse
import collections
import hashlib
import json
import math
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "penumbra-pair-replay"))
from oracle import EX, independent, order

END = struct.unpack("<f", struct.pack("<f", 1.0e30))[0]
HIT = struct.Struct("<IffI")
RAY = struct.Struct("<8f4I")


def read(path, floats, limit):
    stride = 4 * floats
    size = path.stat().st_size
    if not size or size % stride or size > stride * limit:
        raise ValueError(f"{path}: invalid stream length")
    return path.read_bytes()


def records(data, stride, tris):
    seen = set()
    for row in struct.iter_unpack(f"<{stride}f", data):
        if not row[19]:
            continue
        if not all(map(math.isfinite, row[:24])) or not all(v.is_integer() for v in row[12:24]):
            raise ValueError("invalid ray metadata")
        a, b, sample, previous, first, second, tie, winner, x, y, w, h = map(int, row[12:24])
        if not (0 <= x < w and 0 <= y < h and w*h*stride*4 == len(data) and (x, y) not in seen):
            raise ValueError("invalid film address")
        seen.add((x, y))
        if not (0 <= a < len(tris) and 0 <= b < len(tris) and a != b and previous not in (a, b)
                and -1 <= previous < len(tris) and sample >= 0 and min(row[7], row[11]) > 0
                and all(v in (0, 1) for v in (first, second, tie)) and any(row[4:7])
                and winner == 1 + (second if tie else int(row[11] < row[7]))):
            raise ValueError(f"invalid contest at {x},{y}")
        yield row, a, b, winner


def decision(mask, a, b, low, ambiguous):
    if mask != 3:
        return "missing"
    if low:
        return "origin_low"
    if ambiguous or abs(a-b) <= 4.8e-7 * max(1.0, min(a, b)):
        return "close"
    return 1 if a < b else 2


def audit(rows, hits, tris):
    stats = collections.Counter()
    fallback_ns = 0
    for index, ((row, i, j, winner), (mask, a, b, marker)) in enumerate(
            zip(rows, HIT.iter_unpack(hits), strict=True), 1):
        if (marker != index or mask > 3 or not (math.isfinite(a) and math.isfinite(b))
                or not (0 < a and 0 < b)
                or bool(mask & 1) != (a < END) or bool(mask & 2) != (b < END)):
            raise ValueError("incomplete or corrupt ray query output")
        stats["contests"] += 1
        stats[f"mask_{mask}"] += 1
        stats["local_winner_missing"] += int(not (mask & winner))
        q = (tris[i], tris[j], row[:3], row[8:11], row[4:7])
        route = decision(mask, a, b, any(row[8:11]), row[18])
        if isinstance(route, str):
            stats["fallback_" + route] += 1
            start = time.perf_counter_ns()
            result = order(q, EX, exact=True)
            fallback_ns += time.perf_counter_ns() - start
        else:
            stats["hardware_order"] += 1
            result = route
        truth = independent(q)
        stats["reference_vs_captured"] += int(truth != winner)
        stats["result_vs_reference"] += int(result != truth)
        stats["result_vs_captured"] += int(result != winner)
    stats["python_exact_fallback_us"] = fallback_ns // 1000
    return stats


def replay(root, stride, binary, scratch):
    geo = read(root / "geometry.bin", 36, 262144)
    film = read(root / "full.bin", stride, 1_000_000)
    tris = [(t[:3], t[4:7], t[8:11]) for t in struct.iter_unpack("<36f", geo)]
    rays = bytearray()
    for row, i, j, _ in records(film, stride, tris):
        rays.extend(RAY.pack(*row[:3], END, *row[4:7], 0, i, j, 0, 0))
    if not rays:
        raise ValueError("capture contains no contests")
    with tempfile.TemporaryDirectory(dir=scratch) as name:
        work = Path(name).resolve()
        (work / "geometry.bin").write_bytes(geo)
        (work / "rays.bin").write_bytes(rays)
        subprocess.run([binary.resolve(), "--ignored", "--exact", "coverage::final_pairs", "--nocapture"],
                       env=dict(os.environ, RT_PAIR_DIR=str(work)), check=True, timeout=180)
        hits = (work / "hits.bin").read_bytes()
    stats = audit(records(film, stride, tris), hits, tris)
    for field, data in [("geometry", geo), ("film", film), ("gpu", hits)]:
        stats[field + "_sha256"] = hashlib.sha256(data).hexdigest()
    print(json.dumps(dict(stats), sort_keys=True), flush=True)
    if stats["reference_vs_captured"] or stats["result_vs_reference"] or stats["result_vs_captured"]:
        raise SystemExit("unqualified local winner")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("stride", type=int, choices=[24, 28, 32])
    parser.add_argument("binary", type=Path)
    parser.add_argument("scratch", type=Path)
    replay(**vars(parser.parse_args()))
