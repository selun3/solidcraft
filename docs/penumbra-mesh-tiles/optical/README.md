# Final optical tile holdout

Tested 1dc0478dbffcde2d94f4a5666d052b676c1e814f on RX 9070 XT Vulkan/RADV (driver non-conformance warning). Private witness SHA-256 e1edc849bb272837f85e623011b35c896f6d9abfef356464b080aaa5f56a9b20. Pinned Rust 1.99.1 ci package check and build passed. Build lock 0.021 s, library 2.577 s at 16 jobs, sampled peak 865 MiB, no swap-out. Direct witness link separate.

Each isolated control replaces the glass in the public sequence fixture with a centered mesh scaled uniformly to 18 mm maximum extent using flat triangle normals, polished test glass, dense plate and metal. Sphere 3968 triangles, station pane 1152. No full design, original optical binding, scene lighting or animation export claim. Standard scanline preflight refused both sizes. Native tiled Final accepted both without geometry guard changes.

| 3840×2160, 2 spp | 256×128 | 512×256 | Time saved | Peak sampled child RSS MiB |
| --- | ---: | ---: | ---: | ---: |
| Opus sphere | 2256.28 ms | 1524.58 ms | 32.43% | 261.4 → 276.2 |
| SELENE pane | 2300.10 ms | 1475.26 ms | 35.86% | 236.3 → 244.2 |

Use tiled_final_host with SOLIDCRAFT_EXPERIMENTAL_THREADED_BVH=1 and SOLIDCRAFT_EXPERIMENTAL_UNROLLED_SLABS=1 throughout. Start separate processes with SOLIDCRAFT_EXPERIMENTAL_LARGE_TILES unset, 1, 1, unset. The choice freezes at first layout and applies only at 1×. Use seed 37, depth 8, two moving poses per process. Report mean preparation through job completion excluding fixture loading and saving files. 510 → 144 sample calls per 4K frame. Admission grew 30 MiB per job. RSS and device-wide VRAM sampled every 10 ms, no isolated VRAM claim. Exact reproduction requires private inputs and harness.

32 frames including 512×288/4 spp controls. All 64 PNG/EXR files matched their respective first-process references and poses were distinct. Eight separate 1024×576/32 spp cancellations at first observed partial progress reached Cancelled in 0.07–0.23 vs 4.62–5.55 ms. This small sample does not bound worst-case 4K latency. Receipt units are bytes and milliseconds. Keep off pending full CAD, 2× regression, desktop, high spp, cancellation under load and CI.
