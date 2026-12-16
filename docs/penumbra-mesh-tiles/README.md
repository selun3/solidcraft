# Mesh glass tile study

Native RX 9070 XT Vulkan/RADV. Base 231d253 with the example edits committed as 65cc63faaa57276afa7f815f7b5bd1a4cd7dfd2a. Reused the private ci library from 722ba7e with identical GPU source. The source field records the checkout before committing the example. RADV emitted a non-conformance warning.

Run penumbra_perf_sequence NEW_DIR glass 2 WIDTH SPP with PENUMBRA_SEQUENCE_MESH=1, PENUMBRA_BENCH_DIAGNOSTICS=1 and SOLIDCRAFT_EXPERIMENTAL_THREADED_BVH=1. Each face triangle is split into three, producing a 36-triangle closed box on the mesh path with moving camera, metal and dense plate. Depth 8, scale 1, seed 37. Use 8 spp for 512×384 and 1024×768, 4 for 1920×1440. Run the rows in order and reverse with the same binary and cache. Compare each PNG and EXR to its corresponding first-arm pose. All 128 files across 64 frames matched their reference sets, including references.

Reference uses 128×96. All remaining rows enable SOLIDCRAFT_EXPERIMENTAL_UNROLLED_SLABS=1. Unroll keeps the small tile. Set PENUMBRA_SEQUENCE_TILE to wide (256×128, normal FilmPlan dimensions) or large (512×256). Batch2/4 and pipeline use small tiles with SOLIDCRAFT_EXPERIMENTAL_SAMPLE_BATCH=2 or 4 or SOLIDCRAFT_EXPERIMENTAL_PIPELINE_RESIDENCY=1 respectively. Those flags are requests without independent hit or batch counters. Tile sizes and threaded conversions were logged. Each row averages two processes with two frames each. Trace includes host waits. Run python3 summary.py.

| Width | Mode | Frame ms | Trace ms |
| --- | --- | ---: | ---: |
| 512 | reference | 513.16 | 419.56 |
| 512 | unroll | 489.82 | 393.87 |
| 512 | wide | 292.69 | 206.31 |
| 512 | large | 165.60 | 85.52 |
| 512 | batch2 | 469.55 | 385.44 |
| 512 | batch4 | 473.99 | 385.30 |
| 512 | pipeline | 486.36 | 404.58 |
| 1024 | reference | 1289.97 | 1124.88 |
| 1024 | unroll | 1221.35 | 1061.26 |
| 1024 | wide | 753.95 | 604.92 |
| 1024 | large | 401.88 | 265.42 |
| 1024 | batch2 | 1089.96 | 931.68 |
| 1024 | batch4 | 1064.32 | 899.09 |
| 1024 | pipeline | 1143.89 | 986.91 |
| 1920 | wide | 1369.44 | 1027.82 |
| 1920 | large | 742.14 | 438.62 |

Prefer large tiles for further testing at 1×. They quadruple the maximum tile pixel count and double scanline band storage. No change to shipping defaults. Peak memory, cancellation latency, curved and nested optics, private CAD, 4K, 2× and desktop integration remain untested.
