# Exact CPU layout residency for sequential scanline renders

## Motivation

The prior geometry-buffer residency experiment avoids identical GPU
uploads but still rebuilds and packs the CPU BVH for every scanline
render. The existing LayoutCache on the application image host already
has exact reuse and certified refit; the sequential scanline executor
previously did not use it. This change reuses that implementation rather
than adding a second builder, cache algorithm or application host.

Enable only via SOLIDCRAFT_EXPERIMENTAL_SCANLINE_LAYOUT=1 before a
sequential device is opened. Default behavior is unchanged, and the
ordinary ImageHost retains its original 8,192-triangle / 1 MiB cache.
The explicit sequential session may retain at most 131,072 triangles
and 12 MiB of key, permutation, canonical BVH and centroid ranks. Its
executor subtracts a 24 MiB reservation (old entry plus replacement).
When all three scanline residency options are enabled, CPU layout,
atlas and GPU geometry reservations sum to 108 MiB; threaded BVH's
temporary conversion is accounted separately. The standard admission
ceiling remains unchanged. This may refuse larger requests with all
options on, rather than silently relaxing the memory budget.

Exact geometry keys include occurrence, vertex bits and capture
order. Identical keys reuse the original canonical permutation and
node bytes but pack fresh appearance fields. Motion can refit only if
the existing centroid-order/tie and split-axis certificate succeeds;
otherwise rebuild. The ordinary optical bypass remains intact.
Oversized or ineligible captures use the uncached route and do not
evict the resident entry. Parallel preparation is reused on eligible
cache misses: its mutated slice contains the canonical permutation,
so the already packed output is not packed a second time. No retained
threaded ABI is introduced; conversion still occurs per render.
No change to the shader or intersection predicates.

A session discards its CPU layout cache with its device after a failed
render, including cancellation or sink failure. An unhealthy device
is reopened with a fresh cache. There is no shared application host
or MP4-export integration change here. A one-shot scanline invocation
does not retain anything across calls.

## Local qualification, 2026-12-15

Dot's build and software-render locks were occupied and memory PSI was
elevated. No native build or GPU benchmark was launched. Actual-source
isolated CPU tests (the production Rust cache, builder, parallel packer
and synthetic fixture, with serde derive omitted in the extraction
harness) passed three of three with parallel preparation off and
three of three with the parallel option on, the latter restricted to
two CPUs and low priority. No timed speedup claim. Tests assert:

- A 66,048-triangle capture, appearance-only edit and rigid translation
  produce the same packed geometry and node bytes as fresh packing.
  Statistics require one build, one exact hit and one certified refit.
- The ordinary cache bypasses 8,193 triangles, the expanded cache
  admits them, optical bypass preserves the retained entry, and the
  original 2 MiB reservation is unchanged.
- 131,073 triangles bypass the expanded cache without evicting an
  existing smaller entry; fresh packing matches.

The new sequence example additionally asserts zero additional BVH
builds and one layout hit on an identical mapped repeat, a bounded
retained entry and final statistics. This native witness has not yet
been compiled or executed on the new revision. All former native
results remain historical, not evidence for the changed source.

Run the isolated tests from repository root:

    python3 docs/penumbra-parallel-preparation/qualify.py --layout-only

Repeat with SOLIDCRAFT_EXPERIMENTAL_PARALLEL_PREPARATION=1 under the
shared resource policy. The targeted runner filters ten other tests;
they are not claimed as executed in this round.

## Follow-up native validation

The staged runner adds a layout-only and all-seven profile on the
small and dense sequential scanline fixtures, with A/B/B/A output
parity and counters. This adds 32 planned native processes (16 per
backend); the matrix total is 1,152 per cache mode. Dry-plan and
environment isolation checks passed. It also defers admission when
Linux full memory PSI avg10 exceeds 0.25%, even if available RAM looks
sufficient. No native execution is implied by these planning checks.

Measure cold miss, warm exact capture, material-only edit, certified
rigid refit, topology/tie changes, oversized fallback and repeated
device recovery separately. Record preparation/packing, transfer,
total time, RSS, VRAM and actual counters; use matched settings and
exact RGBA/EXR/PNG comparisons. The full pinned Cargo build and CI are
pending, as are 4K production-like comparisons. Do not enable by
default or bypass resource admission.

Exact replay and hardware RT still require the retained-crossing
comparator and precision qualification; this change does not implement
those prerequisites.
