# Wider tiled Final display conversion

Repeat the [default study](DEFAULTS.md) with both arms using all defaults. A uses the original 3364cca50cdfc49df2cf3b909fd38fc5e315c6d9 witness (4 workers, 8 rows), B uses b8983ea7760f6da45169d32eae71dad45936234c (up to 8 workers, 32 rows, executable SHA-256 45e276de52c653c466534c080b341d2ee1c390b0a5b571f9c29ec34d0a985ff5). Use the same private isolated Opus fixture at 1×. Run ABBA then BAAB, four processes per arm. Means in ms. Encoding includes display, PNG and EXR. Only display scheduling changed, so trace fluctuations can obscure the effect on total time.

| Width | spp | Material | Frame A | Frame B | Saved | Encoding A | Encoding B | Saved |
|---:|---:|---|---:|---:|---:|---:|---:|---:|
| 1920 | 4 | glass | 568.7 | 532.7 | 6.3% | 158.5 | 149.0 | 6.0% |
| 1920 | 4 | opaque | 429.7 | 385.0 | 10.4% | 164.6 | 151.4 | 8.0% |
| 3840 | 4 | glass | 1681.6 | 1660.2 | 1.3% | 622.9 | 579.0 | 7.1% |
| 3840 | 4 | opaque | 1442.0 | 1394.8 | 3.3% | 643.4 | 601.9 | 6.5% |
| 3840 | 8 | glass | 2589.9 | 2552.4 | 1.4% | 733.3 | 692.2 | 5.6% |
| 3840 | 8 | opaque | 2108.9 | 2053.1 | 2.6% | 734.1 | 693.6 | 5.5% |

Eight partial-progress cancellations at 1080p/8 spp. Maximum latency in ms (A, B) [0.856, 1.019]

All 48 renders matched both file hashes within case. Raw [ABBA](abba.json) and [BAAB](baab.json) records use base for A and default for B. No full CAD, other CPU, memory pressure or desktop tests.
