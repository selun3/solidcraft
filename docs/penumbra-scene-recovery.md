# Penumbra desktop scene recovery

The production automatic host uses a recovery policy in both whole-film and
tiled preflight/execution. Explicit qualification hosts remain strict. In
particular, the closed optical regression example now uses the strict automatic
host: its rejection assertions must not be weakened to pass a production fallback.

- Retain the original CAD capture and face/body identities. Try the stable
  narrow-triangle ordering before omitting genuinely unrepresentable
  triangles (including zero area, invalid indices and nonfinite/out-of-range
  coordinates). If no primitive survives, use an invisible finite BVH leaf.
- Missing or duplicate face metadata uses body appearance or the first
  override. Unsupported surface parameters use a supported opaque appearance
  where possible, otherwise diffuse base color.
- Keep certified optical volumes. If topology, contact, overlap, camera or
  composition checks cannot certify a volume, approximate it with independent
  dielectric sheets instead of submitting invalid medium state. If separation
  fails for a group, the remaining group may fall back together. At most two
  full lowering retries. A sheet uses incoherent two-interface Fresnel
  reflection, straight transmission and absorption; authored thin-wall
  thickness is retained, otherwise a nominal 1 mm per interface is used.
  Refraction displacement, roughness, dispersion, scattering and transparent
  shadow transport are not reproduced by this approximation.
- Retry contradictory retained-mesh boundary crossings on the GPU. If no
  consistent boundary is recovered, terminate the affected optical path,
  retaining its finite accumulated contribution. Count and log these
  terminations. The estimate can be biased. Stack/queue faults, nonfinite
  transport, cancellation, memory/binding limits, device loss, and invalid
  request/resource errors still fail explicitly rather than hiding corruption.
- Diagnostics reserve an additional 32 bytes per active pixel for the film and
  readback combined. Performance and memory comparisons on healthy scenes
  are required in the shared integration lane (#15); do not duplicate BVH work.

## Acceptance

- Three focused CPU regressions: preserve the valid triangle and face identity
  alongside a zero-area triangle and invalid index; unclosed transmissive face
  uses the sheet fallback and respects cancellation; all-degenerate scene
  uses the invisible leaf.
- Native synthetic example: `penumbra_scene_recovery` exercises both film
  layouts, strict rejection, clean/dirty exact PNG and EXR equality, intersecting
  dielectric bodies and an entirely degenerate scene.
- Static WGSL validation of eight compositions (strict/recovery, textures on/off,
  HDRI on/off) is not native execution.
- Re-run the unfiltered dense CAD holdout reported in #15 (82 triangles
  previously omitted for measurement), compare unchanged healthy scenes with
  identical settings, and validate contact-heavy animation sequences before
  installation. No private captures or fixtures are required in this PR.

This is a deliberate change to automatic-host recovery defaults, not a
claim that arbitrary broken geometry has physically exact optical transport.
