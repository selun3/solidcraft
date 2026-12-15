# Opt-in native GPU pass timing — 2026-12-15

## Motivation

The prior [dense CAD phase study](../penumbra-dense-batches/README.md)
measured 77.284 -> 57.149 seconds of host submit/wait at 4K/4 spp
after switching to exact canonical threaded BVH. Those intervals
include GPU execution; they are not removable CPU idle time.
This adds a diagnostic to measure GPU pass intervals independently
of host submission and waiting, and to identify the next expensive
stage rather than assume that batching will save the entire wait.

## Design

`SOLIDCRAFT_EXPERIMENTAL_GPU_TIMESTAMPS=1` is an explicit opt-in
when opening the tiled-final device. Request only the supported
wgpu TIMESTAMP_QUERY feature; unsupported adapters retain their
normal rendering path and log a warning. A requested profile with
no usable timestamp period or unsupported depth also logs a warning.
The benchmark must reject missing receipts. No default, shader,
sample ordinal, traversal or output-format changes.

Each compute pass records its begin/end timestamp into a job-local
query set: primary, intersect, shade, shadow, sum. At most 16 bounces,
100 timestamp words per sample, four slots per submission batch,
400 queries total. The resolve/readback buffers have disjoint
256-byte-aligned sample slots; together at most 8 KiB of explicit
buffer storage, with a conservative 64 KiB additional admission
estimate per job (not a measured total driver allocation).
Queries and buffers are reused after the existing batch completes.

Resolve and copy commands are appended to each existing sample
submission. Map registration happens once per batch, before the
existing wait for the last submission. No new queue submission
or additional explicit device poll/wait for each pass. The mapped
data is decoded/unmapped after the existing wait; mapping callback
collection has a defensive five-second timeout. Diagnostic
collection failure aborts that experimental run rather than emitting
fabricated timestamps. Normal unprofiled runs are unchanged.

The optional PERF_GPU receipt is emitted when tiled tracing
finishes, before final output encoding completes. Only accept it
from a completed render with matching files. The receipt fields:

    samples,batches,primary_ms,intersect_ms,shade_ms,shadow_ms,sum_ms,span_ms,submit_map_ms,wait_ms,collect_ms

One PERF_GPU_BOUNCE line per configured bounce follows the aggregate
receipt, containing the zero-based bounce and intersect/shade/shadow
milliseconds. These are computed from the same queries and fixed-size
CPU totals; no additional GPU timestamp commands.

Samples are completed tile-sample ordinals, not per-pixel paths.
Each stage sums begin/end GPU timestamp deltas (converted using
queue.get_timestamp_period after integer subtraction). Span sums
the interval from first compute pass begin to final compute pass
end for each sample; excludes inter-submission gaps and work
outside those passes. Pass intervals can overlap; do not treat their
sum as an exclusive partition or subtract it from host wait to
claim CPU idle. Host submit/map, existing wait and readback
collection are separately accumulated. The independent PERF_TILED
receipt retains phase totals. Progressively rendered jobs can include
provisional passes; qualify only the non-progressive tiled final
witness here.

Timestamp commands, resolves, transfers and mapping can perturb
the very workload being measured. First compare instrumented and
uninstrumented variants of the same executable before interpreting
any timing. No claimed zero overhead.

## Qualification plan

Use the shared locks in established order and the existing target.
The exact private filtered CAD control is reused from the prior
study (1,204,109 triangles, basic opaque PBR, original full optical
geometry still not admitted). No private input or output published.

Build the library with pinned Cargo, then link the existing generic
[dense witness](../penumbra-dense-batches/render.rs) against matching
dependency fingerprints, including log. Run the new runner with
the same arguments as the prior study (private origin only locally).

    python3 run.py PRIVATE_WORK 320 4 1 OX OY OZ base base-profile threaded threaded-profile
    python3 run.py PRIVATE_WORK 640 8 1 OX OY OZ base base-profile threaded threaded-profile threaded-profile threaded base-profile base
    python3 run.py PRIVATE_WORK 1920 8 1 OX OY OZ base base-profile threaded threaded-profile threaded-profile threaded base-profile base

Only advance to 4K after exact parity and real timestamps, with
instrumentation overhead quantified. Optional batch2/batch4
comparison against threaded is separate, not assumed beneficial.
The runner accepts only exact PNG/EXR parity, actual conversion
markers, matching completed histogram and timestamp receipt counts,
positive GPU span, eight ordered bounce receipts with matching stage totals,
and finite nonnegative durations. Record RSS,
device-wide VRAM, host phase totals, and native pass timings. Do
not publish private hashes. Full optical, other vendors, real
application export and full CI remain separate gates.

## Current evidence

Actual-source isolated CPU decoder/layout tests: **3 passed,
0 failed**. Depths 0..16, slot count/alignment, large integer tick
deltas, malformed lengths/periods/reversed intervals, and overlapping
pass intervals, including stage/bounce aggregation. Actual module metadata typecheck with wgpu 30.0.2
and the existing pinned dependency artifact passed with -D warnings.
This is not a full GPU crate build or a driver execution.

The independent compile lock was occupied and memory pressure
exceeded the normal qualification threshold during implementation.
No competing build or GPU benchmark launched. Native timing,
integration build and driver validation still required; no per-kernel
result has been measured yet. No installed release, defaults or
long SELENE queue modified.
