# Dense private CAD holdout — 2026-12-15

## Source and private-data boundary

The shared workstream index #17 and actual remote #15 head were
checked first: clean review head **a240e7d9870fa17c079dbffd60c55adf1e6762f4**,
review base 1a6aca7b9b8219dc95f1da745f62d42110ba1270. The runtime
source is unchanged from the previous native instrumented
**7cb27c321310fce2d6564e86e2b85ead87e51e8c** (implementation
57432613fc9a44e2155faffc6e78af4c53ba4c76); GPU artifact hash was
reverified against the four-arm build receipt. The two profiles
use the same executable with all experimental switches cleared
except parallel preparation for the candidate.

A read-only private authored assembly was extracted using a
previously compiled CAD Engine/IO artifact set. The neutral capture
contains the original visible world-space positions, normals,
triangle indices, face indices, body/face colors and basic PBR
parameters: 981 bodies, 1,204,191 triangles. The CAD extraction
artifact set is older than the current GPU source; no claim that
current Engine/CAD capture was benchmarked. Capture and private
scene loading are outside measured frame time. No private file,
mesh dump, camera origin, rendered image, or private output hash
is included in this report.

The benchmark reconstructs an opaque PBR control from that geometry:
opacity forced to one, basic metallic/roughness/IOR/color retained,
no transmission, advanced coats/flakes, authored texture maps,
HDRI or authored lighting. This is intentionally **not** a
production-quality render of the authored optical assembly.

## Admission failure retained

The complete opaque-geometry control failed current Penumbra tiled
admission with InvalidScene: degenerate triangle in experimental
Render v2 capture. The private offending identifier is retained
only in local logs. A separate diagnostic filtered exactly 82
triangles whose camera-relative f32 cross-product squared is
<= 1e-20 (0.00681% of input), leaving 1,204,109 triangles. This
changes the test geometry and is not a renderer fix; the same
filtered capture is used for both reference and candidate.
Original CAD and all engine admission checks remain intact.
A 320x180, 2 spp one-frame filtered smoke completed (2.053 s,
initial shader-cache/setup included). Do not compare it as a
performance sample.

## Method

Native tiled final ImageHost, Radeon RX 9070 XT forced Vulkan/RADV,
depth 8, fixed seed 37, 1x supersampling. Reference: all experimental
flags off. Candidate: only
SOLIDCRAFT_EXPERIMENTAL_PARALLEL_PREPARATION=1.
Both arms use fresh process/device per arm, shared isolated driver
disk cache warmed by the filtered smoke, A/B/B/A order, same scene,
settings and camera poses. No layout cache: this host has no
LayoutCache; the scanline cache's 131,072-triangle ceiling is also
far below the scene size. No inference about layout cache speed
from this study. Actual parallel build receipts are captured via
PERF_ROUTE,parallel_build. PNG and linear EXR hashes are compared
locally against the same filtered reference; only exact file counts
are published.

Measured frame wall from before prepare_submission until PNG/EXR
files written; separate admission/preparation validation
(prepare_submission) and submit-to-completion (includes actual CPU
packing, GPU setup, trace and encoding). **Not** isolated BVH
construction or trace GPU timestamps: the current tiled host does
not expose those scanline-specific phase timers. Disk write time is
included in wall, not fsync. Peak RSS from fresh child resource
wrapper; VRAM sampled at 30 ms device-wide, not job-attributed.
All shared build/render/Radeon locks were held; checked free RAM,
memory PSI and idle GPU before each stage. No installed binary or
long export queue modified.

## 640x360, 4 spp, two camera poses

Four processes, two frames each. Mean across the two arms per
profile, seconds:

| Profile | First frame | Second frame | Mean full frame |
| --- | ---: | ---: | ---: |
| Serial | 3.937399 | 3.719015 | 3.828207 |
| Parallel | 3.654634 | 3.427492 | 3.541063 |

Mean reduction 7.50% (first -7.18%, second -7.84%). Two different
camera yaws; geometry capture fixed. Admission/preparation
validation 129.439 -> 132.306 ms; submit-to-completion
3698.397 -> 3408.386 ms. No claim that admission itself accelerated.
All 16 PNG/EXR comparisons exact, including reference repeats.
Four actual parallel builds, zero in reference. Peak RSS
611,816 -> 639,000 KiB; sampled device VRAM peak 2,193,829,888 bytes
in all four processes. A reference PNG decoded successfully with
34,938 distinct RGB colors; not a visual fidelity claim.

[Raw aggregate receipts](receipts/640-4.json).

## 1920x1080, 8 spp, one frame per process

The 640x360 exact winner was advanced to Full HD. Same scene,
camera, depth and seed; four fresh processes in A/B/B/A order,
one frame each. No within-process warm-frame comparison here.
The driver cache was already warmed by the smaller study.

| Arm | Profile | Admission (ms) | Submit to complete (s) | Frame wall (s) |
| --- | --- | ---: | ---: | ---: |
| A1 | serial | 115.173 | 43.353466 | 43.471476 |
| B1 | parallel | 112.860 | 43.330031 | 43.445697 |
| B2 | parallel | 115.621 | 43.410118 | 43.528586 |
| A2 | serial | 114.914 | 43.558964 | 43.676611 |

Mean full frame 43.574043 -> 43.487142 seconds, approximately
0.20% lower (0.087 s). This is within the observed variation
between reference arms (0.205 s) and is **not convincing evidence
of end-to-end acceleration** at this workload. Actual parallel
build occurred in both candidate arms; all eight PNG/EXR file
comparisons exact. Peak RSS 599,112 -> 600,332 KiB, sampled
device-wide VRAM peak 2,192,510,976 bytes throughout. No second
warm frame was measured at Full HD.

[Raw aggregate receipts](receipts/1080p-8.json) and
[summary CSV](receipts/summary.csv).

## Interpretation and follow-up

The dense holdout reverses the impression created by the earlier
small raster studies: ~7.5% improvement at 640x360/4 spp, but no
material improvement at 1080p/8 spp. CPU preparation can matter
when its share of total work is large; it does not accelerate the
dominant GPU tracing workload. These timings do not establish an
isolated GPU trace cost, since the current tiled host only reports
admission and complete submission wall. Do not extrapolate to 4K,
32/64 spp, a real animation exporter, or the full optical scene.
The next high-value step is exact GPU traversal/dispatch profiling
and testing canonical threaded BVH on this scale, together with
resolving the narrow-triangle admission failure without removing
geometry or changing optical ownership. Retain parallel preparation
as opt-in, not as the basis of a promised full-render speedup.
No defaults changed; installed release unchanged. No long render
resumed; no work left running.

## Reproduction

The generic [capture adapter](capture.rs), [render adapter](render.rs)
and [A/B runner](run.py) are provided without any private asset or
camera target. The measured private helper sources and binaries are
pinned in [provenance](receipts/provenance.json); the public adapter
only parameterizes the camera origin, formats the source and omits
an untested combined profile. It is not a new qualified binary.
Use the private read-only design with the historical CAD Engine
artifact set in the provenance (or rebuild and explicitly requalify
the extraction on a newer one), then link the renderer to the exact
Cargo-built GPU/dependency set from
[previous build receipt](../penumbra-four-arm/receipts/build.json).
Do not combine mismatched Rust crate artifacts. Pass the same
locally retained camera target to all arms.

Run only after taking shared build/software-render, Radeon
validation/exclusive and independent compile locks in established
order and checking GPU idle, available RAM and full memory PSI.
Local private smoke/arm logs, original capture and outputs are
retained for the owner; public receipts contain aggregate counts
and timings only. The first helper link hit a local variable
shadowing error (E0618), corrected before the successful build.
An initial 1080p admission attempt exited before launching a render;
the retry acquired the lane and passed all four arms.
