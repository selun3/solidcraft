# Dense CAD canonical threaded BVH holdout — 2026-12-15

## Provenance and scope

Read shared index #17 before starting. Actual clean remote #15
head was **194d5d8cc3281ff1677ca7d20ba46a97f1d879be**, review
base 1a6aca7b9b8219dc95f1da745f62d42110ba1270. The GPU source
is identical to **7cb27c321310fce2d6564e86e2b85ead87e51e8c**
(implementation 57432613fc9a44e2155faffc6e78af4c53ba4c76).
The exact previously Cargo-built GPU artifact SHA-256 was
reverified. Only the local witness changed: it subscribes to
the existing debug log emitted after successful canonical
threaded conversion. No renderer source or installed executable
was changed.

Same private captured geometry as the [previous dense CAD
holdout](../penumbra-dense-cad/README.md): 981 bodies,
1,204,191 original triangles, 82 excluded due to the packed
coordinate degeneracy guard, 1,204,109 retained. This is a
separate opaque basic-PBR control, not the full authored
optical/HDRI/textured design. The original CAD is read-only;
no guard is bypassed. The private geometry, camera target,
rendered images, and private output digests stay local.

## Method

Radeon RX 9070 XT, forced Vulkan/RADV, native tiled final
ImageHost, 2 spp, depth 8, 1x supersampling, seed 37. Fixed
camera/scene for all arms at a given resolution. Reference:
all experimental switches cleared. Candidate: only
SOLIDCRAFT_EXPERIMENTAL_THREADED_BVH=1. Parallel preparation,
batching, pipeline residency and other experimental options
remain off. One fresh process/device per arm; shared isolated
disk driver cache warmed by a 320x180 smoke pair, including
both shader variants. The subsequent comparisons use A/B/B/A
order. First frame of every process only; no warm in-process
sequence claim.

The witness logger counts the exact core message
`Penumbra canonical threaded BVH active`, emitted alongside
the actual conversion counter after shader and node conversion
succeed. Require exactly one per candidate render, zero per
reference, and zero parallel route markers. The runner also
requires PNG and EXR file hashes to match the first reference
at each resolution; only aggregate match counts are public.
No approximate mode enabled.

Timings include admission/preparation validation separately
from submit-to-completion (CPU packing, GPU setup, tracing,
readback, encoding); total wall ends after writing PNG and
EXR. This is not a GPU timestamp measurement or a separate
BVH packing timer. Private scene loading is outside frame
wall. RSS is fresh child peak, VRAM sampled device-wide at
30 ms. The shared locks and memory/idle checks were held.
One 4K launch deferred after a non-idle GPU reading, without
starting a render; retried after three idle samples.

## Smoke and Full HD

Smoke 320x180: 2.060712 s reference, 1.895959 s threaded.
Both files match, actual conversion marker verified; not a
statistical estimate and includes first variant compilation.

1080p A/B/B/A, seconds:

| Arm | Profile | Admission (ms) | Submit to complete (s) | Frame wall (s) |
| --- | --- | ---: | ---: | ---: |
| A1 | serial stack | 113.523 | 12.018845 | 12.135144 |
| B1 | threaded | 113.689 | 9.047314 | 9.163703 |
| B2 | threaded | 115.598 | 9.015212 | 9.133447 |
| A2 | serial stack | 112.757 | 11.731872 | 11.847315 |

Mean wall 11.991230 -> 9.148575 s, **23.71% lower
(1.31x)**. Every threaded arm ran faster than either reference
arm. Eight file comparisons exact, two real threaded
conversions. Peak RSS 599,072 vs 598,688 KiB. Device-wide
VRAM peak 2,192,510,976 vs 2,193,006,592 bytes. No change
to output precision detected in this specific holdout.

[Smoke receipts](receipts/smoke.json) and
[1080p receipts](receipts/1080p.json).

## 3840x2160, 2 spp, one frame per process

Advanced the exact Full HD winner to UHD 4K, four times the
pixel count at the same sample/depth settings. Same filtered
geometry, camera, seed and isolated driver cache. Four fresh
processes in A/B/B/A order:

| Arm | Profile | Admission (ms) | Submit to complete (s) | Frame wall (s) |
| --- | --- | ---: | ---: | ---: |
| A1 | serial stack | 112.893 | 40.352231 | 40.476449 |
| B1 | threaded | 114.072 | 30.509378 | 30.634872 |
| B2 | threaded | 112.182 | 30.466789 | 30.590390 |
| A2 | serial stack | 113.182 | 40.551450 | 40.675952 |

Mean wall 40.576200 -> 30.612631 s, **24.56% lower
(1.33x)**, about 9.964 seconds saved per measured frame.
The improvement comfortably exceeds the observed arm-to-arm
variation. Every threaded arm is faster than either reference.
All eight PNG/EXR file comparisons exact, two real threaded
conversions, zero parallel preparation markers. Peak child RSS
598,840 vs 598,996 KiB, sampled device-wide VRAM peak
2,192,510,976 vs 2,193,825,792 bytes. No substantial memory
difference visible in these measurements.

[4K receipts](receipts/4k.json) and
[summary CSV](receipts/summary.csv).

## Interpretation and follow-up

The dense holdout provides evidence for a substantial
end-to-end improvement from the exact canonical threaded
traversal at both Full HD and 4K. In contrast with the previous
CPU preparation study, the benefit persists as pixel count
increases. The unchanged admission time and the GPU-side
algorithm change are consistent with a traversal improvement,
but the tiled host does not isolate GPU timestamps from CPU
packing, setup, readback and output encoding. Do not equate the
total-frame reduction with a measured isolated GPU-kernel
speedup.

Ten measured processes across the smoke and both A/B/B/A
comparisons; 20 exact PNG/EXR file comparisons including
reference repeats, five actual threaded conversions and no
parallel builds. At each resolution the reference and candidate
used the same scene and sample count. Two spp is a low-sample
performance control, not a production-quality render. No
comparison at 8/32/64 spp or full authored optical design,
no real application MP4 export, and no assertion about temporal
behavior or other GPU vendors. Do not extrapolate these timings
to those workloads or add the savings to the earlier parallel
preparation result.

The canonical threaded path is now a high-priority candidate
for further exact qualification at realistic sample counts,
including optical boundaries and other scenes, before changing
defaults. Test it alone first, then examine interaction with
parallel preparation and batching independently. The complete
geometry admission blocker remains separate. No renderer
source/default or installed binary changed; no long SELENE
render resumed.

## Reproduction

The generic [render witness](render.rs) and [runner](run.py)
parameterize the private camera target and do not contain the
private capture. The measured helper source and binary digests
are retained in [provenance](receipts/provenance.json); the
public helper is formatted and parameterized, not a separately
qualified binary. Use the same historical CAD extraction and
neutral private capture from the [prior dense
study](../penumbra-dense-cad/README.md). Link with the exact
Cargo-built GPU and dependency artifacts pinned there, plus
the matching log crate used by that GPU artifact. Do not mix
incompatible Rust artifact sets.

With all shared locks held in the existing order and memory,
PSI and GPU idle checked, invoke the local generic runner with
the working directory containing the witness, capture and
isolated cache, then width, spp, frame count, the locally
retained origin coordinates and the arm names:

    python3 run.py PRIVATE_WORK 320 2 1 OX OY OZ base threaded
    python3 run.py PRIVATE_WORK 1920 2 1 OX OY OZ base threaded threaded base
    python3 run.py PRIVATE_WORK 3840 2 1 OX OY OZ base threaded threaded base

New output directories are required. The runner compares
private hashes locally and requires actual route markers.
Only aggregate results are published here.
