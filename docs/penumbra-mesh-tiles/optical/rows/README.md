# Matched glass and opaque Final study

Tested ddd9005cfb68df2e1f2a86860f69e91bcd6a720d on RX 9070 XT Vulkan/RADV (driver non-conformance warning). Native executable SHA-256 d7c9f37b38530f2e63fb442d1f12b1fb41fc942bda340897cd7e008dfed85b63. Same isolated 3968-triangle Opus sphere as [prior study](../README.md), same dense plate, metal, camera, fixed pose, seed 37, depth 8, 1×. The opaque control removes the sphere transmission only. This is a private transformed fixture, not a complete design. No additional optical intersection approximation.

Use tiled_final_host with SOLIDCRAFT_EXPERIMENTAL_THREADED_BVH=1 and SOLIDCRAFT_EXPERIMENTAL_UNROLLED_SLABS=1 throughout. Base uses 256×128. Large forces SOLIDCRAFT_EXPERIMENTAL_LARGE_TILES=1 for both materials. Parallel adds SOLIDCRAFT_EXPERIMENTAL_DISPLAY_ROWS=1 before process start. The earlier auto tile policy remains restricted to transmission. 512×256 already reaches the checked 131072-sample scratch ceiling. No larger allocation was attempted.

At widths of at least 1920 the new opt-in conversion uses four dedicated Rayon workers over up to eight disjoint rows, preserving full-film offsets and ordered EXR writes. Pool creation failure retains serial encoding. No change to global worker settings. Test host and per-arm logs confirmed activation, submission counts and PNG/EXR byte parity. Driver caches were reused. Different materials produced distinct images. Each row averages two independent processes per mode, listed order then reverse. Times include job preparation through completion, excluding capture loading and file saving. All times in ms. Encoding includes display, PNG and EXR work. Savings compare parallel with base except 8K, which compares parallel with large. A dash means unmeasured.

| Material | Width (16:9) | spp | Base | Large | Parallel | Saved | Large encoding | Parallel encoding |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| glass | 1920 | 4 | 1041.54 | 641.14 | 582.89 | 44.04% | 227.55 | 156.91 |
| opaque | 1920 | 4 | 862.06 | 522.37 | 461.33 | 46.49% | 233.29 | 162.68 |
| glass | 1920 | 64 | 5958.25 | 2838.80 | 2666.50 | 55.25% | 251.60 | 174.45 |
| opaque | 1920 | 64 | 5145.61 | 2313.90 | 2190.17 | 57.44% | 294.28 | 226.13 |
| glass | 3840 | 32 | 10349.54 | 5090.25 | 4733.01 | 54.27% | 982.96 | 704.25 |
| opaque | 3840 | 32 | 9165.21 | 4475.92 | 4173.07 | 54.47% | 1083.81 | 796.88 |
| glass | 3840 | 64 | 18365.37 | — | 7816.21 | 57.44% | — | 610.79 |
| opaque | 3840 | 64 | 16292.40 | — | 6868.91 | 57.84% | — | 781.39 |
| glass | 7680 | 4 | — | 6809.38 | 5581.32 | 18.03% | 3554.91 | 2451.57 |
| opaque | 7680 | 4 | — | 6439.91 | 5426.02 | 15.74% | 3662.47 | 2606.51 |

52 completed processes and 104 files including references. Run python3 report.py to regenerate the table. Raw memory fields in bytes, RSS sampled every 20 ms, VRAM device-wide. No 8K high-spp, full CAD, temporal animation, under-load cancellation, adverse memory, UI or full CI result. Previous private auto executable overwritten during witness linking, prior source and receipts retained. The candidate uses a separate executable. GPU package check and build passed with Rust 1.99.1, ci profile, 16-job build 2.579 s, lock 0.015 s, sampled RSS 865.2 MiB, zero swap-out. No defaults or installation changed.
