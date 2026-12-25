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

### Audit UHD receipts offline

Run `python3 -B "$tools/verify_uhd.py" "$OUT/comparison"` on an existing
capture. This uses only the standard library and does not run SolidCraft.
It checks the archive, side-limit rejection, shot, ordered tile areas
(including the reduced preview first), input digests, admission estimates,
PNG and linear master hashes. A is 256 × 128 and B is automatic 512 × 256
on this fixture. Expect 255 and 72 final tiles respectively. If auto falls
back, discard the comparison. The first two traced runs are excluded from
both timing blocks. Negative percentages mean less elapsed time with B.
Memory is estimated admission, not measured peak usage.

Keep both traced PNGs. For timed outputs removed after hashing, the tool
checks the recorded file hashes against the CLI receipts. It hashes every
PNG still present. Linear EXR hashes come from the receipts. Optional
decoded RGBA hashes are checked for consistency only. Elapsed times and
launch conditions are supplied by the collector. Receipts cannot prove
which binary ran or independently establish timings. Keep raw receipts
private as they may contain paths and host details.

### Collect new receipts (requires a GPU)

From the checkout root set `CLI` to an absolute path to one ordinary
SolidCraft CLI build and `OUT` to an absolute writable directory. Record
the revision and binary hash separately. Reserve the GPU exclusively and
use a clean environment with other experiments and profiling disabled.
This Linux example uses fresh per-arm profiles, a separate invalid-size
control and ten sequential launches. The side-limit control only checks
dimensions. The timer spans the CLI process through PNG export.

```bash
tools=docs/penumbra-rt-query/opaque
python3 -B - "$tools" "$CLI" "$OUT/comparison" <<'PY'
import hashlib, json, os, subprocess, sys, time
from pathlib import Path
sys.path.insert(0, sys.argv[1])
from dense import generate, SHOT
from verify_uhd import MEMORY, MODES, ORDER, tile_plan

cli, root = sys.argv[2], Path(sys.argv[3])
root.mkdir(mode=0o700)
scene = root / "scene/dense.sc"
sha = generate(scene.parent, "uhd")["dense.sc"]
plan = dict(scene_sha256=sha, expected_triangles=122880, modes=MODES,
            plans={k: tile_plan(k) for k in MODES}, order="AB ABBABAAB")
(root / "plan.json").write_text(json.dumps(plan))
for i, k in enumerate("B" + ORDER):
    probe = i in (1, 2)
    tag = f"{i:02}-{k}" if i else "negative"
    png = root / (tag + ".png")
    env = {n: v for n, v in os.environ.items() if not n.startswith(
        ("SOLIDCRAFT_", "PENUMBRA_", "PAIR_CAPTURE", "MESA_SHADER_CACHE", "RT_"))}
    for key in ("HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME",
                "XDG_STATE_HOME", "XDG_RUNTIME_DIR", "TMPDIR"):
        path = root / (k if i else "invalid") / key
        path.mkdir(mode=0o700, parents=True, exist_ok=True)
        env[key] = str(path)
    env.update(SOLIDCRAFT_GPU="hardware", SOLIDCRAFT_REQUIRE_GPU="1",
               WGPU_BACKEND="vulkan", RAYON_NUM_THREADS="4",
               SOLIDCRAFT_NO_TELEMETRY="1", SOLIDCRAFT_UPDATE_CHECK="0",
               SOLIDCRAFT_EXPERIMENTAL_LARGE_TILES=MODES[k])
    if probe:
        env["SOLIDCRAFT_PENUMBRA_INPUT_DIGESTS"] = "1"
    cmd = [cli, "render", scene, "--setup", SHOT, "--out", png, "--timeout", "420"]
    if not i:
        cmd.extend(["--width", "8193"])
    receipt = root / (tag + ".json")
    if hashlib.sha256(scene.read_bytes()).hexdigest() != sha:
        raise SystemExit("scene changed")
    with receipt.open("xb") as out, (root / (tag + ".log")).open("xb") as log:
        start = time.monotonic_ns()
        r = subprocess.run(cmd, cwd=root, env=env, stdout=out, stderr=log, timeout=450)
        ms = (time.monotonic_ns() - start) / 1e6
    if not i:
        if r.returncode <= 0 or png.exists() or "8193 × 2160 exceeds" not in (root / "negative.log").read_text():
            raise SystemExit("unexpected dimension control")
        continue
    r.check_returncode()
    data = json.loads(receipt.read_text())
    hashes = dict(png=hashlib.sha256(png.read_bytes()).hexdigest(),
                  exr=data["export"]["linear_master"]["sha256"])
    if i == 1:
        reference = hashes
    if hashes != reference:
        raise SystemExit(tag + ": output mismatch")
    row = dict(tag=tag, k=k, probe=probe, ms=ms, hashes=hashes, match=True,
               admission={n: data["preflight"]["admission"][n] for n in MEMORY})
    with (root / "rows.jsonl").open("a") as stream:
        print(json.dumps(row), file=stream)
PY
python3 -B "$tools/verify_uhd.py" "$OUT/comparison"
```
