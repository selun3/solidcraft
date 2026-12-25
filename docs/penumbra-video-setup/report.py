"""Check an isolated single-camera Export log, one Penumbra setup per frame."""
import csv
import re
import sys


SETUP = "triangles triangle_bytes bvh_bytes pack_us pipeline_us pipeline_hit init_us setup_us"
FRAME = "frame output render_us pipe_us bytes"
CLIP = "frames setup_us render_us pipe_us drain_us wall_us"


def fields(line, names):
    words = line.rstrip().split(" ")[1:]
    if len(words) != len(names.split()):
        raise ValueError(f"unexpected field count in {line!r}")
    result = {}
    for word, name in zip(words, names.split()):
        value = word.removeprefix(name + "=")
        if not re.fullmatch("[0-9]+", value):
            raise ValueError(f"expected a nonnegative {name} field")
        result[name] = int(value)
    return result


def read(lines):
    rows = []
    pending = clip = None
    for line in lines:
        if not line.startswith(("penumbra.setup ", "solidcraft.video ")):
            continue
        if clip is not None:
            raise ValueError("use one isolated export")
        if line.startswith("penumbra.setup "):
            if pending is not None:
                raise ValueError("multiple setups per output, check for transitions or concurrent jobs")
            pending = fields(line, SETUP)
            if pending["triangle_bytes"] != 144 * pending["triangles"] or pending["bvh_bytes"] % 32:
                raise ValueError("unexpected packed record size")
            if pending["pipeline_hit"] > 1 or sum(pending[k] for k in ("pack_us", "pipeline_us", "init_us")) > pending["setup_us"]:
                raise ValueError("inconsistent setup counters")
        elif line.startswith("solidcraft.video frames="):
            clip = fields(line, CLIP)
        else:
            frame = fields(line, FRAME)
            if pending is None or frame["output"] != len(rows) or (rows and frame["frame"] <= rows[-1]["frame"]):
                raise ValueError("unmatched or out-of-order frame")
            rows.append({**frame, **pending})
            pending = None
    if pending is not None or not rows or clip is None or clip["frames"] != len(rows):
        raise ValueError("incomplete export")
    if abs(sum(r["render_us"] for r in rows) - clip["render_us"]) > (len(rows) + 1) // 2:
        raise ValueError("render times disagree")
    return rows


if __name__ == "__main__":
    rows = read(sys.stdin)
    writer = csv.DictWriter(sys.stdout, fieldnames=rows[0].keys())
    writer.writeheader()
    writer.writerows(rows)
