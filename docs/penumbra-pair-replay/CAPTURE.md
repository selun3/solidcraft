# Replay of retained mesh hits from Penumbra Final

The diagnostic patch targets cf4ff83e4a091eead0d1c25667d385a70f153710.
Apply it only to a disposable checkout of that revision. It changes memory
requirements and performs synchronous disk writes. Never install that binary.
The queue code and scripts live in this directory on the research branch.

## Reproduction

Build the patched CLI and render one small trusted Final document per process.
Use a fresh private directory for PAIR_CAPTURE and an available, reserved GPU.
The diagnostic assumes a single geometry allocation, synchronous snapshots,
no adaptive mode and the ordinary mesh traversal. Keep films below one million
pixels and check the adapter storage limits. The film needs 160 bytes per slot
and the additional snapshot readback needs 128 bytes per slot. The diagnostic
writes raw geometry and rays locally. Treat them as private scene data.

    git apply --check "$RESEARCH/capture.patch"
    git apply "$RESEARCH/capture.patch"
    cargo build --locked --profile ci -p solidcraft-cli --bin solidcraft-cli
    mkdir "$OUT"
    PAIR_CAPTURE="$OUT" "$CLI" render "$DOC" --setup 'Optics | Penumbra' --out "$OUT/final.png" --timeout 150
    cmp "$OUT/final.png" "$UNPATCHED_PNG"

The measured glass, frost and SSS gallery documents used a 640×400 film,
16 spp, seed 2026 and yaw 0. Check the actual snapshot layout. These runs
produced two progressive previews followed by four completed tiles at 16 spp.
For those runs only, concatenate the four final tiles in submission order.

    cat "$OUT"/pairs-*-16.bin > "$OUT/full.bin"
    test "$(wc -c < "$OUT/full.bin")" -eq 32768000
    python -B "$RESEARCH/capture.py" "$OUT/geometry.bin" "$OUT/full.bin" "$OUT/check"
    for batch in "$OUT"/check/batch-*; do
        (cd "$batch" && PAIR_REPLAY_CAPTURE=1 "$QUEUE_BINARY" radeon)
    done

Use the queue.rs executable built as for the synthetic queue test. Repeat with
the software adapter and the matching Vulkan ICD. The capture flag disables
synthetic resampling. Each batch contains up to 73,728 records in tile and
pixel order, excluding empty slots. This is not GPU scheduling order.

## Scope of the checks

Each pixel keeps one comparison, preferring ambiguous crossings, then
interior contests, then exterior contests. The last event of equal priority
wins. The four additional floats count eligible hits while occupied, all
same-shell comparisons, interior comparisons and ambiguous comparisons.
The auditor rejects saturated counters. Counts include events whose
geometry did not survive. Do not equate event counts with audited rows. Shadow
rays and subsequent recovery calls are excluded. This is a local decision,
not necessarily the final visible surface. The auditor rejects duplicate
coordinates, inconsistent owner, source plane, orientation and tie decisions.
It also checks the active medium against the packed parent graph. Two integer predicates independently reconstruct
the geometric order with the compensated origin. The exact geometric result
alone cannot authorize a change to the material or medium.

In capture mode owners.bin stores both reported distances, both orientation
flags and the observed local winner. The host appends only the first four
words to each input. A captured pair therefore occupies 448 bytes. Both
shader paths preserve the geometric result in the low byte. The next byte
reports the expected orientation within the traversal tie window when
orientations differ, otherwise the geometric result. The host checks both
against independent expectations. An exact tie or miss outside that window
has no unique geometric owner and fails the comparison with a local winner.
This is a diagnostic gate for audited same-shell candidates.

## Interior and grazing fixture

    python -B "$RESEARCH/ring.py" "$UNPATCHED_CLI" "$NEW_DIRECTORY"

Run the capture and replay steps for ring.sc, low.sc, high.sc and edge.sc.
The ring has major radius 21, minor radius 7 and IOR 1.48. All four PNGs
matched the installed CLI, including a separate regeneration. The counters
recorded 4,933,047 comparisons including 1,515,847 interior events.
Only 127,531 retained rows were replayed, including 58,811 interior rows.
Two ambiguous comparisons survived. RADV and llvmpipe reproduced both
the exact order and local choice on all rows, with 79 exact fallbacks.

| View | Retained | Interior | Ambiguous | Geometric order differs |
|---|---:|---:|---:|---:|
| ring | 31538 | 15259 | 0 | 0 |
| low | 28079 | 18602 | 1 | 0 |
| high | 39838 | 6344 | 1 | 1 |
| edge | 28076 | 18606 | 0 | 0 |

At pixel (405, 220), sample 2 of high, the two binary32 distances both
equal 131.97576904296875. Both triangles intersect the ray. Exact geometry
ranks triangle 3624 first, but the exterior ray requires entry via 3625.
The local winner is not necessarily the final visible surface. The minimal
test in test_capture.py preserves the original coordinates and ray bits.
This example rules out replacing traversal ownership by exact distance alone.

## Original convex controls

All three patched PNGs matched the unmodified installed CLI byte for byte.
All 297,669 recorded choices agreed with both predicates. Of these, 1,233
used nonzero origin lows. All were exterior contests. No ambiguous ownership
ties were observed. The priority capture reproduced their original ownership logs byte for byte.
Those three controls contain no nested media.

## Queue cost

The historical CSV predates the ownership payload and retains the warmup AB and measured ABBA then BAAB per run.
Medians below are host microseconds across 16 observations per arm on RADV
RX 9070 XT, four runs. A resolves inline, B uses an indirect queue.
A separate llvmpipe run verified the same orders and deferred counts.
Both paths include submission and readback. This excludes capture, scene
preparation and rendering, so these numbers cannot predict whole-frame time.

| Scene | Pairs | Deferred | A | B |
|---|---:|---:|---:|---:|
| Glass | 73728 | 109 | 1667 | 1699 |
| Glass | 36381 | 33 | 1649.5 | 1701 |
| Frost | 73728 | 107 | 1678.5 | 1715 |
| Frost | 36358 | 33 | 1656.5 | 1676.5 |
| SSS | 73728 | 31 | 900 | 1549 |
| SSS | 3746 | 0 | 138 | 147.5 |

Keep the inline control for these inputs. The earlier synthetic sparse
speedup did not carry over to any of these recorded batches.

## Nested mesh controls

For containment, use 14163717a1288dac91f0e221c377accb01bd9fe7 for both
the reference CLI and the disposable patched CLI. Set
SOLIDCRAFT_EXPERIMENTAL_MESH_CONTAINMENT=1 on both render processes.
Generate editable inputs with the unmodified CLI and repeat the capture
procedure above for each nested.sc file.

    python -B "$RESEARCH/nested.py" "$UNPATCHED_CLI" two
    python -B "$RESEARCH/nested.py" "$UNPATCHED_CLI" two-reverse --reverse
    python -B "$RESEARCH/nested.py" "$UNPATCHED_CLI" three --triple
    python -B "$RESEARCH/nested.py" "$UNPATCHED_CLI" three-reverse --triple --reverse

The final four floats per pixel store the active parent, candidate shell,
camera nesting flag and occupancy bit. A nonzero active medium need not
mean the candidate is occupied. Entering a child requires its immediate
parent. Leaving requires the child itself. The auditor rejects missing
parents, cycles and inconsistencies between the shader and both triangles.
The graph check does not replace geometric certification. Inspect the
fixture against its known IOR chain as an additional independent check.

| Order | Retained | Nested entry | Nested exit |
|---|---:|---:|---:|
| two | 82636 | 31122 | 2386 |
| two-reverse | 82634 | 31027 | 2390 |
| three | 104781 | 98688 | 2035 |
| three-reverse | 104783 | 98697 | 2031 |

All four instrumented PNGs matched the strict candidate. Reversing body
order preserved both reference PNGs exactly. The BVH can visit candidates
in different orders, so retained row counts differ. The 1.48 ring had
the 1.33 sphere as its parent in every case. The latter had the 1.15
outer sphere as parent in the three-body cases. No ambiguous ownership
ties were retained in these four views.

Run check_chain.py GEOMETRY_BIN on each capture, adding --triple for the
three-body inputs. This test assumes only the generated optical bodies.

## Three-layer absorption check

With #75 and SOLIDCRAFT_EXPERIMENTAL_MESH_CONTAINMENT=1, use NumPy and
the OpenEXR Python bindings to check a scene-linear export from the real
desktop Render button. Use a fresh directory.

    python -B beer.py generate "$CLI" beer-design

Open beer-design/nested.sc, select the saved Optics | Penumbra shot and
render with its saved camera, 64×64, 16 samples, 12 bounces, seed 2026,
no denoising and linear EXR enabled. Export the original EXR.

    python -B beer.py check "$EXR"

All three cylinders have unit IOR. Ignoring the small angle off the axis,
each contributes 4 mm of absorption along the central ray. The expected
RGB is exp(−[0.44, 0.44, 0.38]). Compare all four center pixels at full
coverage, with absolute tolerance 0.0002. This tests that leaving each
child restores its parent medium. It does not test refractive angles.
The native #75 run on RX 9070 XT had maximum absolute error 0.000001797.

### Oblique absorption (#18)

With NumPy, OpenEXR and the opt-in from #75, run in a fresh directory per angle:

```sh
export SOLIDCRAFT_EXPERIMENTAL_MESH_CONTAINMENT=1
python oblique.py generate 0.65 "$CLI" view
"$CLI" render view/nested.sc --setup 'Optics | Penumbra' --out "$PWD/view/result.png" --timeout 150
# Separately open view/nested.sc in the desktop app with the same opt-in.
# Select Optics | Penumbra, render Final and export the linear EXR as view/result.exr.
python oblique.py check 0.65 view/result.exr
```

The angle is measured from the normal in radians (0 < angle <= 0.65).
The central 16×16 pixels see parallel faces far from the cylinder rims.
The reference integrates pixel midpoints and follows up to 15 smooth
interfaces in a white environment, including polarized Fresnel terms
averaged for unpolarized light, Snell refraction and attenuation along
the refracted distance. The 0.005 gate applies to the largest absolute
linear RGB **mean** difference. It cannot certify individual pixels,
internal total reflection in the renderer, curved edges or temporal noise.

On 14163717 (RX 9070 XT, Final, seed 2026, 256 spp), native errors at
0.001, 0.35 and 0.65 radians were 0.001402, 0.001371 and 0.001465.
Each native PNG matched the corresponding CLI file byte for byte.

### Cylindrical total internal reflection (#18)

With NumPy and OpenEXR, repeat for radii 7, 14 and 96 mm in fresh directories.
No experimental mesh containment is needed.

```sh
python -B guide.py generate 14 "$CLI" guide14
"$CLI" render guide14/nested.sc --setup 'Optics | Penumbra' --out "$PWD/guide14/cli.png" --timeout 150
# In the desktop app select the same shot, render Final, export PNG and linear EXR.
cmp guide14/cli.png guide14/desktop.png
python -B guide.py check guide14/desktop.exr
python -B -m unittest discover
```

All three guides have the same 64 mm length and polished 1.5 IOR glass.
The 16×16 central crop enters through the top. Even the shortest
transverse displacement exceeds the 14 mm radius plus the maximum
entry offset. The first pass therefore encounters the cylindrical wall
for both smaller radii and misses it at 96 mm. The side normal has no
axial component. Incidence exceeds the critical angle across the crop
(see test_guide.py), and specular side reflections leave the axial
velocity unchanged. Thus Beer attenuation per cap crossing is independent
of radius. With white illumination, summing all cap reflections gives
F + (1−F)² A / (1−FA), for unpolarized power reflectance F and crossing
transmittance A. Entry and exit radiance factors cancel.

The gate is 0.005 maximum absolute error among three linear channel
means. It allows finite depth, Monte Carlo noise and pixel midpoint
quadrature. On 592fe960, RX 9070 XT, 512 spp, depth 16, seed 2026,
errors at 7/14/96 mm were 0.0008495 / 0.0009020 / 0.0007798.
Native and CLI PNGs matched exactly at each radius. This tests integrated
radiance in a regime requiring TIR, not arbitrary critical-angle
transitions or the correctness of each individual transport event.

### Critical-angle transition (#18)

Repeat the guide procedure with a 28×28×40 mm square prism, index 1.15.
Use angles 0.53, 0.59, 0.604, 0.62 and 0.68 radians from the top normal.
Use a fresh directory per angle.

```sh
python -B prism.py generate 0.604 "$CLI" critical
"$CLI" render critical/nested.sc --setup 'Optics | Penumbra' --out "$PWD/critical/cli.png" --timeout 150
# Select the same shot in the desktop app. Render Final, export PNG and EXR.
cmp critical/cli.png critical/desktop.png
python -B prism.py check 0.604 critical/desktop.exr
python -B -m unittest discover
```

For the central ray the transverse direction cosine in the glass is
sin(angle)/1.15. The side wall starts transmitting when this exceeds
sqrt(1−1/1.15²), at an external camera angle of 0.60394113 radians.
The central crop spans the transition. The reference integrates 8×8
subpixels per pixel, traces successive planar intersections, weights
white-environment exits by Fresnel transmission and Beer attenuation,
and follows the reflected branch through 14 internal encounters.

On #83, RX 9070 XT, 512 spp, 64×64, maximum absolute linear channel
mean errors in the central 16×16 were 0.000149, 0.000096, 0.000029,
0.000150 and 0.000173 respectively (gate 0.005). All five native
PNGs matched the CLI. This covers planar transitions, independently
of #81's curved wall tests away from the critical angle.
