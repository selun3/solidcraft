# Analytic glass traversal on RX 9070 XT

Source 722ba7eef4122ec71e8c5728e3baaf836df53f11. A moving certified glass box, reflective metal and a dense plate. The lowest mean wall time at both sizes came from unrolling the BVH slab loop alone. The extra analytic specialization provided no measurable incremental advantage here. Both experiments remain off by default.

| Width | Mode | Mean frame ms | Host trace ms | Frame change |
| --- | --- | ---: | ---: | ---: |
| 512 | reference | 589.18 | 509.82 | +0.00% |
| 512 | analytic | 583.13 | 496.79 | -1.03% |
| 512 | unroll | 549.57 | 463.41 | -6.72% |
| 512 | both | 551.02 | 462.83 | -6.48% |
| 1024 | reference | 897.55 | 735.56 | +0.00% |
| 1024 | analytic | 870.92 | 716.67 | -2.97% |
| 1024 | unroll | 817.55 | 666.99 | -8.91% |
| 1024 | both | 818.14 | 665.33 | -8.85% |

Use the public penumbra_perf_sequence example from crates/gpu with a new output directory per invocation. Run glass 2 128 4 and motion 2 128 4 for controls, then glass 2 512 16 and glass 2 1024 8 for measurements. Use the same binary and shader cache, hardware Vulkan/RADV, SOLIDCRAFT_EXPERIMENTAL_THREADED_BVH=1 and PENUMBRA_BENCH_DIAGNOSTICS=1. Clear other experimental flags. Run reference, SOLIDCRAFT_EXPERIMENTAL_ANALYTIC_TRACE=1, SOLIDCRAFT_EXPERIMENTAL_UNROLLED_SLABS=1 and both, followed by reverse order for measurements. Compare PNG and EXR bytes for each pose to the first process at that size. Run python3 stats.py for the table. Phase columns are device opening, preparation, tracing including waits, readback, sink and total in milliseconds.

Two processes per mode per measured size, two frames each. All 96 files across 48 frames matched their reference sets, including reference files. Route counters confirmed the analytic path skipped the opaque control. Initial 128-wide glass frame took 375 ms on analytic vs 100 ms on reference with different prior shader cache exposure. Startup costs were not isolated. RADV emitted a non-conformance warning. No optical mesh, nested media, alpha cutout, private scene, 4K, full suite or general speed claim. The analytic path requires zero mesh slots and skips only glass triangles already rejected by their plane tag. Existing analytic boundaries, contacts and shading remain in place.
