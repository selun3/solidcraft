# Render v2 native image host (experimental)

This module provides the native experimental ImageHost for callers to
register explicitly. The standalone command-Session fixture is part of the
separate native qualification change, not a Cargo example supplied by this
core slice.

For both preflight and start, pass `progressive: true` together with
`experimental_executor: "wavefront_v2"` for this image only. Omission leaves
existing executor selection intact. A typed saved `gpu_path` job remains on
the legacy executor, and accepts no experimental override. V2 requests refuse
an absent host or unsupported settings; they do not retry on a different
executor.

Supported subset: untextured opaque flat-normal meshes/face colors, pure
uncoated GGX conductor or genuinely diffuse authored material. Area lights or
one hard directional light and constant ambient, camera lens and Sobol;
raw native OpenEXR and display PNG through existing shared services. Unsupported
combinations are rejected before creating a job identity. Previously saved
native GPU method IDs are not aliased.

The crate/module work uses one sample per host quantum, maximum 1024 px per
axis / 524288 pixels, up to 512 samples and 16 bounces, with geometry and
readback admission. It is not a GPU/Vulkan RT path, a replacement for the
existing browser/CPU producer, or a full new Render workspace. Live previews,
glass, caustics, analytic CAD surface intersections, native materials beyond
this subset, and migration of saved render setups remain separate gates.


## Exact scene-layout reuse

The automatic image host shares one bounded opaque layout cache between
whole-film and tiled renders. Static captures still require bit-identical
geometry. When vertices move, the host may instead reuse only the previous
BVH topology and permutation. It certifies the current centroid ordering
including ties, refits bounds from current vertices, and verifies that the
canonical builder would select the same split axis at every internal node.
If any check fails it rebuilds. Current triangles, including authored
material and normals, are always repacked.

This conservative rule preserves the canonical byte order of primitives and
bounds, including the choice at equal-distance hits. It follows the
constant-topology refit idea in [Wald, Boulos & Shirley (2007), §3.2](https://graphics.stanford.edu/~boulos/papers/togbvh.pdf),
but does not relax the canonical layout or infer stable CAD occurrence IDs
from proximity. Optical workloads and captures above the existing bounded
cache size bypass reuse. The host tracks static hits and refits separately.

## Finite-light selection

The explicit native light-tree qualification host samples a balanced spatial
tree for five or more admitted rectangles, points, or spots. The normal host
does not enable the tree. A child's proxy uses its total scalar
emission and distance to its bounds. Bounds and power estimate importance;
they do not decide whether a light is visible. The actual shaded path still
evaluates the selected light's geometry, material, and shadow. The selector
leaves the HDR and per-light endpoint proposals unchanged.

Each split partitions a contiguous interval of the original 24-bit random
draw. The inverse selection probability follows the final interval length,
including rounding. Mixing the power estimate with a count-weighted uniform
proposal keeps every emitter in support. Rigs of up to four lights keep the
previous sampling path even in the qualification host. Job schema, settings,
and admitted light counts do not change in this slice.

This is an original spatial hierarchy inspired by [Importance Sampling of
Many Lights with Adaptive Tree Splitting](https://fpsunflower.github.io/ckulla/data/many-lights-hpg2018.pdf).
Unlike that method, this slice does not yet include orientation cones or
adaptive splitting. The native `penumbra_studio_twelve_panel_bench` example
can compare tree, weighted, and uniform selection using the same sample rate.

Emissive mesh sampling is a separate qualification. The light tree can group
emissive triangles after the capture path preserves their occurrence identity,
emission scale, winding, and area. Before enabling the new proposal, compare
against an area-integrated reference, with a matching PDF for both explicit
light samples and BSDF paths that hit emitted geometry. Their shared MIS must
not count the same energy twice.
