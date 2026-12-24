"""Offline screening of the frozen synthetic pair pilot. No renderer access."""
import json
import math
from pathlib import Path
import re

# Explicit strata prevent partial receipts from dropping costly contact views.
SUITES = {
    "c": ("front", "rear", "edge", "wide", "reverse", "refract", "pan0", "pan1", "pan2"),
    "o": ("tie2", "tie4"),
    "t": ("tie0",),
}
ARMS = ("A1", "R1", "A2", "R2", "D1", "O1")


def qualify(data, suite):
    views = SUITES[suite]
    runs = {arm: data[suite + arm]["rows"] for arm in ARMS}
    if any(set(rows) != set(views) for rows in runs.values()):
        raise ValueError(f"{suite}: unexpected or incomplete view set")
    veto = set()
    for view in views:
        hashes = [run[view]["sha"] for run in runs.values()]
        if not re.fullmatch("[0-9a-f]{64}", hashes[0]) or len(set(hashes)) != 1:
            raise ValueError(f"{suite}/{view}: missing or mismatched linear EXR")
        diag = runs["D1"][view]
        counts = diag["bounce"]
        if (len(counts) != 16 or any(type(n) is not int or n < 0 for n in counts)
                or any(m > a for a, m in zip(counts[::2], counts[1::2]))
                or sum(counts[::2]) != diag["active"] or not diag["active"]
                or sum(counts[1::2]) != diag["marked"]):
            raise ValueError(f"{suite}/{view}: inconsistent bounce counts")
        for arm in ARMS[:4]:
            row = runs[arm][view]
            for field in ("prepare", "render", "gpu"):
                value = row[field]
                if type(value) not in (int, float) or not math.isfinite(value) or value <= 0:
                    raise ValueError(f"{suite}/{view}/{arm}: invalid {field}")
            if row["prepare"] > row["render"]:
                raise ValueError(f"{suite}/{view}/{arm}: preparation outside total")

    gains = {}
    for field in ("render", "gpu"):
        # render_us is elapsed from before prepare_submission, so count it once.
        gains[field] = []
        for order in ("1", "2"):
            control, replay = (runs[mode + order] for mode in "AR")
            a = math.fsum(control[v][field] for v in views)
            r = math.fsum(replay[v][field] for v in views)
            gains[field].append(100 * (1 - r / a))
            if r >= 0.95 * a:
                veto.add(f"{field}{order}")
            for view in views:
                if replay[view][field] > 1.05 * control[view][field]:
                    veto.add(view)
    return {"decision": "control" if veto else "candidate", "veto": sorted(veto), "savings_pct": gains}


if __name__ == "__main__":
    receipts = json.loads(Path(__file__).with_name("results.json").read_text())
    # Validate all suites before printing any recommendation.
    print(json.dumps({suite: qualify(receipts, suite) for suite in SUITES}, indent=2, allow_nan=False))
