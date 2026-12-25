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
