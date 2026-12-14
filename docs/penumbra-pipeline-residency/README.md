# Immutable per-device pipeline residency

## Implementation

Before this change every Run::new constructed its own shader module, layout
and five pipelines even on a previously used device. reset_tile already
reuses these objects within a still. The new optional one-entry cache on
Device keeps the exact generated WGSL source (at most 1 MiB) and binding
count with an Arc to the immutable pipeline set and matching layout. The
key covers shader substitutions for materials, HDR, aging, adaptive budgets
and other feature variants; no hash collisions or scene-count assumptions.
Different devices have different cache instances. Every job still allocates
its own geometry, parameter, queue, film, auxiliary and readback buffers and
bind groups. Nothing mutable is reused.

Enable only in a qualification process:

    SOLIDCRAFT_EXPERIMENTAL_PIPELINE_RESIDENCY=1

Unset or any other value leaves retention disabled. The original pipeline
creation logic is extracted into the helper; it runs before buffer creation
rather than after binding creation. Cache publication is after both setup
error scopes complete and the device health check. A busy cache lock bypasses
lookup/publication; concurrent misses may compile independently. Replacement
does not invalidate an active job's Arc. No persistent disk cache, shader
change, new GPU binding or geometry lease. Retaining one set limits the
number of *idle* resident variants, not driver memory in bytes or live
concurrent jobs; measure memory and device recovery before default promotion.
An unhealthy device is rejected by the existing health checks.

## Native isolated qualification on 2026-12-14

RX 9070 XT, Vulkan/RADV Mesa 26.3.1-arch3.5, Rust 1.99.1, wgpu 30.0.2.
The actual helper is linked into native.rs against existing wgpu/pollster
rlibs; no whole-crate/application compilation. Used the shared build,
software-render and Radeon-exclusive locks, an isolated driver-cache and
runtime directory, no installed build changes. Initial witness failed
because it requested the generic downlevel limit of 4 storage buffers,
rather than the renderer's 8 (base layout requires 6). Corrected the
witness limit to match the real device admission; all subsequent checks
passed.

Nine independent synthetic five-stage dispatch chains gave exact expected
integer results, including different per-job buffers and use of an old
handle after replacement. Exact source hit, binding-count miss, source
miss and replacement verified. The actual assembled **base Penumbra WGSL**
compiled all five compute pipelines successfully; changing its aging
switch or binding count missed the cache. This is native shader/pipeline
qualification, not a rendered-image parity test of Run::new.

| Order | Mode | Setup wall (ms) |
| --- | --- | ---: |
| 1 | Uncached, populate | 738.177234 |
| 2 | Resident hit | 0.002527 |
| 3 | Resident hit | 0.001554 |
| 4 | Uncached, warm driver | 10.118638 |

Raw timings in [timings.csv](timings.csv). Timed region is only the
pipeline helper, error-scope completion and cache lookup/publication where
applicable, not scene preparation or GPU tracing. First and last misses
have different driver cache states. Two hits are not a statistical latency
study. Do not extrapolate the first miss to every frame, or claim a full
render speedup. At this scale warm recreation saving is ~10 ms per matching
job; potential larger benefit in shader-variant-heavy workloads needs
measurement. A different shader variant evicts the one-entry cache.

## Reproduce

From repository root, with the compatible pinned wgpu and pollster rlibs
and their dependency directory from a native build:

    rustc +1.99.1 -O --edition 2024 -L dependency="$DEPS" \
      --extern wgpu="$WGPU_RLIB" --extern pollster="$POLLSTER_RLIB" \
      docs/penumbra-pipeline-residency/native.rs -o /tmp/pipeline-probe
    /tmp/pipeline-probe

Use the shared GPU/build locks, an idle Radeon, Vulkan adapter selection
and isolated driver cache. The test deliberately selects RX 9070 XT.
No private inputs are needed. Do not run simultaneously with production
or another agent's GPU job.

## Next gate

Actual crate/Run integration test, base and optional shader variants,
fresh per-job buffers and film output (RGBA/alpha/PNG/EXR), concurrency,
allocation and device-loss paths, cancellation, retained memory, and
cold/warm full still and consecutive-frame timings. Coordinate Dot's
single build lane; keep disabled by default until qualified. Separate
device/session persistence and resource uploads from pipeline-only time.
