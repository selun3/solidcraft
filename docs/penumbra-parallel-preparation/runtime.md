# Runtime opt-in and combined geometry-preparation qualification

## Status

Follow-up to the original isolated CPU qualification at commit
`28d0be3b73abcc5cfdd41447d03145c1a0337320`. The two candidates now run
through Penumbra's real native `core::pack` path. They are **off by default**.
No settings schema, UI, shader, material, render algorithm or GPU backend
has changed. This is a draft runtime experiment, not an installed build.

Activate only in an isolated qualification process:

    SOLIDCRAFT_EXPERIMENTAL_PARALLEL_PREPARATION=1 <existing native test executable>

Unset the variable, or use any value other than exactly `1`, for the
original route. The environment is read at preparation time and is never
mutated by the renderer. This is not a new saved render setting.

## Runtime design and fail-closed behavior

- `Run::new` uses `pack` directly or through `LayoutCache::pack`'s
  bypass. Cache-eligible captures remain on the existing small-scene
  cache path (cap 8,192 triangles). The same opt-in reaches other
  native `pack` callers without changing the existing GPU binding ABI.
- Select serial below 65,536 triangles; use 8,192 as the internal subtree
  parallelization threshold. These are conservative experiment values,
  not claimed universal optima.
- Lazily create one process-local dedicated Rayon pool with at most eight
  workers, bounded by available CPU parallelism. No global pool
  configuration or external dependency is added. Reuse it across jobs.
- A nonblocking process-local preparation lease permits one optimized
  pack at a time. Busy/poisoned lease, single available CPU, unsupported
  size or pool creation failure returns to serial without touching
  the input. This avoids stacking multiple eight-worker pools or
  blocking a concurrent job on the lease. It is not a system-wide CPU
  scheduler; coexistence with other compute workloads remains a gate.
- The median partition and node indexing remain identical. Exact node
  allocation is below the existing conservative 2N node envelope. The
  parallel serializer allocates the same final output length and uses
  disjoint initialized slices. Thread stack/allocator overhead and
  peak RSS still require whole-job measurement.
- After starting the optimized route, allocation/build errors propagate.
  Never retry on a capture that may already have been reordered. No
  additional retained geometry buffers or unbounded caches are added.
- Cancellation and progress boundaries are unchanged from the current
  serial preparation. The synchronous pack has no new cancellation
  polling. Native cancellation, pause, resource cleanup and error
  handling must be tested before promotion.

## CPU qualification, 2026-12-14

Run from the root of this branch:

    python3 docs/penumbra-parallel-preparation/qualify.py --bench

The harness compiles the actual extracted median builder, serializer,
runtime selector and candidate module using Rust 1.99.1 and Rayon 1.12.0
in release mode. It is an isolated source test, not the native GPU crate.
Four correctness tests passed, including the dedicated pool selection
and busy-lease fallback. The three explicitly invoked ignored benchmarks
all passed: 120 BVH, 32 pack-only and 32 combined runtime trials.
All compared geometry and tree buffers are byte-identical.
The combined benchmark warms the pool before timing and uses A/B/B/A,
the same capture in each arm, with input cloning and byte comparisons
outside the timer. Allocation, tree construction, tree serialization
and geometry packing are inside the timer. This is not a render time.

Host: Ryzen 9 9950X3D, 16 cores / 32 threads; eight-worker experiment.
Another native compilation was active, with memory pressure and swap.
These are preliminary stage measurements, not isolated whole-job
latency. Fixture 0 = random, fixture 1 = repeated centroids.
Arithmetic means of two runs per arm, milliseconds:

| Triangles | Fixture | Serial | Opt-in | Speedup | Reduction |
| ---: | --- | ---: | ---: | ---: | ---: |
| 65,536 | Random | 16.611 | 4.429 | 3.75x | 73.34% |
| 65,536 | Ties | 14.977 | 2.976 | 5.03x | 80.13% |
| 262,144 | Random | 80.384 | 22.543 | 3.57x | 71.96% |
| 262,144 | Ties | 59.113 | 19.823 | 2.98x | 66.47% |
| 1,048,576 | Random | 369.168 | 117.465 | 3.14x | 68.18% |
| 1,048,576 | Ties | 281.764 | 103.615 | 2.72x | 63.23% |
| 2,258,676 | Random | 833.861 | 298.483 | 2.79x | 64.20% |
| 2,258,676 | Ties | 644.107 | 252.517 | 2.55x | 60.80% |

See [combined raw samples](runtime-preparation.csv),
[rerun BVH samples](runtime-bvh-rerun.csv),
[rerun packing samples](runtime-packing-rerun.csv).
The earlier [qualification](README.md) and its raw samples remain preserved.
The combined experiment is independently timed, not a sum of the earlier
stage means. Do not equate 2.79x preparation speed with a 2.79x render
speed. For a 200-second frame with a comparable preparation cost, the
measured ~0.535-second stage saving alone would be approximately 0.27%
of total time; this is arithmetic illustration, not a native measurement.

## Release gate

- Actual crate build and tests on the pinned PR revision.
- Coordinated Radeon/RADV and software Vulkan runs, same scene, camera,
  seed, samples, depth, resolution, tile plan and exposure, both modes.
- Verify geometry/BVH, linear RGBA, alpha, PNG/EXR and decoded video
  parity, including optical contacts, topology changes and fallback.
- Measure cold pool startup, warm preparation, RSS/VRAM, cancellation,
  pause, concurrency and wall time across stills and moving sequences.
- No default activation, native CI claim or installation until validated.
  Keep Dot's single integration lane and the other workstreams unchanged.
