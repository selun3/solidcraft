# Render image quality integration

This branch is the image-quality integration lane in the personal fork. It
does not replace the performance or workspace UX lanes.

## Inventory and qualification boundary

| Area | Consolidated status |
| --- | --- |
| Thin-film transmission | Runtime candidate, critical-angle handling. |
| Nested camera media | Runtime photon-path candidate. |
| Authored surface emission | Explicit emission, preserves existing BSDF; not general mesh-light NEE. |
| Subsurface scattering | Opt-in qualified closed media in TiledFinal; precision refusal and synthetic box/mesh examples. Microgap composition remains pending. |
| Finite light tree | Opt-in qualification host and benchmark; ordinary sampler retained. |
| Temporal reconstruction | Certified diffuse-history derivative; master preserved; silhouettes, cuts, alpha, diagonals and fractional detail guarded. Native example; not a production video route yet. |
| Adaptive sampling | Independent pilot/final policy and optical-risk tests; not a new default or production GPU scheduler. |
| Continuous spectral sampling | CPU analytic slab witness; not a full spectral runtime. |
| Manifold connections | Stopped-sphere two-refraction reference and CPU visibility; not general manifold MIS. |

Remaining candidates include complementary primary HDR MIS, broader SSS
microgap/roulette composition, path guiding and resource ownership, general
manifold caustics, emissive geometry importance sampling, production temporal
animation routing, reconstruction/upscale and video color/transfer qualification.
The existing HDR and rendering paths are not intentionally replaced.

The performance lane is tracked in [#15](https://github.com/selun3/solidcraft/pull/15)
and Render workspace UX in [#16](https://github.com/selun3/solidcraft/pull/16).
Avoid importing their unrelated changes into this branch.

## Evidence and acceptance

- Isolated Rust tests: six adaptive, fifteen temporal/guard/oracle, five
  spectral; 26 passed during integration. These are not whole-crate GPU tests.
- Changed Rust files passed rustfmt, Git whitespace checks and offline Cargo
  metadata. Full CI was blocked by the shared build lock.
- Before marking ready: run repository CI, native shader validation and
  GPU/CPU fixtures on this exact head. Compare legacy/default renders with the
  pinned base, measure equal-time quality and peak memory, and check stability
  across animation frames, changing lighting, cuts and disocclusions.
- Use public synthetic scenes, independent numerical references, fixed seeds
  and declared sampling budgets. Preserve master radiance/EXR and distinguish
  display reconstruction from transport. No private model or capture belongs
  in this public branch.
- Expose qualified capabilities through the existing Render/Animation settings
  only after their compatibility and fallback contracts pass. No intentional
  default changes in this draft.
