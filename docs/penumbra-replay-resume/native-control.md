# Exact replay resume on Radeon, first native control

RX 9070 XT, Vulkan RADV, same binary and same 256 × 128 tile on a 4K sensor, 32 spp / depth 8, ABBA dispatch order. Protected hardware RT + dense Pair Replay, with or without a 32-byte checkpoint at the first uncertain BVH pair. The continuation evaluates that pair with the exact comparator and walks the deterministic suffix. Other replay reasons stay on the original path. No atomic compact list is used.

| Arm | Tracing GPU time | Replay slot time | Render arm wall |
| --- | ---: | ---: | ---: |
| Baseline first | 6.565 s | 4.695 s | 20.114 s |
| Resume first | 4.893 s | 2.965 s | 22.254 s |
| Resume repeat | 4.883 s | 2.975 s | 6.948 s |
| Baseline repeat | 6.549 s | 4.684 s | 8.684 s |

All four linear RGBA32F hashes matched, including alpha. GPU tracing was about 25% faster and the replay slot about 37% faster. First-use pipeline preparation was higher (15.26 s vs 10.59 s); do not infer a cold-path win. The reverse-order replay and holdouts are still necessary before generalization. Scratch reservation in this diagnostic is one MiB per full tile. No whole frame, final video, default setting, or production renderer change is claimed.

The accompanying Python file is the experimental source transformation, not a production patch. It targets the local research layout corresponding to the existing protected RT study. No scene assets, machine locations, or raw renders are published.
