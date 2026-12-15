# First native Opus GPU timestamps and active queue study

## Provenance and scope (2026-12-15)

The exact remote review head **0aba9b67e9586e4df0591cd7bb68806efe4a6d88**
(base 1a6aca7b9b8219dc95f1da745f62d42110ba1270) was checked
against shared index #17 before the run. The GPU crate compiled
with locked offline Cargo, Rust 1.99.1, ci profile, --lib. The
witness from the earlier dense batch study was direct-linked to
the exact Cargo fingerprint dependencies, including log.
[Provenance](receipts/provenance.json) pins artifacts and witness.

Same private captured 981-body CAD geometry as the
[dense holdout](../penumbra-dense-cad/README.md): 1,204,191
original triangles, 82 filtered for the packed-coordinate
degeneracy guard, 1,204,109 retained. Simplified opaque basic
PBR materials and diagnostic lighting; no complete authored
optical design, textures, HDRI or original camera claim. No
private scene, camera coordinates, render or output digest
published. Radeon RX 9070 XT forced Vulkan/RADV, depth 8, 1x,
seed 37. Fresh process/device per arm, shared isolated shader
disk cache. All locks and idle/RAM/PSI gates held. Two starts
deferred for GPU busy readings exceeding 8%; no render started
on those attempts. Installed release unchanged.

## Smoke

Six completed 320x180/4 spp processes, all 12 PNG/EXR file
comparisons exact, real timestamp and queue receipts with
matching sample/batch totals and identical counts between
traversal variants. First unprofiled arms compiled shaders
cold; do not use their apparent profile-on speedup as overhead.
[Smoke receipts](receipts/smoke/).

## Counterbalanced 640x360 / 8 spp

Six profiles forward/reverse (12 independent processes),
all 24 PNG/EXR comparisons exact. All experimental switches
cleared except those explicitly selected. 72 completed
tile-sample ordinals/frame; eight bounces per sample. No
parallel preparation or sample batching. Exact conversion
markers verified. Same GPU library and witness in every arm.

| Profile | Median process frame wall (s) | Observed profile-on wall difference vs matching unprofiled |
| --- | ---: | ---: |
| stack | 7.004898 | reference |
| stack + timestamps | 7.002279 | -0.037% |
| stack + timestamps + queue headers | 7.010381 | +0.078% |
| threaded | 5.503323 | reference |
| threaded + timestamps | 5.536508 | +0.603% |
| threaded + timestamps + queue headers | 5.531111 | +0.505% |

These small differences (two processes per profile) establish
no material profiling perturbation **in this control**; they
are not a universal bound or evidence of profiler acceleration.
Unprofiled threaded wall is ~21.44% lower than stack.
Timestamp-only and occupancy modes independently agree on
the dominant stages.

Mean GPU pass intervals per frame, seconds (timestamp-only):

| Stage | Stack | Threaded |
| --- | ---: | ---: |
| Primary | 0.000538 | 0.000549 |
| Intersect | 4.356636 | 3.330634 |
| Shade | 0.004045 | 0.004107 |
| Shadow | 1.761207 | 1.308307 |
| Accumulate | 0.000242 | 0.000243 |
| Sum of GPU sample spans | 6.157695 | 4.675897 |
| Host submit and map registration | 0.022613 | 0.022695 |
| Host wait | 6.191829 | 4.706789 |

Intersect plus shadow account for over 99.9% of summed pass
intervals. Stage intervals may overlap; this is not a partition
of exclusive GPU execution time. Host wait includes active
GPU work and mapping, and GPU span omits inter-submission gaps
and work outside compute passes. Do not subtract these values
to claim an exact amount of removable CPU idle.

The queue-header arms record identical useful-work density
for stack/threaded. For threaded occupancy mode:

| Bounce (zero-based) | Live/launched | Share of summed stage intervals (intersect+shade+shadow) |
| --- | ---: | ---: |
| 0 | 100.00% | 9.08% |
| 1 | 89.93% | 13.80% |
| 2 | 41.16% | 13.75% |
| 3 | 24.26% | 13.34% |
| 4 | 14.76% | 13.06% |
| 5 | 9.95% | 12.72% |
| 6 | 6.83% | 12.25% |
| 7 | 4.97% | 11.98% |

Bounces 3--7 account for about 63% of summed pass intervals
with only 5--24% useful-work density. This confirms the
screening rule, but not that inactive lanes cause the entire
cost: remaining rays may be harder to traverse, and the
incoming queue is an upper bound on actual shadow work.
Hardware SIMD occupancy, divergence, memory stalls and
node/triangle visit counts remain unmeasured.

[Complete study, manifest, receipts and analysis](receipts/640-8/).

## Historical candidate: selective traversal-only indirect dispatch

**Follow-up:** [native Sparse Tail qualification](../penumbra-sparse-tail/README.md) completed at the same GPU source; 28 exact file comparisons, 640x360/8 spp +0.805% wall, no material kernel benefit. Leave off. The remaining section describes the pre-build implementation checkpoint.

Source commit **983fc2c24cd511e608a2093d0cd385482a0b68a6** adds
`SOLIDCRAFT_EXPERIMENTAL_SPARSE_TAIL=1` for tiled-final
devices supporting indirect execution. One tiny GPU argument
producer per bounce from zero-based bounce 3; reads the
existing incoming queue count, caps it by allocated queue
capacity, rounds to 64 lanes (minimum one group for empty
queue), and emits a 12-byte indirect argument buffer. The
intersection and shadow passes reuse it; shade still launches
densely and writes only the outgoing queue. Primary and
accumulate stay dense. No change to ray order, sample
ordinal, traversal comparator, material code or number of
bounces. No extra CPU wait or queue submit. Conservative
64 KiB additional admission estimate; actual driver memory
overhead not measured. Unsupported/adaptive/depth <=3
routes stay dense. Queue-header mode is excluded because its
dense lane denominator is invalid for this scheduler.
Timestamp-only profile remains usable; argument producer
time falls in the sample span but not the five existing
pass bins. Completion receipt counts successfully submitted
samples and scheduled producer/indirect passes, not actual
hardware executed groups.

The implementation and runner changes passed formatting and
diff checks; **candidate integration build and GPU parity
not yet validated**. The first compilation attempt stopped
at the occupied shared build/independent compile lane;
subsequent inspection showed full memory PSI >3%. No
competing compilation or GPU job launched. This candidate
is not an established speedup and remains off by default.

Test against the already faster threaded route with the
same newly built witness, not against an older executable:

    python3 run.py PRIVATE_WORK 320 4 1 OX OY OZ base threaded threaded-sparse threaded-profile threaded-sparse-profile
    python3 run.py PRIVATE_WORK 640 8 1 OX OY OZ base threaded threaded-sparse threaded-sparse threaded

Then repeat both threaded routes with timestamps to measure
the producer/indirect cost, and advance winning exact
variants to 1080p and 4K. Require exact PNG/EXR, real threaded
activation, five completed argument passes and ten indirect
dispatches per completed sample for depth 8. The earlier
generic indirect experiments regressed on cheap kernels;
this is a targeted expensive-pass test, not a reversal of
the earlier negative result. Do not extrapolate lane counts
to savings.

## Research priorities from measured evidence

1. Exact intersect and shadow traversal, including opaque
   specialization and protected hardware RT. Start from the
   canonical threaded reference; maintain edge/tie, source
   exclusion and optical fallback. Historical protected RT
   nearest-hit discrepancy still blocks promotion.
2. Selective scheduling of expensive late-bounce passes,
   only if this candidate passes native parity and produces
   measured throughput improvement including barriers.
3. Investigate per-ray node/triangle counts and locality,
   especially the increasing apparent cost per surviving ray.
   Queue count alone cannot identify divergence or cache stalls.
4. Deprioritize shade arithmetic and host batching for this
   opaque workload; full optical/material-rich workloads
   may have different profiles. Keep native full-HD/4K
   timestamps, 32/64 spp, other vendors, real app export,
   cancellation, full CI and unfiltered scene admission as
   separate gates. No default or install changes.
