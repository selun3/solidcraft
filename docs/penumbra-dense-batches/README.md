# Dense CAD tiled phase profiling and sample batch interaction — 2026-12-15

## Provenance and scope

Read shared index #17 and checked actual remote #15 head
**fd2663da7059e4efe48ec3b866f2bfe7f789b15d**, review base
1a6aca7b9b8219dc95f1da745f62d42110ba1270. New diagnostic-only
runtime source **80e6db57cca5941b15ab04453b74ad3c1e0cd843**.
The actual GPU library was rebuilt using Cargo 1.99.1, locked,
offline, ci profile, --lib. The witness was linked directly
against that exact library and the matching Cargo dependency
fingerprints; no full workspace build or CI claim. The library-only
build uses a different artifact set from the earlier example build:
all comparisons below are within this one new executable, not
mixed with the prior 4K/2 spp measurements.

Private geometry is the same 981-body basic opaque PBR control
as the [dense CAD holdout](../penumbra-dense-cad/README.md).
The full 1,204,191-triangle assembly was previously refused by
the packed-coordinate degeneracy guard; 82 triangles are excluded
in the separately labeled diagnostic (1,204,109 retained).
Original CAD remains read-only. No authored transmission, advanced
coats, textures, HDRI or original scene lighting in this control.
No private mesh, coordinates, image or private output digest
published.

## New phase and activation receipts

Optional PENUMBRA_BENCH_DIAGNOSTICS for non-progressive tiled
ImageWork, aggregate receipt emitted only when PNG work completes.
No clocks are read for the added receipt when disabled; no
shader, scheduling or sample selection changes.

- Outer admission/preparation validation: prepare_submission wall.
- Tiled preparation: begin_inner entry to ready TiledWork, includes
  lowering, BVH/packing, buffers, pipeline setup and output allocations.
- Trace wait: summed wall of successful Run::pass_until calls
  (host submit + wait, **not** GPU timestamps). Count completed
  sample deltas in histogram [1,2,3,4]; measure longest call.
- Readback/merge: snapshot and band merge. Row display/EXR,
  final output setup/resource release, and PNG stepping are included
  in encoding. Tile resets, scheduler overhead, and output file
  writes are outside those phase bins but in overall frame wall.
- The histogram counts tile sample completions, not individual
  paths/pixels. Exact threaded conversion verified by existing
  successful conversion log, independently of image parity.
  Longest trace wait is a cancellation/response latency proxy,
  not a measured UI pause or cancel latency.

Reference all experiments off; candidate only threaded BVH,
batch size 4, or both. Parallel preparation and other experiments
off. Native non-progressive tiled final, RX 9070 XT forced
Vulkan/RADV, depth 8, 1x, seed 37, fixed camera. One new device
per process, shared isolated disk driver cache. Smoke 320x180
at 4 spp, one process/profile, variant compilation may affect
first preparation times; not a speed estimate.

The compile lane was initially busy, so the first acquisition
exited without running. Retried under shared locks once available.
A separate 4K launch deferred on non-idle GPU reading, then
retried after idle checks. No other work interrupted. Measured
processes check file parity locally; only counts are published.

## Factorial 640x360, 8 spp

Order base / threaded / batch4 / threaded-batch4, then reverse.
Two processes/profile, one frame per process; mean times in ms:

| Profile | Full frame | Tiled prep | Trace wait | Readback/merge | Encoding |
| --- | ---: | ---: | ---: | ---: | ---: |
| base | 6976.291 | 574.440 | 6201.928 | 4.815 | 78.029 |
| threaded | 5499.526 | 589.405 | 4709.261 | 4.534 | 77.805 |
| batch4 | 6955.430 | 578.864 | 6177.585 | 4.269 | 78.046 |
| threaded-batch4 | 5470.465 | 585.230 | 4684.375 | 5.125 | 78.048 |

Outer admission averaged 112.9–114.8 ms. Threaded traversal
reduces frame wall 21.17% and trace submit/wait 24.07%, despite
slightly greater internal preparation. Batch4 alone reduces
wall by only 0.30%, both by 21.59%; the additional reduction
over threaded alone is 0.53%. These small batch benefits
do not establish a general throughput improvement.

| Profile | Completed calls (per frame) | Tile-sample completions | Longest call (ms, max across arms) | Peak child RSS (KiB) |
| --- | ---: | ---: | ---: | ---: |
| base | 72 x 1 | 72 | 215.347 | 598856 |
| threaded | 72 x 1 | 72 | 162.188 | 600164 |
| batch4 | 18 x 4 | 72 | 734.194 | 599016 |
| threaded-batch4 | 18 x 4 | 72 | 587.913 | 598608 |

Both batch routes demonstrably completed four samples per
call with the same total ordinals. Batch4 increases longest
observed wait 3.62x relative to threaded alone when combined.
Device-wide peak VRAM ~2.07 GiB without batching, ~2.09 GiB
with it; not job-attributed allocation. All 16 PNG/EXR file
comparisons exact, four actual threaded conversions. Smoke
eight exact files, two conversions, 16 single calls versus
four four-sample calls per frame. No approximate mode.

Do not advance batch4 on this workload: small incremental
gain versus materially longer cancellation boundary proxy.
Advance threaded alone to 4K at doubled sample count compared
with the prior 4K/2 spp study. Batch2, actual cancellation
tests, high-spp optical/production scenes and application
export are separate future gates.

[Smoke receipts](receipts/smoke.json) and
[640x360 receipts](receipts/640-8.json).

## 3840x2160, 4 spp, A/B/B/A

Advanced threaded alone against the serial-stack reference. Same
private filtered geometry, fixed camera and seed, 255 tiles with
four samples each (1,020 completed single-sample calls per frame).
The driver cache was already warmed by the smaller comparisons.
One fresh device/process per arm.

| Arm | Profile | Frame wall (s) | Tiled prep (s) | Trace wait (s) | Encoding (s) |
| --- | --- | ---: | ---: | ---: | ---: |
| 1 | base | 80.620830 | 0.577358 | 77.243988 | 2.426265 |
| 2 | threaded | 60.539738 | 0.592352 | 57.150916 | 2.429513 |
| 3 | threaded | 60.525955 | 0.589803 | 57.146181 | 2.419549 |
| 4 | base | 80.700539 | 0.579443 | 77.323469 | 2.430741 |

Mean frame wall **80.660685 -> 60.532847 s
(-24.95%, 1.33x)**.
The summed trace submit/wait falls from 77.283729
to 57.148549 s (-26.05%).
This interval occupies 95.81% of serial
frame wall. Tiled preparation rises slightly, encoding remains
essentially unchanged. Readback/merge 155.951
-> 152.717 ms. Longest sample call
152.419 -> 116.681 ms.
Peak RSS 599148 vs 599012 KiB; device-wide
VRAM 2219458560 vs 2234458112 bytes.
All eight PNG/EXR comparisons exact, two real threaded conversions,
same 1,020 tile-sample completions per frame. Every candidate
faster than either reference. No isolated GPU timestamps.

[4K receipts](receipts/4k-4.json), [summary CSV](receipts/summary.csv).

## Decision

16 measured native processes across three stages, 32 exact file
comparisons (including repeated reference arms), eight actual
threaded conversions. Stackless traversal remains the preferred
exact opt-in candidate: gain persists at 4K after doubling the
sample count, now with phase-level host evidence. Batch4 does
not justify promotion for this scene: nearly neutral throughput
and longer longest-call latency. Do not extrapolate to 32/64 spp,
the full authored optical design, other GPUs or animation export.
Continue with exact GPU traversal/intersection profiling and
independent optical holdouts, then higher samples. Full admission
of unfiltered geometry remains unresolved. No defaults or installed
release changed; no long SELENE render resumed.

## Reproduction

The generic [render witness](render.rs) and [runner](run.py)
parameterize the private origin coordinates; only aggregate receipts
and helper source/binary digests are published. Use the same
historical CAD extraction from [the previous holdout](../penumbra-dense-cad/README.md).
Build the exact diagnostic GPU library using the command in
[provenance](receipts/provenance.json), with the established shared
target/locks. Link the witness with the matching dependency artifact
fingerprints in the receipt. Public helper is formatted and
parameterized, not a separately tested executable. Under shared
Radeon/build locks and idle GPU, RAM and PSI gates:

    python3 run.py PRIVATE_WORK 320 4 1 OX OY OZ base threaded batch4 threaded-batch4
    python3 run.py PRIVATE_WORK 640 8 1 OX OY OZ base threaded batch4 threaded-batch4 threaded-batch4 batch4 threaded base
    python3 run.py PRIVATE_WORK 3840 4 1 OX OY OZ base threaded threaded base

New output directories required. Exact PNG/EXR hashes compared
locally, successful conversion markers and completed sample-batch
histograms required. Aggregate timing and memory receipts retained;
no private geometry or output artifacts committed.
