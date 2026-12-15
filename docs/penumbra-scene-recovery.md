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
  dielectric sheets instead of submitting invalid medium state. For retained-mesh pair separation, collect only the implicated optical
  occurrences, convert them in place, and preserve independent certified
  volumes. A camera-wide or repeated topology failure can still trigger
  group fallback. At most two
  full lowering retries. A sheet uses incoherent two-interface Fresnel
  reflection, straight transmission and absorption; authored thin-wall
  thickness is retained, otherwise a nominal 1 mm per interface is used.
  The sheet approximation now also transmits direct-light visibility with
  the same Fresnel/Beer factor. Refraction displacement, roughness, dispersion
  and scattering are not reproduced. The straight shadow approximation is
  specialized only for runs containing recovery sheets, limited to 256
  crossings; an ambiguous or exhausted segment contributes no direct light.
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

- Four focused CPU regressions: preserve the valid triangle and face identity
  alongside a zero-area triangle and invalid index; unclosed transmissive face
  uses the sheet fallback and respects cancellation; all-degenerate scene
  uses the invisible leaf; two crossed subdivided shells fall back while an
  independent third shell retains its certified volume.
- Native synthetic example: `penumbra_scene_recovery` exercises both film
  layouts, strict rejection, clean/dirty exact PNG and EXR equality, intersecting
  dielectric bodies and an entirely degenerate scene. A separate direct-light
  fixture measures RGB transmission through a colored open sheet against
  the analytic Fresnel/Beer factor at both sample scales.
- Static WGSL validation of twelve compositions (strict/recovery/recovery with sheets,
  textures on/off, HDRI on/off) is not native execution.
- Re-run the unfiltered dense CAD holdout reported in #15 (82 triangles
  previously omitted for measurement), compare unchanged healthy scenes with
  identical settings, and validate contact-heavy animation sequences before
  installation. No private captures or fixtures are required in this PR.

This is a deliberate change to automatic-host recovery defaults, not a
claim that arbitrary broken geometry has physically exact optical transport.

## Remaining robustness work

- Unsupported texture binding/role combinations, invalid lighting and stale
  emission/aging identities are still rejected at request admission.
- A truly unresolved optical proof budget still stops explicitly; a future
  policy should distinguish bounded proof exhaustion from device/resource
  exhaustion without weakening strict qualification.
- Coincident differently colored opaque surfaces require a stable tie policy
  independent of BVH reordering; this needs coordination with performance #15.
