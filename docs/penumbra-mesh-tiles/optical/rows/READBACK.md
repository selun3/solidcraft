# Deferred tile readback on tiled Final

Follow the [streaming study](STREAM.md) with its private isolated Opus fixture, matched camera and transparent/opaque sphere, linear EXR plus PNG, 16:9, 1×, seed 37, depth 8, RX 9070 XT Vulkan/RADV (non-conformance warning). Keep display, EXR, PNG and parallel decode automatic. Set PENUMBRA_BENCH_DIAGNOSTICS=1. Use SOLIDCRAFT_EXPERIMENTAL_TILE_READ to select:

* 0 waits, converts and merges each tile before starting the next.
* 1 waits at reset, then converts the previous tile during the next GPU pass.
* 2 follows 1 with alternating staging buffers. Admission reserves up to 4 MiB extra for a 512×256 tile. Only one read is pending at a time.
* 3 queues the copy, reset and first pass in order before waiting for the prior copy. A single staging buffer is unmapped before reuse. Last tiles in each band drain synchronously.

[First series](read.json) 46f832a5d92b6d2281fcb66189a78e4a05c26cc2 runs 0/1/2/2/1/0. [Second series](fast.json) 63218a47683a0a80718c6bd430f678de3acfa098 runs unset/0/1/1/0/unset, verifying route 3 with unset. Separate native processes with warm driver caches. Witness SHA-256 values 25966313d2cd147acac7dd02b404c0f53bcdf3db0951a8861f41bdff4407648d and 398a0964409d77c5c19fe1e7b4120babeb2e68ce3d6622132658737dd41a5302.

Mean job time in ms, two runs per mode per series. Compare within each series. Deferred conversion moves work from read_ms into trace_ms and reset. Only total time measures benefit. Small differences may reflect run order, scheduling and GPU clocks.

| Width | spp | Material | First 0 | First 1 | First 2 | Second 0 | Second 1 | Second 3 | Saved 3 vs 0 |
|---:|---:|---|---:|---:|---:|---:|---:|---:|---:|
| 1920 | 4 | glass | 370.7 | 369.6 | 365.9 | 366.7 | 368.1 | 359.7 | 1.93% |
| 1920 | 4 | opaque | 275.9 | 272.1 | 274.9 | 268.2 | 268.2 | 272.4 | -1.56% |
| 3840 | 4 | glass | 934.2 | 907.9 | 909.0 | 928.2 | 905.9 | 904.1 | 2.60% |
| 3840 | 4 | opaque | 787.9 | 779.0 | 776.2 | 788.3 | 776.4 | 781.1 | 0.91% |
| 3840 | 8 | glass | 1450.1 | 1394.5 | 1397.9 | 1437.8 | 1389.0 | 1380.2 | 4.01% |
| 3840 | 8 | opaque | 1118.1 | 1105.8 | 1109.8 | 1130.9 | 1102.1 | 1092.9 | 3.35% |
| 3840 | 16 | glass | 2190.8 | 2059.2 | 2078.2 | 2106.1 | 2069.6 | 2112.1 | -0.29% |
| 3840 | 16 | opaque | 1501.5 | 1452.5 | 1447.6 | 1508.0 | 1449.9 | 1444.3 | 4.23% |

96 renders matched both previous output files byte for byte. 12 cancellations requested after ≥34 units at 1080p/8 spp. Worst latency (ms) 3.451905
Peak sampled RSS and device-wide VRAM by mode (MiB, 20 ms samples)

* 0 261.7 1433.7

* 1 261.7 1446.2

* 2 259.7 1446.2

* 3 259.7 1456.3

No full CAD, low-memory, other GPU, desktop or full suite validation.

## Automatic selection

[Final series](chosen.json) at 3b81ff72e1c1240454897169a70c0007e37c64e8 uses 0/unset/unset/0. For eligible non-progressive tiled overlap jobs at 3840×2160 with 512×256 tiles, unset selects 1. This keeps the reset fence and the original staging allocation. Mode 1 improved all six UHD cases in both exploratory series. Alternating buffers added no consistent benefit over mode 1. Queuing through reset regressed slightly for glass at 16 spp. At 1080p the direction varied, so automatic stays synchronous there. Existing 1×, sample, CPU and memory overlap guards apply.

| Width | spp | Material | Off ms | Auto ms | Saved |
|---:|---:|---|---:|---:|---:|
| 1920 | 4 | glass | 364.9 | 363.9 | 0.28% |
| 1920 | 4 | opaque | 264.7 | 265.1 | -0.15% |
| 3840 | 4 | glass | 921.1 | 902.0 | 2.07% |
| 3840 | 4 | opaque | 788.5 | 779.5 | 1.15% |
| 3840 | 8 | glass | 1443.7 | 1396.0 | 3.31% |
| 3840 | 8 | opaque | 1119.7 | 1104.0 | 1.40% |
| 3840 | 16 | glass | 2151.4 | 2062.0 | 4.16% |
| 3840 | 16 | opaque | 1505.2 | 1455.8 | 3.28% |

32 more byte-matched renders including eight 1080p routing controls. Four UHD/6 spp cancellation probes after ≥34 units. Maximum latency in ms 0.696769

Final witness SHA-256 ad87aa25fe828dbc1ce4c55d36cc3c24a7ddc2f9fd49a6156a0ea9ec374d54e7
