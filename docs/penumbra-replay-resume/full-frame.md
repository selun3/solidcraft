# Exact replay checkpoint: full 4K frame crossover

One corrected mixed optical frame (106), 3840 × 2160, 32 spp, depth 8, 2,258,676 triangles. Radeon RX 9070 XT, RADV/Mesa 26.3.1-arch3.5. One isolated executable and resident render host, identical scene, camera, sample seed and protected hardware RT. A = fixed Pair Replay; B = A with a 32-byte checkpoint per lane to continue exact traversal after a flagged crossing. No per-tile selector. Measurements are wall time per render, including preflight and output construction, not video throughput.

| Order | Mode | Wall (s) | Pipeline build / lookup (s) |
| --- | --- | ---: | ---: |
| 1 | A | 273.512 | 10.033 |
| 2 | B | 240.292 | 14.707 |
| 3 | B | 224.535 | <0.001 |
| 4 | A | 260.688 | 0.018 |

A mean 267.100 s; B mean 232.414 s, 12.99% lower. In the reverse arm comparison (run 3 vs. run 4), elapsed time fell 36.153 s (13.87%). The four PNG files were byte-identical, as were the four EXR files, with no changed alpha or decoded pixels. The cache states differ, so preserve individual times rather than treating this as a factorial cache study. This is a one-frame research result; the next useful holdouts are a different full 4K optical frame and a low-replay control. No default, installation, or production queue change.
