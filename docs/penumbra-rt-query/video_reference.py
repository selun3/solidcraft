"""Measure two trusted Penumbra MP4 exports against a higher-spp reference."""
import argparse
from array import array
from contextlib import ExitStack
from fractions import Fraction
import hashlib
import json
import math
from pathlib import Path
import subprocess
import sys

from compare_video import InvalidClip, decode, digest, probe, require, study_hash


class Error:
    """Pool integer channel errors before taking the square root."""

    def __init__(self):
        self.count = self.absolute = self.squared = 0

    @staticmethod
    def metrics(count, absolute, squared):
        return dict(channels=count, mae=absolute/count, rms=math.sqrt(squared/count))

    def add(self, values):
        count = absolute = squared = 0
        for value in values:
            count += 1
            absolute += abs(value)
            squared += value * value
        self.count += count
        self.absolute += absolute
        self.squared += squared
        return self.metrics(count, absolute, squared)

    def report(self):
        return self.metrics(self.count, self.absolute, self.squared)


def measure(streams, width, height, frames):
    stride = width * 3
    size = stride * height
    seen = {key: set() for key in streams}
    previous = {}
    totals = {arm: {k: Error() for k in ("spatial", "temporal", "horizontal")} for arm in ("a", "b")}
    rows = []
    for index in range(frames):
        images = {key: stream.read(size) for key, stream in streams.items()}
        identities = {}
        for key, data in images.items():
            require(len(data) == size, f"truncated {key} frame {index}")
            sha = hashlib.sha256(data).hexdigest()
            require(sha not in seen[key], f"repeated {key} frame {index}")
            seen[key].add(sha)
            identities[key] = sha
        row = dict(index=index, rgb24_sha256=identities)
        for arm, scores in totals.items():
            residual = array("h", (x-y for x, y in zip(images[arm], images["ref"], strict=True)))
            # Exclude row boundaries and compare like channels of adjacent pixels.
            horizontal = (residual[i]-residual[i-3] for start in range(0, size, stride)
                          for i in range(start+3, start+stride))
            row[arm] = dict(spatial=scores["spatial"].add(residual),
                            horizontal=scores["horizontal"].add(horizontal))
            if index:
                row[arm]["temporal"] = scores["temporal"].add(
                    x-y for x, y in zip(residual, previous[arm], strict=True))
            previous[arm] = residual
        rows.append(row)
    require(all(not stream.read(1) for stream in streams.values()), "extra decoded data")
    pooled = {arm: {k: v.report() for k, v in scores.items()} for arm, scores in totals.items()}
    return dict(pooled=pooled, per_frame=rows)


def compare(args):
    w, h, n, fps = args.width, args.height, args.frames, args.fps
    require(2 <= w <= 8192 and 2 <= h <= 8192 and w % 2 == h % 2 == 0
            and 2 <= n <= 3600 and fps > 0, "invalid dimensions or timing")
    require(0 < args.spp < args.ref_spp <= 65536, "higher reference sample count required")
    require(0 <= args.seed < 2**32 and 0 <= args.ref_seed < 2**32 and args.seed != args.ref_seed,
            "distinct unsigned 32-bit seeds required")
    paths = dict(a=args.a, b=args.b, ref=args.ref)
    sidecars = (args.a_study, args.b_study, args.ref_study)
    study = study_hash(sidecars[0], n)
    require(all(study_hash(p, n) == study for p in sidecars[1:]), "different motion studies")
    require(not any(a.samefile(b) for a, b in ((args.a, args.b), (args.a, args.ref), (args.b, args.ref))),
            "three separate exports required")
    hashes = {key: digest(path) for key, path in paths.items()}
    require(hashes["ref"] not in (hashes["a"], hashes["b"]), "duplicate reference file")
    for path in paths.values():
        probe(path, w, h, n, fps)
    with ExitStack() as stack:
        streams = {key: stack.enter_context(decode(path)) for key, path in paths.items()}
        report = measure(streams, w, h, n)
    require(all(hashes[key] == digest(path) for key, path in paths.items()), "clip changed during comparison")
    require(all(study_hash(p, n) == study for p in sidecars), "study changed during comparison")
    declared = dict(spp=args.spp, seed=args.seed, ref_spp=args.ref_spp, ref_seed=args.ref_seed)
    return dict(width=w, height=h, fps=str(fps), frames=n, transitions=n-1, declared=declared,
                study_sha256=study, mp4_sha256=hashes, **report)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("a", "b", "ref", "a-study", "b-study", "ref-study"):
        parser.add_argument("--"+key, type=Path, required=True)
    for key in ("width", "height", "frames", "spp", "ref-spp", "seed", "ref-seed"):
        parser.add_argument("--"+key, type=int, required=True)
    parser.add_argument("--fps", type=Fraction, default=Fraction(24))
    try:
        report = compare(parser.parse_args())
    except (OSError, KeyError, TypeError, ArithmeticError, ValueError, subprocess.SubprocessError) as error:
        message = str(error) if isinstance(error, InvalidClip) else "invalid input or decoder failure"
        print(json.dumps(dict(error=message)), file=sys.stderr)
        return 2
    print(json.dumps(report, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
