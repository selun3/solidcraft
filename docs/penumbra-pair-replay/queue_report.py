"""Summarize complete inline/indirect comparison runs in microseconds."""
import argparse
from pathlib import Path
from statistics import median

CASES = ("original", "empty", "full", "sparse", "tail", "wide_sparse", "wide_cluster", "wide_mixed")


def read(path):
    lines = path.read_text().splitlines()
    if not lines or not lines[0].startswith("adapter "):
        raise ValueError(f"{path}: missing adapter")
    rows = [line.split() for line in lines[1:]]
    if len(rows) != len(CASES) * 10:
        raise ValueError(f"{path}: unexpected row count")
    result = {}
    for i, case in enumerate(CASES):
        group = rows[i * 10:i * 10 + 10]
        for j, (row, mode) in enumerate(zip(group, "ABABBABAAB")):
            if len(row) != 5 or row[:3] != [case, str(j), mode] or row[3] != group[0][3] or int(row[4]) <= 0:
                raise ValueError(f"{path}: invalid {case} round {j}")
        result[case] = (int(group[0][3]), [int(row[4]) for row in group[2:]])
    return lines[0], result


def report(paths):
    if len(set(p.resolve() for p in paths)) != len(paths):
        raise ValueError("duplicate log")
    adapters, runs = zip(*(read(path) for path in paths))
    if len(set(adapters)) != 1:
        raise ValueError("adapter mismatch")
    print("case pending inline_us indirect_us change_pct indirect_wins blocks")
    for case in CASES:
        pending, rounds = zip(*(r[case] for r in runs))
        if len(set(pending)) != 1:
            raise ValueError(f"{case}: inconsistent replay counts")
        samples = {"A": [], "B": []}
        wins = 0
        for times in rounds:
            for mode, value in zip("ABBABAAB", times):
                samples[mode].append(value)
            for start in (0, 4):
                a, b, c, d = times[start:start + 4]
                wins += (b + c < a + d) if start == 0 else (a + d < b + c)
        direct, queued = map(median, samples.values())
        print(case, pending[0], direct, queued, round((queued / direct - 1) * 100, 1), wins, len(rounds) * 2)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("logs", nargs="+", type=Path)
    report(parser.parse_args().logs)
