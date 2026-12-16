# Tiled Final automatic settings

Tested 3364cca50cdfc49df2cf3b909fd38fc5e315c6d9 on RX 9070 XT, Vulkan/RADV. Witness SHA-256 a39903eef97ea81ab6faabaf435bec8b89d595033132f01d8553a6496b7ff70b

Use the [matched Opus fixture](README.md) with the private sphere, unchanged camera and plate, depth 8, seed 37 and linear EXR plus PNG. Remove only sphere transmission for opaque. Run tiled_final_host in separate processes in baseline, automatic, automatic, baseline order with driver cache retained. Set SOLIDCRAFT_EXPERIMENTAL_ variables THREADED_BVH, UNROLLED_SLABS, OPAQUE_TRACE, LARGE_TILES and DISPLAY_ROWS to 0 for baseline. Unset all experimental variables for automatic. Enable PENUMBRA_BENCH_DIAGNOSTICS=1 for both. Compare SHA-256 by material and resolution. Means of two job times in ms per arm exclude fixture loading and saving. The 512-wide control uses 2× supersampling, others 1×.

Automatic traversal retains conversion and shader guards. Opaque specialization requires compatible camera and geometry with no optical metadata or caustic data. Tiles grow to 512×256 only at 1× from 512×256 output, up to 100,000 triangles, with successful admission at ≤75% of executor budget. From width 1920 display conversion uses up to four workers with serial fallback. Sparse tail, forced sample batching and hardware RT remain experimental.

| Material | Width | spp | Baseline | Automatic | Saved | Calls before / after |
|---|---:|---:|---:|---:|---:|---:|
| glass | 1920 | 4 | 1526.0 | 572.0 | 62.5% | 288 / 80 |
| opaque | 1920 | 4 | 1125.5 | 423.5 | 62.4% | 288 / 80 |
| glass | 3840 | 8 | 4838.4 | 2514.2 | 48.0% | 2040 / 576 |
| opaque | 3840 | 8 | 4600.2 | 2213.2 | 51.9% | 2040 / 576 |
| glass | 512 | 2 | 184.8 | 167.1 | 9.6% | 12 / 12 |
| opaque | 512 | 2 | 128.6 | 106.2 | 17.4% | 12 / 12 |

Cancellation latencies in run order (ms) [0.11, 0.19, 0.52, 0.22]

All 24 completed runs matched both output hashes within each case. Diagnostics confirmed unrolled slabs, opaque specialization only for the opaque control and parallel conversion only at widths ≥1920 in automatic mode. Four additional glass jobs at 1920×1080, 8 spp reached Cancelled after partial progress. [Raw metrics](defaults.json) include sampled process RSS and whole-device VRAM in bytes. RADV emitted a non-conformance warning. Full CAD, low memory, other adapters, full suite and desktop integration remain unverified. These small paired samples measure this fixture only.
