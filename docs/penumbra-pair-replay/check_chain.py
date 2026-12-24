"""Check packed geometry against the known fixture, independent of body order."""
import argparse
from pathlib import Path

import numpy as np

from capture import unpack


def check_chain(path, triple):
    rows = np.unique(unpack(path, 36)[:, [3, 17, 35]], axis=0)
    expected = [1.33, 1.48]
    if triple:
        expected.insert(0, 1.15)
    if len(rows) != len(expected) or set(rows[:, 0]) != set(range(1, len(expected) + 1)):
        raise ValueError("unexpected occurrence set or inconsistent material")
    parent = 0
    for ior in expected:
        match = rows[rows[:, 2] == np.float32(ior)]
        if len(match) != 1 or match[0, 1] != parent:
            raise ValueError(f"unexpected parent or IOR at {ior}")
        parent = match[0, 0]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("geometry", type=Path)
    parser.add_argument("--triple", action="store_true")
    args = parser.parse_args()
    check_chain(args.geometry, args.triple)
