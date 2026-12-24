"""Project a complete Penumbra sidecar queue onto abba::bvh_refined.

The reference is the live trace return, *before* path recovery or shading.
The benchmark does not implement all of the renderer's intersection rules.
"""
import argparse
from collections import Counter
import hashlib
import json
import math
from pathlib import Path
import struct

MISS = 0xffffffff
FAR = struct.unpack("<f", struct.pack("<f", 1.e30))[0]
RAY = struct.Struct("<8f4I")
TRACE = struct.Struct("<fIII")
HIT = struct.Struct("<IfII")
# Original slot + 1, pixel, original exclusion, projected slot + 1 or zero.
MAP = struct.Struct("<4I")


def require(ok, message):
    if not ok:
        raise ValueError(message)


def digest(blob):
    return hashlib.sha256(blob).hexdigest()


def read(path, size):
    require(path.stat().st_size == size, f"invalid length: {path.name}")
    return path.read_bytes()


def kind(index, geometry):
    if index < len(geometry)//144:
        glass, = struct.unpack_from("<f", geometry, index*144+140)
        require(math.isfinite(glass), "invalid optical tag")
        return "shell" if glass > 0 else "sheet" if glass < 0 else "opaque"
    if 0xfffffe00 <= index < 0xfffffe00 + 6*50:
        return "analytic"
    if 0xfffffff0 <= index < 0xfffffff0+6:
        return "reflector"
    return {MISS: "miss", 0xfffffffe: "emitter", 0xfffffffd: "absorber",
            0xfffffffc: "scatter", 0xfffffffb: "volume_origin"}.get(index, "unknown")


def project(root, hybrid=False):
    manifest = (root / "manifest.json").read_bytes()
    meta = json.loads(manifest)
    info = {key: meta[key] for key in ("width", "height", "seed", "sample", "bounce", "rays", "triangles")}
    require(all(type(v) is int and v >= 0 for v in info.values()), "invalid metadata")
    pixels = info["width"]*info["height"]
    n, tris = info["rays"], info["triangles"]
    require(0 < n <= pixels <= 1_000_000 and 0 < tris <= 262144, "invalid dimensions")
    require(info["bounce"] or n == pixels, "incomplete primary dispatch")

    def checked(name, size):
        blob = read(root / name, size)
        require(digest(blob) == meta["sha256"][name], f"sidecar hash mismatch: {name}")
        return blob

    geom = checked("geometry.bin", 144*tris)
    before = checked("before.bin", 144*n)
    pixel = checked("pixel.bin", 4*n)
    reference = checked("reference.bin", 16*n)
    seen = bytearray(pixels)
    rays, mapping = bytearray(), bytearray()
    excluded, sources, targets, flags = Counter(), Counter(), Counter(), Counter()
    for slot in range(n):
        pos = slot*144
        px, = struct.unpack_from("<I", pixel, slot*4)
        require(px < pixels and not seen[px], "duplicate or invalid pixel")
        seen[px] = 1
        t, hit, error, mark = TRACE.unpack_from(reference, slot*16)
        require(mark == slot+1 and math.isfinite(t) and t >= 0, "invalid reference")
        targets[kind(hit, geom)] += 1
        o = struct.unpack_from("<3f", before, pos)
        d = struct.unpack_from("<3f", before, pos+16)
        shadow = struct.unpack_from("<4f", before, pos+96)
        skip, = struct.unpack_from("<I", before, pos+116)
        medium, = struct.unpack_from("<f", before, pos+140)
        require(all(map(math.isfinite, (*o, *d, medium))) and any(d), "invalid segment")
        source = kind(skip, geom)
        sources[source] += 1
        # Only the hybrid replays native exclusions through both trace calls.
        projected = 0
        if not hybrid and skip != MISS and skip >= tris:
            excluded[source] += 1
        else:
            rays.extend(RAY.pack(*o, FAR, *d, 0., skip, 0, 0, 0))
            projected = len(rays)//RAY.size
            flags["nonzero_medium"] += int(medium != 0)
            flags["origin_low"] += int(shadow[3] < 0 and any(shadow[:3]))
            flags["trace_error"] += int(error != 0)
            flags["non_triangle_hit"] += int(hit != MISS and hit >= tris)
        mapping.extend(MAP.pack(slot+1, px, skip, projected))
    info.update(submitted=len(rays)//RAY.size, excluded=sum(excluded.values()),
                exclusions=excluded, sources=sources, reference_classes=targets,
                projected_flags=flags, manifest_sha256=digest(manifest))
    files = {"geometry.bin": geom, "rays.bin": rays, "slots.bin": mapping}
    info["sha256"] = {name: digest(blob) for name, blob in files.items()}
    files["queue.json"] = json.dumps(info, sort_keys=True, indent=2).encode()
    return info, files, reference


def prepare(root, work, hybrid=False):
    info, files, _ = project(root, hybrid)
    work.mkdir(mode=0o700)
    for name, blob in files.items():
        with (work / name).open("xb") as f:
            f.write(blob)
    return info


def compare(info, files, reference, output, trace=False):
    geom, rays = files["geometry.bin"], files["rays.bin"]
    metrics = Counter(disagreements=0, both_hit=0, distance_outside_tolerance=0, same_id_distance_outside_tolerance=0)
    pairs, errors = Counter(), Counter()
    worst, examples = 0., []
    for mark, px, skip, projected in MAP.iter_unpack(files["slots.bin"]):
        if not projected:
            continue
        i = projected-1
        expected, target, error, ordinal = TRACE.unpack_from(reference, (mark-1)*16)
        if trace:
            distance, actual, status, stamp = TRACE.unpack_from(output, i*16)
            require(distance >= 0, "negative trace distance")
            metrics["error_word_mismatch"] += int(status != error)
            metrics["trace_byte_differences"] += int(output[i*16:i*16+16] != reference[(mark-1)*16:mark*16])
        else:
            actual, distance, count, stamp = HIT.unpack_from(output, i*16)
        require(ordinal == mark and stamp == projected and math.isfinite(distance), "stale output")
        require(RAY.unpack_from(rays, i*48)[8] == skip, "exclusion changed")
        if not trace and actual == MISS:
            require(distance == FAR and count == 0, "invalid miss")
        elif not trace:
            require(actual < info["triangles"] and actual != skip and count > 0 and 0 < distance < FAR,
                    "invalid hit")
        a, b = kind(target, geom), kind(actual, geom)
        pairs[f"{a}->{b}"] += 1
        metrics["hit_miss_mismatch"] += int((target == MISS) != (actual == MISS))
        metrics["id_mismatch"] += int(target != actual)
        metrics["class_mismatch"] += int(a != b)
        metrics["trace_errors"] += int(error != 0)
        if error:
            errors[str(error)] += 1
        off = False
        if target != MISS and actual != MISS:
            delta = abs(expected-distance)
            off = delta > 4.8e-7*max(1., expected)
            metrics["both_hit"] += 1
            metrics["distance_outside_tolerance"] += int(off)
            metrics["same_id_distance_outside_tolerance"] += int(off and target == actual)
            worst = max(worst, delta)
        if error or target != actual or off or (trace and status != error):
            metrics["disagreements"] += 1
            if len(examples) < 8:
                examples.append(dict(slot=mark-1, pixel=px, x=px % info["width"], y=px // info["width"],
                                     projected=i, reference=[target, expected, error], result=[actual, distance]))
    require(sum(pairs.values()) == info["submitted"], "incomplete comparison")
    return dict(metrics=metrics, pairs=pairs, trace_error_words=errors, examples=examples,
                max_abs_t_on_both_hits=worst, sha256=digest(output),
                matches_submitted=not metrics["disagreements"])


def routes(info, files, output, diagnostic):
    counts, by_source, by_target = Counter(), Counter(), Counter()
    geom = files["geometry.bin"]
    for mark, _, skip, projected in MAP.iter_unpack(files["slots.bin"]):
        offset = (mark-1)*16
        _, target, _, stamp = TRACE.unpack_from(diagnostic, offset)
        require(projected == mark and stamp & 0x7fffffff == mark, "stale route")
        require(output[offset:offset+12] == diagnostic[offset:offset+12], "route pass altered hit")
        fallback = bool(stamp & 0x80000000)
        require(skip == MISS or skip < info["triangles"] or fallback, "sentinel escaped fallback")
        route = "fallback" if fallback else "rt_miss" if target == MISS else "rt_hit"
        counts[route] += 1
        by_source[f"{kind(skip, geom)}->{route}"] += 1
        by_target[f"{route}->{kind(target, geom)}"] += 1
    return dict(counts=counts, by_source=by_source, by_target=by_target)


def verify(root, work, production=False, hybrid=False):
    production = production or hybrid
    info, files, reference = project(root, hybrid)
    for name, blob in files.items():
        require(read(work / name, len(blob)) == blob, f"stale input: {name}")
    require(info["submitted"] > 0, "no representable segments")
    arms = {}
    if production:
        require(not info["excluded"], "production requires every frozen ray")
        info["reference_sha256"] = digest(reference)
    for name in ("trace.bin" if production else "bvh.bin", "hybrid.bin" if hybrid else "scene.bin"):
        output = read(work / name, info["submitted"]*16)
        arms[name] = compare(info, files, reference, output, trace=hybrid or name == "trace.bin")
        if name == "hybrid.bin":
            info["routes"] = routes(info, files, output, read(work/"routes.bin", len(output)))
            info["hybrid_byte_identity"] = output == reference
    if production:
        info["production_byte_identity"] = arms["trace.bin"]["sha256"] == info["reference_sha256"]
    info["arms"] = arms
    info["full_queue_matches"] = not info["excluded"] and all(a["matches_submitted"] for a in arms.values())
    if hybrid:
        info["full_queue_matches"] &= info["production_byte_identity"] and info["hybrid_byte_identity"]
    return info


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("capture", type=Path)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--prepare", type=Path)
    action.add_argument("--verify", type=Path)
    action.add_argument("--verify-production", type=Path)
    action.add_argument("--prepare-hybrid", type=Path)
    action.add_argument("--verify-hybrid", type=Path)
    parser.add_argument("--strict", action="store_true", help="require both arms and complete queue agreement")
    args = parser.parse_args()
    preparing = args.prepare or args.prepare_hybrid
    if preparing:
        result = prepare(args.capture, preparing, hybrid=bool(args.prepare_hybrid))
    else:
        result = verify(args.capture, args.verify or args.verify_production or args.verify_hybrid,
                        production=bool(args.verify_production), hybrid=bool(args.verify_hybrid))
    print(json.dumps(result, sort_keys=True), flush=True)
    if not result["submitted"] or (not preparing and args.strict and not result["full_queue_matches"]):
        raise SystemExit("unqualified dispatch")
