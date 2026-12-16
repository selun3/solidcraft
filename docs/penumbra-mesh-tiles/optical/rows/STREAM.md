# Streaming PNG and parallel readback conversion

Use the [previous overlap protocol](OVERLAP.md) with display and EXR overlap left automatic. Same private isolated Opus fixture, matched sphere with or without transmission, 16:9, 1×, seed 37, depth 8, PNG and EXR. Run separate native processes on RX 9070 XT Vulkan/RADV (non-conformance warning), shared driver cache. Clear experimental overrides for default. Set only the specified variables to 0 for base, with SOLIDCRAFT_EXPERIMENTAL_ prefix. Two processes per arm. Means in milliseconds from job preparation through completion, excluding fixture load and file saving. Peak sampled process RSS in MiB, 20 ms polling. Read includes device copy, wait, conversion, validation and merge. Phase times overlap. Trace variance also affects totals.

* PNG_OVERLAP on b70766bc53e2b54ade19163d0676ab82872944de, default/base/base/default. The streaming writer consumes ordered rows from the same 32-row display group. At UHD the RGBA staging buffer shrinks from 31.64 to 0.47 MiB. Admission conservatively retains the full estimate.
* PARALLEL_DECODE on 72121707cf08f7db790482096cd37e6a20974d7d, base/default/default/base. Tiled Final readbacks of at least 65536 pixels share the existing display pool. Conversion keeps pixel order and validates the first invalid index. GPU submission and map wait remain serial.
* Both switches on the latter source, base/default/default/base. This direct comparison measures the combined effect. The automatic witness SHA-256 is 95e08ed6a65df8f45b849277e9a40d966086c19ddfd5ea26aefa42ca765595f2.

### [png](png.json)

| Width | spp | Material | Base | Auto | Saved | RSS base / auto | Read base / auto |
|---:|---:|---|---:|---:|---:|---:|---:|
| 1920 | 4 | glass | 457.0 | 374.8 | 18.0% | 188.6 / 188.3 | — |
| 1920 | 4 | opaque | 340.5 | 277.0 | 18.6% | 188.0 / 187.9 | — |
| 3840 | 4 | glass | 1308.5 | 962.9 | 26.4% | 282.6 / 255.8 | — |
| 3840 | 4 | opaque | 1077.4 | 805.3 | 25.3% | 282.5 / 253.1 | — |
| 3840 | 8 | glass | 1981.2 | 1538.4 | 22.3% | 287.4 / 259.7 | — |
| 3840 | 8 | opaque | 1645.7 | 1184.1 | 28.1% | 281.9 / 253.0 | — |

### [decode](decode.json)

| Width | spp | Material | Base | Auto | Saved | RSS base / auto | Read base / auto |
|---:|---:|---|---:|---:|---:|---:|---:|
| 1920 | 4 | glass | 379.8 | 374.5 | 1.4% | 187.8 / 187.6 | 23.8 / 13.0 |
| 1920 | 4 | opaque | 279.9 | 270.1 | 3.5% | 191.1 / 187.4 | 22.1 / 12.5 |
| 3840 | 4 | glass | 976.8 | 926.2 | 5.2% | 259.7 / 261.7 | 88.2 / 42.1 |
| 3840 | 4 | opaque | 809.2 | 789.5 | 2.4% | 252.9 / 249.0 | 87.3 / 44.0 |
| 3840 | 8 | glass | 1555.8 | 1437.3 | 7.6% | 260.9 / 259.8 | 86.0 / 42.9 |
| 3840 | 8 | opaque | 1192.8 | 1134.4 | 4.9% | 252.1 / 253.1 | 84.4 / 45.4 |
| 1920 | 2 | glass | 384.0 | 366.1 | 4.7% | 188.0 / 187.9 | 24.1 / 12.0 |
| 1920 | 2 | opaque | 285.7 | 268.2 | 6.1% | 187.9 / 187.9 | 20.9 / 10.6 |

### [both](both.json)

| Width | spp | Material | Base | Auto | Saved | RSS base / auto | Read base / auto |
|---:|---:|---|---:|---:|---:|---:|---:|
| 3840 | 8 | glass | 1883.7 | 1444.5 | 23.3% | 286.9 / 256.8 | 86.4 / 45.3 |
| 3840 | 8 | opaque | 1653.3 | 1132.8 | 31.5% | 281.8 / 253.0 | 88.3 / 45.7 |
| 3840 | 16 | glass | 2734.5 | 2119.2 | 22.5% | 287.5 / 258.1 | 97.4 / 43.8 |
| 3840 | 16 | opaque | 2157.9 | 1583.6 | 26.6% | 279.1 / 250.9 | 84.9 / 43.7 |

80 completed renders matched both file hashes within case, including comparisons to the previous overlap revision where available. PNG streaming stayed off at 2 spp. Eight 1080p/8 spp cancellations after ≥34 units completed in under 4 ms. No full CAD, memory pressure, other adapters, full suite or desktop validation. The ordered PNG stream remains single-writer. The next candidate is staging the next tile while the previous readback is mapped, with a second bounded buffer and cancellation checks.
