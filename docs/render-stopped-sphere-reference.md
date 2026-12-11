# Stopped spherical caustic: native integration reference

This is a validation fixture, not a render mode. It compares endpoint area
integration with a forward-direction integral, then exercises that same
specialized path family against the Penumbra CPU tracer's bounded triangle BVH.
Run the fixture without a GPU:

```sh
cargo run -p solidcraft-gpu --example penumbra_sphere_connection -- comparison.ppm
cargo test -p solidcraft-gpu --example penumbra_sphere_connection
```

The analytic sphere has an entrance pupil (impact at most one quarter of the
radius), two smooth interfaces and homogeneous dielectric interior in air. It is
authoritative geometry in this fixture; it is not inferred from a triangle
mesh. Opaque blockers are separate geometry, and any blocker on the three open
segments vetoes the sample. Work exhaustion and cancellation are errors, not
shadow results. The light has selection probability one and a uniform area PDF;
evaluate its one-sided radiance along the *last refracted segment*, not along
the direct chord from receiver to light. For irradiance, multiply radiance by
the receiver cosine, the polarized Fresnel pair, Beer attenuation, the mapping
Jacobian in sr/mm², and reciprocal source area PDF. A radiance estimator must
add the receiver BSDF; the preview is not a full surface shader.

## Contract for a production consumer

1. Admit only expressly identified analytic lens/pupil geometry with a stable
   body identity and independently certified world transform/smooth material.
   Verify the lens has no other participating media in the proposed branch.
   Do not fit a sphere from mesh normals or use a ray epsilon to turn a triangle
   sphere into a certifiable one. The current renderer-independent ProductScene
   carries triangles and appearances, not analytic lens/pupil descriptors.
2. Expose neutral endpoint draws from RectangleLight: position, one-sided
   normal, emitted radiance, conditional area PDF and emitter identity.
   The current direct RectangleLight.sample preweights for its original
   straight connection, which is not a valid manifold sample. Draw from the
   complete enabled source distribution or correct for light choice. Bound
   the work ledger before adding solver iterations and all segment rays.
3. Keep all non-lens occluders in visibility traversal; exclude only the
   certified optical crossings at known endpoints. Account for thin blockers,
   remaining endpoints and finite-distance tests; a blocker beyond the source
   must not suppress the connection. SharedHit.spawn is useful at converged
   mesh receiver hits, but the solver and visibility must agree on the
   actual receiver point. If the lens and other geometry cannot be tagged
   reliably, decline the specialized estimator for the pair, not the scene.
4. Before adding energy, make exactly one estimator own each covered
   diffuse-to-two-smooth-transmission-to-emitter path (or implement MIS with
   verified proposal PDFs). Tag *both* smooth events with lens identity and
   path direction, retain the emitter identity, and apply the same physical
   pupil predicate to forward and reverse ownership. The CPU photon record
   has source and smooth chain length but no two interface identities. Neither
   deleting all photons from a source nor toggling only the photon backend
   handles overlaps with the BSDF continuation. Keep reflection, beyond-pupil
   physical treatment, non-matching lights, longer chains, and uncertified
   surfaces on their existing paths. The reference fixture has only one
   estimator and therefore has no cross-estimator double count.

The solver is inspired by the endpoint constraints in [Zeltner, Georgiev and
Jakob (2020, 2021 correction)](https://rgl.epfl.ch/publications/Zeltner2020Specular).
This bounded monotone analytic map is not their general stochastic manifold
sampler. It avoids an azimuth seam by working in a Cartesian meridional basis.
