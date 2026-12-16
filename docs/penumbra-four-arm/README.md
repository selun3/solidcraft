# Four-arm Penumbra sequence qualification — 2026-12-15

## Provenance and scope

Read shared index #17 before starting. Actual remote #15 head and clean
local implementation were **57432613fc9a44e2155faffc6e78af4c53ba4c76**;
PR review base was 1a6aca7b9b8219dc95f1da745f62d42110ba1270.
The latter was **not** used as a timing baseline. The controlled
reference and candidate both use the same instrumented source
**7cb27c321310fce2d6564e86e2b85ead87e51e8c**, with the implementation
unchanged and phase/route receipts added. The reference has both
experimental flags off; candidate profiles vary only the two flags.
The previous local correction measured by Dot is not part of this
implementation. It retains a recent refitted pose; no results from
that separate patch are attributed to this head.

Andromeda, Ryzen 9 9950X3D, RX 9070 XT, forced Radeon Vulkan ICD/device
1002:7550, Rust 1.99.1. The actual GPU crate compiled with Cargo
`--locked --offline --profile ci` on the existing shared target.
The full Cargo example invocation was canceled after producing the
GPU library because it was still compiling unused Engine dev
dependencies; its known child was also stopped. No other job was
interrupted. The example was successfully linked directly with
Rust 1.99.1, opt-level 1, against that library and matching direct
dependency fingerprints (see [build receipt](receipts/build.json)).
Not a full workspace/hosted CI build. All measured arms used this
single exact binary. Shared build/software-render/independent-compile
and Radeon validation/exclusive locks were held during measurements;
waited for full memory PSI <=0.25% and GPU idle before starting.
Installed Selune release 56c22b55333b441bca366160176c2e38efb6f47b
was unchanged; no long SELENE render resumed.

## Method

Public generated 66,048-triangle plate, fixed seed 37, depth 8, 1x,
128x96 tile size. Continuous absolute translation by 0.125 per frame
and repeated moved poses (three frames each after initial pose).
Four-arm short run: 128x96, 8 spp, 8 frames, two counterbalanced
orders base/cache/both/parallel and parallel/both/cache/base.
Fresh process and one retained device per arm. Only flags:

| Profile | SCANLINE_LAYOUT | PARALLEL_PREPARATION |
| --- | ---: | ---: |
| base | off | off |
| cache | 1 | off |
| parallel | off | 1 |
| both | 1 | 1 |

All other experimental switches cleared. The warm-up reference
process for each fixture is retained separately, and warms the
isolated disk driver cache. First frame of each measured process
(device startup + first preparation) is distinct from later frames.
The first fixture warm-up may incur driver compilation; subsequent
fixtures sharing its cache are not uniformly cold. No claim of
statistical generalization from two arms per mode.

Phase instrumentation: device opening/preflight, preparation
(lowering, BVH/packing, buffers, pipelines and setup), tracing
submission/wait CPU wall, readback/merge, row sink (EXR and display),
render total. Frame wall includes synthetic scene generation,
EXR completion/sync and PNG encoding. Tracing is host wall, not GPU
timestamp; preparation includes pipeline setup and uploads, not
just BVH. Tile resets and remaining overhead are in render total.
Process wall includes startup, destruction and 20 ms polling;
RSS is fresh child peak, VRAM sampled device-wide, not attributable
allocation. Phase timings add instrumentation overhead equally to
all arms. The draft instrumentation also reads phase clocks when the
diagnostic flag is absent; gate these reads before production promotion. No extrapolation to 4K or CAD capture/export.

## Short results

Two measured sequences per profile and fixture; below mean of
frames 1–7 across both arms (ms). First frame is mean across both
arms, with warm disk driver cache and new device.

| Fixture | Profile | First | Preparation | Trace wait | Full frame | Reduction vs base |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Motion | base | 66.474 | 35.364 | 3.116 | 43.920 | — |
| Motion | cache | 74.910 | 27.473 | 3.091 | 36.439 | 17.03% |
| Motion | parallel | 46.603 | 20.056 | 3.070 | 28.383 | 35.38% |
| Motion | both | 46.887 | 21.680 | 3.052 | 30.214 | 31.21% |
| Repeated moved poses | base | 65.115 | 35.769 | 3.106 | 44.235 | — |
| Repeated moved poses | cache | 72.138 | 27.231 | 3.114 | 35.965 | 18.70% |
| Repeated moved poses | parallel | 45.817 | 20.844 | 3.048 | 29.221 | 33.94% |
| Repeated moved poses | both | 46.618 | 21.617 | 3.133 | 30.230 | 31.66% |

First motion warm-up cold frame: 895.792 ms (130.201 opening,
748.826 preparation). Repeated-pose warm-up first frame 70.714 ms
because the same disk cache had already been populated. Do not mix
these with warmed-process means.

All 16 measured short arms produced 16 identical PNG/EXR files each
against their fixture reference. The cache-enabled sequences each
recorded **1 build, 0 exact hits, 7 certified refits, 0 bypasses**,
retaining 4,780,000 bytes. This includes the repeated moved-pose
fixture: the published cache keeps the original build key, so
repeating a refitted pose still pays for refit. This confirms Dot's
separate recent-pose correction is relevant, not that it is already
present. Both arms logged one actual parallel build and seven
actual indexed parallel packs per sequence. Parallel-only logged
eight actual parallel builds per sequence. Uncached arms' zero
LayoutStats fields mean no cache counters, not zero builds; the
uncached Run path packs/builds each frame. No inference of activation
from matching images alone.

The combination is **6.45% slower** than parallel alone for motion
and **3.45% slower** for repeated moved poses, despite matching
images. Warm cache-only saves 17–19% versus serial reference but
slows the first frame; combined savings are not additive. Peak
child RSS (max of two arms, KiB):

| Fixture | Base | Cache | Parallel | Both |
| --- | ---: | ---: | ---: | ---: |
| Motion | 68,256 | 77,516 | 67,792 | 78,224 |
| Repeat | 68,612 | 78,032 | 67,384 | 78,556 |

Device-wide sampled VRAM peak 1,751,994,368 bytes across these arms;
not proof of identical job allocations. No timing claim for Dot's
separate local correction (reported 21–23% without parallel and
1–4% with it).

## Expanded winner comparison

Only parallel-only advanced against base: 320x240, 16 spp, 12
frames, one A/B/B/A order per fixture (four arms, two repeats per mode). Mean
frames 1–11, ms:

| Fixture | Profile | First | Preparation | Trace wait | Full frame | Reduction |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Motion | base | 107.044 | 35.620 | 42.671 | 102.271 | — |
| Motion | parallel | 94.525 | 19.441 | 42.359 | 84.957 | 16.93% |
| Repeat | base | 108.580 | 35.715 | 43.427 | 102.292 | — |
| Repeat | parallel | 98.575 | 19.775 | 42.153 | 85.643 | 16.28% |

All eight arms had 24 exact PNG/EXR files per arm; all 24 parallel
builds per fixture were observed. Warm preparation ~44–45% lower,
but tracing dominates a larger fraction of frame time. Peak RSS
motion 71,196 -> 68,324 KiB, repeat 69,168 -> 67,440 KiB
(max per mode); sampled device VRAM unchanged. First cold motion
warm-up frame 832.901 ms, repeated warm-up 109.227 ms.
No activation of scanline layout here.

## Glass and reflective metal: native frames + H.264

Synthetic plate plus moving analytic absorbing glass box and metallic
reflective box, small camera yaw change, 256x192, 16 spp, depth 8,
six frames at 24 fps. Renderer is the actual native scanline API;
the PNG frames are passed to real FFmpeg libx264 (CRF18, fast,
one encoder thread, yuv420p). This is a short end-to-end synthetic
render/encode witness, **not the existing Animation application's
export job**; no claims about CAD capture or its UI scheduling.

| Profile | First frame ms | Warm preparation ms | Warm trace wait ms | Warm full frame ms |
| --- | ---: | ---: | ---: | ---: |
| base | 334.092 | 45.635 | 241.881 | 300.883 |
| parallel | 312.223 | 25.489 | 231.633 | 269.808 |

Warm full frame -10.33%, preparation -44.15%. Trace wait varied
between arms; do not attribute its difference to a CPU packing
optimization. 12 actual parallel builds across two sequences.
All four arms matched all 12 PNG/EXR files; all four H.264 files
also matched SHA-256 and six decoded frame hashes, so no additional
flicker/edge/glass/reflection differences versus this exact reference.
No approximate path was enabled, no perceptual quality or general
glass correctness claim.

Full render process + real encode, seconds (encode separately):

| Order | Profile | Render process | Encode | Combined |
| --- | --- | ---: | ---: | ---: |
| 1 | base | 1.872 | 0.199 | 2.071 |
| 2 | parallel | 1.670 | 0.040 | 1.710 |
| 3 | parallel | 1.709 | 0.040 | 1.749 |
| 4 | base | 1.872 | 0.039 | 1.910 |

The first encoder invocation is slower; compare the warmed last
base (1.910 s) with the two parallel arms (1.710/1.749 s), not a
claim that CPU preparation improves encoding. Peak RSS base 69,100
vs parallel 67,076 KiB; device-wide VRAM peak unchanged.
Optical layout bypass is an existing admission rule, not exercised
with the cache switch in this expanded optical test.

## CPU checks

After native measurements, reran the actual-source isolated CPU suite
with parallel preparation requested under the shared compile locks:
12 passed, 0 failed, 4 timing benchmarks ignored. See
[CPU receipt](receipts/cpu-tests.txt). No skipped benchmark is
reported as passed.

## Decision and next gate

- Parallel preparation alone is the only winner advanced in this
  run. Keep as an explicit opt-in candidate for >=65,536-triangle
  scenes when the bounded worker pool and host memory are available.
  Exact output and actual route activation were observed in opaque
  motion, repeated poses and the glass/metal fixture. Keep original
  serial fallback for small/busy cases.
- Cache alone is useful for serial preparation on these dense
  sequences when RAM permits, but the first-frame penalty and
  repeated-refit miss mean do not change defaults. Port/review Dot's
  last-refitted-pose correction as a separately identified candidate
  and rerun matched four-arm tests with counters.
- Do not combine cache and parallel automatically on current head:
  both regress versus parallel-only. Do not infer additive gains.
- Further representative 1080p/4K, dense 0.73–2.26M meshes,
  actual application Animation MP4 and independent holdouts, pinned
  full crate tests/CI, cancellation and memory-budget tests remain
  pending. The full 1,152-process matrix was not executed: this
  adaptive subset was deliberately selected per the request.
- No defaults, application installation or long SELENE queue changed.

## Reproduction and receipts

From the exact instrumented revision build the native example:
`cargo +1.99.1 build --locked --offline --profile ci -p solidcraft-gpu --example penumbra_perf_sequence`.
Use Dot's existing target and acquire shared locks in established
order; do not run against installed executable. Validate clean pinned
source and binary SHA. The direct link used here is documented in
build.json (artifact names and digests, no local paths).

```sh
python3 docs/penumbra-four-arm/run.py "$EXAMPLE" "$NEW_OUT" --fixtures motion repeat --frames 8 --width 128 --samples 8 --cycles 2 --source 7cb27c321310fce2d6564e86e2b85ead87e51e8c --implementation 57432613fc9a44e2155faffc6e78af4c53ba4c76
# Repeat with --frames 12 --width 320 --samples 16 --modes base parallel
# Glass: --fixtures glass --frames 6 --width 256 --samples 16 --modes base parallel --encode
```

[Summary CSV](receipts/summary.csv), [short](receipts/short),
[expanded](receipts/expanded), [glass](receipts/glass) contain raw
per-frame and process timing/activation counters, warm-up receipts
and public synthetic file hashes. 28 measured native sequences,
five reference warm-ups, 496 file comparisons against reference
(including repeated reference arms), and 24 decoded video frames
across four arms. No private captures or binary output published.
