# AMDGPU client residency after cancellation

Run on Linux with Python 3 and read access to the desktop process fdinfo.
Use the PCI address of the rendering GPU. Record a single process, with
no competing jobs in it. Start after a warm-up render and keep the
monitor running through the last retry.

```sh
python monitor.py "$PID" 0000:03:00.0 > timeline.jsonl
# Stop the sampler after the last retry, then run:
python report.py .
python -m unittest
```

Supply cancel-observed.json as a JSON list, one object per confirmed
cancellation. Record integer time.monotonic_ns() timestamps on the same
host immediately before starting the job (before_ns), pressing Cancel
(press_ns) and pressing Render again (retry_press_ns). Keep at least one
second idle before the first job and wait five seconds before retry.
Independently verify job IDs, running state, cancellation and output.

Duplicate file descriptors count once. The report requires one stable
client and rejects gaps over 50 ms. It reports the first sample in the
last uninterrupted sequence at the original baseline through retry
(minimum one second). A null means no qualifying observation, including
when residency was already at or below baseline just before the click.
Reads are timestamped on completion. Changes between samples can be missed.

On #75 with RX 9070 XT, six cancellations per resolution at 512 spp,
the idle reading was 214828 KiB. Only a 12 KiB increase was visible
just before cancellation. Sampled return ranges were 25.38–32.29 ms
at 960×640 and 25.73–32.17 ms at 1920×1280 (maximum gaps 25.30 and
24.79 ms rounded up). The retry PNGs matched within each size.
These counters include reusable pools. Neither a return to baseline
nor an empty queue establishes physical release of individual allocations.

## Vulkan resource lifetimes

For an isolated Linux x86-64 desktop test using RADV, first confirm that
the selected GPU reports VK_EXT_device_memory_report and
deviceMemoryReport = true in vulkaninfo. This optional explicit layer
enables the extension at device creation. It expects an application
that does not already enable the extension. Build with the Vulkan SDK
headers. Scope both environment variables to the test process only.

```sh
mkdir layer
cp layer.json layer/
c++ -std=c++17 -Wall -Wextra -Werror -fPIC -shared report_layer.cpp -o layer/report_layer.so
VK_LAYER_PATH="$PWD/layer" VK_INSTANCE_LAYERS=VK_LAYER_SOLIDCRAFT_memory "$APP" --new-instance 2>solidcraft.log
python lifetimes.py .
```

Record the same cancel-observed.json as above with phase set to "running"
only after checking the active job. Use a single render at a time,
no concurrent previews or unrelated Vulkan work in this process.
Pair each cancellation with its own retry. Check the completed retry
image independently. Capture stderr from process start until after the
last retry. Keep raw logs private: handles may include process addresses.
The analyzer outputs aggregate timing and byte counts only. Do not use
this instrumented run to measure throughput; logging perturbs timing.

* sc_mem pairs driver-reported ALLOCATE/FREE events by device and memory
  object ID. Buffer sizes count logical requests, not physical bytes.
  Imports and failed allocations make this particular experiment invalid.
* sc_buf pairs successful vkCreateBuffer calls with the start of
  vkDestroyBuffer. No fence or wait is inserted. Device memory can remain
  reserved after a buffer's destruction. Host timing cannot establish
  when a physical page was returned to the operating system.
* The window spans the start request through the instant before retry.
  new_live_at_press counts only new objects still live at Cancel.
  window_survivors also catches objects created after the click.
  last_window_release_ms measures the last matching release request or
  driver event after the click. Null indicates no such observation.
  Counts cover the isolated time window and do not infer object ownership
  from an application job ID.

### RX 9070 XT, installed 592fe960

Native Cancel after 200 ms of work on shot B (asymmetric matte box,
512 spp, depth 4, seed 37, linear EXR, no denoise), then Render again
after about five seconds. Six running cancellations per resolution.

| Resolution | Buffers created in six windows | Surviving to retry | Last destroy request from click |
| --- | ---: | ---: | ---: |
| 960×640 | 10627 | 0 | 22.83–24.25 ms |
| 1920×1280 | 12808 | 0 | 20.69–25.72 ms |

At press, 9–10 new buffers held 28332040–28332044 logical bytes.
Before each retry, pre-existing buffers accounted for 524520 bytes.
Three driver allocations totaling 256 MiB were present at press and
before retry. The smaller callback-only experiment also observed three
allocations and no frees in either resolution before teardown.
The internal queue sample was empty in all 12 instrumented trials.
Retries matched within resolution. This bounds observed retention for
these shots only. It does not demonstrate physical page reclamation.
