"""Compare two trusted, full-study Penumbra MP4 exports on the CPU."""
import argparse
from contextlib import contextmanager
from fractions import Fraction
import hashlib
import json
from pathlib import Path
import struct
import subprocess
import sys


class InvalidClip(ValueError):
    """An error safe to report without local paths or scene contents."""


def require(condition, reason):
    if not condition:
        raise InvalidClip(reason)


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def study_hash(path, frames):
    require(path.stat().st_size <= 4_000_000, "oversized study")
    data = json.loads(path.read_bytes())
    study, = data["studies"]
    require(isinstance(study["keys"], list) and isinstance(study["name"], str), "expected motion.list JSON")
    require(type(study["steps"]) is int and study["steps"] == frames, "study length mismatch")
    normalized = json.dumps(data, sort_keys=True, separators=(",", ":"), allow_nan=False)
    return hashlib.sha256(normalized.encode()).hexdigest()


def validate(meta, width, height, frames, fps):
    stream, = meta["streams"]
    require((stream["codec_name"], stream["pix_fmt"]) == ("h264", "yuv420p"), "expected H.264 yuv420p")
    require((stream["width"], stream["height"]) == (width, height), "unexpected dimensions")
    require(int(stream["nb_frames"]) == frames == len(meta["frames"]), "unexpected frame count")
    require(Fraction(stream["avg_frame_rate"]) == Fraction(stream["r_frame_rate"]) == fps, "unexpected FPS")
    tick = Fraction(stream["time_base"])
    require(all(frame["pts"] * tick * fps == i for i, frame in enumerate(meta["frames"])), "irregular frame times")


def probe(path, width, height, frames, fps):
    fields = "stream=codec_name,pix_fmt,width,height,r_frame_rate,avg_frame_rate,nb_frames,time_base:frame=pts"
    raw = subprocess.check_output([
        "ffprobe", "-v", "error", "-f", "mov", "-protocol_whitelist", "file",
        "-threads", "1", "-select_streams", "v", "-show_entries", fields,
        "-of", "json", str(path.resolve(strict=True)),
    ], stderr=subprocess.DEVNULL)
    validate(json.loads(raw), width, height, frames, fps)


@contextmanager
def decode(path):
    cmd = ["ffmpeg", "-nostdin", "-v", "error", "-xerror", "-hwaccel", "none",
           "-threads", "1", "-filter_threads", "1", "-f", "mov", "-protocol_whitelist", "file",
           "-i", str(path.resolve(strict=True)), "-map", "0:v:0", "-fps_mode", "passthrough",
           "-pix_fmt", "rgb24", "-threads", "1", "-f", "rawvideo", "pipe:1"]
    with subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as proc:
        try:
            yield proc.stdout
            require(proc.wait() == 0, "decoder failed")
        finally:
            if proc.poll() is None:
                proc.kill()


def delta(a, b):
    if a == b:
        return 0, 0
    count = peak = 0
    for x, y in zip(struct.iter_unpack("BBB", a), struct.iter_unpack("BBB", b), strict=True):
        if x != y:
            count += 1
            peak = max(peak, abs(x[0]-y[0]), abs(x[1]-y[1]), abs(x[2]-y[2]))
    return count, peak


def compare_frames(a, b, size, frames):
    rows = []
    seen = (set(), set())
    for i in range(frames):
        left, right = a.read(size), b.read(size)
        require(len(left) == len(right) == size, f"truncated frame {i}")
        hashes = [hashlib.sha256(frame).hexdigest() for frame in (left, right)]
        for label, history, sha in zip(("baseline", "probe"), seen, hashes):
            require(sha not in history, f"repeated {label} frame {i}")
            history.add(sha)
        changed, peak = delta(left, right)
        rows.append(dict(index=i, baseline_rgb24_sha256=hashes[0], probe_rgb24_sha256=hashes[1],
                         changed_pixels=changed, max_channel_error=peak))
    require(not a.read(1) and not b.read(1), "extra decoded data")
    return rows


def compare(args):
    w, h, n, fps = args.width, args.height, args.frames, args.fps
    require(0 < w <= 8192 and 0 < h <= 8192 and 2 <= n <= 3600 and fps > 0, "invalid dimensions or timing")
    paths = (args.baseline, args.probe)
    require(not paths[0].samefile(paths[1]), "two independent exports required")
    sidecars = (args.baseline_study, args.probe_study)
    studies = [study_hash(p, n) for p in sidecars]
    require(studies[0] == studies[1], "different motion studies")
    before = [digest(p) for p in paths]
    for path in paths:
        probe(path, w, h, n, fps)
    with decode(paths[0]) as a, decode(paths[1]) as b:
        rows = compare_frames(a, b, 3*w*h, n)
    require(before == [digest(p) for p in paths], "clip changed during comparison")
    require(studies == [study_hash(p, n) for p in sidecars], "study changed during comparison")
    changed = [r["index"] for r in rows if r["changed_pixels"]]
    return dict(width=w, height=h, fps=str(fps), frames=n, study_sha256=studies[0],
                baseline_mp4_sha256=before[0], probe_mp4_sha256=before[1],
                exact=not changed, different_frames=changed, per_frame=rows,
                changed_pixels=sum(r["changed_pixels"] for r in rows),
                max_channel_error=max(r["max_channel_error"] for r in rows))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("baseline", "probe", "baseline-study", "probe-study"):
        parser.add_argument("--"+key, type=Path, required=True)
    for key in ("width", "height", "frames"):
        parser.add_argument("--"+key, type=int, required=True)
    parser.add_argument("--fps", type=Fraction, default=Fraction(24))
    args = parser.parse_args()
    try:
        report = compare(args)
    except (OSError, KeyError, TypeError, ArithmeticError, ValueError, subprocess.SubprocessError) as error:
        # Keep filenames, study content and decoder diagnostics out of reports.
        message = str(error) if isinstance(error, InvalidClip) else "invalid input or decoder failure"
        print(json.dumps(dict(error=message)), file=sys.stderr)
        return 2
    print(json.dumps(report, indent=2))
    return 0 if report["exact"] else 1


if __name__ == "__main__":
    sys.exit(main())
