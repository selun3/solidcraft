# Penumbra native qualification: coordinated, staged, fail-closed

Owner: #15 performance. This document and run.py are the planned
qualification of the new preparation, pipeline, batch, sequence and
atlas routes. Run only on a clean, pinned revision supplied by Dot in
the **single existing integration lane**. This branch is a review draft,
not the installed build. No new integration branch, automatic queue
resume, background service or install step. No native results are
claimed just because a case is planned.

## Invocation and admission

The default is a dry-run plan, which does not build or render:

    python3 docs/penumbra-validation/run.py --stage smoke --backend hardware

After Dot confirms availability, use its existing checkout and target
directory; do not create a competing target or branch. From that
checkout (which must contain this script):

    python3 docs/penumbra-validation/run.py --stage smoke --backend hardware \
      --execute --expected-head "$(git rev-parse HEAD)" \
      --target-dir "$DOT_TARGET_DIR" --out "$NEW_RECEIPT_DIR"

For actual execution, independently verify the expected full SHA from
Dot rather than treating an arbitrary current checkout as qualified.
The runner refuses dirty or mismatched HEAD, missing existing target,
existing receipt directory, unavailable shared locks, insufficient RAM
or disk, elevated full memory PSI (avg10 > 0.25%) and a busy/mismatched Radeon. It acquires build, software-render,
Radeon validation, GPU-exclusive and independent compile locks without
waiting, holds them while running, and stops on first failure or parity
mismatch. It uses hardware/forced RADV or software/forced lavapipe;
verify adapter in the logs and reject fallback. No private asset paths
are embedded. The runner is Linux/Andromeda-specific; cross-platform
review is a separate gate.

The runner uses a fresh Python resource wrapper (no GNU time dependency); success and failure propagation were checked on the host. It invokes isolated CPU qualification, real crate wavefront
tests (record filtered/ignored/skipped explicitly), builds selected
examples on the existing target, and runs each candidate in A/B/B/A
order with fresh processes. It clears experimental settings and sets
only the intended seven options. Default driver cache is shared per
comparison; use --cache-mode fresh for independent disk-cache arms.
Driver in-process cache, first device startup and warmed frame costs
are different things; report separately. Save process wall time,
fresh Python resource wrapper peak child RSS (Linux KiB) in logs, sampled device-wide VRAM, exit status, SHA,
exact output hashes and every raw observation locally. Timeouts fail
the stage; no automatic continuation. Review logs before publishing
aggregate receipts; never publish private input, raw render, local
filesystem paths or sensitive document information.

## Staged automatic matrix (planned, not executed)

| Stage | Radeon | Software Vulkan | Main purpose |
| --- | ---: | ---: | --- |
| Smoke | 12 | 12 | Three cases, baseline vs all opt-ins, A/B/B/A |
| Matrix | 364 | 308 | 13/11 cases, five single-factor settings + two combined settings |
| Factorial | 92 | 92 | 24 profiles (23 comparisons with reference) on dense mapped sequence |
| Stress | 16 | — | UHD host, 4K/8K 2x raw scanlines, dense 4K admission/render |
| Threaded | 104 | 88 | Canonical stackless alone and with the original four options |
| Resident | 16 | 16 | Geometry residency alone and all six on both scanline fixtures |
| Layout | 16 | 16 | CPU layout residency alone and all seven on both scanline fixtures |
| Total | 620 | 532 | 1,152 native example processes per selected cache mode |

The total includes repeated reference arms, not 1,152 distinct scenes
or passed checks. Start with smoke; stop if it fails. Run matrix next,
then targeted factorial, threaded, resident, layout and stress. Do not launch all stages in parallel.
Use fresh-cache repeats for representative pairs, not as evidence of
warm speedup. The factorial varies parallel CPU off/on, pipeline cache
off/on, samples per wait 1/2/4, atlas off/on, with threaded, geometry and CPU layout residency off. It uses the 66,048-triangle
mapped sequence so all four switches have an opportunity to engage. The threaded stage covers the matrix fixtures with the threaded route alone and combined. The resident and layout stages exercise the two sequential scanline fixtures only; application-host jobs cannot activate those expanded caches.
Record actual route activation/counters; if an option bypasses, mark
that cell as fallback rather than qualifying its fast path.

Cases use existing public synthetic fixtures:
- Fresh/resident scanline device, 13 spp, 2x, irregular 31x17 tiles,
  moving geometry/camera/seed, sink error and cancellation/recovery,
  exact display RGBA8, texture edit and upload counters. Dense variant
  exercises parallel preparation. Default and each experimental arm
  must produce equal output file sets and bytes.
- Tiled vs standard image host, 1x and 2x reconstruction, lens,
  motion refit, cancellation; narrow/degenerate geometry recovery.
- Small high-resolution streaming witness, aging, crossing and
  absorbing contacts, finite slab, analytic and closed-mesh glass.
- Large capacity and 50 optical volume controls on Radeon; verify
  documented capability rejection and no unreported fallback.
- Full-raster 4K/8K stress examples use their existing low-sample
  settings; these are capacity/tiling checks, not representative
  32-spp performance benchmarks.

## Additional required gates (explicit native/manual, not runner claims)

| Gate | Fixtures and assertions |
| --- | --- |
| Build and static | repository CI command, full GPU/render/engine tests, rustfmt, clippy, pinned Cargo.lock; optional shader variants including HDRI + atlas, aging, caustic fixture/adaptive, mixed optical; fail on unsupported capability unless expected refusal |
| Precision | relative subnormal arithmetic, signed zero, edge/vertex hits, coincident surfaces, microgaps, dielectric contacts, reflected and transmitted shadows, nested/absorbing media and dispersion; exact primitive/occurrence/material and hit distance, no missing pixels or diagnostics |
| Geometry admission | empty/degenerate input, 8,192 ordinary cache boundary, 131,072 expanded scanline boundary, 65,535/65,536/65,537 parallel boundary, 150k, 0.73M, 1.25M, 2.26M synthetic triangles, device storage/address limits, high supersampling, host pool under concurrent jobs, allocated bytes and expected rejection |
| Cache invalidation | identical capture, changed appearance/normals, tie changes, signed-zero/nonfinite geometry, topology/add/remove/reorder, camera-relative origin, changed atlas length/alignment/capacity, texture/HDR switch, shader source/binding change, device retirement and reopen |
| Pipeline & memory | cold/warm device creation, variant churn, two simultaneous hosts/jobs with independent buffers, one-entry eviction, process peak RSS and device-wide VRAM, repeated 100+ frame sequence; retained allocation plateau, no extra unaccounted pool credits |
| Batches | 1/2/4 at spp 1,2,3,4,11,12,13,16,32,64,128; depth 1,2,4,8,16; progressive checkpoints, adaptive fallback, exact ordinal/film/alpha, no stale samples after tile reset; time to first preview and pause/cancel acknowledgement, 30 s batch timeout and failure recovery |
| Atlas & sink | identical atlas zero second logical bytes; small and scattered edit, resize, >8 MiB bypass, CPU/GPU bytes and transfer latency; no stale texture after cancellation/error; raw RGBA8 exact to decoded PNG and scene-linear presentation, color metadata, alpha, partial writer/pipe failure and discard |
| Animation (#19 owner) | CAD and Penumbra MP4 actual UI export, first cold export, warm export, moving geometry/camera/lights, 24/30/60 fps, pause at frame boundary, resume/cancel, change document, encoder early exit/disk failure, decoded frames/timebase/count/VUI and output atomically published; do not reuse old screenshots |
| Quality (#18 owner) | opt-in SSS, temporal reconstruction, light tree and optical materials in combined build; compare equal spp/depth/seeds and matched temporal sequence, no image quality changes attributed to performance without evidence |
| Whole-job performance | public opaque and mixed-material synthetic fixtures, 1080p and 4K, 32/64 spp depth 8, actual consecutive absolute poses and 4K reference sequence; report CAD capture/preflight, BVH, packing, uploads, compilation, tracing, readback, display/encoding, total wall, RSS and VRAM separately; cold/warm, at least 3–5 repetitions, interleaved orders |
| Recovery | cancellation before admission, during preparation/tracing/encoding/row output, stale job/preview, resource allocation rejection, device loss or deliberate test seam, timeout, competing render; no final publication on error, work leases released, next valid request succeeds |

For exact optimizations require byte-identical canonical geometry and
linear RGBA/alpha on the same backend and settings, then exact
presentation bytes. Across different backends compare documented
numerical tolerance and diagnostics rather than assuming byte identity.
For deliberately approximate RT or quality techniques there is no
implicit tolerance: characterize max/RMS and percentile channel errors,
pixel locations, primitive/material identity, alpha, temporal stability,
PSNR/SSIM where appropriate, and get explicit acceptance before using a
nonexact route. Separate correctness and instrumented/timing runs.

Performance acceptance must be decided after observed variance and
whole-job time, not theoretical work counts. Keep exact-quality
baseline, report median/range, distinguish cold and warm, and reject
systematic regressions or worse cancellation/peak-memory behavior.
A useful stage-only win is not automatically a default change.

## Remaining research implementation dependencies

- Exact replay continuation: archived research transform assumes
  retained-crossing, stackless traversal and protected RT pipeline;
  current #15 now has a canonical threaded cursor as an opt-in, but still lacks the retained-crossing/replay contract.
  Port the prerequisite exact crossing/replay path as a scoped,
  independently qualified change first; no blind patch application.
  Verify checkpoint generation/ownership, complete traversal state,
  analytic and optical state, capacity and stale-ticket fallback.
  Then compare restart vs resume within the same mode and against
  classic reference on opaque, optical, low/high-replay holdouts.
- Protected hardware RT: earlier nearest-hit material/occurrence
  discrepancies remain unresolved. Do not promote missed or accepted
  hits on a heuristic certificate. Qualify against exact classical
  traversal, including near-coincident/edge and medium transitions.
- [Canonical threaded BVH and geometry residency](../penumbra-threaded-bvh/README.md) are implemented and have partial native controls; the complete matrix is pending. Recovered near-first experiments remain archival.
- Near-first pruning, local BLAS/TLAS, larger BVH cache: qualify
  deterministic tie/ordering, conservative bounds, allocation leases
  and independent holdouts; no inferred equivalence from geometry-only
  controls. Keep classic fallback and retained source receipts.
- General sparse dispatch: two previous native controls regressed.
  Do not enable just to complete a checklist. Only new expensive
  traversal-specific timing could reopen it.
- Session/atlas/direct RGBA: implemented renderer-side; application
  export consumer remains #19 and needs coordinated integration and
  parity. Do not create a second host/export path.

Final gate: record exact review SHA and integrated SHA separately, the
executed cases and raw receipts, hosted CI statuses, installation state,
and any unresolved manual gates in #17's performance row. Do not mark
skipped checks as green. No merge or install without review.
