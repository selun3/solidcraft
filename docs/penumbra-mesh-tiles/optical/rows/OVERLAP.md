# Overlapping display conversion and linear EXR with tracing

Reproduce the [isolated Opus comparison](DEFAULTS.md) on RX 9070 XT RADV, seed 37, depth 8, 1×, PNG plus linear EXR. Use tiled_final_host, non-progressive jobs, PENUMBRA_BENCH_DIAGNOSTICS=1. Clear experimental overrides. In [pilot](pilot.json) 873f05c0894c5d1a4e1fec9000f236033becbefa run off/on/on/off (unset vs SOLIDCRAFT_EXPERIMENTAL_OVERLAP=1). In [candidate](automatic.json) 805a8fce7c22613745090258964c45583b453bdd run auto/off/off/auto (unset vs SOLIDCRAFT_EXPERIMENTAL_OVERLAP=0). Raw mode base denotes off, default denotes on or auto. Candidate executable SHA-256 181a7e173bb5cfe1506e02fa7ea4f516aed3772cf09549d8d8f54a3cba4123f4.

One worker owns the completed band, display buffer and ordered EXR stream while the next band traces. Join before reusing storage and on drop. PNG compression and last band stay synchronous. Phase times overlap and cannot be summed. Trace wait also varied, so savings are end-to-end observations. Two independent processes per arm per revision. Candidate frame times in ms. Peak process RSS sampled every 20 ms, in MiB.

| Width | spp | Material | Off | Auto | Saved | Pilot saved | RSS off | RSS auto |
|---:|---:|---|---:|---:|---:|---:|---:|---:|
| 1920 | 4 | glass | 546.1 | 457.9 | 16.2% | 14.0% | 188.6 | 187.9 |
| 1920 | 4 | opaque | 389.7 | 343.9 | 11.8% | 10.8% | 191.8 | 190.1 |
| 3840 | 4 | glass | 1731.1 | 1328.2 | 23.3% | 23.4% | 276.5 | 287.5 |
| 3840 | 4 | opaque | 1423.2 | 1086.8 | 23.6% | 21.3% | 265.1 | 281.4 |
| 3840 | 8 | glass | 2529.9 | 1990.7 | 21.3% | 19.4% | 275.7 | 292.0 |
| 3840 | 8 | opaque | 2039.5 | 1655.5 | 18.8% | 21.2% | 267.3 | 277.8 |

All 48 main runs matched prior wide-row outputs byte for byte. Eight additional 1080p/2 spp controls stayed serial across bands and matched within material. Eight 1080p/8 spp cancellations requested at ≥32 completed units (first band boundary) reached Cancelled. Worst observed cancellation latency across arms in ms 0.962

Automatic at 1920–3840 pixels wide, multiple bands, 1×, ≥4 spp, ≥8 available logical CPUs and total estimate including extra band within 75% of executor cap. Extra band at 256 rows costs 7.5 MiB at 1080p and 15 MiB at UHD. Allocation or thread launch failure falls back to serial band processing. No forced resource exhaustion, full CAD, other devices, desktop or full suite validation. RADV reported a non-conformance warning.
