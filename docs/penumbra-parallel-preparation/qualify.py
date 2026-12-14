"""Compile the actual CPU builder/packer and runtime route, not a rewritten model.

Run from anywhere with Python 3, Rust 1.99.1 and cached Rayon dependencies.
No GPU, engine, private scene, installation or persistent build lane required.
"""
import argparse
import json
from pathlib import Path
import re
import subprocess
import tempfile

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--bench", action="store_true", help="also run all ignored CPU benchmarks")
args = parser.parse_args()
root = Path(__file__).resolve().parents[2]
wavefront = root / "crates/gpu/src/wavefront"
core = (wavefront / "core.rs").read_text()
start = core.index("#[derive(Clone, Copy)]\npub(super) struct Triangle")
end = core.index("const LAYOUT_TRIANGLES")
abi = (wavefront / "geometry_admission.rs").read_text()
constants = [
    re.search(r"pub\(super\) const " + name + r": u64 = \d+;", abi).group()
    for name in ("NODE_BYTES", "TRIANGLE_BYTES")
]
with tempfile.TemporaryDirectory(prefix="penumbra-preparation-") as directory:
    work = Path(directory)
    (work / "src").mkdir()
    (work / "Cargo.toml").write_text(
        '[package]\nname = "penumbra-preparation-qualification"\n'
        'version = "0.1.0"\nedition = "2024"\n'
        '[dependencies]\nrayon = "=1.12.0"\n'
    )
    (work / "src/lib.rs").write_text(
        '#![allow(dead_code)]\nmod core {\n'
        'type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;\n'
        'type V3 = [f32; 3];\n' + '\n'.join(constants) + '\n'
        + core[start:end] + '\n#[path = '
        + json.dumps(str(wavefront / "parallel_layout.rs"))
        + ']\nmod parallel_layout;\n#[path = '
        + json.dumps(str(wavefront / "threaded_bvh.rs"))
        + ']\nmod threaded_bvh;\n}\n'
    )
    command = ["cargo", "+1.99.1", "test", "--offline", "--release", "-j", "2", "--lib"]
    subprocess.run(command + ["--", "--test-threads=1"], cwd=work, check=True)
    if args.bench:
        for name in ("benchmark_parallel_layout", "benchmark_parallel_packing", "benchmark_runtime_preparation"):
            subprocess.run(command + [name, "--", "--ignored", "--nocapture", "--test-threads=1"], cwd=work, check=True)
