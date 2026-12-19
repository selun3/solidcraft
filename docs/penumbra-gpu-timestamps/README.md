# Opt-in native GPU pass timing — 2026-12-15

[Tiled batch host timings](BATCH-TIMING.md) separate previous-tile work
from the final submission wait without requiring timestamp queries.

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

## Active queue measurement (separate opt-in)

With timestamps requested, the additional
`SOLIDCRAFT_EXPERIMENTAL_GPU_OCCUPANCY=1` flag records the existing
first four bytes of the incoming path queue after primary generation
and after each completed shadow stage except the last. No shader
changes, new atomics, extra dispatch, or additional host wait.
Queue buffers get COPY_SRC only for this diagnostic. Header copies
are written into disjoint regions of the same sample readback slots,
never overlapping resolved timestamps. The maximum explicit buffer
size and conservative admission estimate remain unchanged. The
copies can introduce GPU barriers and perturb pass timings, so
compare the occupancy diagnostic separately from timestamp-only.

PERF_GPU_QUEUE reports zero-based bounce, summed live path count,
summed launched lanes (rounded to 64-wide groups), and number of
tile-sample calls with an empty incoming queue. Logical useful-work
density is live/launched, **not** shader wave occupancy, SIMDs active,
or measured hardware utilization. In particular the shadow kernel
also checks ray.state.z; incoming queue length is an upper bound on
actual shadow rays, not a count of occlusion queries. The opaque
witness has no adaptive sampling: verify initial count equals
width*height*spp, nonincreasing counts, identical launch denominators,
ordered per-bounce records, and exact count equality across matched
occupancy arms. No claim about branching optical paths from this
control.

## Qualification plan

Use the shared locks in established order and the existing target.
The exact private filtered CAD control is reused from the prior
study (1,204,109 triangles, basic opaque PBR, original full optical
geometry still not admitted). No private input or output published.

Build the library with pinned Cargo, then link the existing generic
[dense witness](../penumbra-dense-batches/render.rs) against matching
dependency fingerprints, including log. Run the new runner with
the same arguments as the prior study (private origin only locally).

    # Smoke all three instrumentation states, both traversal routes.
    python3 run.py PRIVATE_WORK 320 4 1 OX OY OZ base base-profile base-occupancy threaded threaded-profile threaded-occupancy

    # Counterbalanced 640x360 screen; two fresh processes per profile.
    python3 run.py PRIVATE_WORK 640 8 1 OX OY OZ base base-profile base-occupancy threaded threaded-profile threaded-occupancy threaded-occupancy threaded-profile threaded base-occupancy base-profile base

    # Advance only if the previous stage has exact parity, valid receipts
    # and acceptable overhead. Repeat at 1080p with same sample count.
    python3 run.py PRIVATE_WORK 1920 8 1 OX OY OZ base base-profile base-occupancy threaded threaded-profile threaded-occupancy threaded-occupancy threaded-profile threaded base-occupancy base-profile base

The runner requires a fresh output directory and emits a manifest
before starting and a completion marker only after all route,
count and parity gates pass. Summarize the resulting directory with:

    python3 analyze.py PRIVATE_WORK/timestamp-640-8-1

The analyzer rejects incomplete or mixed studies; reports median
process-level mean frame wall, ranges and repeat counts, mean
stage/bounce intervals, host and memory receipts, profile overhead
against matching uninstrumented routes, and logical live-lane
fractions. For the occupancy variant only, it flags sparse,
expensive bounces with <=25% live lanes and >=5% of the sum of
measured GPU pass intervals. These thresholds are screening
heuristics, not estimated savings or hardware occupancy. Timing
shares normalize by interval sum, not GPU elapsed time. Only
advance to 4K after valid results and quantifying overhead; use
the timestamp-only and uninstrumented modes for throughput if
the header-copy probe materially perturbs timing. Compare warm
driver-cache runs separately; do not use smoke as a speed claim.

## Candidate selection after profiling

| Observation | Next isolated experiment | Qualification |
| --- | --- | --- |
| Intersect dominates | Canonical traversal and opaque slab/triangle specialization; inspect generated GPU code before replacing division or changing arithmetic | Exact edge, signed-zero, contact and independent dense holdout; preserve visit/tie order. Compare against threaded, not only old stack. |
| Shadow dominates | Specialize opaque any-hit traversal; protected hardware ray-query candidate only when conservative equivalence/fallback is justified | Separate real shadow-ray count from incoming queue upper bound; exact misses, edges, source exclusion and optical fallback. |
| Sparse late bounces still expensive | Selective indirect dispatch for expensive passes only; do not repeat broad indirect policy | Compare dense versus selective path including producer/barrier cost; previous generic indirect experiments regressed. |
| Shade dominates | Profile material branches and memory traffic; specialize opaque path without changing RNG, operation order or medium semantics | Coordinate optical changes with #18; preserve EXR/PNG parity for exact variants. |
| Host submission/collection dominates | Reduce command recording or map frequency without changing sample sequence or cancellation boundaries | Timestamp overhead control; measure actual cancellation and memory. Batch4 was near-neutral on dense CAD. |

Select the largest measured bottleneck, not the largest potential
lane-count reduction. Retain the previously recovered exact replay
research as a separate traversal candidate; do not port its
historical approximate RT or near-first comparator blindly.
Use matched A/B/B/A uninstrumented full-frame tests for throughput
after each isolated experiment, report negative results, and
require independent opaque and optical cases before any default
change. Full unfiltered geometry admission, other vendors,
representative 32/64 spp, application export, and CI remain
separate gates.

## Initial native qualification

See [native results and aggregate receipts](NATIVE-RESULTS.md) for
the successful pinned GPU build, 18 native processes/36 exact file
comparisons and actual stage/bounce/queue evidence. The following
section records the earlier isolated checks, before native execution.

## Earlier evidence (pre-native)

Actual-source isolated CPU decoder/layout/queue tests: **4 passed,
0 failed**. Depths 0..16, slot count/alignment, large integer tick
deltas, malformed lengths/periods/reversed intervals, and overlapping
pass intervals, including stage/bounce aggregation and disjoint bounded queue slots, count validation, rounded lanes and empty samples. Actual module metadata typecheck with wgpu 30.0.2
and the existing pinned dependency artifact passed with -D warnings.
Four synthetic analyzer checks also passed (overhead and sparse screening, incomplete study, mismatched totals/coverage, order/route). These are not measured GPU data. This is not a full GPU crate build or a driver execution.

The independent compile lock was occupied and memory pressure
exceeded the normal qualification threshold during implementation and follow-up.
No competing build or GPU benchmark launched. Native timing,
integration build and driver validation still required; no per-kernel
result has been measured yet. No installed release, defaults or
long SELENE queue modified.
