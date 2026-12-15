# Performance research and implementation decisions

This is the evolving technical record for fork PR #15. Results are
qualification-specific; preserve prior raw receipts and negative
findings, rather than rewriting the historical baseline. The
[shared issue #17](https://github.com/selun3/solidcraft/issues/17)
tracks the current pinned head and acceptance gate. Quality changes
belong to #18, Render UX to #16, Animate workflow/export UI to #19.
Shared renderer optimizations have one implementation here; coordinate
consumers and the single test build with the integration owner.

## Architecture and evidence

The native wavefront renderer prepares camera-relative mesh captures,
packs 144-byte triangle records and 32-byte median BVH nodes, creates
GPU storage and five compute pipelines, then traverses one complete sample
at a time. Within a tiled still it already retains scene resources and
pipelines across tiles. It has a bounded opaque exact-layout cache;
the cache declines optical work and large captures. Each new job still
needs preparation, GPU bindings and a fresh film.

The current `Run::pass` in `crates/gpu/src/wavefront/core.rs` writes
the sample ordinal at byte 124 of the camera uniform, submits generation,
intersection, material shading, shadows and accumulation, waits for the
submission and advances the completed sample count. Each bounce uses
the dense ceil(pixels/64) grid. The WGSL intersection, shade and shadow
kernels check the incoming queue's atomic size and return for inactive
lanes. The primary and accumulation kernels are different: they address
the full pixel film. The host steps the provisional preview at samples
3 and 12; final tiled work reports completed samples and handles row
publication separately. Preserve these semantics.

The priority is matched end-to-end render and animation throughput, not
just isolated stage acceleration. Current findings, with supporting
source and original reproduction receipts:

| Candidate | Existing evidence | Decision / next qualification |
| --- | --- | --- |
| [Parallel BVH and packing](../penumbra-parallel-preparation/runtime.md) | Exact buffers, combined warm CPU path 833.861 to 298.483 ms on synthetic 2.26M random triangles | Implemented as bounded opt-in; actual crate/GPU, RSS and full-job validation pending |
| [Immutable pipeline residency](../penumbra-pipeline-residency/README.md) | Native base shader compiled, nine exact synthetic chains, warm recreation 10.119 ms vs resident hit ~0.002 ms | Runtime opt-in implemented; whole-render parity and memory pending |
| [Sparse dispatch negative results](../penumbra-dispatch-occupancy/README.md) | Historical 58.5–60% fewer groups, both standalone and producer args regress cheap kernels | Retain dense default; do not repeat unqualified general indirect route |
| [Exact replay continuation](../penumbra-replay-resume/full-frame.md) | One 4K frame, 32 spp/depth 8, mean 267.100 to 232.414 s, same protected RT and byte-identical PNG/EXR | Highest traversal priority: port exact state, qualify contacts and fallback, independent low-replay/optical holdouts |
| [Persistent session](../penumbra-persistent/README.md) | Two 4K frames through H.264, 331.754 to 296.961 s, same hybrid baseline | Highest animation priority; test session/device/pipeline leases separately from geometry and RT |
| [Secondary hardware RT](../penumbra-secondary/README.md), [hybrid](../penumbra-hybrid/README.md) | Nearest-hit disagreements including different occurrence/material; protected camera reduced but did not prove equality | Do not accept fast misses or candidate distance alone as certification; keep classic fallback and qualify all accepted hits |
| [Local replay selection](../penumbra-local-replay/README.md) | Per-tile differences, few sampled submissions, cache/order effects | Preserve actual sample ordinals; compare timing overhead, quality, first-job latency and warm throughput |
| [Incremental atlas](../penumbra-atlas-range/README.md) | 12 vs 8,407,088 logical upload bytes in one update; exact tested windows | Scope immutable texture residency and byte comparisons, not a proven wall-time gain |
| [Direct RGBA](../penumbra-raw-video/README.md) | About 0.19 s over two 4K frames for isolated delivery; metadata-sensitive | Lower priority; typed bounded sink only, preserve alpha/color metadata and cancellation, coordinate exporter #19 |
| Exact opaque cache/refit | Original cache limited to 8,192 triangles; byte-order proof and unit witnesses | Check actual lease/memory composition and full crate tests; larger entries require measured memory accounting |

These trials use different baselines, binaries and cache states. No
cumulative speedup is established. The exact replay synthetic reference
has 15,600 cases and zero mismatches; it is not native GPU validation.

## Experiment design: sparse dispatch

**Recovered outcome:** [both historical indirect experiments](../penumbra-dispatch-occupancy/README.md) regressed on the measured scheduling witness. This supersedes treating general sparse dispatch as an untested first priority. Only a distinct native expensive-traversal experiment could change that decision.


Bibliography and open-source reference: Laine, Karras & Aila (2013),
[wavefront path tracing](https://research.nvidia.com/publication/2013-07_megakernels-considered-harmful-wavefront-path-tracing-gpus);
[PBRT v4 wavefront implementation](https://www.pbr-book.org/4ed/Wavefront_Rendering_on_GPUs/Path_Tracer_Implementation);
[Cycles kernel scheduling](https://developer.blender.org/docs/features/cycles/kernel_scheduling/).
The existing GPU queue counters already provide an occupancy signal.
First instrument the live count per bounce and GPU timestamps separately
from normal timing. Use the same synthetic dense and sparse scenes with
depth and samples fixed. Quantify excess workgroups and barriers; a
smaller dispatch is not automatically faster because indirect argument
generation and synchronization also cost GPU time.

Candidate: a small compute pass derives ceil(active/64) from the current
incoming count, clamps to allocated queue capacity, writes a valid
indirect argument triplet, then uses a correctly synchronized indirect
dispatch for the relevant intersection/shade/shadow work. Keep primary
and accumulation dense; verify queue reset, empty queues, parity of the
two alternating queues, ordering of shadow work, adaptive budgets and
out-of-range counters. Explicitly account for added storage/indirect
buffer usage and binding limits. Use a dense reference and fallback.
Do not enable on any platform until shader validation and native
timing prove the actual benefit. No new algorithm or shader patch
is claimed by this document.

## Experiment design: bounded sample submission batches

**Implemented opt-in:** [sequence optimizations](../penumbra-validation/SEQUENCE.md) include bounded batches, sequential device residency, atlas updates and direct display RGBA8; isolated tests only, native gate pending. The [staged runner and protocol](../penumbra-validation/README.md) define the remaining qualification.


Separate this from sparse dispatch. A submission currently changes a
uniform before queue submission, so simply recording several samples in
one encoder with a shared uniform would risk sampling the wrong ordinal.
Keep per-sample uniform ordering and command submission; test small
bounded groups before waiting, with explicit completed versus submitted
counts, cancellation, pause and failure semantics. Preserve preview
checkpoints and the original timeout policy; never increase batch size
blindly on long-running tiles. Test batches 1/2/4, retain the synchronous
baseline, and measure GPU occupancy, submission count, host waits, time
to first preview and pause/cancel latency. Avoid growing retained command
buffers or unbounded GPU queues. The experimental runtime batch route remains disabled by default.

## Experiment design: immutable device/pipeline and resource residency

**Implemented first slice:** [bounded immutable pipeline residency](../penumbra-pipeline-residency/README.md), disabled by default. Native helper/shader qualification passed; session persistence and mutable resource leases remain separate experiments.


Separate persistent document/session cost from resource residency and
pipeline compilation. `Run::new` currently creates its shader module,
bind-group/pipeline layout and compute pipelines; `reset_tile` already
reuses them within a still. Reuse only within the same healthy device
and a key covering shader source and feature/binding variants (HDR,
texture, caustic, aging, adaptive options, device features and limits).
GPU buffers are job-owned, and concurrent jobs may not mutate the same
parameters, paths, queues or film. A bounded immutable resource lease
requires exact content identity; release or invalidate on device failure,
size/layout changes and cancellation. Do not infer identity merely from
the camera or geometry count. Measure compile/setup/transfer separately
from tracing and final encoding. For 4K motion, compare absolute poses,
same seed/settings, cold and warm A/B/B/A, exact output and memory
pressure. Avoid reproducing the earlier hybrid RT accuracy limit by
testing against the classic reference as well as within a mode.

## Experiment design: acceleration structures

References: Wald, Boulos & Shirley (2007), DOI
10.1145/1189762.1206075; Kopta et al. (2012), *Fast, Effective BVH Updates
for Animated Scenes*; Karras (2012), [parallel BVH construction](https://research.nvidia.com/publication/2012-06_maximizing-parallelism-construction-bvhs-octrees-and-k-d-trees);
[PBRT v4 BVH source](https://github.com/mmp/pbrt-v4/blob/master/src/pbrt/cpu/aggregates.cpp).
Our deterministic parallel median builder preserves the exact existing
split/tie layout instead of adopting a new SAH or LBVH. Larger retained
layouts, rigid TLAS refit, local-coordinate BLAS, quantized/wide BVH and
quality-aware rotations are separate hypotheses. They may change
candidate order, precision, memory use or traversal cost. Require
canonical hit identity at ties and optical interfaces, exact material
and occurrence provenance, conservative bounds, and predictable
allocation behavior. Compare full build plus tracing cost, not tree
build latency alone. The older local-space geometry study was not
byte-identical and is not promoted.

## Sequence and full validation follow-up

[Canonical-order threaded BVH and bounded geometry storage](../penumbra-threaded-bvh/README.md) are implemented. Actual-source native Radeon dense A/B/B/A: 11 output files per arm identical, five active conversions on the retained session, zero logical repeated geometry upload; warm process wall 1.001→0.751 s, increased peak RSS, not a representative 4K result. Threaded-requested optical A/B: 32 crossing + 12 absorbing files exact, activation counter not exposed in those examples. Historical near-first timing and source preserved; no general activation. Matrix expanded to 1,120 planned processes per cache mode.


[Implementation and exact-source checks](../penumbra-validation/SEQUENCE.md) · [Staged validation protocol and runner](../penumbra-validation/README.md). Replay/RT prerequisites, negative indirect evidence and #19 ownership remain explicit. No hosted CI or installed-build claim.

## Expanded sequential CPU layout residency (2026-12-15)

[Implementation and exact-source checks](../penumbra-scanline-layout/README.md): reuse the canonical layout cache in the explicit scanline session, capped at 131,072 triangles / 12 MiB and 24 MiB reserved. Three tests pass with each of serial and parallel preparation requested; native build deferred under occupied shared locks and memory pressure. Matrix expanded to 1,152 planned processes per cache mode. No new GPU timing or default change.

## Parallel serialization of retained canonical order

[Scanline layout follow-up](../penumbra-scanline-layout/README.md): reuse the same bounded parallel pool for exact cache hits and certified refits, encoding the current capture directly in the retained order. Actual-source isolated suite 12 passed, 4 timing benchmarks ignored. New indexed benchmark plans 96 samples; no speed claim while shared build lane occupied and memory pressure elevated. Native matrix remains 1,152 planned processes.

## Four-arm native sequence study (2026-12-15)

[Exact pinned results](../penumbra-four-arm/README.md): 28 measured native arms, 496 exact PNG/EXR file comparisons, actual route and cache counters, 4 exact H.264 outputs. Published implementation 5743261, instrumented source 7cb27c3. At 128x96, warm parallel-only -35.38% motion / -33.94% repeated poses, both -31.21% / -31.66%; cache alone -17.03% / -18.70%, with one build and seven refits but zero hits, including repeated moved poses. Parallel-only expanded at 320x240 -16.93% / -16.28%; optical 256x192 -10.33%. Retain separate local recent-pose correction as unqualified on this head. Full application exporter, representative 4K, full matrix, pinned full workspace and CI pending. No defaults or installed release changed.

## Dense private CAD holdout (2026-12-15)

[Native dense CAD study](../penumbra-dense-cad/README.md): actual visible 981-body, 1,204,191-triangle assembly; full geometry rejected by narrow-triangle admission. Separately filtered opaque PBR control removes 82 triangles (1,204,109 remain), no guard disabled. Parallel-only vs serial A/B/B/A: 640x360/4 spp 3.828→3.541 s mean frame (-7.50%), 1080p/8 spp 43.574→43.487 s (-0.20%, within observed variation). 24 exact PNG/EXR comparisons, six actual parallel builds, peak RSS/VRAM recorded. Actual full optical design, isolated tiled phase timings, 4K, exporter and CI not qualified. No private asset/output published, no defaults changed.

## Dense canonical threaded BVH at 4K (2026-12-15)

[Native holdout and receipts](../penumbra-dense-threaded/README.md): same private 1,204,109-triangle filtered opaque control, identical GPU source and artifact. Only threaded BVH enabled; actual conversion confirmed and parallel preparation off. 1080p/2 spp A/B/B/A mean 11.991→9.149 s (-23.71%); 4K/2 spp 40.576→30.613 s (-24.56%). 20 exact file comparisons including smoke and reference repeats, five active conversions, negligible observed RSS/VRAM difference. Tiled full-frame wall, not isolated GPU timestamps. Higher spp, full optical design, full admission and app export remain pending. No source/default/install changes.

## Dense tiled phase profiling and batch interaction (2026-12-15)

[Native report and aggregate receipts](../penumbra-dense-batches/README.md): diagnostic source 80e6db5, new pinned Cargo library build; same 1.204M-triangle private filtered opaque control. 640x360/8 spp four-arm mean wall: base 6.976 s, threaded 5.500, batch4 6.955, both 5.470; only 0.53% incremental benefit from batching with threaded, longest call 162→588 ms. 4K/4 spp A/B/B/A mean 80.661→60.533 s (~25% lower), summed trace submit/wait 77.284→57.149 s (~26% lower). 32 exact file comparisons including smoke, eight actual threaded conversions, completed sample histogram checks. No full optical or 32/64 spp claim. No defaults or install changes.

## Native GPU timestamp diagnostic (2026-12-15)

[Design and qualification runner](../penumbra-gpu-timestamps/README.md): opt-in tiled-final wgpu TIMESTAMP_QUERY, actual primary/intersect/shade/shadow/sum GPU pass intervals and per-bounce totals, sample span and host submit/map/wait/collect separately. Four bounded query slots, no extra explicit queue submission or device poll per pass; instrumentation overhead must be measured. Actual-source decoder/layout tests 3 passed, module metadata check against wgpu 30.0.2 passed. Shared independent compile lock busy; full integration build and Radeon profiling not run. No native per-kernel numbers yet; prior host timings remain distinct.

[Active queue profiling follow-up](../penumbra-gpu-timestamps/README.md): separate opt-in copies existing 4-byte queue headers; actual logical live/launched lanes and empty tile-sample counts per bounce, no shader change. Four isolated Rust tests and wgpu module metadata check passed; four synthetic analyzer tests passed. No native timing yet (shared independent compile lock held). New counterbalanced on/off/timestamp/occupancy study and conditional candidate selection preserve prior negative indirect results.

[First native GPU timestamps and queue study](../penumbra-gpu-timestamps/NATIVE-RESULTS.md): exact 0aba9b6 Cargo GPU build; 18 processes/36 exact comparisons. 640x360/8 spp counterbalanced: unprofiled stack 7.005 s/threaded 5.503 s; matching profiling differences -0.04% to +0.60%. Timestamp-only intersect 4.357→3.331 s, shadow 1.761→1.308 s; late five bounces ~63% of interval sum at 5–24% live lanes. Selective expensive-pass indirect prototype 983fc2c implemented, full build and native parity blocked by occupied compile lane; no candidate speedup yet. Preserve previous negative indirect outcomes.

[Selective sparse tail native result](../penumbra-sparse-tail/README.md): 14 processes/28 exact files; actual candidate 983fc2c compiled with private PR15 target. 640x360/8 spp threaded 5.462 s vs sparse 5.506 s (+0.805%), profiled GPU sample span 4.650→4.649 s. No throughput gain; keep off. Witness compile+link 0.763 s, rust-lld sampled ~0.121 s. No alternate-linker or production GPU claim.

[Sparse Tail 4K follow-up](../penumbra-sparse-tail/README.md#independent-resolution-holdout-3840x2160--4-spp): same verified binary, A/B/B/A 3840x2160/4 spp depth 8, threaded 60.183837 s vs sparse 60.289387 s (+0.1754%), host trace submit/wait 56.775611→56.878943 s, eight exact files, four threaded conversions, two sparse frames (20,400 scheduled indirect passes). Neutral, no default change; no 4K GPU timestamp attribution.

## Reproduction / reporting contract

For every promoted candidate record source revision, compiler/backend,
hardware, fixtures and settings, cold/warm execution order, all timing
samples, parity or explicit approved tolerance, memory peaks, cancellation
and failure behavior. Distinguish isolated source tests from full crate,
native GPU, hosted CI and installation. Negative and inconclusive trials
remain part of the record. Use public synthetic fixtures or aggregate
receipts; no private design files, render assets, local paths or
conversation links. Keep experimental defaults off until a measured
native acceptance gate and coordinated review.
