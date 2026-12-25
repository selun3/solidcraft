# Penumbra Final optical boundaries

Generate nine small synthetic SolidCraft documents from the checkout root.
Python 3.11+ and its standard library suffice for generation and CPU tests.
Use an existing output directory outside the checkout. The generator creates
a **new** scenes directory and prints SHA-256 values pinned by the tests.
The optional tenth file only enables retention of the axial linear master.

```bash
tools=docs/penumbra-rt-query
python3 -B -m unittest discover -s "$tools/optical" -p test_optical.py
python3 -B "$tools/optical/generate.py" "$OUT/scenes" --linear-axial
```

All shots use millimetres, 96 × 96 pixels, eight samples, depth 12, seed
2026, white illumination and no denoising.

| Case | What it exercises |
| --- | --- |
| axial | Both flat caps of a closed cylinder, IOR 1, absorption only |
| refract | Same geometry, IOR 1.474, possible internal reflections |
| inner, tangent, outer | Camera target X of 11.92, 12 and 12.08 across a radius 12 cylinder. Tangency is nominal due to tessellation and subpixel sampling. |
| near, separated | Nested media of IOR 1.33 and 1.15. Front gaps 0.002 and 0.030 bracket the 0.006352 guard at nominal distance 794 (8e-6 × 794). |
| touch, cross | Zero gap and 0.025 overlap. Both violate the strict clearance above 0.001. |

## Positive comparisons

Follow the [Final pilot](../FINAL.md) to build matching disposable fixtures
and reserve the idle GPU. Keep the exclusive lock for the entire loop.
Use the same source revision for shader verification and both binaries.

```bash
export RT_WITNESS_EXCLUSIVE=1
for case in axial refract inner tangent outer near separated; do
  python3 -B "$tools/benchmark_final.py" --baseline "$OUT/standard" \
    --probe "$OUT/probe" --scene "$OUT/scenes/$case.sc" \
    --setup 'Optics | Penumbra' --output "$OUT/check-$case" \
    --gpu-busy "$GPU_BUSY" --lock-fd "$LOCK_FD" --rounds 1 || exit 1
done
```

The harness separates first runs and measures ABBA followed by BAAB. Require
the expected software and hardware route diagnostics and byte-identical PNGs.
These checks cannot establish per-ray hardware coverage or physical accuracy.

Keep **touch** and **cross** out of the benchmark. In separate strict CLI
validation runs on each arm, request the same shot with a fresh output path.
Require exit 1 with InvalidScene for touching or overlapping surfaces before
RT setup, and no output image. A driver or parser error fails this control.

## Independent axial reference

Use the desktop Final path for axial-linear.sc because the CLI exports PNG.
Open the saved Optics | Penumbra setup, keep its orthographic camera at
distance 16 aimed at the origin with zero yaw, pitch and roll, and export
the completed job's linear EXR on each arm under the same reservation.

The footprint's corner radius is 6.4 × √2 mm, inside the 12 mm radius.
At IOR 1 every axial path traverses 12 mm between caps. With a unit white
environment, Beer–Lambert predicts linear RGB exp(−12 × σ), where
σ = (0.01, 0.03, 0.025) per mm. Expect (0.88692044, 0.69767633, 0.74081822).
Check all pixels before exposure, tone mapping or display conversion.
For example, with optional OpenEXR 3.5 and NumPy:

```python
import OpenEXR
import numpy as np

def check(path):
    with OpenEXR.File(path) as image:
        pixels = image.channels()["RGBA"].pixels.copy()
    assert pixels.shape == (96, 96, 4) and pixels.dtype == np.float32
    assert np.isfinite(pixels).all() and (pixels[..., 3] == 1).all()
    expected = np.exp(-12 * np.array([0.01, 0.03, 0.025]))
    assert np.abs(pixels[..., :3] - expected).max() <= 2e-4
    return pixels.tobytes()

assert check("A.exr") == check("B.exr")
```

Decoded float equality excludes container metadata. This analytical check
only applies to the axial IOR 1 control.

## A second glass surface behind the silhouette

A hardware query can miss a nearer curved surface yet return a positive
proposal for a more distant glass body. Retesting that triangle confirms
its distance but cannot prove visibility. Neither an empty query nor an
opaque proposal exercises this case.

`silhouette.py` places a red-absorbing cylinder in front of a separate
blue-absorbing glass cylinder. A 2 mm air gap separates their Y bounds.
Before refraction, rays on both sides of the foreground contour reach the
rear cap. In the ideal continuous geometry, half the pixel-center columns
also intersect the foreground. The three cameras use a target-plane
half-width of about 0.24 mm. Moving from 40 to 4,096 mm increases the scale
of the distance comparison while keeping that footprint. The last view
samples the opposite edge to probe differences at tessellation seams.

Set tools as in the first example. Use a matched pair of fixtures containing the optical RT experiment and
the exclusive reservation described above. If using a separate renderer
checkout, set SOURCE to the clean checkout used for both fixtures.

```bash
export RT_WITNESS_EXCLUSIVE=1
python3 -B -m unittest discover -s "$tools/optical" -p test_silhouette.py
python3 -B "$tools/optical/silhouette.py" "$OUT/silhouettes"
for case in backstop backstop-far backstop-mirror; do
  python3 -B "$tools/benchmark_final.py" --source "$SOURCE" \
    --baseline "$OUT/standard" --probe "$OUT/probe" \
    --scene "$OUT/silhouettes/$case.sc" --setup 'Optics | Penumbra' \
    --output "$OUT/check-$case" --gpu-busy "$GPU_BUSY" --lock-fd "$LOCK_FD" \
    --rounds 1 || exit 1
done
```

Compare each probe only with its own software traversal reference. Check
that each reference shows both the foreground edge and exposed rear glass.
A flat image or a clipped contour is inconclusive. The CPU tests describe
ideal geometry before tessellation and jitter. A matching PNG does not
prove that a hardware query skipped the foreground or that every ray took
the intended path.

## Quarter-pixel pan across the glass edge

Move the target X of the distant view by −0.5, −0.25, 0, +0.25 and +0.5
pixels at the target plane. At 4,096 mm and the fixed field of view, each
step moves the camera by about 0.00125 mm. The centre input is byte-identical
to `backstop-far.sc`. Every view keeps the seed and both optical bodies fixed.
This probes changes in which surface is visible as the silhouette moves
across a pixel. These are independent Final images without video encoding.

Generation and unit tests need only Python 3.11+. PNG comparison uses Pillow.
Use a fresh output directory and the [Final pilot](../FINAL.md) fixtures
and lock. Use a runner compatible with the renderer's triangle diagnostics.
A renderer with labelled triangle and leaf routes needs the corresponding
version of `benchmark_final.py`.

```bash
python3 -B -m unittest discover -s "$tools/optical" -p test_silhouette.py
python3 -B "$tools/optical/pan.py" generate "$OUT/pan"
mkdir "$OUT/check-pan" || exit 1
export RT_WITNESS_EXCLUSIVE=1
for step in step0 step1 step2 step3 step4; do
  python3 -B "$tools/benchmark_final.py" --source "$SOURCE" \
    --baseline "$OUT/standard" --probe "$OUT/probe" \
    --scene "$OUT/pan/$step.sc" --setup 'Optics | Penumbra' \
    --output "$OUT/check-pan/$step" --gpu-busy "$GPU_BUSY" \
    --lock-fd "$LOCK_FD" --rounds 1 || exit 1
done
python3 -B "$tools/optical/pan.py" compare "$OUT/check-pan"
```

The comparator checks the five scene hashes, matching binaries and shaders,
recorded routes, full run order and exact PNGs. The five software references
must differ and show both absorption colours. It measures the cold A/B pairs
as RGBA8 before compression. Each frame reports changed pixels and the peak
absolute channel error. Each transition reports the same metrics for the
change in signed error, `(B[i] − A[i]) − (B[i−1] − A[i−1])`. A constant bias
can have zero temporal error. A one-frame error inside the sequence affects
two transitions. Require zero for both metrics.

An aborted run cannot pass. If cold pairs exist for all five steps,
`compare` can still report their errors when measurement stopped at a PNG
difference. Check the original benchmark failure separately. Agreement in
RGBA8 does not establish linear radiance equality or which rays used RT.
