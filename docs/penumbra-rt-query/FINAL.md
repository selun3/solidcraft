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

The first run of each arm has a fresh profile. Driver caches outside the
profile may already be populated. Include those first runs separately.
Each subsequent round uses ABBA followed by BAAB. Wall time includes process
startup, scene preparation, device setup, acceleration structures, rendering
and PNG export. Any route change, fallback or different PNG stops the
comparison. Inspect the output and the diagnostic log on failure. A successful
hardware setup does not imply every ray used hardware.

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
