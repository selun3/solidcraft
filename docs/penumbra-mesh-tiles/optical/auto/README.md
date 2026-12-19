# Experimental optical tile selection

Source 934333fc8e6ddb85a093251661f000dc86ca0d61. Native witness SHA-256 9771070413efe86cb86ce86c57d32a3bbe5827cda20e0a9ba1f3ed72db77e506. See [fixture provenance](../README.md). These are isolated transformed meshes with controlled materials, lights and camera. Full designs and their authored optics remain untested. RADV emitted a non-conformance warning.

Set SOLIDCRAFT_EXPERIMENTAL_LARGE_TILES=auto before opening Final. Unset retains 256×128. Value 1 retains the earlier forced 1× experiment. Auto tries 512×256 only for transmission at 1×, dimensions at least 512×256 and at most 100,000 triangles, and accepts it only when the full checked estimate fits 75% of the executor limit. These cutoffs are conservative hypotheses. The host still controls actual resource leases. Dynamic free RAM is excluded to keep validation, reservation and execution deterministic. Validation now checks admission with the original scale before local tile sampling. No installation or default change.

Use the prior private witness inputs with threaded BVH and unrolled slabs enabled throughout. One fixed pose per process, seed 37, depth 8, unset/auto/auto/unset. Mean elapsed ms from preparation through job completion, including encoding and excluding loading and file writes. Calls counted from completed sample submissions. Memory estimates, sampled RSS and device-wide VRAM in bytes, polling every 20 ms. The private harness also prints an unused scanline plan. Only the Final job counts and admission estimates are used here.

| Isolated mesh | Film | spp | Unset ms | Auto ms | Reduction | Calls |
| --- | --- | ---: | ---: | ---: | ---: | --- |
| opus | 3840×2160 | 16 | 6305.64 | 3481.75 | 44.78% | 4080 → 1152 |
| station | 3840×2160 | 16 | 6615.61 | 3630.26 | 45.13% | 4080 → 1152 |
| opus | 7680×4320 | 4 | 10206.83 | 6796.35 | 33.41% | 4080 → 1020 |

All 32 PNG/EXR outputs across 16 completed jobs matched each group's reference, including the 512×288 2× control (24 calls in both modes). Eight 4K 32 spp jobs were cancelled at first observed partial progress, 0.012–0.427 ms to Cancelled. These were not completed throughput runs or worst-case latency tests. Admission rose by 30 MiB at 4K and 37.5 MiB at 8K. No 8K station, high-density threshold sweep, memory-pressure test, desktop or full CI run. Direct boundary test and package check passed. Locked 16-job library build took 2.568 s after 20.019 s queue wait, 874.5 MiB sampled RSS, zero swap-out. Witness linked separately.
