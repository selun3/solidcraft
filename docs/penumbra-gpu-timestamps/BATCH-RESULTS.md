# Tiled Final on Radeon RX 9070 XT

Keep the default of one sample per batch. With deferred reads enabled,
four samples reduced mean opaque frame time by 5.8%, but the glass scene
went from 3.37 to 12.85 ms at the 95th percentile per batch. The glass
frame means varied substantially between runs of the same configuration.
This short capture cannot establish a throughput win or a cancellation bound.

## Paired observations

Revision `373e4c9d6493063e4c9379ef194a74a545145444`, RADV GFX1201, one
device and one serial queue. The [probe](batch_probe.rs) creates a base and
nine alternating diffuse and reflective stripes, then adds two transmitting
panes in the second scene. Each process opens one tiled Final ImageHost.
It renders two camera positions per scene, opaque first, at 1920 × 540,
12 tiles, 8 spp, depth 8, seed 37 and scale 1. Frame time includes request
construction, preparation, submission, completion and retrieval of the encoded
frame. It excludes host creation, scene construction and file writes.

After two warm-ups the same binary ran timing off, on, on, off with read
mode 1 and one sample per batch. Opaque frame means were 131.21 ms off and
127.60 ms on. Glass means were 193.27 ms off and 185.66 ms on. No overhead
was apparent in this small sample. Do not interpret the lower means as a
speedup from logging.

Each read mode then ran 1, 2, 4, 4, 2, 1 samples per batch with timing
enabled and device queries disabled. Times below are milliseconds. Each
mean covers four frames from two processes. Percentiles use nearest rank
over pooled batch wall intervals, including both deferred and ordinary
batches, with 384, 192 or 96 intervals per scene for sizes 1, 2 or 4.

| Read | Samples | Opaque frame mean | Glass frame mean | Opaque batch p95 | Glass batch p95 | Glass batch max |
|---:|---:|---:|---:|---:|---:|---:|
| 0 | 1 | 128.92 | 190.72 | 1.71 | 2.92 | 3.48 |
| 0 | 2 | 126.76 | 187.23 | 3.45 | 5.35 | 6.35 |
| 0 | 4 | 124.25 | 183.50 | 6.79 | 10.67 | 12.47 |
| 1 | 1 | 128.91 | 208.26 | 1.96 | 3.37 | 4.32 |
| 1 | 2 | 126.52 | 180.22 | 3.79 | 5.41 | 6.01 |
| 1 | 4 | 121.42 | 201.08 | 6.87 | 12.85 | 15.85 |

A separate single process with GPU timestamps, read mode 1 and batch size 1
reported p95 GPU spans of 1.55 ms opaque and 2.71 ms glass. These spans can
overlap host activity. See [field definitions](BATCH-TIMING.md).

All 76 jobs completed through the wavefront executor. Across 19 processes
each view matched its warm-up PNG and linear EXR byte for byte. All four
reference RGBA arrays were finite. The coverage check accepted 4,224 batch
records, with no records from disabled arms. See [individual frame times](batch-frames.csv)
and [reference hashes](batch-images.sha256). Parity only tests repeatability
at these settings. The two camera positions share a process and the scenes
run in fixed order. Higher-sample convergence, long exports and interactive
click-to-acknowledgement and terminal latency remain untested.

## Repeat the capture

Use a clean disposable checkout on a single idle GPU under the local
exclusive build and GPU locks. The measured probe used Rust 1.99.1 with
the workspace CI profile settings and matching cached dependencies linked
directly with rustc. The following Cargo equivalent uses a temporary example
in the checkout. The probe creates each output directory and refuses to
reuse it. Allow space for 76 PNG and EXR pairs. Use a fresh output root.

```bash
set -euo pipefail
docs="$PWD/docs/penumbra-gpu-timestamps"
example=crates/gpu/examples/batch_probe.rs
test ! -e "$example"
cp "$docs/batch_probe.rs" "$example"
cargo build --locked --profile ci -p solidcraft-gpu --example batch_probe
probe="$(realpath "${CARGO_TARGET_DIR:-target}/ci/examples/batch_probe")"
cd "$(mktemp -d)"
pwd
export RAYON_NUM_THREADS=4 PENUMBRA_BENCH_DIAGNOSTICS=1
export SOLIDCRAFT_EXPERIMENTAL_OVERLAP=1
unset SOLIDCRAFT_EXPERIMENTAL_LARGE_TILES PENUMBRA_SEQUENCE_MESH
trial() {
  local name=$1
  SOLIDCRAFT_EXPERIMENTAL_SAMPLE_BATCH=$2 SOLIDCRAFT_EXPERIMENTAL_TILE_READ=$3 \
    PENUMBRA_BATCH_TIMING=$4 SOLIDCRAFT_EXPERIMENTAL_GPU_TIMESTAMPS=$5 \
    timeout 100 "$probe" "$name" >"$name.stdout" 2>"$name.stderr"
  test "$(grep -c '^frame,' "$name.stdout")" = 4
  if [[ $4 == 1 ]]; then
    python3 "$docs/batch_timing.py" "$name.stderr" --frames 4 --tiles 12 --spp 8 >"$name.json"
    test "$(grep -c '^PERF_BATCH,' "$name.stderr")" = "$((384 / $2))"
  else
    test "$(grep -c '^PERF_BATCH,' "$name.stderr")" = 0
  fi
  (cd "$name" && sha256sum *.png *.exr) >"$name.sha"
  cmp warm0.sha "$name.sha"
}
trial warm0 1 1 0 0
trial warm1 1 1 1 0
trial off1 1 1 0 0
trial on1 1 1 1 0
trial on2 1 1 1 0
trial off2 1 1 0 0
for read_mode in 0 1; do
  n=0
  for size in 1 2 4 4 2 1; do
    n=$((n+1))
    trial "read$read_mode-$n" "$size" "$read_mode" 1 0
  done
done
trial device 1 1 1 1
```

For each scene and condition average column six of the corresponding
`frame` rows in stdout (seconds). For batch p95 sort column 14 of
`PERF_BATCH` in stderr (nanoseconds) and select rank ceil(0.95 × count).
Frames 1 and 2 are opaque, 3 and 4 include glass. Compare hashes within
a run because drivers and build settings may differ between machines.
