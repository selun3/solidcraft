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
