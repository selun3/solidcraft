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
starting a timed run. Only B gets `SOLIDCRAFT_EXPERIMENTAL_RT_LEAVES=auto`.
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

### Test the token gate on eligible inputs

Use a trusted scene with a linear EXR master enabled. Run the same command
as above with `--check-token-gate`, a fresh output directory and either
`--expect triangles` or `--expect leaves`. Repeat for the other path with
a suitable scene. Leave the round count at one. This correctness check
replaces timing with three separate processes and fresh profiles.

| Arm | Executable | RT request | Required evidence |
| --- | --- | --- | --- |
| A | Ordinary CLI | None | Ordinary Penumbra with no RT marker |
| U | Same ordinary CLI | Automatic | One missing-token refusal, unchanged admission |
| B | Isolated test launcher | Automatic | The requested query and its full reservation |

All three must agree on PNG bytes, linear master size and SHA-256, frame
settings and geometry count. A threshold refusal fails the control. A
positive B demonstrates eligibility on the selected device. The test
cannot establish how many rays took the hardware path. Use the controls
array in `summary.json` for diagnosis. Run the separate timing mode for
a speed comparison.

For a separate desktop test under the same reservation, launch the isolated
desktop fixture with SOLIDCRAFT_EXPERIMENTAL_RT=1 and
PENUMBRA_BENCH_DIAGNOSTICS=1. Use a clean test profile. Check the real Render
button, cancel, repeat and export. Verify the rt_query diagnostic in stderr
and compare exported images with an ordinary launch. Close the test app
before releasing the lock.

## Check the full-film policy

Use a separate source checkout and matching executables with the experimental
`film` selector. This harness does not add the selector to the renderer. Pick
a saved tiled Final with a linear master. For example, an opaque 4,096-triangle
mesh at 1000 × 625 and 12 spp exercises the exact lower sample bound when
rendered without supersampling, adaptive sampling or volumes. The equivalent
999 × 625 test should stay on ordinary Penumbra.

~~~bash
python3 -B "$tools/benchmark_final.py" --source "$FILM_SOURCE" --traversal film \
  --baseline "$FILM_OUT/standard" --probe "$FILM_OUT/probe" \
  --scene "$SCENE" --setup "$SHOT" --output "$FILM_OUT/film-control" \
  --gpu-busy "$GPU_BUSY" --lock-fd "$LOCK_FD" --expect leaves --check-token-gate
~~~

For a refusal, use another output directory, omit `--check-token-gate` and
specify `--expect threshold`. The latter runs the ordinary timing sequence.
For a positive mesh glass control use `--expect triangles`. The token
control requires ordinary A, ordinary U requesting RT without the token,
and experimental B with the selected query. Never use these three samples
as a timing comparison.

Only a leaf query in film mode can report the fixed replay marker. Require
it once, before the query, even for large opaque jobs. For 1,024 to 65,535
triangles require at least 7,500,000 primary samples over the full output.
The admission delta must be exactly 2 MiB plus 256 bytes per triangle.
The operator chooses the expected branch from the scene. The receipts do
not independently prove the average mesh density, every eligibility flag,
or which individual rays used hardware. Ordinary automatic selection keeps
its 65,536-triangle opaque minimum. Compare both modes against the same
ordinary reference before using the results.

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
