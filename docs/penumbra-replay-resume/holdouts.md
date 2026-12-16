# Exact replay resume: independent frame holdouts
Same protected RT experiment and same shader binary as the first resume control. Each arm renders a 256 × 128 crop on a 4K sensor at 32 spp and eight bounces, ABBA, on RX 9070 XT / RADV.

| Frame | Admission | Baseline GPU | Resume request GPU | Result |
| --- | --- | ---: | ---: | --- |
| 81 | No retained mixed crossings, no checkpoint buffer | 1.448 / 1.170 s | 1.451 / 1.175 s | Correctly bypassed, exact output |
| 107 | Retained mixed crossings, checkpoint enabled | 7.829 / 7.715 s | 5.947 / 6.011 s | About 23% lower tracing time, exact output |

All eight results match their per-frame linear RGBA32F reference, including alpha. On frame 107 the replay slots dropped from 6.000 / 5.894 s to 4.113 / 4.176 s. Warm render-arm wall time was 9.797 s baseline and 8.078 s with continuation. Different first-use compile times still apply.

The first automated reader wrongly required allocation on both frames; the native logs show it was correct to refuse frame 81. A corrected reader verifies admission per arm, hashes every raw tile against its own native receipt, and compares alpha and linear output. No render was repeated to recover these results. This is not a full-image or video timing.
