# Recovered negative results: sparse dispatch

Historical research on Radeon RX 9070 XT (Vulkan/RADV Mesa
26.3.1-arch3.5), 2026-12-14. This is a recovered aggregate receipt, not a
new run on the current PR. Previous read-only occupancy diagnostics on
two private 4K frame tiles (256x128, 32 spp, depth 8) preserved their
linear hashes. Only aggregate counts, synthetic source and timing
samples are retained here; no scene, images, frame identifiers or hashes.

The current Penumbra dense dispatch issues 131,072 workgroups per stage
over these tiles. The captured active queue profiles imply 54,396 and
52,465 groups with ideal sizing, reductions of 58.5% and 60.0%.
That is a count reduction, not a timing prediction.

Both isolated witnesses replay the two captured *median* active-count
profiles and a synthetic empty-tail profile with three inexpensive
GPU stages per bounce. Each arm is measured using GPU timestamps over
15 sequences, four repetitions per mode with interleaved order. All
36 output comparisons per experiment matched exactly. Mode 0 is dense,
mode 1 indirect as early as supported, mode 2 indirect from bounce 4.
The producer experiment also appends queue slots in both arms and
updates the workgroup bound in the indirect arm. Its baseline differs
from standalone, so compare only within each experiment.

Median GPU milliseconds per sequence:

| Experiment | Profile | Dense | Indirect early | Indirect tail |
| --- | ---: | ---: | ---: | ---: |
| Standalone args dispatch | 0 | 0.058824 | 0.141100 | 0.109551 |
| Standalone args dispatch | 1 | 0.055755 | 0.139912 | 0.109171 |
| Standalone args dispatch | Empty tail | 0.056287 | 0.143016 | 0.109319 |
| Producer emits args | 0 | 0.084959 | 0.140483 | 0.123448 |
| Producer emits args | 1 | 0.083981 | 0.137019 | 0.121819 |
| Producer emits args | Empty tail | 0.084163 | 0.136707 | 0.121207 |

Both designs regress this cheap-kernel workload even with sparse or
empty tails. Do not implement as a general runtime replacement merely
because the occupancy counts look favorable. An expensive native
traversal-specific selective schedule remains untested by these witnesses.
If revisiting, use native timestamps and total wall time, preserve all
samples and exact output, compare dense fallback and count overhead.
Prioritize exact replay and bounded session/pipeline residency instead.

Sources: [WebGPU dispatch indirect contract](https://www.w3.org/TR/webgpu/#dom-gpucomputepassencoder-dispatchworkgroupsindirect),
[Cycles GPU scheduling](https://github.com/blender/blender/blob/main/intern/cycles/integrator/path_trace_work_gpu.cpp),
[PBRT wavefront queues](https://www.pbr-book.org/4ed/Wavefront_Rendering_on_GPUs/Path_Tracer_Implementation).
See occupancy.json for aggregate counts and the standalone/producer
directories for recovered source and raw samples (formatting only changed).
To reproduce, compile each native.rs with Rust 1.99.1 and the wgpu/pollster
rlibs as in the pipeline witness, then execute from its directory with
the shared Radeon locks. No renderer or private geometry is needed.
