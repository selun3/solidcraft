"""Build the two isolated Final test entry points without running them.

python3 -B build_final.py --source CHECKOUT --out NEW_DIRECTORY --jobs 4

Use a trusted, clean Git checkout. Hold the project's build lock when
sharing a target directory. Cargo runs offline and locked, separately for
each app, so feature unification across apps cannot change either control.
The output contains the test CLI (probe), its normal control (standard),
the desktop test app (native/desktop/solidcraft), logs and SHA-256 receipts.
Keep the directory private. Cargo logs contain local paths. Never install
the test binaries. Device opt-in stays entirely inside the Rust fixtures.
"""
import argparse
import hashlib
import json
import mmap
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys


def revision(source):
    def git(*args):
        return subprocess.check_output(["git", *args], cwd=source, text=True).strip()

    if Path(git("rev-parse", "--show-toplevel")).resolve() != source:
        raise ValueError("--source must be the root of the SolidCraft checkout")
    if git("status", "--porcelain", "--untracked-files=no"):
        raise ValueError("the checkout has staged or unstaged changes")
    return git("rev-parse", "HEAD"), git("rev-parse", "HEAD^{tree}")


def shader_sources(source):
    """Use the selected checkout, which may differ from this script's tree."""
    folder = source / "crates/gpu/src/wavefront"
    composer = (folder / "rt_shader.rs").read_text(encoding="utf-8")
    names = {"wavefront.wgsl", "aging_wavefront.wgsl", "rt_query.wgsl"}
    names.update(re.findall(r'include_str!\s*\(\s*"(rt_\w+\.wgsl)"', composer))
    shaders = {}
    for name in sorted(names):
        data = (folder / name).read_bytes()
        if not data.strip():
            raise ValueError(f"empty shader: {name}")
        shaders[name] = data
    return shaders


def verify_shaders(products, shaders):
    """A Cargo path or a fresh link can still point to stale GPU code."""
    hashes = {name: hashlib.sha256(data).hexdigest() for name, data in shaders.items()}
    for binary in products:
        with binary.open("rb") as stream, mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as image:
            for name, data in shaders.items():
                if image.find(data) < 0:
                    raise ValueError(f"{binary} lacks the complete {name} (SHA-256 {hashes[name]}). "
                                     "Discard this build and use a separate --target-dir")
            if "rt_leaves.wgsl" not in shaders and image.find(b"fn rt_leaf_stack(") >= 0:
                raise ValueError(f"{binary} unexpectedly contains the leaf-query variant")
    return hashes


def unique(paths, name):
    if len(paths) != 1:
        raise ValueError(f"expected exactly one {name} in Cargo output, found {len(paths)}")
    return next(iter(paths))


def artifacts(log, package):
    """Use only the current Cargo run, never a glob over cached rlibs."""
    binaries, native = set(), set()
    libs = {name: set() for name in (package.replace("-", "_"), "solidcraft_gpu", "wgpu")}
    with log.open(encoding="utf-8") as lines:
        for line in lines:
            msg = json.loads(line)
            if msg["reason"] == "build-script-executed":
                native.update(msg["linked_paths"])
            if msg["reason"] != "compiler-artifact":
                continue
            name = msg["target"]["name"]
            if name == package and msg.get("executable"):
                binaries.add(Path(msg["executable"]))
            if name in libs:
                libs[name].update(Path(f) for f in msg["filenames"] if f.endswith(".rlib"))
    binary = unique(binaries, package)
    deps = binary.parent / "deps"
    flags = ["-L", f"dependency={deps}"]
    for name, candidates in libs.items():
        path = unique({p for p in candidates if p.parent == deps}, f"{name} target rlib")
        if not path.is_file():
            raise ValueError(f"missing Cargo artifact for {name}")
        flags.extend(["--extern", f"{name}={path}"])
    for path in sorted(native):
        flags.extend(["-L", path])
    return binary, flags


def execute(command, source, env, log, *, messages=None):
    with log.open("xb") as errors:
        if messages:
            with messages.open("xb") as output:
                result = subprocess.run(command, cwd=source, env=env, stdout=output, stderr=errors)
        else:
            result = subprocess.run(command, cwd=source, env=env, stdout=errors, stderr=errors)
    if result.returncode:
        raise RuntimeError(f"{command[0]} exited with {result.returncode}. See {log}")


def build(args, env, mode):
    source, out = args.source, args.out
    package = "solidcraft-cli" if mode == "cli" else "solidcraft"
    fixture = source / "docs" / "penumbra-rt-query" / "tests" / f"final_{mode}.rs"
    if not fixture.is_file() or not (fixture.parent / "test_device.rs").is_file():
        raise ValueError(f"missing {mode} fixture or test_device.rs in {fixture.parent}")
    subprocess.run(["git", "ls-files", "--error-unmatch", "--", str(fixture), str(fixture.parent / "test_device.rs")],
                   cwd=source, stdout=subprocess.DEVNULL, check=True)
    print(f"Building {mode} from the selected checkout", flush=True)
    cargo = [env.get("CARGO", "cargo"), "build", "--offline", "--locked", "--profile", "ci",
             "-p", package, "--bin", package, "--message-format=json-render-diagnostics"]
    target = ["--target", args.target] if args.target else []
    if args.jobs is not None:
        cargo.extend(["--jobs", str(args.jobs)])
    messages = out / f"{mode}.jsonl"
    execute(cargo + target, source, env, out / f"{mode}.build.log", messages=messages)
    binary, flags = artifacts(messages, package)
    test = out / ("probe" if mode == "cli" else "native/desktop/solidcraft")
    test = test.with_suffix(binary.suffix)
    test.parent.mkdir(parents=True, exist_ok=True)
    rustc = [env.get("RUSTC", "rustc"), "--cfg", "test", "--edition=2024",
             "-Copt-level=1", "-Cdebug-assertions=no", "-Coverflow-checks=yes"]
    if args.target:
        linker = env.get("CARGO_TARGET_" + args.target.replace("-", "_").upper() + "_LINKER")
        if linker:
            rustc.append(f"-Clinker={linker}")
    execute([*rustc, *target, *flags, str(fixture), "-o", str(test)], source, env, out / f"{mode}.link.log")
    products = [test]
    if mode == "cli":
        control = (out / "standard").with_suffix(binary.suffix)
        shutil.copy2(binary, control)
        products.append(control)
    return products


def checksum(path):
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--source", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True, help="new directory, outside the installed application")
    parser.add_argument("--only", choices=["cli", "desktop", "both"], default="both")
    parser.add_argument("--jobs", type=int)
    parser.add_argument("--target-dir", type=Path, help="override CARGO_TARGET_DIR for these builds only")
    parser.add_argument("--target", default=os.environ.get("CARGO_BUILD_TARGET"), help="Rust target triple for Cargo and rustc")
    parser.add_argument("--toolchain", help="rustup toolchain override for Cargo and rustc, otherwise use the checkout default")
    args = parser.parse_args()
    if args.jobs is not None and args.jobs < 1:
        parser.error("--jobs must be positive")
    args.source = args.source.resolve(strict=True)
    args.out = args.out.resolve()
    env = os.environ.copy()
    if args.toolchain:
        env["RUSTUP_TOOLCHAIN"] = args.toolchain.removeprefix("+")
    if args.target_dir:
        env["CARGO_TARGET_DIR"] = str(args.target_dir.resolve())
    elif env.get("CARGO_TARGET_DIR"):
        env["CARGO_TARGET_DIR"] = str(Path(env["CARGO_TARGET_DIR"]).resolve())
    head, tree = revision(args.source)
    shaders = shader_sources(args.source)
    args.out.mkdir(mode=0o700, parents=True, exist_ok=False)
    products = [args.out / "head", args.out / "tree"]
    for path, value in zip(products, (head, tree)):
        path.write_text(value + "\n", encoding="ascii")
    for mode in (["cli", "desktop"] if args.only == "both" else [args.only]):
        binaries = build(args, env, mode)
        hashes = verify_shaders(binaries, shaders)
        products.extend(binaries)
        if revision(args.source) != (head, tree):
            raise RuntimeError("source changed during build. Discard these outputs")
    manifest = args.out / "shaders.json"
    manifest.write_text(json.dumps(hashes, indent=2, sort_keys=True) + "\n", encoding="ascii")
    products.append(manifest)
    receipt = args.out / "build.sha"
    lines = [f"{checksum(path)}  {path.relative_to(args.out).as_posix()}\n" for path in products]
    receipt.write_text("".join(lines), encoding="ascii")
    print(f"Verify with sha256sum -c build.sha in {args.out}")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, RuntimeError, subprocess.CalledProcessError) as error:
        sys.exit(f"build_final: {error}")
