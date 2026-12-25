# Tiled Final batch timing

For non-progressive tiled Final jobs, set `PENUMBRA_BATCH_TIMING=1` to
write one `PERF_BATCH` line to stderr after each successful sample batch.
The option is off by default. It leaves the selector, sample sequence,
submission count, mapping, waits, readback policy and GPU query settings alone.
Whole-frame jobs do not emit these rows.

For a **progressive tiled** job, including a saved Final still on the
progressive host, set `PENUMBRA_BATCH_TIMING=progressive` instead. The two
values select mutually exclusive hosts. A progressive UI update can spend
time preparing a provisional image between batches. Compare the sum of
batch intervals with the full process time separately. The difference
includes other work such as scene preparation, device setup and encoding.
Use the same arm with timing disabled to check measurement overhead.
GPU spans still require the separate timestamp option and adapter support.

`PERF_TILED` and `PERF_GPU` retain their existing fields. Their host wait
intervals can include processing a deferred read from the previous tile.
Use the separate residual interval below to study the last submission wait.
No host wait alone measures GPU execution or cancellation latency.

## Capture

Use a fresh process for each configuration. Capture stderr in a local file,
with a unique filename per process. A blocked logging destination can
delay the next step. For the first paired measurement keep the same binary,
scene, resolution, sample count, camera, executor, memory policy, thermal
state and readback mode. Set these environment variables for both arms.

```sh
export PENUMBRA_BENCH_DIAGNOSTICS=1
export SOLIDCRAFT_EXPERIMENTAL_SAMPLE_BATCH=1
export SOLIDCRAFT_EXPERIMENTAL_TILE_READ=0
export SOLIDCRAFT_EXPERIMENTAL_GPU_TIMESTAMPS=0
```

Compare `PENUMBRA_BATCH_TIMING=0` and `1` in ABBA order after warm-up.
Use outer job elapsed time to measure observer overhead. Compare completed
PNG, linear EXR and decoded video frames where applicable. Keep incomplete
and cancelled jobs separate. Verify output and route before studying other
batch limits (2 or 4) and readback settings (0 or 1). Readback still requires
the existing overlap and admission guards. Inspect the reported read mode
and deferred flag to confirm what ran.

For an independent GPU timing series, set
`SOLIDCRAFT_EXPERIMENTAL_GPU_TIMESTAMPS=1` for both arms on a supported adapter.
Compare query-on and query-off overhead separately. The host timer does not
enable GPU queries. GPU timings may overlap host intervals.

## CSV layout

```text
PERF_BATCH,frame,tile,first,count,read_mode,deferred,start_ns,submit_ns,previous_wait_ns,decode_ns,merge_ns,residual_ns,wall_ns,gpu_ns
```

- `frame` is a process-local identifier allocated per instrumented tiled job,
  starting at 1. It is independent of animation timeline numbering.
- `tile` and `first` are zero-based tile and sample ordinals. `count` is the
  actual number of submitted samples, including shorter final batches.
- `read_mode` is the effective tiled readback mode. `deferred=1` identifies
  a batch that consumes the preceding tile during execution.
- `start_ns` is the monotonic batch start offset from tiled job initialization.
  `submit_ns` runs from that start through validation, command encoding,
  the final queue submission and any timestamp-map registration.
- `previous_wait_ns` covers the prior copy fence when needed and readiness
  of the mapped buffer. `decode_ns` covers decoding, validation and unmapping.
  `merge_ns` covers consumption into the band. These three intervals are
  zero for batches without a deferred read. Work already performed at tile
  reset or in a synchronous read lies outside this batch.
- `residual_ns` measures the remaining host interval through the last
  submission wait after processing the previous tile, or directly after
  submission when no previous tile is consumed.
- `wall_ns` covers the entire batch call including optional query collection
  and progress bookkeeping. It excludes reporting, the cancellation check
  and any work performed between batches.
- `gpu_ns` is the sum of the device timestamp spans of the samples in this
  batch, rounded to nanoseconds. Each span goes from the start of the first
  compute pass to the end of the last. Gaps between submissions are excluded.
  The value is `NA` when queries are unavailable or disabled.

## Summaries

From this directory, for example, analyze one three-frame log with 20 tiles
per frame and four samples per tile.

```sh
python3 batch_timing.py final.log --frames 3 --tiles 20 --spp 4
python3 -B -m unittest test_batch_timing.py test_analyze.py
```

The analyzer reports nearest-rank p50, p95 and maximum in nanoseconds per
frame, effective read mode, actual batch size and deferred flag. Missing GPU
data is JSON null. Supply all three expected counts to check full sample
coverage. With no expected counts a valid prefix can be summarized for
diagnosis. Batch coverage alone cannot establish that encoding and the job
completed. Check terminal status separately. For cancellation, measure
the native click, acknowledgement and terminal event independently.

See the [Radeon paired capture](BATCH-RESULTS.md) for a synthetic ImageHost
fixture, the per-process measurements and limits of the short run.
