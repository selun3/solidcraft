# Render / Penumbra / Animation performance integration

Scope: this fork-only draft integrates rendering and export performance
without replacing the separate Animate UI/UX work. Base is upstream main
`1a6aca7b9b8219dc95f1da745f62d42110ba1270` (2026-12-14).
No source PR is closed or merged by this integration.

[Dense CAD Final tile measurements](DENSE-TILES-ABBA.md) compare the automatic
selector on two moving 1080p scenes and list the remaining qualification gates.

## Product code candidates in the branch

| Source | Scope | Qualification on this branch |
| --- | --- | --- |
| [#28767](https://github.com/tangency-labs/solidcraft/pull/28767) | Relative GPU subnormal rounding | Ported; native tests pending |
| [#29410](https://github.com/tangency-labs/solidcraft/pull/29410) | Device geometry buffer limits and shared memory admission | Ported; native tests pending |
| `3338f290e64e`, `23903486c4ad`, `2acfd9da0552` | Exact opaque layout reuse, fail-closed BVH refit, whole/tiled parity witness | Ported with dynamic host memory reconciliation; native tests pending |

The BVH port retains checked tiled accounting and the registered pool ceiling,
deducts the bounded cache reserve, and preserves a rebuild fallback.
Do not treat an unchanged layout as permission to reuse stale material data.

## Recovered research artifacts (not active features)

| Artifact | Source |
| --- | --- |
| [Pair replay](../penumbra-pair-replay/README.md) | [#32062](https://github.com/tangency-labs/solidcraft/pull/32062) |
| [RT contact qualification](../penumbra-rt-query/README.md) | [#32166](https://github.com/tangency-labs/solidcraft/pull/32166) |
| [Hybrid RT](../penumbra-hybrid/README.md) | [#32167](https://github.com/tangency-labs/solidcraft/pull/32167) |
| [Persistent GPU sessions](../penumbra-persistent/README.md) | [#32387](https://github.com/tangency-labs/solidcraft/pull/32387) |
| [Direct RGBA](../penumbra-raw-video/README.md) | [#32389](https://github.com/tangency-labs/solidcraft/pull/32389) |
| [Incremental atlas](../penumbra-atlas-range/README.md) | [#32390](https://github.com/tangency-labs/solidcraft/pull/32390) |
| [Secondary RT](../penumbra-secondary/README.md) | [#32399](https://github.com/tangency-labs/solidcraft/pull/32399) |
| [Local replay selection](../penumbra-local-replay/README.md) | [#32405](https://github.com/tangency-labs/solidcraft/pull/32405) |
| [Exact replay continuation](../penumbra-replay-resume/README.md) | Local reference, research transform and receipts recovered separately |

Research patch applicability is not production readiness. Most public patches
require rebasing onto current interfaces. The direct RGBA benchmark must
be replaced by a typed bounded frame sink, not its stdout/empty PNG hook.
Protected RT still has a nearest-hit material discrepancy relative to the
classic path. Do not enable it by default. Relative performance numbers
from different binaries, scenes or cache states are not additive.

## Additional source custody (local candidates, not yet ported)

The following candidate tips have been located in independent development
trees and their commit series archived locally. These identifiers record
provenance, not links to public GitHub objects or a claim that the source
has been integrated. No private scene assets or local paths are included.

| Family | Original candidate tip | Next dependency |
| --- | --- | --- |
| Composed BVH / scattering | `0919018e97b0` | Reconcile only missing behavior after BVH port |
| CAD pose and first-hit provenance | `294cbcbb7982` | Canonical geometry identity |
| Rigid TLAS refit | `10571457bf8a` | Hardware RT adapter and fallback |
| Closed-media SSS / path budget | `4ab58abc6b30`, `5912261d2f51` | Optical and precision qualification; quality feature |
| Native path guiding | `3a4567726204`, `f42a7305865c` | Retained resource ownership and scene identity |
| Finite light tree / immutable uploads | `a7eb3ad600ba`, `3585b6cc3714` | Native lease and sampling parity |
| Temporal native consumer / quality | `328bc96574f0`, `2c1af9bbe5bf` | Frame identity, optical veto, linear HDR and history bounds |
| Combined temporal / guiding | `f81e3cc3ad0a` | Independent qualification of constituent changes |
| Native MP4 anchor / fallback | `923d2f0741c0` | Separate Animate export contract; bounded dispatch |
| Manifold light transport | `234c13cfc91d` | Visibility / energy qualification |
| Rendering default / Shots | `a9cb59cfa273`, `8e29b489f89b` | Existing Rendering workflow PRs; separate product UI |
| Video cold-start recovery | `bbc7e52ec6d8` | Animate native export contract |

Other local experiments (adaptive sampling, compaction, HDR/MIS, video
transport profiling, RT filtering, optical microgaps) require additional
source and dependency reconciliation. Do not promote solely on directory
names or earlier discussion.

## CPU preparation candidates (runtime opt-in)

[Original deterministic parallel BVH and geometry packing qualification](../penumbra-parallel-preparation/README.md)
and [runtime opt-in / combined qualification](../penumbra-parallel-preparation/runtime.md).
Four isolated correctness tests and three explicit CPU benchmarks pass.
A synthetic 2,258,676-triangle random capture took 833.861 vs 298.483 ms
for combined preparation (2.79x), exact bytes; no full-render speedup
or native GPU claim. Serial is the default.

[Research record and next experiment designs](RESEARCH.md) preserves
architecture, references, prior results, negative findings, priorities,
ownership and acceptance criteria for subsequent optimization rounds.

## Native pipeline residency and recovered negative evidence

[One-entry per-device immutable pipeline cache](../penumbra-pipeline-residency/README.md): opt-in runtime path, exact source/layout, native shader and synthetic dispatch witness passed. [Sparse dispatch historical controls](../penumbra-dispatch-occupancy/README.md): both indirect approaches regressed inexpensive stages; dense remains the baseline.

## Sequence optimization and coordinated qualification

[Bounded sample batches, sequential scanline device, atlas and direct RGBA8](../penumbra-validation/SEQUENCE.md) are implemented as opt-in or explicit API routes. [Validation protocol and executable dry-run planner](../penumbra-validation/README.md) includes the staged native matrix, remaining research dependencies and manual integration gates.

## Canonical threaded BVH and exact geometry storage

[Implementation, native source qualification and recovered near-first evidence](../penumbra-threaded-bvh/README.md): opt-in stackless canonical order and bounded sequential geometry buffers. Seven isolated tests passed (three benchmarks not run); actual-source native dense 11 files per arm exact, 44 optical output pairs exact with threaded requested. Full pinned Cargo/CI, software and 4K representative tests remain pending. The [runner](../penumbra-validation/run.py) now plans 1,120 native processes per cache mode.

## Sequential CPU layout residency

[Expanded exact layout cache](../penumbra-scanline-layout/README.md) is integrated as an explicit scanline opt-in, retaining the original application-host budget. Three actual-source tests passed in each of two preparation configurations; pinned native qualification remains pending. The [runner](../penumbra-validation/run.py) now plans 1,152 processes per cache mode.

## Cached-order parallel packing

[Follow-up and qualification](../penumbra-scanline-layout/README.md): exact layout hits/refits now share the bounded parallel serializer. Isolated CPU suite 12 passed; four timing benchmarks remain unexecuted in this round. No new switch or native claim.

## Native four-arm sequence qualification

[Report and raw aggregate receipts](../penumbra-four-arm/README.md): compare exact base/cache/parallel/both, separate startup, preparation, trace waits and complete frame/encode. 28 native measured arms, 496 exact file comparisons and four matching synthetic MP4s. Parallel-only advanced; combined regressed versus it. Recent-pose correction remains separate. Adaptive subset of the full planned matrix, not a production 4K or application export qualification.

## Dense private CAD holdout

[Native report and aggregate receipts](../penumbra-dense-cad/README.md): 1.204M triangles; full geometry rejected, filtered opaque control exact in 24 file comparisons. Parallel-only -7.50% at 640x360/4 spp, negligible -0.20% at 1080p/8 spp. GPU tracing-dominated workloads need separate optimization; no full optical/4K claim.

## Dense canonical threaded BVH at 4K

[Native report and aggregate receipts](../penumbra-dense-threaded/README.md): same 1.204M-triangle filtered private CAD holdout, only canonical threaded BVH enabled, actual conversion and byte-identical output confirmed. 1080p/2 spp -23.71%, 4K/2 spp -24.56% total frame wall, 20 exact file comparisons including smoke. Higher-sample and full optical admission qualification pending; not a default change.

## Dense tiled phase profiling and batch interaction

[Native report and receipts](../penumbra-dense-batches/README.md): optional aggregate phase timing and actual completed sample histograms. 640x360/8 spp batching has negligible benefit and materially longer waits. Threaded alone advanced to 4K/4 spp, mean 80.661→60.533 s; trace submit/wait ~26% lower. 32 exact file comparisons, no default change.

## Native GPU timestamps

[Diagnostic and runner](../penumbra-gpu-timestamps/README.md): opt-in per-stage/per-bounce GPU intervals and separate host submission, wait and collection. Bounded query resources; exact profile on/off comparisons required. Three isolated CPU checks and wgpu module metadata check passed; full native integration/driver qualification blocked by shared compile lane.

[Active queue and automated analysis follow-up](../penumbra-gpu-timestamps/README.md): independently opt-in active queue receipts and complete-study analyzer, four Rust and four synthetic Python checks passed; native overhead and counters unqualified.

[Native GPU timing evidence and selective traversal candidate](../penumbra-gpu-timestamps/NATIVE-RESULTS.md): exact GPU crate build at 0aba9b6; 18 native processes/36 exact comparisons, ~99.9% of summed pass intervals in intersection and shadow. Targeted indirect candidate 983fc2c remains unqualified; no full-HD/4K timestamp or production-optical claim.

## Verification gates

- [x] Source PR cherry-picks and whitespace check.
- [x] Recovered replay reference: 15,600 cases, zero mismatches;
  16,126 stale-ticket rejections, matching archived receipt.
- [ ] Compile and run unit tests at the actual integration HEAD.
- [ ] Native Radeon and software Vulkan parity, including optical contacts.
- [ ] Exact linear / alpha and display comparison; document any justified
  approximation rather than treating few changed pixels as automatic parity.
- [ ] Cold/warm repeated end-to-end video and still benchmarks with equal
  seeds/settings; peak RAM/VRAM, cancellation, pause, restart and output
  validity. Do not overlap GPU tests with other jobs.
- [ ] Review candidate source before publishing; do not copy private scenes,
  raw renders, binary build products, tokens or local machine paths.
- [ ] Review actual combined diff and CI before marking ready.
