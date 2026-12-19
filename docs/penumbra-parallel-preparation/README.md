# Deterministic parallel geometry preparation: qualification candidates

**Historical first-round report.** The two candidates were test-only at
this stage. The subsequent [runtime opt-in qualification](runtime.md)
records the actual integration and combined timings. Original raw samples
are preserved.

## Decision and architecture

The current Penumbra wavefront builder in `crates/gpu/src/wavefront/core.rs`
scans triangle bounds, partitions the full Triangle records with
`select_nth_unstable_by` at each median split, appends the two child roots,
then recursively builds left and right on the calling thread. Leaves hold
at most four primitives. The shader receives a 32-byte node and a 144-byte
triangle ABI. The layout cache has a limit of 8,192 triangles and bypasses
optical cases; it cannot help the 2,258,676-triangle historical full-frame
test. The classic renderer already has a parallel SAH builder in
`crates/gpu/src/path/scene.rs`, but its split heuristic and ABI differ.
Do not import that builder or change the tie order at coincident surfaces.

The original median algorithm fixes subtree sizes before examining geometry.
Preallocate the exact node count, preserve the two sibling roots followed by
left descendants then right descendants, and let Rayon process disjoint
mutable slices above a threshold. No new atomics, no unsafe code, no
per-subtree node allocations, no change to centroid comparisons or bounds.
A second candidate packs independent 144-byte records directly into a
preallocated, initialized array, preserving little-endian words, flags,
floating-point payloads, and capture order. It costs an initial zero fill
and is limited by memory bandwidth. Both candidates are in
`crates/gpu/src/wavefront/parallel_layout.rs`, under the existing test-only
module; neither changes runtime behavior.

## Reproduce

From the repository root run:

    python3 docs/penumbra-parallel-preparation/qualify.py --bench

The isolated Cargo harness compiles the actual current Triangle, Node,
median builder and serializer extracted verbatim from core.rs with the ABI
constants from geometry_admission.rs, plus the test module. It is not a
mock renderer and does not compile the full crate or WGSL. Rust 1.99.1,
Rayon 1.12.0, rayon-core 1.13.0; release build. AMD Ryzen 9 9950X3D
(16 cores / 32 threads), explicit eight-thread pool for timings, four for
parity tests. Another native compilation was active on the machine, so
these are preliminary CPU timings with contention, not isolated latency
estimates. Each BVH setting runs A/B/B/A; packing runs two such cycles.
The input clone, expected result construction and comparisons are outside
timing. BVH includes node allocation, construction and serialization;
packing includes allocation and zero fill in the candidate. Raw measurements
are in parallel-bvh.csv and parallel-pack.csv.

## Results (arithmetic mean, milliseconds)

| Triangles | BVH A random | BVH B random | A/B | BVH A ties | BVH B ties | A/B |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 8,192 | 1.468 | 1.360 | 1.08x | 1.020 | 0.857 | 1.19x |
| 65,536 | 14.180 | 4.195 | 3.38x | 10.371 | 3.138 | 3.30x |
| 262,144 | 68.449 | 15.406 | 4.44x | 45.570 | 12.767 | 3.57x |
| 1,048,576 | 297.081 | 87.398 | 3.40x | 213.197 | 75.079 | 2.84x |
| 2,258,676 | 701.574 | 196.274 | 3.57x | 514.009 | 188.536 | 2.73x |

Table selects threshold 8,192 for comparison across sizes. The raw CSV also
covers 32,768 and 131,072. Do not select a production threshold from these
few repetitions. At 2,258,676 primitives the random fixture saves ~505 ms
of BVH preparation and the repeated-centroid fixture saves ~325 ms.

| Triangles | Serial packing | Parallel packing | A/B |
| --- | ---: | ---: | ---: |
| 65,536 | 1.652 | 0.544 | 3.04x |
| 262,144 | 9.622 | 3.321 | 2.90x |
| 1,048,576 | 43.951 | 31.540 | 1.39x |
| 2,258,676 | 94.424 | 64.132 | 1.47x |

Three correctness tests passed: 1,031 node-count cases, 1,056 exact
layout/order/material fixtures across irregular sizes, ties, reversed and
ordered input, signed zero, and 28 ABI cases including arbitrary float
bits and NaN payloads. Both ignored benchmarks were explicitly run
and passed (120 BVH and 32 packing measured trials with byte/order checks).
No image was rendered in this experiment; equal buffers are stronger than
a tolerated image difference at this boundary, but are not native GPU
or whole-job validation. No end-to-end speedup or peak RSS measurement.
Do not add these stage savings to historical GPU timing improvements.

## Research and next experiments

- Wald, Boulos & Shirley (2007), *Ray Tracing Deformable Scenes using
  Dynamic Bounding Volume Hierarchies*, DOI 10.1145/1189762.1206075.
  Existing conservative refit is a start. Investigate larger, budgeted
  cache entries only with exact geometry/occurrence validation, independent
  lease accounting and optical/tie cases; canonical rebuild is the fallback.
- Kopta et al. (2012), *Fast, Effective BVH Updates for Animated Scenes*,
  https://scholars.duke.edu/publication/1602188. Rotations can improve
  degraded trees after refit but would change canonical ordering; do not
  introduce without deterministic hit policy and exact parity.
- Karras (2012), *Maximizing Parallelism in the Construction of BVHs,
  Octrees, and k-d Trees*, https://research.nvidia.com/publication/2012-06_maximizing-parallelism-construction-bvhs-octrees-and-k-d-trees.
  LBVH construction is a separate long-term experiment, not the current
  implementation. Compare traversal cost and precision, not build time alone.
- Pharr, Jakob & Humphreys, *Physically Based Rendering*, 4th ed.,
  https://www.pbr-book.org/4ed/Primitives_and_Intersection_Acceleration/Bounding_Volume_Hierarchies
  and https://github.com/mmp/pbrt-v4/blob/master/src/pbrt/cpu/aggregates.cpp:
  recursive parallel construction motivates disjoint subtrees. Our code
  preserves the existing Penumbra layout rather than adopting pbrt's SAH.
- Laine, Karras & Aila (2013), *Megakernels Considered Harmful: Wavefront
  Path Tracing on GPUs*, https://research.nvidia.com/publication/2013-07_megakernels-considered-harmful-wavefront-path-tracing-gpus;
  pbrt wavefront implementation
  https://www.pbr-book.org/4ed/Wavefront_Rendering_on_GPUs/Path_Tracer_Implementation;
  Blender Cycles scheduling https://developer.blender.org/docs/features/cycles/kernel_scheduling/.
  Penumbra already separates intersection, shade, shadow and accumulation.
  In core.rs each bounce dispatches ceil(pixels/64) groups even after queue
  shrinkage, and each sample waits for GPU completion. Measure queue occupancy,
  dispatch time and synchronization overhead; qualify indirect dispatch only
  where its setup overhead pays off. Retain the dense fallback; sample ordering,
  cancellation and progressive film must remain correct.
- Prior Penumbra evidence: persistent session took 296.961 vs 331.754 s
  for two full 4K views through H.264 (one pair, identical outputs within
  hybrid baseline); atlas 12 vs 8,407,088 logical bytes without end-to-end
  time evidence; checkpoint replay mean 12.99% lower in one 4K crossover,
  exact PNG/EXR within protected RT mode. Direct RGBA alone saved ~0.19 s
  over two frames; prioritize session/pipeline residency and replay before
  video delivery. Hybrid RT still has nearest-hit discrepancies vs classic.
  See the respective reports in the integration inventory. No independent
  cumulative speedup is established.

Next native gate: coordinate build lane with Dot, run actual crate tests,
validate identical uploaded geometry and linear/alpha/PNG/EXR outputs on
Radeon and software Vulkan, measure isolated CPU time/peak RSS and full job
timing on at least two synthetic scenes and motion sequence. Test allocation
failure, small-scene fallback, cancellation and concurrent render workloads.
Only after that decide whether to promote the builder and packing into
runtime under an appropriate bounded scheduling policy. Do not change
quality or Animation UI ownership.
