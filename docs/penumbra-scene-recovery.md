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

## Six-line follow-up

| Issue | Candidate policy | Acceptance / limits |
| --- | --- | --- |
| Coincident surfaces | Equal represented hit distances use occurrence then lexicographic material/geometry payload; no arbitrary depth offset or wider hit tolerance. | Exact PNG/EXR under triangle reorder. Nearly coincident but unequal hits, changing occurrence IDs and topology are not solved. Coordinate traversal semantics and timings with #15. |
| Nested glass | Fully contained, separated, polished analytic 12-triangle boxes may retain a certified immediate-parent graph. The ray can enter a child or exit its current medium, using the incident and transmitted IORs and restoring parent extinction on exit. Camera outside all volumes; no roughness, SSS, straight-shadow or thin-film combinations in the nested group. | Unit clearance and nearest-parent tests; index-matched nested Beer chord witness; add unequal-IOR/TIR, dispersion, deeper graph and independent holdouts. The explicit general legacy nested_media option and arbitrary nested meshes remain unsupported. |
| Glass/metal/opaque contact | Local sheet fallback at unqualified contact; compatible PBR closures retained, unsupported mixtures approximated by a conductor or dielectric. Finite emitter or shadow-mode refusal degrades only the implicated volume; an uncertified nested child/parent degrades its connected nested group. | Moving contact through separated, touching and penetrating poses, repeated PNG/EXR. Not a general bonded interface or true overlapping-medium solver. |
| Textures | Keep valid bindings and drop unsupported roughness/metallic roles when possible, preserving base and normal maps. Never reassign ordinal/name or alter the document; reserve conservatively for uncertain decoded metallic maps. | Healthy base-color plus incompatible metalness must match base-color-only output. Corrupt codec data, unsupported explicit request features, stale emission/aging and invalid lighting may still fail. |
| Precision | Propagate fatal traversal diagnostics from the precise crossing retry; stop invalid queue/stack paths; distinguish known bounded proof exhaustion from actual job/device/memory limits. No duplicate precision or BVH implementation from #15. | Isolated error disposition and clearance tests; check high-coordinate, shared-edge, extremely thin and contact-heavy scenes in the combined lane. Message-based proof classification is deliberately narrow; migrate to typed internal diagnostics. |
| Temporal stability | Stable exact ties and a history-free per-pose recovery policy. | Repeated poses must be byte-exact. No claim that crossing a certification threshold is visually continuous. Temporal history across recovery-mode changes needs explicit sequence provenance and a frozen/invalidated recovery signature; coordinate with #19 before enabling production temporal history. |

The new native witness extends the prior ten renders to 38 planned renders
(19 per sample scale), including colored sheet shadows, nested absorption,
five moving glass/metal poses, coincident geometry reorder and material-map
fallback. These are acceptance assertions, not a report of execution.
Static WGSL and isolated helper validation do not qualify the native
renderer. Keep the candidate in draft until a fresh exact-head build, all
CPU/native cases, healthy-scene parity, combined animation, and CI pass.

## Native six-line qualification and arbitrary-shell research (2026-12-15)

Andromeda RX 9070 XT, Vulkan/RADV, offline Rust 1.99.1 CI-profile library
build and direct linkage of the committed public witness against Cargo's
reported rlibs. Both scales completed all 38 renders (19 per scale).
Eight strict preflight negative controls, 24 exact PNG/EXR byte comparisons,
and 18 analytic RGB channel assertions passed. The index-matched nested
box absorption check is not an unequal-IOR/TIR proof. The five glass/metal
poses per scale include separated, touching and penetrating states; only
repeated-pose equality is asserted, not perceptual continuity between
different poses.

- Executable SHA-256:
  `00d60735410184bec2026c48101ed9e96792234c91ea8774ead0d5868e40e5d8`.
- Tested source: parent 39d07e2f9b0899204e278b2f91d3b233aea5f64e
  plus retained-separation diff SHA-256
  `bfe8615c2dd53030d2e492cd7a41660f64a7e6ccad8782c5c6673472b147ed19`.
- All 11 real optical-components/retained-separation CPU module tests
  passed, zero skipped. Standalone harness imports the actual modules and
  existing Cargo-built geometry/render/robust dependencies; only unused
  packed-renderer record types are minimal scaffolding.
- New qualification functions certify both shells' clearance and exact
  connected-component membership, and determine the immediate parent from
  a complete laminar relation graph. Tests cover containment in both
  directions, separate shells with overlapping AABBs, near contact,
  penetration, disconnected subjects, cancellation, reversed pair order,
  missing/duplicate relations, inconsistent transitivity and cycles.
  These helpers are **not wired into runtime mesh admission**. The production
  nested path remains limited to certified analytic boxes.
- Shader source unchanged from the 12 validated compositions at 39d07e2.
  Full repository CI, full Rust suite, native unequal-IOR and arbitrary
  nested mesh transport, large unfiltered holdout, perceptual continuity,
  and combined-lane installation remain pending.

## Precision, sequence policy and unequal-IOR follow-up (2026-12-15)

- 13/13 actual optical-components/retained-separation CPU module tests:
  two new extreme-coordinate cases exercise nested clearance on exact
  binary32 coordinates around 8,000 mm and cyclic winding recovery on a
  skinny triangle extending to 9,000 mm; collapsed packed area is refused.
- 4/4 isolated sequence planner tests. The qualification-only planner
  consumes the sampled optical-body modes with stable occurrence keys;
  union-find connects every certified nested relationship encountered.
  If a body needs sheet fallback at any sampled pose, its whole connected
  group is frozen to that mode for the clip. Independent certified bodies
  remain unchanged. Invalid catalogs, cycles, unplanned fallbacks and
  parent contradictions reject the plan; mode/parent signatures can
  invalidate history. No frames or images are retained. The renderer
  and Animation #19 do **not** yet consume this plan. No claim of
  perceptual continuity between distinct poses or arbitrary motion.
- Offline Cargo CI-profile library build passed. Full public recovery
  witness rerun on isolated RX 9070 XT Vulkan/RADV: **40/40 renders**,
  both 1x and 2x; all prior comparisons preserved. New 32x32, 128-spp,
  depth-16, near-normal nested box witness uses IOR 1.5 outside / 2.4
  inside with distinct absorption and a separate finite-depth path
  enumeration reference (Fresnel, Beer, eta-squared). Mean linear RGB:

  | Case | R | G | B |
  | --- | ---: | ---: | ---: |
  | Reference | 0.369130582 | 0.199186922 | 0.112879678 |
  | Native 1x | 0.368675058 | 0.198828552 | 0.112663425 |
  | Native 2x | 0.369049204 | 0.199167116 | 0.112939234 |

  All six additional channel checks passed (absolute tolerance 0.008;
  maximum observed difference 0.000456). Near-normal incidence only:
  this is not a general TIR, roughness, spectral or nested mesh result.
- Executable SHA-256:
  `346859e510c6df5ba16eb91166b2cfc9afd36a9141563b2707732b3cd663f6cb`.
  Tested source: parent 00bd14b8fa1ec54b54b5bc0cda05555a2294095f
  plus tracked diff SHA-256
  `143c462d4cd32b1176057e093ebae31211ffd0bfdaedb540d447d11ad442f25a`
  and new recovery_sequence.rs SHA-256
  `cdab710096e27d3404f61d9538a348e264550161fe12376a6ba1553c3652e739`.
  No production shader change. Full crate test suite, general nested mesh
  runtime, sequence-plan integration, combined Opus/SELENE holdout and
  hosted CI remain gates before installation.

## Retained nested transport and sequence adapter candidate (2026-12-15)

The previous 49ea2c59cc67 native receipt remains valid for that source only.
This follow-up introduces a runtime candidate for fully separated, connected,
outward, polished nondispersive retained mesh shells (13..100000 triangles
within the existing tiled shape/placement certificate). Mixed analytic/mesh
nesting, rough nested optics, SSS, dispersion and authored straight shadows
remain conservatively refused or approximated when necessary.

- Reuse the same bounded clearance and bidirectional membership proof
  during pair separation. Admit a parent relation only after both
  individual shell certificates and a resolved exact pair proof; compile
  surviving relations into a complete laminar graph. If any proven
  parent/child is degraded, propagate recovery to its connected group.
  The automatic recovery host selects the existing tiled profile for
  multiple potentially eligible retained optical meshes; this is a quality
  routing change, not a measured performance optimization.
- Encode the certified parent occurrence in an unused optical triangle
  brush lane and the uniform descriptor. No new GPU storage binding.
  Traversal admits the current shell or its immediate child; entering and
  exiting use the corresponding incident/transmitted IOR and restore
  parent extinction. Missing parent descriptors terminate with the
  existing optical diagnostic rather than inventing a medium. Strict
  qualification keeps its former separation policy. Shared precision
  predicates remain owned by #15; only medium eligibility and crossing
  state change here.
- Actual closed_mesh, optical_components and retained_separation modules
  compiled in a standalone harness with Cargo-built dependencies:
  **27/27 CPU tests**. New case certifies two 48-triangle sheared
  subdivided shells in uploaded precision and proves containment,
  rejects their penetrating variant. The added full-lowering assertion
  checks parent occurrence packing and independent shell retention, but
  has not yet run in the full GPU crate.
- Renderer-side opt-in `wavefront::recovery_sequence::FrozenRecovery::apply_to_capture`
  materializes the frozen recovery policy in a clone of ProductScene.
  Stable optical occurrence bindings must match the complete catalog;
  forced optical body and face transmissions retain extinction and
  authored sheet thickness (or the documented 1 mm nominal thickness),
  other materials, mesh Arcs, occurrence order and face IDs are retained.
  Actual source module **5/5 CPU tests**, including reordered capture,
  unchanged original, stable face metadata and invalid bindings.
  This is an adapter for #19, not an installed export feature. #19 must
  supply stable capture identities and obtain the actual per-pose modes
  under the renderer's existing admission/lease; freeze after scanning
  the sampled poses, apply to each immutable render capture, recertify
  its final signature and invalidate history on changes. Do not duplicate
  proof work or change the shared animation branch from #18.
- The independent finite-depth reference now enumerates both Fresnel
  polarizations and Snell-correct oblique Beer chord lengths. Extracted
  exact-source CPU oracle passed normal/oblique and trapped TIR controls
  (1/1). At IOR 1.5/2.4 the red reference is 0.3691305815762256
  normal and 0.3642474170713081 at 0.35 rad. The trapped TIR control is
  an oracle result only, not GPU validation.
- Twelve composed WGSL variants passed Naga, formatting/diff checks passed.
  Shader SHA-256 `69cf28ece4479fd226536b2043dc689b5bc4cbe8e1f028401b146d8f7b7adedd`.
  New public native matrix is 44 planned renders at 1x/2x, including
  sheared retained shell near-normal and oblique witnesses. Fresh
  Cargo build and native execution were blocked by the shared build
  lane (coordinated GPU validation, then #19 and #16); **no new native
  result claimed**. Keep draft and do not install.
- Dense Opus opaque PBR control: reuse #15's existing read-only private
  neutral capture and public runner
  `docs/penumbra-dense-cad/render.rs` at 0aba9b67e9586e4df0591cd7bb68806efe4a6d88,
  staged a local adapter selecting the automatic recovery host for full
  geometry. Compare strict full admission, recovery full and the prior
  filtered control, starting 320x180/2 spp/depth 8, identical seed and
  camera. Original input 1,204,191 triangles; previous filtered
  control removed 82. Report actual admitted/retained counts and
  omitted triangle diagnostics, image completion and healthy parity;
  private assets/logs/images stay local. Staged, not executed.
  SELENE contact animation, actual sequence integration and full
  repository CI remain pending.
