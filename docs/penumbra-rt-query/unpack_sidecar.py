"""Validate one GPU dispatch and export its exact queue order for replay."""
import argparse
import hashlib
import json
import math
from pathlib import Path
import struct

RAY_BYTES = 144
HIT = struct.Struct("<fIII")


def require(ok, message):
    if not ok:
        raise ValueError(message)


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def environment(root):
    source = (root / "source.wgsl").read_text()
    enabled = "const HDR_ENABLED: bool = true;" in source
    bound = "@group(0) @binding(8) var<storage,read> hdr_map: HdrMap;" in source
    path = root / "environment.bin"
    require(enabled == bound == path.is_file(), "environment binding and upload disagree")
    if not enabled:
        return None
    with path.open("rb") as file:
        header = file.read(32)
        require(len(header) == 32, "truncated environment header")
        w, h, count, pad, cosine, sine, intensity, reserved = struct.unpack("<4I4f", header)
        require(w * h == count > 0 and path.stat().st_size == 32 + 32 * count, "invalid environment dimensions")
        require(pad == reserved == 0 and math.isfinite(intensity) and intensity >= 0
                and abs(cosine*cosine + sine*sine - 1) < 1e-5, "invalid environment transform")
        for _ in range(count):
            r, g, b, pdf, threshold, alias, p, q = struct.unpack("<5f3I", file.read(32))
            require(all(map(math.isfinite, (r, g, b, pdf, threshold))) and pdf >= 0 and 0 <= threshold <= 1
                    and alias < count and p == q == 0, "invalid environment texel")
    return dict(binding=8, width=w, height=h, intensity=intensity)


def extract(root):
    hdr = environment(root)
    pixels, depth, sample, bounce, camera_size, triangles = map(int, (root / "layout.txt").read_text().split())
    require(0 < pixels <= 1_000_000 and 0 <= bounce < depth and 0 <= sample < 2**24, "bad dispatch metadata")
    require(128 <= camera_size <= 65536 and camera_size % 16 == 0, "bad camera size")
    require(0 < triangles <= 262144 and (root / "geometry.bin").stat().st_size == triangles * 144, "bad geometry")
    nodes = (root / "nodes.bin").stat().st_size
    require(0 < nodes <= triangles * 64 and nodes % 32 == 0, "bad BVH")
    start = 4 + pixels * 4
    post = start + pixels * RAY_BYTES
    hits = post + pixels * RAY_BYTES
    cam = hits + pixels * 32
    path = root / "dispatch.bin"
    require(path.stat().st_size == cam + camera_size, "truncated or extended readback")
    data = memoryview(path.read_bytes())
    count, = struct.unpack_from("<I", data)
    require(0 < count <= pixels and (bounce != 0 or count == pixels), "invalid or empty incoming queue")
    w, h, seed, ordinal = struct.unpack_from("<4I", data, cam + 112)
    require(w * h == pixels and sample == ordinal, "wrong film or ordinal")
    records = {name: bytearray() for name in ("before", "after", "reference", "pixel")}
    seen = bytearray(pixels)
    for slot in range(count):
        i, = struct.unpack_from("<I", data, 4 + slot * 4)
        require(i < pixels and not seen[i], "out-of-range or duplicate queue entry")
        seen[i] = 1
        dist, lo, hi, err_lo, err_hi, pixel, mark, stamp = struct.unpack_from("<8f", data, hits + slot * 32)
        require((pixel, mark, stamp) == (i, slot + 1, sample), "stale or missing result")
        require(math.isfinite(dist) and dist >= 0, "bad hit distance")
        require(all(0 <= n < 65536 and n.is_integer() for n in (lo, hi, err_lo, err_hi)), "corrupt integer halves")
        before = data[start+i*144:start+(i+1)*144]
        ox, oy, oz, _, dx, dy, dz, _ = struct.unpack_from("<8f", before)
        require(all(map(math.isfinite, (ox, oy, oz, dx, dy, dz))) and any((dx, dy, dz)), "bad ray")
        records["before"].extend(before)
        records["after"].extend(data[post+i*144:post+(i+1)*144])
        records["pixel"].extend(struct.pack("<I", i))
        records["reference"].extend(HIT.pack(dist, int(lo) | int(hi) << 16, int(err_lo) | int(err_hi) << 16, slot + 1))
    records["camera"] = data[cam:]
    paths = ["source.wgsl", "probe.wgsl", "layout.txt", "dispatch.bin", "nodes.bin", "geometry.bin", "lights.bin"]
    if hdr is not None:
        paths.append("environment.bin")
    for key, raw in records.items():
        name = f"{key}.bin"
        with (root / name).open("xb") as file:
            file.write(raw)
        paths.append(name)
    receipt = dict(width=w, height=h, seed=seed, sample=sample, bounce=bounce, rays=count, triangles=triangles,
                   sha256={name: digest(root / name) for name in paths})
    if hdr is not None:
        receipt["environment"] = hdr
    with (root / "manifest.json").open("x") as file:
        json.dump(receipt, file, indent=2)
    return receipt


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    print(json.dumps(extract(parser.parse_args().directory), indent=2))
