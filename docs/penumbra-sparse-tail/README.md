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
off. A user-requested 4K holdout was subsequently completed below. Surviving rays may dominate traversal cost; investigate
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


## Independent resolution holdout: 3840x2160 / 4 spp

2026-12-15. User-requested follow-up to determine whether the
640x360 result generalizes to a much larger resolution. Exact review
HEAD `26f97dc4356962c42a12ae7c3b0690e2eeaaef74`, unchanged GPU
implementation `983fc2c24cd511e608a2093d0cd385482a0b68a6`.
The previously qualified binary was reused with verified SHA-256;
no new compilation or linking. Same filtered opaque PBR control,
depth 8, 1x, seed 37. Four fresh processes/devices with shared
isolated warm shader cache, A/B/B/A order, no GPU timestamp
instrumentation or queue-header probe. Existing tiled host phase
diagnostics remain enabled in both routes.

The first admission attempt was deferred by the joint integration
build. On the retry, all seven target/build/GPU coordination
locks were acquired after 46.805 s, memory full PSI avg10 0.21%,
52.9 GiB available and three idle GPU samples at 6%. The wait
is excluded from frame wall time. Installation unchanged.

| Arm | Route | Frame wall (s) | Host trace submit/wait (s) | Longest call (ms) |
| --- | --- | ---: | ---: | ---: |
| A1 | threaded | 60.095352 | 56.672706 | 117.544 |
| B1 | threaded-sparse | 60.216529 | 56.808818 | 115.596 |
| B2 | threaded-sparse | 60.362244 | 56.949067 | 115.466 |
| A2 | threaded | 60.272321 | 56.878516 | 117.419 |
| Mean A | threaded | 60.183837 | 56.775611 | — |
| Mean B | threaded-sparse | 60.289387 | 56.878943 | — |

Wall difference **+0.1754%** (0.10555 s/frame); host trace
submit/wait difference +0.1820%. This is essentially neutral,
within the magnitude of the reference repeat spread, not a
demonstrated improvement or meaningful regression. The 4K
result independently confirms the earlier near-neutral outcome.
All eight PNG/EXR file comparisons passed exactly, including
reference repeats. Four actual threaded conversions, 1,020
single tile-sample calls per frame; each sparse frame scheduled
5,100 argument producer passes and 10,200 indirect dispatches.
Totals for this holdout: 10,200 producer passes and 20,400
indirect dispatches. These count scheduled passes, not measured
physical groups. Peak child RSS 598,328 vs 598,840 KiB.
Peak device-wide VRAM 1,982,304,256 vs 1,847,660,544 bytes;
device-wide readings vary across arms (last reference
1,846,181,888 bytes), so no candidate memory saving is claimed.

Keep Sparse Tail off by default. Combined sparse campaign now
18 processes, 36 exact file comparisons and eight sparse frames.
Prioritize reducing per-ray traversal cost rather than expanding
this scheduling strategy. No 4K per-kernel GPU timestamps,
full optical scene, 32/64 spp, animation export, production
defaults or CI qualification claimed.

[Complete 4K receipts](receipts/4k-4/), including admission,
provenance and phase summary. The shared runner and analyzer
now accept a threaded first reference to avoid a redundant
conventional stack render. The analyzer additionally checks
sparse activation counts and rejects unexpected/missing receipts;
five synthetic analyzer tests and all prior receipt sets pass.

Reproduce under the same coordinated locks and matching binary:

    python3 run.py PRIVATE_WORK 3840 4 1 OX OY OZ threaded threaded-sparse threaded-sparse threaded
