"""Audit nearest hits on every triangle for the *subset* of saved contest rays.

Requires NumPy. ROOT STRIDE --prepare DIR creates immutable inputs in a new
directory. ROOT STRIDE --verify DIR validates scene.bin or a fallback.txt
receipt there. ROOT STRIDE BINARY SCRATCH does both around an isolated test
under the caller's exclusive GPU reservation. No hardware hit is used to
prune the CPU search. A local contest winner need not be the nearest hit.
"""
import argparse
from collections import Counter
import hashlib
import json
import math
import os
from pathlib import Path
import struct
import subprocess
import tempfile
import time

import numpy as np

from replay_pairs import END, RAY, read, records
from oracle import asint

MISS = 0xffffffff
RESULT = struct.Struct("<IfII")


def inputs(root, stride):
    geometry = read(root / "geometry.bin", 36, 262144)
    film = read(root / "full.bin", stride, 1_000_000)
    triangles = np.frombuffer(geometry, "<f4").reshape(-1, 9, 4)[:, :3, :3].astype(float)
    if not np.isfinite(triangles).all():
        raise ValueError("nonfinite geometry")
    rays = bytearray()
    winners = []
    stats = Counter(film_slots=len(film) // (stride * 4), triangles=len(triangles))
    for row, i, j, winner in records(film, stride, triangles):
        # The hardware contract uses the high part only. Keep the low
        # part for a separate, compensated reference, never for the query.
        rays.extend(RAY.pack(*row[:3], END, *row[4:7], 0, int(row[15]) & MISS, 0, 0, 0))
        winners.append((i if winner == 1 else j, row[8:11]))
        stats["with_origin_low"] += int(any(row[8:11]))
    if not winners:
        raise ValueError("no captured contests")
    stats["contest_rays"] = len(winners)
    stats["slots_without_contest"] = stats["film_slots"] - len(winners)
    stats["film_sha256"] = hashlib.sha256(film).hexdigest()
    stats["scope"] = "all captured triangles, last saved local contest per populated pixel only"
    return {"geometry.bin": geometry, "rays.bin": bytes(rays)}, triangles, winners, stats


def hierarchy(triangles):
    # Median BVH. Child indices are explicit, leaves carry global IDs.
    lower, upper = triangles.min(axis=1), triangles.max(axis=1)
    centers = lower + upper
    bounds, edges = [], []

    def node(ids):
        slot = len(edges)
        edges.append(None)
        lo, hi = lower[ids].min(axis=0), upper[ids].max(axis=0)
        bounds.append((lo, hi))
        if len(ids) == 1:
            edges[slot] = (ids[0], -1)
        else:
            axis = np.argmax(hi - lo)
            mid = len(ids) // 2
            ids = ids[np.argpartition(centers[ids, axis], mid)]
            edges[slot] = (node(ids[:mid]), node(ids[mid:]))
        return slot

    node(np.arange(len(triangles)))
    return np.array(bounds), np.array(edges)


def candidates(tree, origins, directions, low):
    """Conservative slabs, rounding subtraction and division outwards."""
    bounds, edges = tree
    rays = np.arange(len(origins))
    nodes = np.zeros_like(rays)
    while len(nodes):
        near, far = np.zeros(len(nodes)), np.full(len(nodes), END)
        for k in range(3):
            o, d = origins[rays, k], directions[rays, k]
            lo = np.nextafter(bounds[nodes, 0, k] - o, -np.inf)
            hi = np.nextafter(bounds[nodes, 1, k] - o, np.inf)
            if low is not None:
                lo = np.nextafter(lo - low[rays, k], -np.inf)
                hi = np.nextafter(hi - low[rays, k], np.inf)
            zero = d == 0
            far[zero & ((lo > 0) | (hi < 0))] = -1
            d = np.where(zero, 1., d)
            left = np.where(zero, -np.inf, np.where(d < 0, hi, lo) / d)
            right = np.where(zero, np.inf, np.where(d < 0, lo, hi) / d)
            near = np.maximum(near, np.nextafter(left, -np.inf))
            far = np.minimum(far, np.nextafter(right, np.inf))
        keep = near <= far
        rays, children = rays[keep], edges[nodes[keep]]
        leaves = children[:, 1] == -1
        yield from zip(rays[leaves].tolist(), children[leaves, 0].tolist())
        nodes = children[~leaves].ravel()
        rays = np.repeat(rays[~leaves], 2)


def sub(a, b):
    return a[0]-b[0], a[1]-b[1], a[2]-b[2]


def cross(a, b):
    return a[1]*b[2]-a[2]*b[1], a[2]*b[0]-a[0]*b[2], a[0]*b[1]-a[1]*b[0]


def dot(a, b):
    return a[0]*b[0]+a[1]*b[1]+a[2]*b[2]


def intersection(tri, origin, direction):
    # All float32 components are integers in units of 2^-149. Inclusive
    # edge tests, strict positive t, exact comparisons before conversion.
    a, e, f = tri
    p = cross(direction, f)
    det = dot(e, p)
    if not det:
        return None
    s = sub(origin, a)
    q = cross(s, e)
    u, v, t = dot(s, p), dot(direction, q), dot(f, q)
    if det < 0:
        u, v, t, det = -u, -v, -t, -det
    if u >= 0 and v >= 0 and u + v <= det and 0 < t < int(END)*det:
        return t, det
    return None


def integers(v):
    return tuple(map(asint, v))


def reference(triangles, data, winners):
    tree = hierarchy(triangles)
    tris = []
    for vertices in triangles:
        a, b, c = map(integers, vertices)
        tris.append((a, sub(b, a), sub(c, a)))
    rows = np.frombuffer(data, "<f4").reshape(-1, 12)
    skips = rows.view("<u4")[:, 8]
    best = [None] * len(rows)
    counts = [0] * len(rows)
    compensated = {}
    for start in range(0, len(rows), 2048):
        batch = rows[start:start+2048]
        hi, direction = batch[:, :3].astype(float), batch[:, 4:7].astype(float)
        low = np.array([v for _, v in winners[start:start+len(batch)]])
        for extra in (False, True):
            indices = np.flatnonzero(low.any(axis=1)) if extra else np.arange(len(batch))
            if not len(indices):
                continue
            origins = [integers(o) for o in hi[indices]]
            offsets = low[indices] if extra else None
            if extra:
                origins = [tuple(x+y for x, y in zip(o, integers(l))) for o, l in zip(origins, offsets)]
            dirs = [integers(d) for d in direction[indices]]
            target = compensated if extra else best
            for local, prim in candidates(tree, hi[indices], direction[indices], offsets):
                i = start + int(indices[local])
                if prim == skips[i]:
                    continue
                pair = intersection(tris[prim], origins[local], dirs[local])
                if pair is None:
                    continue
                if not extra:
                    counts[i] += 1
                num, den = pair
                prev = target.get(i) if extra else best[i]
                if prev is None or num*prev[1] < den*prev[0]:
                    target[i] = (num, den, [prim])
                elif num*prev[1] == den*prev[0]:
                    prev[2].append(prim)
    return best, counts, compensated


def nearest(hit):
    return (min(hit[2]), hit[0]/hit[1]) if hit else (MISS, END)


def audit(work, files, triangles, winners, stats):
    for name, blob in files.items():
        path = work / name
        if path.stat().st_size != len(blob) or path.read_bytes() != blob:
            raise ValueError(f"{name} changed or stale")
        stats[name + "_sha256"] = hashlib.sha256(blob).hexdigest()
    device, fallback = work / "scene.bin", work / "fallback.txt"
    if device.exists() == fallback.exists():
        raise ValueError("expected exactly one output")
    if device.exists():
        if device.stat().st_size != len(winners)*RESULT.size:
            raise ValueError("incomplete ray query output")
        raw = device.read_bytes()
        stats["gpu_sha256"] = hashlib.sha256(raw).hexdigest()
    else:
        reason = fallback.read_text().strip()
        if not reason:
            raise ValueError("missing fallback reason")
        stats["device_fallback"] = reason
        raw = None
    start = time.perf_counter_ns()
    best, counts, compensated = reference(triangles, files["rays.bin"], winners)
    stats["python_reference_us"] = (time.perf_counter_ns()-start)//1000
    exact = bytearray()
    for i, ((winner, low), hit, count) in enumerate(zip(winners, best, counts, strict=True)):
        ref, t = nearest(hit)
        physical = compensated.get(i) if any(low) else hit
        stats["corrected_origin_changes_id"] += int(nearest(physical)[0] != ref)
        stats["local_winner_not_global"] += int(not physical or winner not in physical[2])
        stats["reference_miss"] += int(hit is None)
        stats["reference_tie"] += int(hit is not None and len(hit[2]) > 1)
        exact.extend(RESULT.pack(ref, t, count, i+1))
    stats["reference_sha256"] = hashlib.sha256(exact).hexdigest()
    if raw is None:
        # Keep software output separate from actual hardware receipts.
        with (work / "software.bin").open("xb") as f:
            f.write(exact)
    else:
        compare_stream(raw, files, triangles, best, counts, stats)
        controls = [work / name for name in ("bvh.bin", "raw_rt.bin") if (work / name).exists()]
        if len(controls) > 1:
            raise ValueError("ambiguous baseline")
        if controls:
            sibling = controls[0]
            if sibling.stat().st_size != len(raw):
                raise ValueError("incomplete baseline output")
            control = sibling.read_bytes()
            baseline = Counter(gpu_sha256=hashlib.sha256(control).hexdigest())
            compare_stream(control, files, triangles, best, counts, baseline)
            stats[sibling.stem] = dict(baseline)
            pairs = Counter()
            for a, b in zip(RESULT.iter_unpack(control), RESULT.iter_unpack(raw), strict=True):
                pairs["different_id"] += int(a[0] != b[0])
                pairs["different_count"] += int(a[2] != b[2])
                pairs["different_distance"] += int(a[1] != b[1])
                pairs["distance_outside_tolerance"] += int(abs(a[1]-b[1]) > 4.8e-7*max(1., a[1]))
            stats["paired"] = dict(pairs)
            if sibling.stem == "raw_rt":
                stats["refinement_pass"] = bool(
                    stats["raw_id_distance_pass"] and not stats["candidate_count_mismatch"]
                    and not pairs["different_id"] and not pairs["different_count"])
            stats["both_arms_pass"] = bool(
                stats["raw_id_distance_pass"] and baseline["raw_id_distance_pass"]
                and not (stats["candidate_count_mismatch"] or baseline["candidate_count_mismatch"]
                         or pairs["distance_outside_tolerance"]))
    return stats


def compare_stream(raw, files, triangles, best, counts, stats):
    errors = []
    for i, (hit, count) in enumerate(zip(best, counts, strict=True)):
        ref, t = nearest(hit)
        prim, distance, found, marker = RESULT.unpack_from(raw, i*RESULT.size)
        skip = RAY.unpack_from(files["rays.bin"], i*RAY.size)[8]
        if (marker != i+1 or not math.isfinite(distance)
                or (prim == MISS and (found != 0 or distance != END))
                or (prim != MISS and (prim >= len(triangles) or prim == skip
                    or not found or not 0 < distance < END))):
            raise ValueError(f"invalid device row {i}")
        stats["gpu_miss"] += int(prim == MISS)
        stats["id_mismatch"] += int(prim != ref)
        stats["id_outside_nearest_set"] += int(prim != ref and (not hit or prim not in hit[2]))
        stats["candidate_count_mismatch"] += int(found != count)
        stats["miss_disagreement"] += int((prim == MISS) != (ref == MISS))
        if prim != MISS and ref != MISS:
            error = abs(distance-t)
            errors.append(error)
            stats["distance_outside_tolerance"] += int(error > 4.8e-7*max(1., t))
        if prim != ref and "first_disagreement" not in stats:
            stats["first_disagreement"] = dict(index=i, gpu=[prim, distance], reference=[ref, t])
    stats["distance_abs_p99"] = float(np.quantile(errors, .99)) if errors else None
    stats["distance_abs_max"] = max(errors, default=None)
    stats["raw_id_distance_pass"] = not (stats["id_mismatch"] or stats["distance_outside_tolerance"])



def prepare(work, files):
    for name, blob in files.items():
        with (work / name).open("xb") as f:
            f.write(blob)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("stride", type=int, choices=[24, 28, 32])
    parser.add_argument("binary", nargs="?", type=Path)
    parser.add_argument("scratch", nargs="?", type=Path)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--prepare", type=Path)
    mode.add_argument("--verify", type=Path)
    mode.add_argument("--verify-abba", type=Path, help="require both ABBA readbacks")
    parser.add_argument("--strict", action="store_true", help="fail on raw ID or distance disagreement")
    args = parser.parse_args()
    if args.verify_abba:
        controls = sum((args.verify_abba / name).is_file() for name in ("bvh.bin", "raw_rt.bin"))
        if controls != 1 or not (args.verify_abba / "scene.bin").is_file():
            raise ValueError("both ABBA outputs are required")
        args.verify = args.verify_abba
    if args.prepare or args.verify:
        if args.binary or args.scratch:
            parser.error("do not combine split phases with a binary")
    elif not args.binary or not args.scratch:
        parser.error("provide a binary and scratch directory or one split phase")
    capture = inputs(args.root, args.stride)
    if args.prepare:
        args.prepare.mkdir(mode=0o700)
        prepare(args.prepare, capture[0])
        print(json.dumps(capture[-1], sort_keys=True))
        return
    if args.verify:
        stats = audit(args.verify, *capture)
    else:
        with tempfile.TemporaryDirectory(dir=args.scratch) as name:
            work = Path(name).resolve()
            prepare(work, capture[0])
            subprocess.run([args.binary.resolve(), "--ignored", "--exact", "scene::full_scene", "--nocapture"],
                           env=dict(os.environ, RT_SCENE_DIR=str(work)), check=True, timeout=300)
            stats = audit(work, *capture)
    print(json.dumps(stats, sort_keys=True), flush=True)
    if args.strict and stats.get("both_arms_pass", stats.get("raw_id_distance_pass")) is False:
        raise SystemExit("unqualified hardware result")


if __name__ == "__main__":
    main()
