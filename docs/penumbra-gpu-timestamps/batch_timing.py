#!/usr/bin/env python3
"""Summarize one Penumbra process log. No third-party dependencies."""
import argparse
from collections import defaultdict
import json
from pathlib import Path

FIELDS = ("submit", "previous_wait", "decode", "merge", "residual", "wall", "gpu")


def distribution(values):
    ordered = sorted(values)
    size = len(ordered)
    return {
        "p50": ordered[(50 * size - 1) // 100],
        "p95": ordered[(95 * size - 1) // 100],
        "max": ordered[-1],
    }


def summarize(lines, frames=None, tiles=None, spp=None):
    if any(n is not None and n < 1 for n in (frames, tiles, spp)):
        raise ValueError("expected counts must be positive")
    groups = defaultdict(list)
    progress = {}
    for number, line in enumerate(lines, 1):
        if not line.startswith("PERF_BATCH,"):
            continue
        fields = line.rstrip().split(",")[1:]
        if len(fields) != 14:
            raise ValueError(f"line {number}: wrong PERF_BATCH field count")
        gpu = None if fields[-1] == "NA" else int(fields[-1])
        values = list(map(int, fields[:-1]))
        frame, tile, first, count, mode, deferred, start, *host = values
        if min(values) < 0 or (gpu is not None and gpu < 0) or not frame or not 1 <= count <= 4 or mode > 3 or deferred > 1:
            raise ValueError(f"line {number}: invalid batch label or interval")
        if sum(host[:-1]) > host[-1]:
            raise ValueError(f"line {number}: host segments exceed wall time")
        if (deferred and (mode == 0 or first or not tile)) or (not deferred and any(host[1:4])):
            raise ValueError(f"line {number}: inconsistent deferred read")
        if frame not in progress and tile != 0:
            raise ValueError(f"line {number}: missing first tile")
        prev_tile, end, stop, prev_mode, timed = progress.get(frame, (0, 0, 0, mode, gpu is not None))
        if mode != prev_mode or timed != (gpu is not None) or start < stop:
            raise ValueError(f"line {number}: mixed or overlapping batches")
        if tile == prev_tile + 1 and (spp is None or end == spp):
            end = 0
        elif tile != prev_tile:
            raise ValueError(f"line {number}: unexpected tile")
        if first != end or (spp is not None and first + count > spp):
            raise ValueError(f"line {number}: unexpected sample ordinal")
        progress[frame] = (tile, first + count, start + host[-1], mode, timed)
        groups[frame, mode, count, deferred].append((*host, gpu))
    if not progress or (frames is not None and len(progress) != frames):
        raise ValueError("no batch data or wrong frame count")
    for frame, (tile, end, *_rest) in progress.items():
        if (tiles is not None and tile + 1 != tiles) or (spp is not None and end != spp):
            raise ValueError(f"frame {frame}: incomplete tile or sample coverage")
    result = []
    for (frame, mode, count, deferred), rows in sorted(groups.items()):
        stats = {name: distribution(column) if column[0] is not None else None
                 for name, column in zip(FIELDS, zip(*rows), strict=True)}
        result.append(dict(frame=frame, read_mode=mode, samples=count, deferred=bool(deferred),
                           batches=len(rows), nanoseconds=stats))
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path)
    for name in ("frames", "tiles", "spp"):
        parser.add_argument("--" + name, type=int, help="expected " + name + " for a complete run")
    args = parser.parse_args()
    try:
        with args.log.open(encoding="utf-8", errors="replace") as source:
            print(json.dumps(summarize(source, args.frames, args.tiles, args.spp), indent=2))
    except (OSError, ValueError) as error:
        parser.error(str(error))
