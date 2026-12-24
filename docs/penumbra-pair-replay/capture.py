"""Audit the priority same-shell contest per pixel in a Final snapshot."""
import argparse
from collections import Counter
import json
from pathlib import Path
import struct

import numpy as np

from oracle import EX, independent, order


def unpack(path, width):
    size = path.stat().st_size
    if not size or size % (width * 4):
        raise ValueError(f"{path}: incomplete records")
    return np.memmap(path, dtype="<f4", mode="r").reshape(-1, width)


def audit(geometry, snapshot, output):
    triangles = unpack(geometry, 36)
    records = unpack(snapshot, 32)
    pixels = records[:, :24]
    counters = records[:, 24:28]
    if (not np.isfinite(counters).all() or np.any(counters < 0)
            or np.any(counters >= 2**24) or np.any(counters != np.floor(counters))):
        raise ValueError("invalid or saturated counters")
    occupied, total, interior, ties = counters.T
    if (np.any(interior > occupied) or np.any(interior > total) or np.any(ties > total)
            or np.any((total > 0) != (pixels[:, 19] != 0))
            or np.any((ties > 0) != (pixels[:, 18] != 0))
            or np.any((ties == 0) & ((interior > 0) != (records[:, 31] != 0)))):
        raise ValueError("inconsistent contest priority")
    ids = np.flatnonzero(pixels[:, 19])
    if not len(ids):
        raise ValueError("no same-shell contests recorded")
    # Independent double precision check of the reported orientation.
    # Validate the packed parent graph separately from the active medium.
    mesh = triangles[(triangles[:, 35] > 0) & (triangles[:, 16] > 0)]
    links = np.unique(mesh[:, [3, 17]], axis=0)
    if (not np.isfinite(links).all() or np.any(links != np.floor(links))
            or np.any(links[:, 0] <= 0) or np.any(links[:, 1] < 0)):
        raise ValueError("invalid shell or parent identifier")
    graph = dict(links.tolist())
    if len(graph) != len(links):
        raise ValueError("inconsistent shell parents")
    for start in graph:
        node = start
        path = set()
        while node:
            if node in path or node not in graph:
                raise ValueError("cyclic or missing parent")
            path.add(node)
            node = graph[node]
    parent, shell, enabled, occupied = records[ids, 28:].T
    if (not np.isin(enabled, [0, 1]).all() or np.any(enabled != enabled[0])
            or np.any((parent != 0) & (enabled == 0))):
        raise ValueError("invalid nesting flag")
    rows = pixels[ids]
    if not np.isfinite(rows).all():
        raise ValueError("nonfinite capture")
    if not np.all(rows[:, 22:] == rows[0, 22:]):
        raise ValueError("inconsistent film dimensions")
    for slot in (0, 1):
        index = rows[:, 12 + slot]
        if np.any((index < 0) | (index >= len(triangles))):
            raise ValueError("triangle index out of bounds")
        tri = triangles[index.astype(int)].astype(np.float64)
        if not np.isfinite(tri[:, :12]).all():
            raise ValueError("invalid vertices")
        inside = rows[:, 3] == tri[:, 3]
        if np.any(shell != tri[:, 3]) or np.any(parent != tri[:, 17]):
            raise ValueError("shell or parent differs from triangle")
        if np.any(inside != occupied) or np.any(~inside & (rows[:, 3] != parent)):
            raise ValueError("unrelated active medium")
        normal = np.cross(tri[:, 4:7] - tri[:, :3], tri[:, 8:11] - tri[:, :3])
        side = np.einsum("ij,ij->i", normal, rows[:, 4:7])
        if np.any(side == 0) or np.any(rows[:, 16 + slot] != np.where(inside, side > 0, side < 0)):
            raise ValueError("unverified orientation")
    stats = Counter(nested_entry=int(np.sum((parent != 0) & (occupied == 0))),
                    nested_exit=int(np.sum((parent != 0) & (occupied == 1))))
    seen = set()
    output.mkdir()
    with (output / "ownership.jsonl").open("x") as log:
        for start in range(0, len(ids), 73728):
            batch = output / f"batch-{start:06}"
            batch.mkdir()
            with ((batch / "queries.bin").open("xb") as queries,
                  (batch / "expected.bin").open("xb") as expected,
                  (batch / "owners.bin").open("xb") as owners):
                for pixel in ids[start:start + 73728]:
                    row = pixels[pixel]
                    if not np.isfinite(row).all() or not np.equal(row[12:], np.floor(row[12:])).all():
                        raise ValueError(f"{pixel}: invalid capture")
                    i, j, sample, previous, first, second, ambiguous, winner = map(int, row[12:20])
                    x, y, width, height = map(int, row[20:])
                    if not (0 <= x < width and 0 <= y < height) or (x, y) in seen:
                        raise ValueError(f"{pixel}: invalid or repeated film location")
                    seen.add((x, y))
                    if not (0 <= i < len(triangles) and 0 <= j < len(triangles) and i != j
                            and -1 <= previous < len(triangles) and previous not in (i, j)
                            and sample >= 0 and min(row[7], row[11]) > 0
                            and all(v in (0, 1) for v in (first, second, ambiguous))):
                        raise ValueError(f"{pixel}: invalid indices or hit metadata")
                    a, b = triangles[i], triangles[j]
                    if not (a[3] == b[3] > 0 and min(a[35], b[35], a[16], b[16]) > 0):
                        raise ValueError(f"{pixel}: inconsistent retained shell")
                    if previous >= 0:
                        old = triangles[previous]
                        if old[3] == a[3] and old[35] > 0 and old[16] in (a[16], b[16]):
                            raise ValueError(f"{pixel}: excluded source plane")
                    near = abs(row[11] - row[7]) <= np.float32(4.8e-7) * max(np.float32(1), row[7])
                    if ambiguous != (near and first != second):
                        raise ValueError(f"{pixel}: inconsistent tie flag")
                    if winner != 1 + (second if ambiguous else int(row[11] < row[7])):
                        raise ValueError(f"{pixel}: inconsistent local winner")
                    vertices = [t[:12].reshape(3, 4)[:, :3] for t in (a, b)]
                    q = (*vertices, row[:3], row[8:11], row[4:7])
                    result = independent(q)
                    if result != order(q, EX, exact=True):
                        raise ValueError(f"{pixel}: exact oracles disagree")
                    for v in (*vertices[0], *vertices[1], *q[2:]):
                        queries.write(struct.pack("<3f4x", *v))
                    expected.write(struct.pack("<I", result))
                    owners.write(struct.pack("<ffIII", row[7], row[11], first, second, winner))
                    outcome = ("no_hit" if result == 0 else "tie" if result == 3 else
                               "agree" if result == winner else "different")
                    stats[outcome] += 1
                    stats["ambiguous"] += ambiguous
                    stats["inside"] += int(row[3] == a[3])
                    stats["compensated"] += int(any(row[8:11]))
                    print(json.dumps(dict(pixel=int(pixel), xy=[x, y], sample=sample, previous=previous,
                                          shell=float(a[3]), parent=float(a[17]), medium=float(row[3]),
                                          indices=[i, j], planes=[float(a[16]), float(b[16])],
                                          oriented=[first, second], ambiguous=ambiguous,
                                          local=winner, geometric=result)), file=log)
    events = dict(zip(("occupied_hits", "comparisons", "interior_comparisons", "ambiguous_comparisons"),
                      map(int, counters.sum(axis=0, dtype=np.float64))))
    return dict(pixels=len(pixels), triangles=len(triangles), contests=len(ids), events=events, **stats)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("geometry", "snapshot", "output"):
        parser.add_argument(name, type=Path)
    print(json.dumps(audit(**vars(parser.parse_args()))))
