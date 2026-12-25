# Measure fresh geometry setup during video export

Use a native desktop with Penumbra enabled. Set both
`SOLIDCRAFT_VIDEO_TIMING=1` and `SOLIDCRAFT_PENUMBRA_SETUP_TIMING=1`.
Capture stderr for one short, uninterrupted export with one camera per frame.
Keep input digests off while measuring. Use a separate run with
`SOLIDCRAFT_PENUMBRA_INPUT_DIGESTS=1` to check which inputs repeat.
From this directory run

```sh
python3 -m unittest test_report
python3 report.py < export.log > frames.csv
```

The report accepts one fresh-buffer setup per output, including subranges.
It rejects missing records and extra setups such as two renders for a
crossfade. It assumes an isolated session. Do not mix in other jobs.

Each `penumbra.setup` record describes a successful run setup. The timer
starts after the initial device and cancellation checks and ends after the
resource checks and optional pipeline publication. It includes these intervals.

* `pack_us` covers packing captured triangles and building or reusing their BVH.
* `pipeline_us` covers pipeline lookup and creation. A hit reused the pipelines.
* `init_us` covers the two host calls to initialise storage buffers for triangles
  and nodes. The byte counts measure their logical contents. Driver staging and
  GPU transfer time need separate measurement.

The setup total also includes shader composition and other resource creation.
Do not add it to render duration. The existing clip summary's `setup_us`
measures preparation before visiting poses and is separate from this per-frame
column. No camera, names or geometry contents are printed. Explicit scanline
geometry sessions use their own partial-write counters and are excluded.
