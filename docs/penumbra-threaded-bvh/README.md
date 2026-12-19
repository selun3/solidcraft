# Canonical-order stackless BVH and exact scanline geometry residency

## Why this route, not a general near-first walk

The original median tree uses a LIFO traversal that pushes the left child
before the right, visits the right subtree first, and preserves leaf order.
Equal or nearly equal intersections, material/occurrence choice and optical
state can depend on that visitation order. An earlier CPU near-first study
on two complex captures reported ~26.5% fewer primary AABB tests, ~21%
fewer secondary AABB tests and ~35% fewer triangle tests; this is work
count, not GPU speed. Historical native near-first witness used a
different renderer revision (413dad7dfcefcae29ec8a75fdb63f04108539f02
and 3682c1aa7ff41041d48ed0b48902ed5612dfedb5 as recorded in its pins).
Four opaque/contact controls admitted the experiment; SSS correctly
fell back. All five matched PNG and EXR in those four-arm controls,
but timings were not uniformly better, and the distance slack is not
a formal floating-point certificate. Keep this algorithm archived
rather than enabling it. [Aggregate historic CSV](historical-near-first.csv)
and [historical WGSL witness](historical-near-first.wgsl) retain the
evidence, not a production patch. No private captures or rendered images.

References: [Aila and Laine, Understanding the Efficiency of Ray Traversal on GPUs](https://users.aalto.fi/~ailat1/HPG2009/);
[Hapala et al., Efficient Stack-less BVH Traversal for Ray Tracing](https://dcgi.fel.cvut.cz/home/hapalam/index.php?page=publications);
[PBRT BVH](https://www.pbr-book.org/4ed/Primitives_and_Intersection_Acceleration/Bounding_Volume_Hierarchies);
[Ylitie et al., Efficient Incoherent Ray Traversal on GPUs Through Compressed Wide BVHs](https://research.nvidia.com/publication/2017-07_efficient-incoherent-ray-traversal-gpus-through-compressed-wide-bvhs).
No new wide/quantized BVH or alternative intersection predicate is used.

## Implementation: canonical threaded BVH

Opt in with SOLIDCRAFT_EXPERIMENTAL_THREADED_BVH=1 before device creation.
After ordinary packing (including exact layout cache/refit or parallel
builder), convert the packed binary nodes to right-before-left preorder.
Keep every bound bit and leaf primitive interval. For internal nodes
only, reuse the existing start word as the exclusive subtree-end
cursor. The node stays 32 bytes and triangles stay 144 bytes; no extra
GPU buffer, binding, or per-ray stack. The shader removes the stack and
advances a cursor; rejected internal boxes jump to the escape index.
Closest-hit and any-hit predicates, pruning limit, optical and tie
logic, leaf iteration, sample ordinals and shader variants are otherwise
unchanged.

The CPU converter checks nonempty aligned input, forward child indices,
original depth envelope, exact reverse-contiguous leaf partition,
and the exact node count. It allocates a separate output, at most
64 MiB, before replacing the original. The admission estimate charges
the upper bound (2 nodes per triangle x 32 bytes, capped at 64 MiB).
Invalid layout, over-cap input, allocation failure, or missing/ambiguous
shader markers retains the original tree and original shader together.
The canonical cache never stores the changed node ABI. Generated shader
text is part of the existing exact pipeline cache key. The diagnostic
counter proves actual conversions in the sequence test.

This is a narrower prerequisite for exact continuation: a cursor can
represent the canonical traversal position without saving a stack.
It does not port the retained-crossing comparator, uncertainty marker,
32-byte replay ticket, protected RT or resume kernel from the historical
research. Those remain independent qualification dependencies.

## Implementation: geometry storage on an explicit scanline session

SOLIDCRAFT_EXPERIMENTAL_SCANLINE_GEOMETRY=1 enables one idle triangle
buffer (CPU mirror capacity at most 16 MiB) and one idle BVH buffer
(at most 4 MiB), only on LinearScanlineSession's sequential device.
Reuse the existing atlas delta helper, exact little-endian bytes and
four-byte-aligned first/last changed span. Identical bytes upload zero
logical bytes; changed lengths/oversized inputs allocate normally.
The triangle and node buffers may be retained independently; exact
packed content determines reuse, including canonical/threaded ABI,
not camera name, counts, pointer equality or a hash.

Deduct an additional 60 MiB conservative reservation from the scanline
executor admission (old CPU mirrors + GPU buffers + staging allowance).
If both atlas and geometry residency are requested, the reservations
sum to 84 MiB. This is a conservative logical accounting policy, not
a guaranteed physical driver-memory bound or an outer global lease.
The new job's capture remains separately estimated. Each Run takes
the idle ownership and publishes after the final snapshot and all rows
succeed. Error, cancellation, invalidated device or failed consumer
discards the session. No shared mutable state between concurrent jobs,
no TLAS, no application host or MP4 exporter change. Packed geometry
is still rebuilt on each frame; this avoids compatible uploads but
does not eliminate capture or BVH work. Large scene residency and
full CAD persistence still require measured admission and integration.

## Qualification performed 2026-12-14

- Rust 1.99.1 isolated actual-builder harness: 7 passed, 3 ignored
  benchmarks were **not** executed in this round. The three new
  tests cover 8,512 canonical leaf-order/pruning comparisons (133
  sizes x four fixture distributions x 16 state-dependent predicates),
  malformed layouts and unique shader markers. Exact leaf order and
  output size agree; not a ray-material/image test by themselves.
- Full actual solidcraft-gpu source type-checked with -D warnings
  against existing native dependency rlibs from a related build, and
  the sequence example type-checked. A prior integrated-target artifact
  set lacked usable transitive crates, so it was not used. Found and
  fixed a real borrow-lifetime error in the earlier atlas integration
  by explicitly typing the buffer initialization closure's slice.
- Actual current GPU source was code-generated and linked with the
  sequence and optical examples (opt-level=1, no debug info, existing
  dependency artifacts, not a full pinned Cargo workspace build).
  See [tested source hashes](tested-sources.sha256). Native Radeon
  RX 9070 XT, forced Vulkan/RADV, device 1002:7550; existing build,
  software-render, independent compile and Radeon-exclusive locks held.
  No installed binary or old export queue touched.
- Small earlier A/B control on the intermediate source matched 11
  output files; not counted as current-source evidence.
- Current-source dense 66,048-triangle 87x49 moving/mapped sequence,
  13 spp depth 4 2x and mapped 3 spp 1x, irregular 31x17 tiles,
  same fixture/seed/settings per arm. Four fresh processes A/B/B/A,
  shared isolated driver cache. A = all six switches off (batch 1);
  B = parallel preparation, pipeline residency, batch 4, atlas,
  threaded BVH and geometry residency. All four arms completed and
  all 11 EXR/RGBA files per arm matched byte-for-byte. The existing
  example asserts fresh/resident image identity, actual device-open
  count, changed geometry/camera/seed, sink failure and cancellation
  recovery, direct display RGBA8 and changed texture results.
  B's final session device logged five actual threaded conversions,
  A zero. Identical mapped capture repeated with zero additional
  geometry and atlas logical upload bytes. Changed capture wrote
  10,592,104 geometry bytes and 1,140 of 1,184 atlas bytes; this edit
  changes most of the data and is not an efficient sparse-edit case.
- Additional native A/B tests with **only** threaded BVH requested:
  crossing-contact (32 files) and absorbing-contact (12 files) passed
  their own assertions and produced identical file sets/bytes. Those
  ImageHost examples do not expose the threaded activation counter;
  do not infer actual activation from the flag alone. No claim for
  the #18 quality branch or combined desktop build.

| Dense arm | Process wall s | Peak child RSS KiB | Device-wide VRAM peak bytes |
| --- | ---: | ---: | ---: |
| A1 | 2.252458 | 198988 | 1945595904 |
| B1 | 2.001218 | 217984 | 1994166272 |
| B2 | 0.751323 | 96416 | 1961365504 |
| A2 | 1.001178 | 71496 | 1945595904 |

Raw [process receipts](dense-native.csv), [per-render times](dense-frames.csv)
and [optical receipts](optical-native.csv). Warm pair B2/A2 suggests
~25% lower wall time (1.33x) on this small raster with dense preparation,
while peak child RSS increases from ~69.8 to ~94.2 MiB. First misses
compile different shader variants; do not aggregate cold and warm
or extrapolate these four processes to 4K. Shared driver cache,
different variant keys, one warm arm per mode and instrumentation
sampling preclude a statistical production speedup claim. VRAM is
sampled device-wide, not job-attributed. No native claim for software
Vulkan or for all individual switches beyond these controls.

## Next gate

[Coordinated validation](../penumbra-validation/README.md) now includes
threaded-only and threaded-combined comparisons, plus scanline geometry
residency-only/all-six comparisons on small and dense fixtures. Actual
crate/Cargo tests, shader variants, application animation consumer,
memory budget pressure, cap bypass, device loss, 4K matched 32/64 spp
and full sequence throughput remain required. Do not change defaults.
General near-first remains archived until independently certified;
retained-crossing and RT replay port must preserve canonical optical
ownership and prove exact fallback on current source.
