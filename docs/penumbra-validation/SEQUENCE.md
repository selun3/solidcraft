# Bounded sequence optimization implementation

**Follow-up:** [native threaded BVH and geometry residency qualification](../penumbra-threaded-bvh/README.md) supersedes the original uncompiled status for the tested current-source examples. The atlas borrow-lifetime error was corrected there; full pinned Cargo/CI remains pending.


This follow-up to the pipeline residency and parallel preparation rounds
adds four separable candidates to the existing #15 branch. It does not
change any saved settings, shader algorithms, installed executable, or
the #19 Animation exporter. Existing opt-ins remain off by default.

## Sample submission batches (runtime opt-in)

Set SOLIDCRAFT_EXPERIMENTAL_SAMPLE_BATCH to exactly 2 or 4; all other
values use one sample per wait. The value is latched for each Run.
Adaptive fixture jobs remain at one. Provisional tiled previews still
advance one sample at a time. Whole-film progressive work clips a batch
at samples 3 and 12 and at the final count. Final tiled work and
scanline streams clip at the requested total.

Each sample uses the original command sequence, separate ordinal
uniform write and separate queue submission. Only the last submission
is waited upon. wgpu 30.0.2 Queue::write_buffer documents that staging
writes execute immediately before the next submitted commands; do not
combine ordinal writes before one submission. Queue and film state
remain job-local. Completed sample count advances only after successful
wait. No new sample reuse, filtering, or change in random streams.

The experimental maximum is four in-flight sample submissions. Pause
and cancellation are observed at batch boundaries, not within a
submission. The existing 30-second poll deadline now applies to the
entire batch; expensive tiles can expose a timeout or responsiveness
regression. This is a hard native acceptance gate; do not promote
before matched native latency measurements. No asynchronous publication.

## Explicit sequential scanline device residency

LinearScanlineSession::default() lazily creates the same normal native
device previously used by render_linear_scanlines. Its render method
requires &mut self, serializes jobs, and retains only the device after
success. All scene/camera/material captures, geometry, film, queues and
bind groups are rebuilt. On error (including cancellation or failed
row sink) the session discards the device; next invocation opens a new
one. It can use the existing optional exact pipeline cache. The existing
one-shot wrapper still creates a fresh session per call. This is a
renderer API for explicit consumers, not a second application host or a
new Animation export route. #19 already owns the shared GUI host.

The native sequence example compares independent and reused devices
over distinct geometry, camera and seed, checks actual device-open
counts, cancellation after row zero, sink failure and recovery.

## Bounded scanline atlas residency (runtime opt-in)

Set SOLIDCRAFT_EXPERIMENTAL_SCANLINE_ATLAS=1 before opening the explicit
scanline device. This is restricted to that device (not ImageHost
workers). No cache on the normal or tiled application hosts. Retain at
most one entry: an exact CPU mirror with capacity at most 8 MiB and the
matching GPU storage buffer. Subtract a conservative 24 MiB reservation
from this executor's work budget before admission: previous mirror,
previous GPU buffer and maximum staging write. The new job's allocations
are still covered by its existing admission. This is a logical budget,
not a measured driver-memory bound or a global pool lease.

Take ownership of the idle entry before binding it. If lengths differ
or the new allocation exceeds the cap or alignment contract, create a
fresh buffer (oversized entries are not retained). For aligned equal
sizes compare 4-byte words, identify the first and last differing word
and write only that contiguous span. Identical bytes perform no write.
The current input bytes become the next mirror; no hash-only identity
or mutable shared scene data. On completion wait for all readbacks,
accept every row, drop the Run and publish only to a healthy device.
Errors/cancellation discard the session and its resources. No atlas
lease is returned in a Drop handler. Logical counters distinguish full
uploads and reuse; they do not measure transfer time or physical bytes.

The initial isolated CPU test reconstructs every contiguous changed
interval for aligned lengths 0 to 128 bytes (including empty, edge,
misaligned and size-change cases). Source type-check of atlas helper
against existing wgpu 30.0.2 rlibs passed; no native upload yet.
The new sequence witness includes repeated exact mapped capture, a
camera/texture edit, fresh comparison and logical counters. The dense
version uses a public 66,048-triangle grid so the combined experiment
is above the parallel preparation threshold.

## Direct display RGBA8 row sink

LinearScanlineSession::render_rgba8 converts ordered linear rows via the
same Presentation::display / encode_at path used by tiled output. It
keeps one width-times-four byte buffer and returns typed row slices;
no PNG, EXR, stdout protocol or empty success payload. Rejects linear
master output, denoising, nonidentity finishing and backdrops rather
than silently dropping them. The caller must commit a temporary output
only after successful complete delivery. On a row error the underlying
session is discarded. The example compares exact RGBA8 against
presentation of the independent linear master.

This is the bounded renderer-side delivery API. FFmpeg lifecycle,
frame assembly, MP4 metadata, pause/resume, UI and integration with the
existing native exporter belong to #19. Do not duplicate its producer
or introduce a separate application export workflow. The new API is
not wired to the existing MP4 exporter yet.

## Validation status

- Exact-source isolated Rust tests: sample planner (two tests,
  0..512 samples x three limits x both checkpoint policies), atlas
  changed-span reconstruction (one test), all passed.
- Atlas GPU helper type-checked against wgpu 30.0.2; no device opened.
- rustfmt and git diff --check pass; offline locked cargo metadata passes.
- Runner dry-plan matrix cardinality and output-hash checks pass.
- No whole GPU crate build, native sequence render, performance
  measurement, hosted CI or installation for these changes yet.
- Historical parallel preparation and pipeline qualification remain
  separate evidence, not measurements of this revision.

The [staged validation protocol](README.md) specifies how to execute
native qualification in Dot's existing build lane.
