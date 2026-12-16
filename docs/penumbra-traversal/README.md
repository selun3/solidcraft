# Opaque traversal and unrolled BVH slab tests

Tested source `3417964391c01deb161d0d75f8f91bed5a594b57` on RX 9070 XT, Vulkan/RADV. The driver emitted its non-conformance warning. Both options remain experimental and off by default. Each comparison uses the same native binary and canonical threaded BVH. This study uses a filtered opaque basic-PBR capture with 981 bodies and 1,204,109 triangles. Preflight removed 82 narrow triangles. Results apply only to this control.

Mean seconds per frame across two independent unprofiled processes per row. Negative changes indicate less elapsed time relative to threaded at that resolution. The 640 screen reverses the order of the four variants on the second pass. Larger runs use A/B/B/A. Depth 8, 1×, seed 37.

| Film | spp | Mode | Seconds | Change |
| --- | --- | --- | ---: | ---: |
| 640×360 | 8 | threaded | 5.4483 | +0.00% |
| 640×360 | 8 | threaded-opaque | 4.8822 | -10.39% |
| 640×360 | 8 | threaded-unroll | 4.9523 | -9.10% |
| 640×360 | 8 | threaded-opaque-unroll | 4.4398 | -18.51% |
| 1920×1080 | 4 | threaded | 17.2344 | +0.00% |
| 1920×1080 | 4 | threaded-opaque-unroll | 13.4513 | -21.95% |
| 3840×2160 | 4 | threaded | 59.8191 | +0.00% |
| 3840×2160 | 4 | threaded-opaque-unroll | 46.3759 | -22.47% |

One profiled process per mode at 640×360 supports a traversal improvement. GPU timestamps for intersection fell from 3240.8 to 2663.9 ms and shadows from 1279.1 to 886.9 ms with both changes. Larger runs have host wall timings only. See [process receipts](receipts) for ranges, counters, binary SHA-256, memory and per-bounce timings.

## Reproduction

Build solidcraft-gpu with pinned Rust 1.99.1 in the ci profile. On Andromeda the private target wrapper is `~/.cache/solidcraft-performance-pr15/perf-build build solidcraft-gpu`. Reuse the matching native witness under the shared Radeon lock. Pass a fresh private directory containing render and geometry.bin to [run.py](../penumbra-gpu-timestamps/run.py) followed by width, spp, 1, three private camera coordinates and the exact mode list in each manifest. Run [analyze.py](../penumbra-gpu-timestamps/analyze.py) on the resulting timestamp directory. The private input and witness are excluded here.

For a public control run the penumbra_perf_sequence example with a fresh output directory and either `motion 2 128 4` or `glass 2 128 4`. Set SOLIDCRAFT_EXPERIMENTAL_THREADED_BVH=1 and PENUMBRA_BENCH_DIAGNOSTICS=1. Compare both SOLIDCRAFT_EXPERIMENTAL_OPAQUE_TRACE and SOLIDCRAFT_EXPERIMENTAL_UNROLLED_SLABS unset, each at 1 independently, then both at 1. Across 16 frames the 24 candidate PNG/EXR files matched their eight reference files. Opaque traversal activated on both motion frames when requested and never on glass. Slab unrolling also ran on glass.

The opaque path requires the reviewed threaded shader body, empty optical records and masks, zero per-triangle optical tags and no caustic fixture. Tile reset rejects optical camera changes on this pipeline. Unrolling preserves axis order, zero-direction branches, division and early exits. No change to triangle arithmetic, geometry admission, defaults or installation. Broader optical scenes, unfiltered CAD, higher sample counts, other drivers, desktop export and full CI remain unqualified.
