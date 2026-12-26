# Final traversal experiment

This test exercises Penumbra on a Vulkan device using the experimental wgpu
ray-query API. Use a disposable checkout, trusted test scenes, an idle
development GPU and a separate output directory. Never install or package
the test entry points. The normal application does not issue the experimental
token. The environment variable alone cannot enable ray queries.

## Build and check

From the checkout root, reserve the build directory before compiling.
Use a populated Cargo cache for the pinned toolchain. On Linux, Python 3.11
or newer can build the CLI and desktop fixtures with their original entry
points and Cargo feature sets. Use an absolute path for the new output.

~~~bash
tools=docs/penumbra-rt-query
python3 -B "$tools/build_final.py" --source "$PWD" --out "$OUT" --jobs 8
(cd "$OUT" && sha256sum -c build.sha)
(cd "$tools" && python3 -B -m unittest discover -s tests -p test_benchmark_final.py)
~~~

A shared Cargo target can contain an older GPU library even after linking
a new fixture. Before writing `build.sha`, the builder searches every output
binary for the full bytes of the base wavefront, aging and RT query shaders,
including the leaf shader when the composer includes it. The receipt covers
their SHA-256 manifest in `shaders.json`. Treat a missing receipt as a failed
build. On a mismatch, discard the output and rebuild with a fresh
`--target-dir` outside the checkout. Preserve the shared cache.

The benchmark repeats the shader check on both CLIs before the first launch.
It uses this script's checkout by default. Pass `--source CHECKOUT` to check
a different clean variant. The shader hashes are recorded in `inputs.json`.
This check detects missing or stale embedded sources. It cannot establish
which code ran, detect Rust-only changes with identical shader bytes or
authenticate a binary. Keep the route diagnostics and image comparisons.

## Measure

Hold an exclusive GPU lock throughout. Pass the file descriptor inherited
from your scheduler. The descriptor must hold a full-file exclusive flock.
Set GPU_BUSY to the gpu_busy_percent file for the selected AMD adapter,
SCENE to the input document and SHOT to the name of its saved Final shot.
The launcher inherits the selected Vulkan driver and adapter. Use a new
directory for each comparison. Private logs include local paths.

~~~bash
export RT_WITNESS_EXCLUSIVE=1
python3 -B "$tools/benchmark_final.py" --baseline "$OUT/standard" \
  --probe "$OUT/probe" --scene "$SCENE" --setup "$SHOT" \
  --output "$OUT/comparison" --gpu-busy "$GPU_BUSY" --lock-fd "$LOCK_FD"
~~~

The default `--traversal triangle` keeps the triangle probe. To measure
AABB leaf queries instead, use an opaque scene and a checkout whose
`crates/gpu/src/wavefront/rt_shader.rs` includes `rt_leaves.wgsl`.
Set LEAF_SOURCE to that checkout and LEAF_OUT to the output of the build
step above with `--source "$LEAF_SOURCE"`. Both binaries must come from
the same build. The harness can live in another checkout.

~~~bash
python3 -B "$tools/benchmark_final.py" --source "$LEAF_SOURCE" --traversal leaves \
  --baseline "$LEAF_OUT/standard" --probe "$LEAF_OUT/probe" \
  --scene "$SCENE" --setup "$SHOT" --output "$LEAF_OUT/comparison" \
  --gpu-busy "$GPU_BUSY" --lock-fd "$LOCK_FD"
~~~

The baseline uses ordinary traversal. Only probe B receives the RT flag,
and only a leaf run sets `SOLIDCRAFT_EXPERIMENTAL_RT_LEAVES=1`. Leaf-capable
builds must report `traversal=leaves` or `traversal=triangles` as requested
on every RT setup line. Older triangle-only builds use the original untagged
diagnostic. Missing shaders stop the run before launch. In manual modes a setup fallback
stops measurement and leaves the CLI log in the comparison directory.
The requested traversal is recorded in `inputs.json` and `summary.json`.
A successful leaf setup still permits per-ray retries on the ordinary BVH.

The first run of each arm has a fresh profile. Driver caches outside the
profile may already be populated. Include those first runs separately.
Each subsequent round uses ABBA followed by BAAB. Wall time includes process
startup, scene preparation, device setup, acceleration structures, rendering
and PNG export. Any unexpected route, refusal or different PNG stops the
comparison. Inspect the output and the diagnostic log on failure. A successful
hardware setup does not imply every ray used hardware.

### Check automatic selection and threshold fallback

Build both CLIs from the same checkout with the automatic selector in
`crates/gpu/src/wavefront/rt_host.rs` and both query shaders. Set
`AUTO_SOURCE` to that checkout and `AUTO_OUT` to its build output.
Keep the same exclusive reservation. Choose the expected outcome **before**
starting a run. Only B gets `SOLIDCRAFT_EXPERIMENTAL_RT_LEAVES=auto`.
The harness checks the selector diagnostic in the source and probe before
launch and requires exactly one matching decision per probe process.

| `--expect` | Example input | Required decision |
|---|---|---|
| `triangles` | Eligible transmissive mesh, at least 8,192 total triangles | Triangle query |
| `leaves` | Opaque scene, at least 65,536 triangles | Leaf query |
| `threshold` | A small opaque or optical control below its respective minimum | Ordinary traversal with the exact below-threshold diagnostic |

~~~bash
python3 -B "$tools/benchmark_final.py" --source "$AUTO_SOURCE" \
  --baseline "$AUTO_OUT/standard" --probe "$AUTO_OUT/probe" \
  --traversal auto --expect threshold --scene "$SCENE" --setup "$SHOT" \
  --output "$AUTO_OUT/small-control" --gpu-busy "$GPU_BUSY" --lock-fd "$LOCK_FD"
~~~

Repeat with a new output directory and matching scene for each expectation.
Generated documents from a separate optical study can be supplied directly
as `--scene`. Use the shot name saved by that generator. Select strict
Final scenes whose source and packed counts agree. Recovery, unsupported
hardware, missing tokens and other fallback reasons fail the comparison.
Thresholds describe this experiment and may change with the implementation.

In automatic mode the cold A receipt anchors the request, options, resolution,
executor and memory plan. Both query paths require a matching triangle count
and exactly 2 MiB plus 256 bytes per triangle added to preparation and total
admission. Threshold fallback must retain A's plan unchanged. The harness
checks the required host bytes against the plan, ignoring fluctuations in
available RAM. The plan describes admission, not physical allocation.
Every run compares the exported PNG bytes and the CLI's linear master
receipt when enabled. The harness does not write or independently decode EXR.

`runs.jsonl` records route, admission, RT reserve and linear master for
each process. A threshold run has no query setup entries and zero RT setup
time in the summary. Its wall time still includes the whole process and
measures the cost of the fallback decision. Keep this control separate
from hardware timings.

For a separate desktop test under the same reservation, launch the isolated
desktop fixture with SOLIDCRAFT_EXPERIMENTAL_RT=1 and
PENUMBRA_BENCH_DIAGNOSTICS=1. Use a clean test profile. Check the real Render
button, cancel, repeat and export. Verify the rt_query diagnostic in stderr
and compare exported images with an ordinary launch. Close the test app
before releasing the lock.

## Boundaries

Packed geometry is reused across tiles of one run. A new run can rebuild
the acceleration structures. Analytic volumes, compensated origins, volume
events, close candidates and ambiguous triangle tests retain the ordinary
traversal. An adapter or setup refusal should fall back while the device
remains healthy. A device failure must still be reported. Keep analytical
checks, contact tests, new camera angles and animation sequences in the
qualification set. An exact finite gallery does not prove equivalence for
all meshes or portable performance across drivers.

## Check an exported camera move

For a short orbit, export the same full study in both desktop runs. Save
the JSON result of `motion.list` for each run with only that study present.
Use the same document, camera track, export settings and FFmpeg version.
Confirm the routes separately in the application logs. Keep the clips,
study files and logs private. After export this comparison needs only
Python 3.11+, FFmpeg and ffprobe on the CPU.

~~~bash
python3 -B "$tools/compare_video.py" --baseline "$A/movie.mp4" --probe "$B/movie.mp4" \
  --baseline-study "$A/study.json" --probe-study "$B/study.json" \
  --width 1280 --height 720 --frames 6 --fps 24
(cd "$tools" && python3 -B -m unittest discover -s tests -p test_compare_video.py)
~~~

The script checks normalized study JSON, full length, H.264 yuv420p,
dimensions, frame rate and presentation times. Use a continuously moving
shot with distinct frames. Any repeated decoded frame disqualifies this
fixture, including intentional holds. Exit 0 means exact decoded RGB24,
1 means pixel drift and 2 means invalid evidence. Frame numbers start at
zero. Each differing pixel counts once per frame. The peak is the largest
absolute channel difference on a 0–255 scale. SHA-256 values cover each
MP4, each decoded frame and the normalized study. Container bytes may
differ with identical RGB. Captions are outside this check.

H.264 is lossy and predicts across frames. Encoding can hide small changes
or propagate them into later frames. Investigate disagreements using
pre-encode images. This comparison alone cannot establish the traversal
route, confirm the source document, or prove equality of linear radiance.

A shared Cargo target can contain an older GPU library even after linking
a new fixture. Before writing `build.sha`, the builder searches every output
binary for the full bytes of the base wavefront, aging and RT query shaders,
including the leaf shader when the composer includes it. The receipt covers
their SHA-256 manifest in `shaders.json`. Treat a missing receipt as a failed
build. On a mismatch, discard the output and rebuild with a fresh
`--target-dir` outside the checkout. Preserve the shared cache.

The benchmark repeats the shader check on both CLIs before the first launch.
It uses this script's checkout by default. Pass `--source CHECKOUT` to check
a different clean variant. The shader hashes are recorded in `inputs.json`.
This check detects missing or stale embedded sources. It cannot establish
which code ran, detect Rust-only changes with identical shader bytes or
authenticate a binary. Keep the route diagnostics and image comparisons.

## Measure motion against a higher-sample reference

Render the same short, continuously moving study three times. Use a
common seed and budget for A and B. Change only the setting under test.
For the reference, use a higher sample count and a different seed. Check
the actual Final receipts for every pose. Video quality presets can
override a saved shot's seed, depth and sample count. Keep the same depth,
camera, lights, tone mapping and encoder settings. A reference can also
be encoded from the matching Final PNG sequence with the exporter's
FFmpeg arguments. Check each pose against the study before supplying
its JSON. Use Python 3.11+ with FFmpeg and ffprobe.

~~~bash
python3 -B "$tools/video_reference.py" \
  --a "$A/movie.mp4" --b "$B/movie.mp4" --ref "$R/movie.mp4" \
  --a-study "$A/study.json" --b-study "$B/study.json" --ref-study "$R/study.json" \
  --width 96 --height 96 --frames 8 --fps 24 \
  --spp 64 --seed 21026 --ref-spp 512 --ref-seed 51713
(cd "$tools" && python3 -B -m unittest discover -s tests -p test_compare_video.py)
~~~

The CPU comparison checks all three studies, frame counts, dimensions,
presentation times and rates. It rejects repeated decoded frames and
byte-identical reference files. The report includes SHA-256 identities
for the normalized study, MP4s and decoded frames. Sample counts and seeds
are declarations. The clips cannot establish them or prove scene identity.
Exit 0 indicates a completed measurement. Invalid inputs return 2.

For each RGB24 channel let E be candidate minus reference, in display
levels. Spatial error uses E. Temporal error on row t uses E(t) minus
E(t−1) at fixed pixel coordinates, starting at frame 1. Horizontal error
uses E(x) minus E(x−1) within each scanline. Each score reports channel
count, mean absolute error and root mean square error. Pooled scores
combine all channels before taking the square root. Check all three
scores and individual transitions. Smoothing may reduce temporal error
while increasing spatial and edge error. Compression can mask or amplify
differences. Inspect the pre-encode frames before attributing a change
to the renderer.

## Reproduce the six-frame orbit series

Use Python 3.11+ in this directory. The generator prints a JSON array of
`[command, params]` pairs for a trusted local client. It opens no windows,
runs no commands and needs no GPU.

~~~bash
python3 -B orbit.py > "$PRIVATE/commands.json"
python3 -B -m unittest discover -s tests -p test_orbit.py
~~~

For acquisition, use the same verified experimental desktop fixture and
exclusive device reservation as above. Run one fresh process per export,
keeping a separate warm shader cache per arm. Use the same driver, FFmpeg
version, hardware device and thread counts. Set `RT_WITNESS_EXCLUSIVE=1`
only under the reservation. Set `PENUMBRA_BENCH_DIAGNOSTICS=1`,
`SOLIDCRAFT_VIDEO_TIMING=1`, `SOLIDCRAFT_EXPERIMENTAL_RT_LEAVES=auto`
and `SOLIDCRAFT_EXPERIMENTAL_PATH_GUIDING=0` throughout. Use
`SOLIDCRAFT_EXPERIMENTAL_RT=0` for A and `1` for B. Enable
`SOLIDCRAFT_PENUMBRA_INPUT_DIGESTS=1` only for the two warm exports.
Run in this order, naming a private folder for each export.

~~~
warm-A warm-B 1-A 2-B 3-B 4-A 5-B 6-A 7-A 8-B
~~~

1. Begin with an empty document. Execute the first 48 pairs in order.
   Save those pairs as `scene.json` and the result of `render.scene` as
   `render-scene.json`. Expect 24 bodies of 4,096 triangles each.
2. Start the view at target [0,0,0], distance 640, yaw −0.40 and pitch
   0.55 radians. Execute the final pair and save the result of
   `motion.list` as `study.json`. Use the full Orbit study, no shot or
   environment override, Penumbra Standard (Q-002), 1280×720, 24 fps.
3. Export once to `rt/smoke.mp4`, retaining stderr as `solidcraft.log`.
   Confirm the live study and document revision are unchanged. Keep all
   evidence private. Disable encoder taps in the eight timed runs.

Audit the parent directory of the ten folders offline with FFmpeg and
ffprobe on the CPU.

~~~bash
python3 -B orbit.py --audit "$PRIVATE/orbit" > "$PRIVATE/report.json"
~~~

The audit checks frame indices, per-frame routes, setup timings, the warm
input and tile digests and the fixed preview/tile layout. It calls
`compare_video.py` on five independent pairs. This fixture additionally
requires identical MP4 bytes across all ten runs. A different encoder
or metadata timestamp can therefore invalidate an otherwise exact decode.
Any invalid evidence exits nonzero. No input media or logs are modified.

The timing keys retain their log names ending in `_us`, but values in the
report are **milliseconds**. Series exclude warm runs. Medians use four
exports per arm. Means are [A, B] for ABBA then BAAB. Pack/build/fence
totals cover the six queries of each timed B export. Wall time is the video
worker interval, excluding application startup and human interaction.
Folder labels declare acquisition order. Logs cannot prove that order,
device exclusivity or build identity. Warm hashes cover render inputs.
Decoded equality does not prove pre-encode equality or quality on other
scenes.

### Two tinted rings with overlapping silhouettes

The glass variant checks the automatic triangle route on two disjoint
closed meshes. Keep the hardware reservation, process isolation, warmup
and ABBA then BAAB order from the orbit test above. Leave traversal
specializations off. Both arms use the **same experimental desktop**.
Only the RT switch differs between timed arms.

~~~bash
python3 -B orbit.py --glass > "$PRIVATE/glass-commands.json"
python3 -B orbit.py --glass --audit "$PRIVATE/glass" > "$PRIVATE/glass-report.json"
~~~

1. In a new document, run the two solid commands. Save those command
   pairs as `scene.json` and the response to `render.scene` as
   `render-scene.json`. Check the expected names and order before binding.
2. Run the study and shot commands. For each binding separately, replace
   `$current_revision` with the numeric revision from a fresh
   `document.inspect` immediately before invoking `render.optics.bind`.
   Save the `setup` field of `render.settings.get` for Optics as
   `setup.json` and the `motion.list` response as `study.json`.
3. Export the entire Orbit with the Optics shot and scene lighting at
   1280×720 and 24 fps. Leave export quality at Standard (Q-002).
   The saved shot has 16 samples, depth 12 and seed 2026. Animation Export
   applies 512 samples, depth 8 and seed 21026 to the temporary video job.
   The audit checks the saved shot. It cannot infer the selected quality
   from an encoded video.
   Save the movie and log under the same names as above. Also retain an
   exact copy of the input PNG stream as `rt/input.pngstream` for **each**
   export, including all timed runs. Use the same transparent byte capture
   on both arms. Capture cost is included in these worker timings.

The offline check validates the shot and both optical targets. It matches
the six logged payload lengths to PNG boundaries, decodes RGBA with FFmpeg
and compares each frame across all ten runs before also checking the final
MP4s. Only arm B should report a single 8,192-triangle query per frame.
A query marker shows the selected route. It does not measure the fraction
of rays served by hardware. Keep raw logs and captures outside Git.

### Direct intersection queue reset

Use the 24-ring orbit, the same ten folders and the same executable for
both arms. Run separate series for each traversal. For ordinary compute
set `SOLIDCRAFT_EXPERIMENTAL_RT=0` throughout. For the isolated RT fixture
set `SOLIDCRAFT_EXPERIMENTAL_RT=1`, `SOLIDCRAFT_EXPERIMENTAL_RT_LEAVES=auto`
and `SOLIDCRAFT_EXPERIMENTAL_RT_FIXED_META=1` throughout. Leave
`SOLIDCRAFT_EXPERIMENTAL_QUEUE_RESET` unset for A and set it to `1` for B.
Disable sparse dispatch, adaptive sampling, GPU timestamps and occupancy
probes. Each frame must log parallel preparation, then the reset marker
only in B, then fixed metadata and one leaf query only in RT mode.

Keep the two warm input traces and save the exact FFmpeg input bytes as
`rt/input.pngstream` for those two runs only. Use direct encoding for all
eight timed exports. Save one `CLICK animation:export:video ` line and one
`single picker ` line with their event details in each run's `rpc.log`.
Record the MP4 SHA-256 as `file_sha256` in `click-result.json` alongside
the observed booleans `one_export_click` and `live_source_preserved`.
Both must be true. These are trusted harness receipts.

~~~bash
python3 -B orbit.py --reset ordinary --audit "$PRIVATE/ordinary" > "$PRIVATE/ordinary.json"
python3 -B orbit.py --reset rt --audit "$PRIVATE/rt" > "$PRIVATE/rt.json"
~~~

The audit requires exact warm PNG and RGBA frames, equal non-shader
inputs, distinct shaders, unchanged payload sizes and exact MP4 bytes and
decodes. For an independent control compare `warm_inputs_sha256` (excludes
the shader), `pre_encoder` and the MP4 hashes against a separately acquired
ordinary series. Timed runs have no pre-encode pixel evidence.
A valid series may return `favorable: false`. Both wall and render medians
must fall by at least 2%. For both metrics the B mean must beat A in each
block, and the mean of adjacent pair changes (B/A − 1) must be negative
for each order, AB and BA. The decision uses unrounded worker timings.
