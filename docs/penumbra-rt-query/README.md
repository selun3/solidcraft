# Do ray queries return both sides of a tagged contact?

A ray through glass can have a second material at the same distance. Accepting
the first reported triangle and terminating the query can discard that
material. This isolated Vulkan test records which material classes the query
actually enumerates, before Penumbra decides how light travels through them.
It makes no change to rendering or adapter selection.

## Run outside the application

From the repository root, copy these tests into a disposable Cargo package.
The first command that runs tests exercises the CPU fixture. The second test
requires exclusive access to an idle Radeon RX 9070 XT on RADV and experimental
wgpu ray queries. Do not set the environment variable until the GPU is reserved.
The variable only confirms operator intent. It cannot reserve the device.

~~~bash
set -eu
d=$(mktemp -d)
cp -r docs/penumbra-rt-query/tests "$d/"
cp Cargo.lock "$d/"
cd "$d"
cat > Cargo.toml <<'TOML'
[package]
name="ray-query-study"
version="0.1.0"
edition="2024"
[dependencies]
wgpu={version="30",default-features=false,features=["std","wgsl","vulkan"]}
pollster="0.4"
sha2="0.10"
TOML
cargo test --test contacts
RT_WITNESS_EXCLUSIVE=1 cargo test --test contacts -- --ignored --nocapture
~~~

## Expected observations

Each cell has two triangles. Even primitive IDs label optical surfaces and
odd IDs opaque ones. The four fixture groups have coincident faces, an opaque face 0.0001
behind or ahead of the optical one, or an opaque face one f32 ULP behind
at unit ray distance.
The shader forces non-opaque candidates, bypasses the excluded primitive and
collects both classes without committing or shortening the segment. Every
static or translated batch contains 1,024 rays in each expected class
(miss, opaque, optical, both). The maximum distance also rejects short rays.
For the final batch the optical layer moves behind the origins. Any stale
geometry that still reports it fails the byte comparison.

The three sizes are 131,072, 524,288 and 2,258,676 triangles. The unindexed
vertex validation envelope is three times the primitive count. One instance
moves by 0.5 while retaining the BLAS. Moving the optical vertices rebuilds
the BLAS. Setup measures wall time through the GPU fence including host work.
Each trial timestamps 32 dispatches of the same 4,096 rays. Validation reads
the final output of each trial. The SHA-256 covers two bytes per ray, the
candidate mask and a separate route. A zero route means miss, 1 means
opaque, 2 means optical and 3 requests fallback. The probe tracks the
nearest candidate of each class independently. If both are present within
4.8e-7 times the larger of one and the nearer distance, the probe defers
instead of relying on enumeration order. The window is specific to these
unit-distance tests. The probe reports the fallback request without running
a second traversal.

The RX 9070 XT on RADV matched the CPU fixture across 18 readbacks of
4,096 rays. 7,311 of those 73,728 results requested fallback. All three
rebuilt scenes had zero mixed candidates after moving the optical layer.

These are interior rays and synthetic tags. This cannot establish watertight
edges, general ordering, refraction, absorption, transmission, image quality or
video speed. A renderer still needs precise handling of uncertain interfaces.
A failed capability assertion disqualifies this test device. A product path
would also need memory admission and a classic fallback.

## Design references

- [Vulkan ray traversal](https://docs.vulkan.org/spec/latest/chapters/raytraversal.html) defines candidate and committed intersections.
- [Vulkan acceleration structures](https://docs.vulkan.org/spec/latest/chapters/accelstructures.html) motivates separating local geometry builds and instance changes.
- [pbrt-v4 wavefront integrator](https://github.com/mmp/pbrt-v4/blob/20e41fd83789f12550e2c31b2047898c9e20e46c/src/pbrt/wavefront/integrator.cpp) separates intersection, material evaluation and shadow work. This probe stops before material evaluation.

## Capture a complete Penumbra dispatch for traversal benchmarks

`sidecar.py` prints a patch for a **disposable diagnostic checkout**. The regular
application, shader and build flags are unchanged. Never install the patched
binary. Use a private output directory because files contain actual geometry,
lighting, rays and camera data. A capture requires an exclusive GPU slot.
Build under the same compiler, build locks and compatible cache as the ordinary
CLI. First render the small control without instrumentation, using identical
scene, setup, environment, adapter and settings. Run these steps from the
disposable checkout root, with an absolute SCENE and a fresh private OUT.
The example uses a saved setup called `Optics | Penumbra`.

~~~bash
set -euo pipefail
umask 077
mkdir "$OUT"
probe=docs/penumbra-rt-query
python3 -B "$probe/sidecar.py" > "$OUT/probe.patch"
git apply --check "$OUT/probe.patch"
git apply "$OUT/probe.patch"
cargo build --offline --locked --profile ci -p solidcraft-cli --bin solidcraft-cli
cp "${CARGO_TARGET_DIR:-target}/ci/solidcraft-cli" "$OUT/probe-cli"
PENUMBRA_SIDECAR="$OUT/dispatch" PENUMBRA_SAMPLE=0 PENUMBRA_BOUNCE=0 \
  "$OUT/probe-cli" render "$SCENE" --setup 'Optics | Penumbra' --out "$OUT/probe.png" --timeout 150
cmp "$CONTROL_PNG" "$OUT/probe.png"
python3 -B "$probe/unpack_sidecar.py" "$OUT/dispatch"
(cd "$probe" && python3 -B -m unittest test_sidecar)
~~~

Use a new destination per zero-based sample and bounce. Start with bounce 0,
then choose a nonempty secondary queue for optical cases. The probe requires
one film, at most 1,000,000 pixels and 262,144 triangles, without adaptive,
caustic or texture buffers. Sky gradients and HDR environments keep their packed lighting table at binding 8. A second film or changed tile is unsupported.
A nonexistent ordinal produces no dispatch. Treat any render failure, image
difference, invalid input, missing file or empty queue as unqualified. The
staging allocation costs 324 bytes per pixel plus the uniform and four bytes.
The diagnostic film is 64 bytes per pixel. Never time the instrumented build.

### Replay contract

The patch records the actual incoming queue and full path buffers immediately
before and after the selected `intersect` dispatch. It adds two vec4 records per
live slot after the two reserved film planes. The first records the global
`trace` result before recovery or scattering. The second completes the error
word and tags the result with pixel, slot plus one and ordinal. Integer halves
fit exactly in f32, including the miss sentinel. The uniform is copied from the
GPU in the same submission, so the recorded ordinal includes table uploads.
The unpacker verifies queue bounds, uniqueness, slot tags and ordinal before
writing the manifest. All binaries are little endian.

* `geometry.bin`, `nodes.bin`, `lights.bin` contain the packed source uploads.
  When HDR_ENABLED is true, bind the captured `environment.bin` as read-only
  storage at binding 8. Procedural skies use this path too. The unpacker verifies
  the shader declaration, table dimensions, transform, texels and alias bounds
  and includes the table digest in the manifest.
  `camera.bin` is the effective camera including the optical table.
  `source.wgsl` is the final selected shader before adding capture writes.
  `probe.wgsl` is the diagnostic variant.
* `before.bin` and `after.bin` each contain N complete 144-byte Ray values
  in **incoming slot order**, compacted from the original per-pixel arrays.
  `pixel.bin` maps slots to the original u32 film indices. In each Ray, bytes
  0, 16, 96, 112 and 128 start o, d, shadow_segment, state and medium.
  Keep state as four u32 words, including the excluded primitive at byte 116.
  The low residual is shadow_segment.xyz only when shadow_segment.w is negative.
* `reference.bin` contains N records `<fIII` giving global hit distance, index,
  error and one-based slot from the trace call. Compare these with a replay
  of the original shader's trace using FAR, any=false and the captured medium.
  For an end-to-end intersect test, use `after.bin` instead and reconstruct the
  full incoming queue and path indexing. Exclude capture and validation from
  timings. Compare output independently on each ABBA arm and preserve hashes.
* `dispatch.bin` is the raw readback. For P allocated pixels it contains
  `u32 count; u32 ids[P]; Ray before[P]; Ray after[P]; vec4 hits[2*P]; Camera`.
  Only the first count slots and the pixel indices they identify are active.
  `layout.txt` lists P, depth, sample, bounce, camera bytes and triangle count.
  `manifest.json` records hashes and run dimensions.

This dispatch includes misses and other rays outside the historical selected
pair population. The local winners in `full.bin` cannot serve as global hit
references. For historical comparisons join by camera, geometry, sample,
pixel, exact origin, direction, low residual, medium and previous primitive
where available. Require a unique match across bounces and retain the actual
u32 state from the new capture. Report unmatched or ambiguous rows separately.
A changed queue order is possible between runs. Feed exactly the same frozen
input order to both benchmark arms.
