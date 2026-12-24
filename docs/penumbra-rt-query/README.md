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
scratch=$(mktemp -d)
d="$scratch/docs/penumbra-rt-query"
mkdir -p "$d" "$scratch/crates/gpu/src"
cp -r crates/gpu/src/{wavefront,path} "$scratch/crates/gpu/src/"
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
RT_WITNESS_EXCLUSIVE=1 cargo test --test contacts -- --ignored --exact classify_contacts --nocapture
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

## Local candidate coverage on captured Penumbra Final rays

Use the isolated package above, including the tests/real subdirectory.
Keep this repository and its sibling penumbra-pair-replay/oracle.py available
for the Python 3.10+ driver. Use a fresh writable scratch directory. The
first two commands below run CPU checks. Reserve the same idle Radeon as
above before launching the last command, which invokes the Rust test binary
and then checks each local contest on CPU.

~~~bash
# From the disposable package, with REPO, SCRATCH and CAPTURE absolute paths.
driver="$REPO/docs/penumbra-rt-query"
python3 -B "$driver/test_replay_pairs.py"
cargo test --test contacts
bin=$(cargo test --test contacts --no-run --message-format=json | python3 -c '
import json,sys
p, = [e["executable"] for e in map(json.loads,sys.stdin)
      if e.get("executable") and e["target"]["name"]=="contacts"]
print(p)')
RT_WITNESS_EXCLUSIVE=1 python3 -B "$driver/replay_pairs.py" "$CAPTURE" 24 "$bin" "$SCRATCH"
~~~

CAPTURE contains geometry.bin (36 little-endian floats per Penumbra
Triangle, xyz at offsets 0, 4 and 8) and full.bin (the complete final
snapshot, including empty pixels). Use captures from the
[Final contest instrumentation](https://github.com/selun3/solidcraft/pull/73)
for glass, frost and SSS at 16 spp, stride 24. Stride 28 accepts the
[interior priority](https://github.com/selun3/solidcraft/pull/74) extension
and 32 the [nested ownership](https://github.com/selun3/solidcraft/pull/76)
extension. Only the common first 24 floats are consumed. Concatenate
the final sample's film chunks in capture order as in the original audits.
Check the instrumented PNG against its ordinary Final control first.
Keep input geometry, snapshots and renders outside the checkout.

The test builds one identity instance of the whole triangle buffer.
Each pair of candidate IDs comes from one previously captured contest.
The query uses the high origin and direction, positive distances below
1e30 and no commit. The mask bits show which of these two candidates were
enumerated. The recorded local winner never enters the GPU input.
A missing candidate, compensated origin, captured ambiguity or near tie
routes to exact integer pair intersection on CPU including the low origin.
The proximity window is a research heuristic. All outcomes are checked
against independent exact geometry and the captured local decision. Any
disagreement fails qualification, including a contact whose local policy
differs from geometric ordering. The driver reports a missing winner
even when the fallback successfully recovered it.

Each process reports AS and pipeline setup, five fenced dispatches
(first cold) with copy and separate mapping, and Python fallback time.
The five output streams must be byte-identical. This measures a biased
sample of known contests, with no global nearest-hit search, no full
material or medium handling and no product speed claim. The fallback
resolves just the two faces, without a second whole-scene traversal.

## Whole-mesh segment query

The isolated `scene::full_scene` test uses the same package and pinned
adapter. It builds one BLAS with all captured triangles and one identity
TLAS. Each captured contest supplies one ray. Neither pair ID is sent to
this shader. The input is still biased toward pixels with optical contests.
The segment uses the high origin, direction, open distance interval and
excluded source primitive. The kernel enumerates every non-opaque candidate
without shortening the segment, ignores the source primitive, and selects
minimum positive distance with lower primitive ID on exact f32 equality.

Use the capture and package instructions above, with NumPy for scene.py.
Keep the test binary outside the source tree. Use an empty, new work path
and reserve the adapter for the middle command only.

~~~bash
work="$SCRATCH/scene-01"
python3 -B "$driver/scene.py" "$CAPTURE" 24 --prepare "$work"
RT_SCENE_DIR="$work" RT_WITNESS_EXCLUSIVE=1 "$bin" --ignored --exact scene::full_scene --nocapture
python3 -B "$driver/scene.py" "$CAPTURE" 24 --verify "$work" --strict
~~~

For a CPU fallback exercise, use another fresh work path and set
`RT_FORCE_FALLBACK=1` on the middle command. This returns before GPU
initialization. An unavailable adapter, features, capacity or device
request also produces fallback.txt, which tells the verifier to produce
software.bin. Shader, submission and readback failures fail the test.
Only scene.bin is hardware evidence. Check the reported route separately
from the strict comparison result.

The work directory contains little-endian arrays without headers.

* geometry.bin contains the 36-float records described above.
* rays.bin uses `<8f4I`: origin xyz, end, direction xyz, start, excluded
  primitive (0xffffffff for none) and three zero words.
* scene.bin uses `<IfII`: primitive, distance, count of accepted candidates
  and one-based input ordinal. A miss returns 0xffffffff, end and zero count.

Times separate file reading and validation, device creation, packing and
upload, fenced acceleration structure construction, shader and ray buffer
setup, and timing buffers. The first nine dispatches submit and wait
individually without readback. A separate submission resolves timestamps
and reads the last result. The next nine include a copy in each submission
and report mapping separately. Each copied output must equal the first
series' final output. Both series report eight steady passes after omitting
their first timing. Device timestamps cover the compute pass, while host
times include encoding, submission, synchronization and driver overhead.

This benchmark does not implement Penumbra's medium, compensated origin,
analytic shapes, ownership or shading policies. It cannot establish image
parity or application speed. Its purpose is to detect geometric disagreements
and measure the cost of enumeration on reusable acceleration structures.

## Paired BVH and hardware enumeration

For the same captures, use the whole-mesh driver in split mode with an
unused work path. Both kernels run on the same pinned device. This
comparison requires working RT and timestamps. It fails instead of
substituting a CPU arm when either capability is missing.

~~~bash
work="$SCRATCH/abba-01"
python3 -B "$driver/test_abba.py"
python3 -B "$driver/scene.py" "$CAPTURE" 24 --prepare "$work"
# Reserve the idle adapter for this command.
RT_SCENE_DIR="$work" RT_WITNESS_EXCLUSIVE=1 "$bin" --ignored --exact abba::enumeration --nocapture
python3 -B "$driver/scene.py" "$CAPTURE" 24 --verify-abba "$work" --strict
~~~

A (0) rebuilds the binary hierarchy over the packed triangle order, with
two consecutive children per split and at most four primitives per
leaf. Splitting contiguous ranges avoids changing primitive IDs. Its
WGSL adapts the unthreaded stack, conservative slabs and ordinary
triangle test from crates/gpu/src/wavefront/wavefront.wgsl. B (1)
uses the whole-mesh ray query. Both traverse the full open segment
without clipping to an intermediate hit and report the minimum ID on
ties. They share the original ray bits, workgroup size, result layout,
timer and fence code. Both hierarchies and both pipelines remain resident.

In each copy mode, one warmup per arm precedes six four-dispatch
blocks alternating ABBA and BAAB. Output ordinals are cleared before
each measured submission. Every dispatch must reproduce its arm's
warmup bytes. With copy=false the verification transfer runs in a
separate submission after the timed fence. With copy=true it runs
inside the timed submission, after the timestamped pass. Mapping and
CPU validation stay outside both fences. Reports include per-ray
device time, block totals, per-arm medians and median absolute deviations
and the median paired difference per dispatch. Setup is shown separately
in fixed A then B order. Neither a refit nor peak allocation is measured.

The verifier requires both bvh.bin and scene.bin and computes the
independent reference once for both. With --strict, an ID or count
mismatch or a distance outside tolerance fails the comparison. Keep
the failure report even if the timings look favorable. Running the two
arms is a diagnostic comparison. It does not measure a combined fallback,
the production optical predicates or end-to-end rendering speed.

## Recompute distance on the RT winner

The `abba::refined` experiment shares one BLAS and TLAS between the
unchanged RT query (A) and the query with compensated distance (B).
Use a new work path with the same preparation and verification as above.

~~~bash
work="$SCRATCH/refined-01"
python3 -B "$driver/scene.py" "$CAPTURE" 24 --prepare "$work"
RT_SCENE_DIR="$work" RT_WITNESS_EXCLUSIVE=1 "$bin" --ignored --exact abba::refined --nocapture
python3 -B "$driver/scene.py" "$CAPTURE" 24 --verify-abba "$work"
~~~

The traversal and minimum selection are identical. Only B binds another
storage buffer containing the original 144-byte records. After traversal,
a non-miss indexes that buffer once and runs Penumbra's compensated
shell_precise_triangle_distance on the selected triangle. Its arithmetic
is copied from crates/gpu/src/wavefront/wavefront.wgsl, starting at
shell_precise_sum_integer_word and ending before ShellPoint. The low
origin is zero for this measurement because the query and independent
reference both start at the stored high origin. An invalid distance on
a reported hit fails the readback check. There is no silent substitution
of the original distance or a different face.

The verifier puts raw_rt.bin under raw_rt and evaluates scene.bin (B)
at the top level. refinement_pass requires B to match independent IDs,
counts and distance tolerance, and to preserve every A ID and count.
The stricter both_arms_pass and --strict still include all A errors.
Use abba::bvh_refined in another fresh work directory to compare the
software BVH against B. The original abba::enumeration remains the
unrefined BVH versus RT comparison. Refining a winner cannot recover
a missing candidate or correct selection of a different face.

## Replay a complete captured dispatch

Use the separate [Penumbra sidecar capture and unpacker](https://github.com/selun3/solidcraft/tree/efc91154eb8c2a8352416d1b83136a27b8cfe20a/docs/penumbra-rt-query)
on a fresh directory per sample and bounce. Verify the instrumented PNG
against its unmodified control first. Use bounce 0 and a nonempty later
bounce from the same scene. CAPTURE must contain the unpacker's manifest
and binary files. The older pair-contest film is not a suitable input.
The Python bridge uses the standard library only. Use the same exclusive
device reservation and compiled test executable as above for the Rust step.

~~~bash
driver=docs/penumbra-rt-query
(cd "$driver" && python3 -B -m unittest test_queues)
work="$SCRATCH/dispatch-01"
python3 -B "$driver/queues.py" "$CAPTURE" --prepare "$work"
RT_SCENE_DIR="$work" RT_WITNESS_EXCLUSIVE=1 "$bin" --ignored --exact abba::bvh_refined --nocapture
python3 -B "$driver/queues.py" "$CAPTURE" --verify "$work" --strict
~~~

Preparation checks hashes for the geometry, input paths, pixel map and
trace results. It emits the original geometry, high-origin rays at FAR,
an audit summary and slots.bin. Each little-endian slots record is four
u32 words giving one-based original queue slot, zero-based film pixel,
unchanged source primitive or sentinel and one-based benchmark slot.
A zero in the last word marks an excluded ray. The benchmark accepts
one primitive exclusion or MISS (0xffffffff). Other values, including
SUBSURFACE_ORIGIN (0xfffffffb) and analytic boundaries, keep their exact
bits in the map and are counted under exclusions. They are never silently
converted into ordinary misses. A queue with no representable ray stops
before benchmarking. Both arms receive identical compacted order.

Verification rebuilds and checks the inputs, then compares bvh.bin and
scene.bin independently to the captured global trace by original slot.
The examples include the film pixel and coordinates. Class pairs are
reference → result, using triangle glass.w for shell, sheet and opaque
geometry, and the original shader's reserved IDs for nontriangle events.
A trace error, different ID (including hit/miss) or absolute distance
error above 4.8e-7 × max(1, reference t) on two hits counts as a
disagreement. Both-hit distance statistics include wrong-face hits.
A separate count restricts distance failures to identical IDs. The
captured trace does not provide a candidate count. Strict mode also
fails on excluded rays. Without strict mode disagreements are reported
as data, while malformed streams still fail.

These are geometric dispatch measurements. Nonzero medium and origin
residuals are counted among submitted rays, but neither is in the query
ABI. Analytic glass, medium eligibility, previous-plane exclusion,
surface offsets, optical tie orientation and renderer error propagation
are not implemented by the benchmark. The reference precedes crossing
recovery, scattering and emitter selection. Agreement on a queue does
not establish full transport equivalence or justify a production switch.

## Replay the production distance predicates on the selected triangle

Use a fresh queue work directory for each capture. This opt-in test keeps
the same A arm, hardware enumeration, comparator and distance tolerance.
Only B's final triangle evaluation changes.

~~~bash
work="$SCRATCH/parity-01"
python3 -B "$driver/queues.py" "$CAPTURE" --prepare "$work"
RT_SCENE_DIR="$work" RT_SIDECAR_DIR="$CAPTURE" RT_WITNESS_EXCLUSIVE=1 \
    "$bin" --ignored --exact abba::bvh_parity --nocapture
python3 -B "$driver/queues.py" "$CAPTURE" --verify "$work"
~~~

The Rust harness checks the queue and sidecar hashes, maps submitted slots
to before.bin, checks the query origin, direction and exclusion, and
uploads the original Camera plus one vec4 per submitted ray. The vec4
contains the carried origin residual only when shadow_segment.w is negative,
and medium.w. Camera, Triangle, ordinary and shell distance predicates,
EPS and compensation must match the captured shader sections. Only the
static reviewed code is compiled. Neither arm reads reference.bin.

After choosing a primitive, B applies the captured shell eligibility,
previous-plane and medium conditions and computes the distance with
shell_triangle_hit or triangle_hit. A rejected winner fails validation
instead of reporting an invented replacement hit. The hardware query
still uses the high origin and excludes only the source primitive. It
does not apply Penumbra's optical rules to every candidate, handle
analytic surfaces or resolve competing interface ownership. Its limit
is the original segment end. This is a diagnostic of distance on the
chosen triangle, not a production traversal replacement.

Check arms["scene.bin"] for the hardware result and arms["bvh.bin"] for
the separate software enumeration control. --strict still requires both
arms and every captured slot. A passing hardware arm alone does not
qualify the complete experiment.

## Production trace versus RT winner

With the same exclusive reservation, use a fresh work directory per capture.
The standalone build above retains the relative paths of the production
shaders embedded at compile time.

~~~bash
python3 -B "$driver/queues.py" "$CAPTURE" --prepare "$work"
RT_SCENE_DIR="$work" RT_SIDECAR_DIR="$CAPTURE" RT_WITNESS_EXCLUSIVE=1 \
  "$bin" --ignored --exact abba::production --nocapture
python3 -B "$driver/queues.py" "$CAPTURE" --verify-production "$work" --strict
~~~

Arm A restores the full incoming queue, pixel-indexed rays, camera, triangle
buffer and unthreaded BVH. It calls Penumbra's trace and trace_filtered
through the same prefix as intersect, recording distance, ID, error and
one-based slot in trace.bin before recovery. Only the embedded HDR variant
with inactive aging is supported. Captured source must match it byte for
byte and is never compiled from disk at runtime. Arm B is the bvh_parity
RT arm with compact rays and winner recomputation, writing scene.bin.

Both arms reuse the frozen inputs across ABBA/BAAB rounds. Each is scored
against the original reference.bin with the existing ID, error and distance
criteria. production_byte_identity separately reports exact control equality.
Partial projections are unsupported. Timings include each arm's own memory
layout and access pattern. The control reuses captured nodes while RT builds
its acceleration structures once, timed separately. This isolates traversal
on recorded paths and excludes downstream transport, queue regeneration
and final image quality. It cannot establish an end-to-end rendering speedup.

## Production trace versus the frozen hybrid

Use the same isolated binary and exclusive device reservation as above.
Use a new work directory for each captured queue, including deep SSS bounces.

~~~bash
python3 -B "$driver/queues.py" "$CAPTURE" --prepare-hybrid "$work"
RT_SCENE_DIR="$work" RT_SIDECAR_DIR="$CAPTURE" RT_WITNESS_EXCLUSIVE=1 \
  "$bin" --ignored --exact abba::hybrid --nocapture
python3 -B "$driver/queues.py" "$CAPTURE" --verify-hybrid "$work" --strict
~~~

Both timed arms restore the original incoming indices, full path records,
camera, geometry and BVH. A runs the production trace. B adds the hybrid
dispatch and rt_query.wgsl frozen from 681b1a37733768a9804d6e36ffbbe74485142dee
with the HDR binding layout. Its candidate can trigger a full trace_filtered
retry. The hybrid projection retains every exclusion word including
SUBSURFACE_ORIGIN. Both trace.bin and hybrid.bin must match the independent
captured reference.bin byte for byte with no trace errors. The distance
tolerance counts are diagnostics only for this comparison.

A separate untimed replay writes routes.bin with the ordinal high bit set
when the candidate requests a retry. The verifier checks every hit word
against timed B, validates the ordinal, requires retries on non-triangle
origins other than MISS, and reports fallback, rt_hit and rt_miss by origin
and returned class. Fallback includes both pre-query rejection and retries
after a query. These counts describe the instrumented replay. Device
or pipeline setup failure aborts the experiment. No film or transport
steps are timed and the production application is unchanged.
