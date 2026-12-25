"""Generate and compare five Final views of a moving glass silhouette."""
import argparse
import hashlib
import json
import math
from pathlib import Path
import sys

from silhouette import CASES, SHOT, scene, write


# Pin the study itself so a reordered or edited input cannot pass by
# producing identical images on both arms.
STUDIES = (
    "efd3a8235723e9dda634f3c8e95b69e22670a2270566bc5a6d170128036075e1",
    "20e07283bfffe84300d4da2ed8206002845b25f63c343dc052992167a1c40142",
    "cbb06575536bd011b2d9b4c900c5d4fba8242954e372ad21d5d20ede9d756817",
    "1329d1cf2a1deaab8ad1de5d0a041fff49744794bb70bf260d4fea15358b5a8b",
    "412d12da57378e0b8bb05b00fbb4fb7ab295e8af7e715990f6fe099425113fd8",
)


def require(ok, why):
    if not ok:
        raise ValueError(why)


def generate(directory):
    directory.mkdir(mode=0o700)
    for i, expected in enumerate(STUDIES):
        name = "backstop-far"
        doc = scene(name, *CASES[name])
        shot = doc["render"]["setups"][SHOT]
        camera = shot["camera"]
        pixel = 2 * camera["distance"] * math.tan(camera["fov"]/2) / shot["width"]
        camera["target"][0] += (i-2) * 0.25 * pixel
        digest = write(directory / f"step{i}.sc", doc)
        require(digest == expected, f"step{i} input changed")


def difference(values):
    require(len(values) % 4 == 0 and values, "expected RGBA pixels")
    return dict(pixels=sum(any(values[i:i+4]) for i in range(0, len(values), 4)),
                peak=max(map(abs, values)))


def measure(pairs):
    """Signed errors first. A sign reversal can span 510 channel levels."""
    frames, transitions = [], []
    previous = None
    for reference, probe in pairs:
        error = [b-a for a, b in zip(reference, probe, strict=True)]
        frames.append(difference(error))
        if previous is not None:
            transitions.append(difference([now-old for now, old in zip(error, previous, strict=True)]))
        previous = error
    require(len(frames) == len(STUDIES), "expected five pairs")
    return dict(frames=frames, transitions=transitions)


def pixels(path):
    from PIL import Image
    with Image.open(path, formats=["PNG"]) as image:
        require(image.size == (96, 96) and image.mode in ("RGB", "RGBA"), "unexpected PNG format")
        return image.convert("RGBA").tobytes()


def check_contrast(rgba):
    # The front surface absorbs red. The exposed rear surface absorbs blue.
    def blue_minus_red(columns):
        offsets = (4*(96*y+x) for y in range(96) for x in columns)
        return sum(rgba[i+2]-rgba[i] for i in offsets)

    require(blue_minus_red(range(5)) > 0 > blue_minus_red(range(91, 96)),
            "missing foreground or exposed rear glass")


def read_pair(directory, index):
    meta = json.loads((directory / "inputs.json").read_bytes())
    require(meta["setup"] == SHOT and meta["sha256"]["scene"] == STUDIES[index], "wrong input or shot")
    require(meta.get("traversal", "triangle") == "triangle" and meta["cold_order"] == "AB"
            and meta["measured_order"] == "ABBABAAB", "unexpected benchmark protocol")
    rows = [json.loads(line) for line in (directory / "runs.jsonl").read_text().splitlines()]
    require(2 <= len(rows) <= 10, "missing cold pair or extra runs")
    # Keep failed cold pairs diagnosable. benchmark_final stops on its first
    # unequal PNG, so an incomplete series must never qualify as a success.
    order = meta["cold_order"] + meta["measured_order"]
    exact = len(rows) == len(order) and (directory / "summary.json").is_file()
    if exact:
        summary = json.loads((directory / "summary.json").read_bytes())
        require(all(summary[k] == meta[k] for k in ("sha256", "shader_sha256", "setup", "measured_order"))
                and summary["png_sha256"] == rows[0]["png_sha256"], "summary mismatch")
    images = []
    for j, row in enumerate(rows):
        arm = order[j]
        phase = "cold" if j < 2 else "measured"
        require((row["index"], row["phase"], row["arm"]) == (j, phase, arm), "unexpected run order")
        require(isinstance(row["rt"], list) and bool(row["rt"]) == (arm == "B")
                and all(event["triangles"] > 0 for event in row["rt"]), "unexpected RT route")
        path = directory / f"{j:03}-{phase}-{arm}.png"
        digest = hashlib.sha256(path.read_bytes()).hexdigest()
        require(row["png_sha256"] == digest, "PNG digest mismatch")
        exact = exact and digest == rows[0]["png_sha256"] and row["exact"] is True
        if j < 2:
            images.append(pixels(path))
    check_contrast(images[0])
    return (meta["sha256"]["A"], meta["sha256"]["B"], meta["shader_sha256"]), images, exact


def compare(directory):
    data = [read_pair(directory / f"step{i}", i) for i in range(len(STUDIES))]
    require(all(pins == data[0][0] for pins, _, _ in data), "binary or shader changed")
    require(len({pair[0] for _, pair, _ in data}) == len(data), "static or repeated reference")
    metrics = measure(pair for _, pair, _ in data)
    equal = all(row["pixels"] == 0 for group in metrics.values() for row in group)
    return dict(**metrics, complete_and_exact=equal and all(ok for _, _, ok in data))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["generate", "compare"])
    parser.add_argument("directory", type=Path)
    args = parser.parse_args()
    if args.action == "generate":
        generate(args.directory)
        for i, digest in enumerate(STUDIES):
            print(f"{digest}  step{i}.sc")
    else:
        report = compare(args.directory)
        print(json.dumps(report, indent=2))
        require(report["complete_and_exact"], "incomplete run or PNG drift")


if __name__ == "__main__":
    try:
        main()
    except ImportError:
        sys.exit("PNG comparison requires Pillow")
    except (OSError, KeyError, TypeError, ValueError) as error:
        sys.exit(str(error) if type(error) is ValueError else "invalid or incomplete pan receipts")
