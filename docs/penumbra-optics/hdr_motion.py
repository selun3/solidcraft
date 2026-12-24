"""Measure primary diffuse HDR and panel selection on a moving matte fixture.

Run python hdr_motion.py CLI NEW_DIRECTORY under your GPU reservation.
Requires the studio split and panel diagnostics, NumPy and Pillow. The full
17-pose run creates 51 documents and runs 153 serial Penumbra Final renders.
Use --frames 3 for a smoke test or --hdr PATH for another trusted linear
sRGB Radiance map. Outputs stay in NEW_DIRECTORY. B denotes both proposals.
Use --video to disable still denoising before encoding. Set --seed and
--reference-seed to distinct unsigned 32-bit values for independent trials.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess

from compare_motion import compare
from motion_quality import read

HERE = Path(__file__).resolve().parent
DEFAULT = HERE.parents[1] / "assets/render/starter/environments/exports/showroom-ribbons.hdr"
MODES = {"A": "0", "B": "1", "split": "split", "panels": "panels", "R": "0"}


def render(cli, root, tag, arm, digest, denoise, seed):
    stem = root / arm / tag
    env = dict(os.environ, PENUMBRA_BENCH_DIAGNOSTICS="1",
               SOLIDCRAFT_EXPERIMENTAL_STUDIO_STRATA=MODES[arm])
    proc = subprocess.run(
        [cli, "render", tag + ".sc", "--setup", "Optics | Penumbra",
         "--out", stem.with_suffix(".png"), "--timeout", "150"],
        cwd=root, env=env, capture_output=True, timeout=180)
    stem.with_suffix(".log").write_bytes(proc.stderr)
    stem.with_suffix(".out").write_bytes(proc.stdout)
    proc.check_returncode()
    config, _, _ = read(stem, int(tag.rsplit("-", 1)[1]))
    if config[1]["seed"] != seed:
        raise ValueError(f"{stem}: unexpected seed")
    if config[1]["denoise"] is not denoise:
        raise ValueError(f"{stem}: unexpected denoise setting")
    routes = {line for line in proc.stderr.splitlines() if line.startswith(b"PERF_ROUTE,studio_")}
    expected = set() if arm in ("A", "R") else {
        b"PERF_ROUTE,studio_" + ("strata" if arm == "B" else arm).encode()}
    hdr = json.loads(proc.stdout)["preflight"]["environment"]
    if (routes != expected or hdr["kind"] != "radiance_hdr"
            or hdr["source_sha256"] != digest or hdr["intensity"] != .45
            or hdr["rotation_rad"] != .3):
        raise ValueError(f"{stem}: unexpected renderer route or HDR receipt")


def run(cli, root, hdr, count, *, denoise=True, seed=6517, reference_seed=28411):
    if not (0 <= seed < 2**32 and 0 <= reference_seed < 2**32 and seed != reference_seed):
        raise ValueError("use distinct unsigned 32-bit seeds")
    if not 2 <= count <= 17:
        raise ValueError("use 2 to 17 camera poses")
    root.mkdir()
    for arm in MODES:
        (root / arm).mkdir()
    commands = json.loads((HERE / "matte-hdr.json").read_text())
    params = commands["commands"][3]["params"]
    local = root / "input.hdr"
    shutil.copyfile(hdr, local)
    digest = hashlib.sha256(local.read_bytes()).hexdigest()
    if hdr == DEFAULT and digest != params["expected_sha256"]:
        raise ValueError("starter map changed")
    params.update(path=local.name, expected_sha256=digest)
    setup = params["set"]
    for step in range(count):
        setup["camera"]["yaw"] = .34 + (step - count // 2) * .006
        for spp in (16, 64, 256):
            setup["job"]["options"].update(samples=spp, denoise=denoise,
                                           seed=reference_seed if spp == 256 else seed)
            tag = f"matte-{step}-{spp}"
            (root / "cmd.json").write_text(json.dumps(commands))
            subprocess.run([cli, "run", "cmd.json", "--param-check", "strict", "--quiet",
                            "--save", tag + ".sc"], cwd=root, check=True, timeout=90)
            arms = ["A", "B", "panels", "split"]
            if step % 2:
                arms.reverse()
            for arm in (["R"] if spp == 256 else arms):
                render(cli, root, tag, arm, digest, denoise, reference_seed if spp == 256 else seed)
    report = {}
    for mode in ("B", "panels", "split"):
        scores = compare(root, "matte", count, candidate=mode)
        if all((root / mode / png.name).read_bytes() == png.read_bytes()
               for png in (root / "A").glob("*.png")):
            raise ValueError(f"{mode}: no visible output change across the sweep")
        report[mode] = scores
    (root / "scores.json").write_text(json.dumps(report, indent=2, allow_nan=False))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli", type=Path)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--hdr", type=Path, default=DEFAULT)
    parser.add_argument("--frames", type=int, default=17)
    parser.add_argument("--video", action="store_true", help="disable still denoising as in the MP4 renderer")
    parser.add_argument("--seed", type=int, default=6517)
    parser.add_argument("--reference-seed", type=int, default=28411)
    args = parser.parse_args()
    run(args.cli.resolve(), args.directory.resolve(), args.hdr.resolve(), args.frames, denoise=not args.video,
        seed=args.seed, reference_seed=args.reference_seed)
