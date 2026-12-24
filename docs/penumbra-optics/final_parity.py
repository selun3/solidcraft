"""Check two sets of CLI Penumbra Final renders of the same saved scenes.

Run python final_parity.py BASE CANDIDATE. Each directory must contain
{glass,frost-box,frost,polymer,sss-slabs,sss}-{800,1000}.png and matching
.out JSON receipts from solidcraft-cli render at 64 spp, aspect ratio 8:5.
This checks exact regression parity, not physical accuracy or convergence.
"""
import argparse
import hashlib
import json
import struct
from pathlib import Path


def receipt(directory, scene, width):
    stem = directory / f"{scene}-{width}"
    data = json.loads(stem.with_suffix(".out").read_text(encoding="utf-8"))
    png = stem.with_suffix(".png").read_bytes()
    size = (width, width * 5 // 8)
    if (png[:16] != b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR"
            or png[16:24] != struct.pack(">II", *size)):
        raise ValueError(f"{stem}: invalid PNG header or dimensions")
    preflight = data["preflight"]
    profile = preflight["resolved"]["profile"]
    if profile["mode"] != "final" or preflight["options"]["samples"] != 64:
        raise ValueError(f"{stem}: expected Final at 64 spp")
    frame = data["export"]["frame"]
    expected = {
        "width": width, "height": size[1],
        "executor": "wavefront-v2-experimental", "backend": "builtin",
        "png_bytes": len(png), "png_sha256": hashlib.sha256(png).hexdigest(),
    }
    for key, value in expected.items():
        if frame[key] != value:
            raise ValueError(f"{stem}: unexpected {key}")
    return profile, preflight["options"], frame["encoding"], frame["alpha"], expected


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("base", type=Path)
    parser.add_argument("candidate", type=Path)
    args = parser.parse_args()
    if args.base.samefile(args.candidate):
        parser.error("supply two distinct directories")
    for scene in ("glass", "frost-box", "frost", "polymer", "sss-slabs", "sss"):
        for width in (800, 1000):
            before = receipt(args.base, scene, width)
            after = receipt(args.candidate, scene, width)
            if before != after:
                raise ValueError(f"{scene}-{width}: settings or output changed")
            print(scene, width, after[-1]["png_sha256"])


if __name__ == "__main__":
    main()
