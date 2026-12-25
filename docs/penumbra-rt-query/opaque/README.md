# Opaque torus arrays

From the checkout root, use Python 3.11+ with its standard library and an
existing output directory outside the checkout. The generator creates a new
subdirectory and prints SHA-256 values for the complete archives.

```bash
tools=docs/penumbra-rt-query/opaque
python3 -B -m unittest discover -s "$tools" -p test_dense.py
python3 -B "$tools/dense.py" "$OUT/rings"
```

Open either file and select the saved **Optics | Penumbra** setup. Both
scenes use 24 opaque rings, six colors, the same orthographic camera and
640 × 400 Final at 16 samples per pixel, seed 2026, without denoising.

* **mosaic.sc** spreads the rings across a single 6 × 4 grid.
* **overlap.sc** offsets two 4 × 3 grids by (24, 9, 28) mm. Rings overlap
  in projection with a 14 mm gap between the layers' closest surfaces.

Neither archive contains a mesh cache. Record the regenerated triangle
count for each run. A tessellation of 4,096 triangles per ring would give
98,304 total. Tests pin the exact archive bytes, including ZIP timestamps
and permissions. Repacking or saving again can change these digests.

For traversal comparisons, keep the same input and build settings in both
arms. Verify the intended route from diagnostics and compare each PNG with
the software traversal reference. The [Final pilot](../FINAL.md) accepts
the `rt_query` setup diagnostic only. It cannot certify a separate leaf
traversal route. Archive equality alone says nothing about rendered pixels.

## Longer traces and tile selection

The default profile above is unchanged. Use separate directories to
isolate the cost of more samples from the change in geometry at UHD.

```bash
python3 -B "$tools/dense.py" --profile large "$OUT/large"
python3 -B "$tools/dense.py" --profile uhd "$OUT/uhd"
```

* `large` keeps the same 24 bodies, camera and lighting. Each setup now
  uses 1600 × 1000 and 32 samples. Compare traversals on each scene.
* `uhd` writes one `dense.sc` with two 5 × 3 layers, a camera distance
  of 360 mm, 3840 × 2160, four samples and eight bounces. It requests a
  linear master alongside the PNG. At 4,096 triangles per ring this
  passes 100,000 triangles, enough to exercise automatic tile selection.

For the UHD comparison use a single ordinary Final binary with large
tiles disabled and with automatic selection. Confirm the actual plan,
including partial tiles and excluding the provisional image. Keep the
same shot, seed and output mode on both sides. Check both the PNG and
the linear master before reporting timings. Separate instrumented
controls from timed launches and run both orders (ABBA and BAAB).
Neither profile changes application defaults or starts a render.

## Output aspect and coverage

Run the following with the leaf-query version of the Final benchmark.
The four archives use the same mosaic and camera. Each keeps a scene-linear
master. Only output dimensions and the PNG background vary across the set.
Portrait and square deliberately crop the outer rings. This checks a fixed
camera without implicit reframing.

```bash
python3 -B "$tools/dense.py" "$OUT/scenes" --profile outputs
python3 -B -m unittest discover -s "$tools"
```

For each of `landscape`, `portrait`, `square`, `opaque` use the matching
`$OUT/scenes/NAME.sc` with `--traversal leaves` and a fresh output directory
`$OUT/runs/NAME`. Keep the same two binaries. Use the same exclusive device
locks for all trials. Then, with Pillow available, run

```bash
python3 -B "$tools/check_outputs.py" "$OUT/runs"
```

The check reads the ten receipts per view (cold AB followed by ABBA and
BAAB), route logs, PNG bytes, alpha histogram and recorded EXR identities.
The linear master retains associated coverage even with a solid PNG backdrop.
The report gives wall-clock medians excluding the cold pair. This checks
separate Final invocations, without exercising a batch scheduler or decoding
the EXR files.
