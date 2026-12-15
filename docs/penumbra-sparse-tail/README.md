# Selective late-bounce indirect dispatch: native dense CAD result

2026-12-15. Actual review head d9b5c768931912a00bce95a1d8a7907e919b4d7d;
GPU source identical to implementation 983fc2c24cd511e608a2093d0cd385482a0b68a6.
Shared index and locks checked. Private PR15 Cargo target only,
no writes to Dot's integration target. Exact-head targeted check
and library build passed (warm wall 0.767 and 0.256 s). The native
witness was directly linked against matching private Cargo artifact
fingerprints (see [provenance](receipts/provenance.json)).
Compile+link 0.763 s, external rust-lld sampled active 0.121 s at
20 ms intervals, peak tree RSS 401.2 MiB, 38 system swap-in pages
and zero swap-out. This is a small witness, not a desktop link or
a comparison of alternate linkers.

Same private filtered 1,204,109-triangle opaque PBR control from
the [earlier study](../penumbra-gpu-timestamps/NATIVE-RESULTS.md),
not full unfiltered or optical Opus. Native tiled final RX 9070 XT,
Vulkan/RADV, depth 8, 1x, seed 37. Exact PNG/EXR parity with
reference, actual threaded conversion and scheduled sparse pass
receipts required. Sparse only affects intersect and shadow from
zero-based bounce 3; shade, primary and accumulation unchanged.
Separate fresh device/process per arm, shared isolated shader cache.
No parallel preparation or other experiments.

Five 320x180/4 spp smoke processes: all 10 file comparisons exact,
four threaded conversions, two sparse frames; 80 producer and 160
scheduled indirect passes per sparse frame. Cold pipeline compilation
varies, no speed claim from smoke.

## 640x360 / 8 spp

One original stack control, then four profiles forward and reversed:
threaded / threaded-sparse / threaded-profile / threaded-sparse-profile /
threaded-sparse-profile / threaded-profile / threaded-sparse / threaded.
Each completed frame has 72 single tile-sample calls. Sparse receipt
360 producer and 720 scheduled indirect passes per sparse frame.
All 18 file comparisons exact, eight threaded conversions and four
sparse frames. Scheduled pass counts do not measure physical hardware
groups or lanes.

| Profile | Full frame mean (s) | GPU intersect (s) | GPU shadow (s) | GPU sample span (s) | Host submit/map (ms) |
| --- | ---: | ---: | ---: | ---: | ---: |
| stack control (one arm) | 6.964539 | — | — | — | — |
| threaded | 5.461544 | — | — | — | — |
| threaded-sparse | 5.505531 | — | — | — | — |
| threaded-profile | 5.448982 | 3.304506 | 1.309378 | 4.649732 | 23.285 |
| threaded-sparse-profile | 5.459505 | 3.304369 | 1.307472 | 4.648915 | 27.932 |

Unprofiled pair ranges: threaded 5.456065–5.467023 s;
sparse 5.486954–5.524108 s. Sparse wall is 0.805% higher.
Profiled wall is 0.193% higher; GPU sample span is practically
unchanged (-0.018%), intersection -0.004%, shadow -0.146%.
Host submit/map increases about 4.65 ms per frame. GPU sample
span includes argument production within the first-to-last pass
interval; individual stage bins do not. No claim about exclusive
GPU time or exact cost of argument production.

## Decision

14 native processes, 28 exact PNG/EXR file comparisons, 12 actual
threaded conversions, six sparse frames with 1,600 scheduled
producer and 3,200 indirect passes in total. Candidate correctness
validated only on this opaque fixture. The logical lane reduction
does not translate into a measured throughput gain. Leave default
off; do not extend this candidate to expensive 1080p/4K without
a new reason. Surviving rays may dominate traversal cost; investigate
actual geometry predicates, register pressure, node/primitive
visits, locality and protected hardware RT instead. Prior generic
indirect-dispatch negative results remain relevant.

No full optical holdout, hardware occupancy or node-visit
measurement, production 32/64 spp, app export, full Rust suite,
CI or installation changes. Original scene admission is still
separate. No private inputs, outputs or output hashes published.

[Smoke receipts](receipts/smoke/) · [640x360 receipts](receipts/640-8/).

Reproduce using the existing [runner and analyzer](../penumbra-gpu-timestamps/README.md)
and exact private Cargo witness, under the private target and shared GPU/build locks:

    python3 run.py PRIVATE_WORK 320 4 1 OX OY OZ base threaded threaded-sparse threaded-profile threaded-sparse-profile
    python3 run.py PRIVATE_WORK 640 8 1 OX OY OZ base threaded threaded-sparse threaded-profile threaded-sparse-profile threaded-sparse-profile threaded-profile threaded-sparse threaded
