# Penumbra Final on dense CAD at 1080p

The automatic tile selector reduced mean time to a completed image from
13.470 s to 5.016 s on the moving, opaque tube array after the first frame.
The larger plan added 30 MiB to the host's admission estimate. On the smaller
array both revisions already selected the larger tiles.

## Revisions and scope

- A is `732f03c913607db512e5d1774b549dd7b070c2e8` from #15.
- B is `30feb31d0ca4f9d6516a102a8fd085ed3f083172`. Only
  `crates/gpu/src/wavefront/film.rs` differs. B extends the 1× automatic
  512 × 256 plan to 1920–3840 pixels wide and 1080–2160 pixels high,
  up to 1,210,000 triangles. The small plan must pass admission first.
  The larger plan must fit within 75% of the executor's memory limit.
  Otherwise the original plan remains available.
- One AMD Radeon RX 9070 XT, RADV GFX1201, Mesa 26.3.1. The two GPU libraries
  were built from their respective source trees with Rust 1.99.1, optimization
  level 1, overflow checks on and the same cached dependencies. The driver
  reported its RADV conformance warning.
- This measures the native Penumbra tiled Final ImageHost through completion
  with PNG and linear EXR. Desktop interaction, document tessellation, video
  encoding and disk writes fall outside the measured interval.

## Protocol

Each scene ran in its own serialized queue. Warm up each revision once,
then start four fresh processes in A, B, B, A order. Each process creates
one host and submits three successive views. Use four Rayon threads and
`PENUMBRA_BENCH_DIAGNOSTICS=1`. Leave `SOLIDCRAFT_EXPERIMENTAL_LARGE_TILES`
and `SOLIDCRAFT_EXPERIMENTAL_TILE_READ` unset.

Use the repository's [radial-hole tube](../../tests/oracle/41-tube-radial-holes/reference.stl),
6,788 triangles. Copy the three vertices and facet normal of each binary STL
triangle into an opaque mesh. For each column and row translate the mesh by
`((column - (cols - 1)/2) * 48, (row - (rows - 1)/2) * 48, -30)` using
floating-point division. In row-major order cycle RGB through (125,163,187),
(216,143,72) and (164,176,168). Use the union of the mesh bounds.

| Scene | Grid | Triangles | Orthographic camera distance |
| --- | ---: | ---: | ---: |
| Dense | 17 × 10 | 1,153,960 | 562 |
| Control | 4 × 3 | 81,456 | 200 |

Use a 1920 × 1080 opaque image, background RGB (30,40,50), origin target,
pitch 1.16 radians, yaw 0.03, 0.04 and 0.05 radians in order.
Use `wavefront::tiled_final_host()`, 4 spp, maximum depth 8, seed 37,
linear EXR enabled and other job options at their defaults. Time from
request construction before `prepare_submission` through `submit_prepared`,
`wait_timeout` and retrieval of the completed frame. Verify the executor
ID, image dimensions and admitted triangle count. Count tiles from the
sample-weighted PERF_TILED batch counters divided by spp.

## Per-process results

Times are milliseconds. The first frame includes first-use work in each
process, with system caches potentially warm. Frames 2 and 3 supply the
warm comparison.

| Scene | Arm | Frame 1 | Frame 2 | Frame 3 | Tiles per frame |
| --- | --- | ---: | ---: | ---: | ---: |
| Dense | 1A | 13453.508 | 13502.146 | 13459.784 | 72 |
| Dense | 2B | 5000.554 | 5021.996 | 5012.170 | 20 |
| Dense | 3B | 5041.693 | 5023.979 | 5004.629 | 20 |
| Dense | 4A | 13457.497 | 13464.112 | 13454.304 | 72 |
| Control | 1A | 1590.713 | 1411.796 | 1487.181 | 20 |
| Control | 2B | 1505.023 | 1424.027 | 1454.188 | 20 |
| Control | 3B | 1546.276 | 1433.498 | 1476.530 | 20 |
| Control | 4A | 1555.911 | 1457.759 | 1477.959 | 20 |

| Scene | Revision | Warm mean (ms) | Warm median (ms) | Warm range (ms) |
| --- | --- | ---: | ---: | ---: |
| Dense | A | 13470.09 | 13461.95 | 13454.30–13502.15 |
| Dense | B | 5015.69 | 5017.08 | 5004.63–5023.98 |
| Control | A | 1458.67 | 1467.86 | 1411.80–1487.18 |
| Control | B | 1447.06 | 1443.84 | 1424.03–1476.53 |

The dense warm mean fell 62.76%. Including all six measured frames per
revision gives 13,465.23 → 5,017.50 ms (−62.74%). The 0.80% change in
the control warm mean falls within overlapping ranges. This small sample
does not establish a speedup for the control.

| Dense scene | A | B |
| --- | ---: | ---: |
| Mesh construction per process (ms) | 41.07 | 42.37 |
| Host opening per process (ms) | 16.45 | 16.36 |
| Submission preparation (ms) | 53.75 | 53.52 |
| Internal preparation (ms) | 499.91 | 508.43 |
| Trace and wait combined (ms) | 12,827.88 | 4,402.55 |
| Readback and merge (ms) | 48.72 | 17.73 |
| Encoding (ms) | 296.43 | 291.70 |
| Separate disk write (ms) | 2.75 | 2.88 |
| Estimated job memory (MiB) | 1,027.49 | 1,057.49 |

Frame counters are warm means. Internal phases overlap, so their times
cannot be added. Estimated job memory is an admission value, not measured VRAM.

## Output parity and remaining gates

All 24 measured frames matched the corresponding first A view byte for
byte in both formats. The three views had distinct PNG hashes in every arm.
The reference RGBA float32 EXRs contained finite values. This establishes
relative parity for the sampled motion only. Four spp cannot establish
convergence. The proposed selector covers more resolutions than this test.
Before promotion, test UHD, more geometry and material mixes including
glass and scattering, constrained memory, cancellation and other adapters.
Hardware ray tracing and fallback were not compared here.

<details>
<summary>SHA-256 digests shared by all four arms for each view</summary>

```text
7b3f27da79852cd5a71931097cba8a1ff52d4df8073b5038d1cc22fa4abc8b4c  dense-1.png
11758965ddfb17c0c5c7f365943effeb0d7858ccc1ca6985e74ac3f7d9e8a92b  dense-1.exr
88be5b60b26b0135a2e05be93eeacff4c1b36e75657d3eb753973df00408af05  dense-2.png
f3acb916535c43416f6001ecee1d28759e81a50de383312aa2f46b405878d9a6  dense-2.exr
5bb1e279ee98316bdc9ec426cfd7c52dcbede0c869921f7afd33c37db74c954a  dense-3.png
8fc17148dc79c79fb85d7eb14328f588dd18c2eee119fe2d2aaaff1287297a5a  dense-3.exr
538c8c5922cde8eff6e38f2ee9bd1268cc426be1b375caf1258cfa109858c772  control-1.png
e4890f9969de875471a30b92f42f625cd9f4c06a5938bf20ae35e4c25fe22b4b  control-1.exr
cde803698617e71d194334c935e36b23be7ff734241ee426c5ae5039ed61f194  control-2.png
74c2ed715ef361b639f78f972eba3ad2dd1cd24d72b8585d476f89b3f17a4971  control-2.exr
48ed70172fb07ee5e3d0ca4268998b956a50c13803e87f3875e6793e4f083ee3  control-3.png
192f566bbd958a1b577a9ee038836de0b9e149c8f18da02bb0cf97c03e1f8909  control-3.exr
```

</details>
