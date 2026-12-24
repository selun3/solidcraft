//! Conservative clearance and containment for the opt-in optical-array host.
//! The caller has already certified each dielectric shell and supplies the
//! exact camera-relative f32 coordinates that the GPU will traverse.
use super::optical_components::{MembershipBudget, Triangle, component_membership};
use super::{OpticalVolume, ProductScene, Triangle as PackedTriangle, scene_error};
use solidcraft_kernel_api::Vec3;
use solidcraft_render::{
    job::{CancelToken, ErrorCode, JobError, Result},
    optical_boundary::{ContactIndex, forbidden_contact},
};

const MAX_QUERY_STEPS: usize = 8_000_000;
const MIN_CLEARANCE: f64 = 0.001;

pub(super) fn recoverable_optical_proof(error: &JobError) -> bool {
    error.code == ErrorCode::InvalidScene
        || (error.code == ErrorCode::LimitExceeded
            && matches!(
                error.message.as_str(),
                "Penumbra closed mesh: contact index budget exhausted"
                    | "Penumbra large glass requires the bounded exact interface-plane lattice"
                    | "Penumbra authored-scale mesh requires bounded exact interface-plane keys"
                    | "Penumbra placed mesh requires bounded exact interface-plane keys"
                    | "Penumbra retained optical contact query budget exceeded"
                    | "Penumbra optical membership work budget exceeded"
                    | "component audit triangle limit"
                    | "component audit connected-component limit"
            ))
}

fn v(p: [f64; 3]) -> Vec3 {
    Vec3::new(p[0], p[1], p[2])
}

pub(super) struct SeparationBudget {
    queries: usize,
    membership: MembershipBudget,
}

impl Default for SeparationBudget {
    fn default() -> Self {
        Self { queries: MAX_QUERY_STEPS, membership: MembershipBudget::default() }
    }
}

impl SeparationBudget {
    #[allow(dead_code, reason = "used by the standalone retained-clearance audit")]
    pub(super) fn remaining(&self) -> (usize, usize) {
        (self.queries, self.membership.remaining())
    }
}

fn outside(shell: &[Triangle], subject: &[Triangle], budget: &mut MembershipBudget, cancel: &CancelToken) -> Result<()> {
    let result = component_membership(shell, subject, budget, cancel)?;
    if result.outside == 0 || result.inside != 0 || result.unresolved != 0 {
        return Err(scene_error("Penumbra optical separation cannot certify exterior-only components"));
    }
    Ok(())
}

pub(super) fn certify_pair(
    a: &[Triangle],
    b: &[Triangle],
    both_shells: bool,
    clearance: f64,
    budget: &mut SeparationBudget,
    cancel: &CancelToken,
) -> Result<()> {
    certify_clearance(a, b, clearance, budget, cancel)?;
    outside(a, b, &mut budget.membership, cancel)?;
    if both_shells {
        outside(b, a, &mut budget.membership, cancel)?;
    }
    Ok(())
}

fn certify_clearance(a: &[Triangle], b: &[Triangle], clearance: f64, budget: &mut SeparationBudget, cancel: &CancelToken) -> Result<()> {
    let load = |i: usize| b.get(i).map(|t| t.map(v));
    let mut index = ContactIndex::new(b.len())?;
    while !index.step(load, cancel)? {}
    for tri in a {
        let gap_bounds = |axis: usize| {
            (
                tri.iter().map(|p| p[axis]).fold(f64::INFINITY, f64::min) - 2.0 * clearance,
                tri.iter().map(|p| p[axis]).fold(f64::NEG_INFINITY, f64::max) + 2.0 * clearance,
            )
        };
        let [(lx, hx), (ly, hy), (lz, hz)] = [0, 1, 2].map(gap_bounds);
        let mut query = index.query([Vec3::new(lx, ly, lz), Vec3::new(hx, hy, hz), Vec3::new(lx, hy, lz)])?;
        let source = tri.map(v);
        while let Some(entry) = index.query_step(&mut query, cancel)? {
            if budget.queries == 0 {
                return Err(JobError::new(ErrorCode::LimitExceeded, "Penumbra retained optical contact query budget exceeded"));
            }
            budget.queries -= 1;
            if let Some(i) = entry {
                let target = load(i).ok_or_else(|| scene_error("invalid retained contact index"))?;
                if forbidden_contact(source, target, false) {
                    return Err(scene_error("Penumbra rejects touching or overlapping surfaces"));
                }
                if !cad_geom::retained_triangle::triangle_gap_exceeds_clearance(source, target, clearance) {
                    return Err(scene_error("Penumbra cannot certify sufficient optical clearance"));
                }
            }
        }
    }
    Ok(())
}

/// Qualification only: both inputs must already be individually certified,
/// connected, outward closed shells in their exact uploaded coordinates.
/// An AABB overlap is never a containment proof. Clearance and exact parity
/// membership are jointly required; mixed/disconnected witnesses abstain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ShellRelation {
    Separate,
    AContainsB,
    BContainsA,
}

pub(super) fn certify_relation(
    a: &[Triangle],
    b: &[Triangle],
    clearance: f64,
    budget: &mut SeparationBudget,
    cancel: &CancelToken,
) -> Result<ShellRelation> {
    if !clearance.is_finite() || clearance < MIN_CLEARANCE {
        return Err(scene_error("invalid retained shell clearance"));
    }
    cancel.check()?;
    certify_clearance(a, b, clearance, budget, cancel)?;
    let ab = component_membership(a, b, &mut budget.membership, cancel)?;
    let ba = component_membership(b, a, &mut budget.membership, cancel)?;
    let inside = |r: super::optical_components::ComponentMembership| match (r.inside, r.outside, r.unresolved) {
        (1, 0, 0) => Ok(true),
        (0, 1, 0) => Ok(false),
        _ => Err(scene_error("nested optical proof requires one resolved connected component per shell")),
    };
    match (inside(ab)?, inside(ba)?) {
        (false, false) => Ok(ShellRelation::Separate),
        (true, false) => Ok(ShellRelation::AContainsB),
        (false, true) => Ok(ShellRelation::BContainsA),
        (true, true) => Err(scene_error("contradictory optical containment")),
    }
}

/// Parent selection uses the proven relation graph, not AABB size or
/// traversal order. The caller must supply all unordered pair relations.
/// Return a parent index for each shell (None is air).
pub(super) fn containment_parents(count: usize, relations: &[(usize, usize, ShellRelation)]) -> Result<Vec<Option<usize>>> {
    if count > 64 || relations.len() != count.saturating_mul(count.saturating_sub(1)) / 2 {
        return Err(scene_error("incomplete or oversized nested optical relation graph"));
    }
    let mut contains = [0u64; 64];
    let mut seen = [0u64; 64];
    for &(a, b, relation) in relations {
        if a >= count || b >= count || a == b || seen[a] & (1u64 << b) != 0 {
            return Err(scene_error("duplicate or invalid nested optical relation"));
        }
        seen[a] |= 1u64 << b;
        seen[b] |= 1u64 << a;
        match relation {
            ShellRelation::Separate => (),
            ShellRelation::AContainsB => contains[a] |= 1u64 << b,
            ShellRelation::BContainsA => contains[b] |= 1u64 << a,
        }
    }
    // A valid strict containment order is transitive, irreflexive, and
    // all containers of any child form a chain (laminar family).
    for a in 0..count {
        for b in 0..count {
            if contains[a] & (1u64 << b) != 0 && (contains[b] & (1u64 << a) != 0 || contains[b] & !contains[a] != 0) {
                return Err(scene_error("inconsistent nested optical transitivity"));
            }
        }
    }
    let mut parents = vec![None; count];
    for (child, parent) in parents.iter_mut().enumerate() {
        let containers: Vec<_> = (0..count).filter(|&p| contains[p] & (1u64 << child) != 0).collect();
        for &a in &containers {
            for &b in &containers {
                if a != b && (contains[a] & (1u64 << b)) == 0 && (contains[b] & (1u64 << a)) == 0 {
                    return Err(scene_error("incomparable nested optical parents"));
                }
            }
        }
        *parent = containers.into_iter().min_by_key(|&p| contains[p].count_ones());
    }
    Ok(parents)
}

pub(super) fn clearance_if_close((alo, ahi): ([f64; 3], [f64; 3]), (blo, bhi): ([f64; 3], [f64; 3])) -> Option<f64> {
    let scale = [alo, ahi, blo, bhi].into_iter().flatten().map(f64::abs).fold(1.0_f64, f64::max);
    let clearance = MIN_CLEARANCE.max(32.0 * f64::from(f32::EPSILON) * scale);
    (!(0..3).any(|axis| blo[axis] - ahi[axis] > clearance || alo[axis] - bhi[axis] > clearance)).then_some(clearance)
}

fn pair_context(mut error: JobError, optical: usize, other: usize) -> JobError {
    // The pair is meaningful for scene rejection; keep resource and
    // cancellation dispositions unchanged for the job supervisor.
    if error.code == ErrorCode::InvalidScene {
        error.message = format!("{} (render.scene indices: optical body {optical}, other body {other})", error.message);
    }
    error
}

// Diagnose the captured scene, never the current (possibly edited) document.
// Keep user-authored labels bounded and single-line, even in CLI diagnostics.
fn body_label(name: &str) -> String {
    let mut chars = name.chars();
    let mut label: String = chars.by_ref().take(48).map(|c| if c.is_control() { ' ' } else { c }).collect();
    if chars.next().is_some() {
        label.push('…');
    }
    label
}

fn describe_contact(error: &mut JobError, optical: &str, other: &str, clearance: f64) {
    if error.code == ErrorCode::InvalidScene
        && (error.message.starts_with("Penumbra rejects touching or overlapping surfaces")
            || error.message.starts_with("Penumbra cannot certify sufficient optical clearance"))
    {
        error.message.push_str(&format!(
            ". {:?} / {:?}. Required gap > {clearance} mm.",
            body_label(optical),
            body_label(other)
        ));
    }
}

pub(super) fn validate(packed: &[PackedTriangle], glass: &[OpticalVolume], scene: &ProductScene, cancel: &CancelToken) -> Result<()> {
    incompatible_shells(packed, glass, scene, cancel, false, |_, _| false).map(|_| ())
}

/// Collect only optical occurrences implicated by a failed pair proof.
/// A fallback sheet is still geometry, so pairs against an already marked
/// shell must be checked too. Resource and cancellation errors stay fatal.
pub(super) fn incompatible_shells(
    packed: &[PackedTriangle],
    glass: &[OpticalVolume],
    scene: &ProductScene,
    cancel: &CancelToken,
    recover: bool,
    allow_nested: impl Fn(&OpticalVolume, &OpticalVolume) -> bool,
) -> Result<(Vec<usize>, Vec<(usize, usize)>)> {
    let count = scene.meshes.len();
    let mut contains = Vec::new();
    let mut incompatible = std::collections::BTreeSet::new();
    let mut bodies = vec![Vec::<Triangle>::new(); count];
    let mut bounds = vec![([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]); count];
    for tri in packed {
        cancel.check()?;
        let i = (tri.occurrence - 1) as usize;
        let vertices = tri.vertices.map(|p| p.map(f64::from));
        bodies[i].push(vertices);
        for p in vertices {
            for (axis, x) in p.into_iter().enumerate() {
                bounds[i].0[axis] = bounds[i].0[axis].min(x);
                bounds[i].1[axis] = bounds[i].1[axis].max(x);
            }
        }
    }
    let mut budget = SeparationBudget::default();
    let mut proof_exhausted = false;
    for shell in glass.iter().filter(|s| s.mesh) {
        for (i, body) in bodies.iter().enumerate() {
            cancel.check()?;
            if i == shell.body || body.is_empty() {
                continue;
            }
            let other = glass.iter().find(|g| g.body == i);
            if other.is_some_and(|g| g.mesh && i < shell.body) {
                continue;
            }
            let Some(clearance) = clearance_if_close(bounds[shell.body], bounds[i]) else {
                continue;
            };
            let checked = if proof_exhausted {
                Err(JobError::new(ErrorCode::LimitExceeded, "Penumbra retained optical contact query budget exceeded"))
            } else if other.is_some_and(|g| !g.mesh) {
                Err(scene_error("Penumbra retains the bounds guard for analytic optical volumes"))
            } else if let Some(other) = other.filter(|g| allow_nested(shell, g)) {
                certify_relation(&bodies[shell.body], body, clearance, &mut budget, cancel).map(|relation| match relation {
                    ShellRelation::Separate => (),
                    ShellRelation::AContainsB => contains.push((shell.body, other.body)),
                    ShellRelation::BContainsA => contains.push((other.body, shell.body)),
                })
            } else {
                certify_pair(&bodies[shell.body], body, other.is_some(), clearance, &mut budget, cancel)
            };
            if let Err(error) = checked {
                let mut error = pair_context(error, shell.body, i);
                if !recover || !recoverable_optical_proof(&error) {
                    describe_contact(&mut error, &scene.meshes[shell.body].name, &scene.meshes[i].name, clearance);
                    return Err(error);
                }
                if error.code == ErrorCode::LimitExceeded {
                    proof_exhausted = true;
                }
                let first = incompatible.insert(shell.body);
                let second = other.is_some() && incompatible.insert(i);
                if first || second {
                    log::warn!("Penumbra local optical separation fallback: {}", error.message);
                }
            }
        }
    }
    // An approximate member cannot be left inside a certified parent,
    // nor may a child's certified parent disappear after a separate failure.
    loop {
        let before = incompatible.len();
        for &(a, b) in &contains {
            if incompatible.contains(&a) || incompatible.contains(&b) {
                incompatible.insert(a);
                incompatible.insert(b);
            }
        }
        if incompatible.len() == before {
            break;
        }
    }
    Ok((incompatible.into_iter().collect(), contains))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn contact_detail_preserves_ordinals_and_bounds_labels() {
        let mut error = pair_context(scene_error("Penumbra rejects touching or overlapping surfaces"), 3, 5);
        describe_contact(&mut error, "Lens\nA", &"玻".repeat(90), 0.001);
        assert!(error.message.contains("optical body 3, other body 5"));
        assert!(error.message.contains("Lens A"));
        assert_eq!(error.message.matches('玻').count(), 48);
        assert!(error.message.ends_with("Required gap > 0.001 mm."));
        let mut cancelled = JobError::new(ErrorCode::Cancelled, "stop");
        describe_contact(&mut cancelled, "a", "b", 0.001);
        assert_eq!(cancelled.message, "stop");
    }

    #[test]
    fn proof_exhaustion_is_not_device_or_memory_exhaustion() {
        assert!(recoverable_optical_proof(&JobError::new(ErrorCode::InvalidScene, "contact")));
        for reason in [
            "Penumbra retained optical contact query budget exceeded",
            "Penumbra optical membership work budget exceeded",
            "Penumbra placed mesh requires bounded exact interface-plane keys",
        ] {
            assert!(recoverable_optical_proof(&JobError::new(ErrorCode::LimitExceeded, reason)));
        }
        for code in [ErrorCode::Cancelled, ErrorCode::AllocationFailed, ErrorCode::HostUnavailable, ErrorCode::LimitExceeded] {
            assert!(!recoverable_optical_proof(&JobError::new(code, "memory or device envelope")));
        }
    }

    #[test]
    fn pair_context_preserves_resource_and_cancellation_errors() {
        let rejected = pair_context(JobError::new(ErrorCode::InvalidScene, "contact"), 1, 7);
        assert_eq!(rejected.code, ErrorCode::InvalidScene);
        assert_eq!(rejected.message, "contact (render.scene indices: optical body 1, other body 7)");
        for code in [ErrorCode::LimitExceeded, ErrorCode::Cancelled] {
            let error = pair_context(JobError::new(code, "stopped"), 1, 7);
            assert_eq!(error.code, code);
            assert_eq!(error.message, "stopped");
        }
    }

    fn tetra(offset: f64, scale: f64) -> [Triangle; 4] {
        let vertices = [[0., 0., 0.], [8., 0., 0.], [0., 8., 0.], [0., 0., 8.]].map(|p| p.map(|x| x * scale + offset));
        [[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]].map(|f| f.map(|i| vertices[i]))
    }
    #[test]
    fn disjoint_overlapping_bounds_and_nested_are_distinct() {
        let a = tetra(0.0, 1.0);
        let c = CancelToken::default();
        for both in [false, true] {
            certify_pair(&a, &tetra(3.0, 0.1), both, MIN_CLEARANCE, &mut SeparationBudget::default(), &c).unwrap();
            assert!(certify_pair(&a, &tetra(1.0, 0.01), both, MIN_CLEARANCE, &mut SeparationBudget::default(), &c).is_err());
        }
        assert!(certify_pair(&tetra(1.0, 0.01), &a, true, MIN_CLEARANCE, &mut SeparationBudget::default(), &c).is_err());
        // An open or closed opaque skin can surround a shell without its
        // surface ever entering the glass. It is not treated as a medium.
        certify_pair(&tetra(1.0, 0.01), &a, false, MIN_CLEARANCE, &mut SeparationBudget::default(), &c).unwrap();
    }
    #[test]
    fn nested_relation_requires_clearance_and_bidirectional_membership() {
        let c = CancelToken::default();
        let a = tetra(0.0, 1.0);
        let b = tetra(1.0, 0.1);
        let far = tetra(3.0, 0.1); // overlapping AABBs but disjoint shells
        let relation = |a: &[Triangle], b: &[Triangle]| certify_relation(a, b, MIN_CLEARANCE, &mut SeparationBudget::default(), &c);
        assert_eq!(relation(&a, &b).unwrap(), ShellRelation::AContainsB);
        assert_eq!(relation(&b, &a).unwrap(), ShellRelation::BContainsA);
        assert_eq!(relation(&a, &far).unwrap(), ShellRelation::Separate);
        assert!(relation(&a, &tetra(2.4, 0.1)).is_err());
        assert!(relation(&a, &tetra(8.0 / 3.0 + 0.0001, 0.1)).is_err());
        let mut disconnected = b.to_vec();
        disconnected.extend(far);
        assert!(relation(&a, &disconnected).is_err());
        c.cancel();
        assert_eq!(relation(&a, &b).unwrap_err().code, ErrorCode::Cancelled);
    }

    #[test]
    fn sheared_subdivided_shells_pass_exact_retained_topology_and_containment() {
        let shell = |scale: f64, offset: f64| {
            let p = [[-4., -4., -2.], [4., -4., -2.], [4., 4., -2.], [-4., 4., -2.], [-4., -4., 2.], [4., -4., 2.], [4., 4., 2.], [-4., 4., 2.]]
                .map(|[x, y, z]| Vec3::new(scale * (x + 0.25 * z) + offset, scale * y, scale * z));
            let mut out = Vec::new();
            for f in
                [[0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7], [0, 1, 5], [0, 5, 4], [1, 2, 6], [1, 6, 5], [2, 3, 7], [2, 7, 6], [3, 0, 4], [3, 4, 7]]
            {
                let [a, b, c] = f.map(|i| p[i]);
                let (ab, bc, ca) = ((a + b) * 0.5, (b + c) * 0.5, (c + a) * 0.5);
                for t in [[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]] {
                    out.push(t.map(|p| [p.x, p.y, p.z]));
                }
            }
            out
        };
        let outer = shell(2.0, 0.0);
        let inner = shell(1.0, 0.0);
        let c = CancelToken::default();
        for shell in [&outer, &inner] {
            let packed: Vec<_> = shell.iter().map(|t| t.map(|p| p.map(|v| v as f32))).collect();
            let (lo, hi) = packed.iter().flatten().fold(([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]), |(lo, hi), p| {
                (std::array::from_fn(|i| lo[i].min(p[i])), std::array::from_fn(|i| hi[i].max(p[i])))
            });
            let ids = super::super::closed_mesh::certify_tiled_placement(&packed, [0.0, 0.0, 40.0], lo, hi, &c).unwrap();
            assert_eq!(ids.len(), 48);
            assert!(ids.iter().all(|&id| id > 0.0));
        }
        assert_eq!(certify_relation(&outer, &inner, MIN_CLEARANCE, &mut SeparationBudget::default(), &c).unwrap(), ShellRelation::AContainsB);
        assert!(certify_relation(&outer, &shell(1.0, 7.0), MIN_CLEARANCE, &mut SeparationBudget::default(), &c).is_err());
    }

    #[test]
    fn retained_clearance_scales_with_large_binary32_coordinates() {
        let pack = |shell: [Triangle; 4]| shell.map(|t| t.map(|p| p.map(|x| f64::from(x as f32))));
        let outer = pack(tetra(8000.0, 1.0));
        let inner = pack(tetra(8001.0, 0.1));
        let almost_contact = pack(tetra(8000.001, 0.1));
        let far = pack(tetra(8003.0, 0.1));
        let bounds = ([8000.0; 3], [8008.0; 3]);
        let clearance = clearance_if_close(bounds, bounds).unwrap();
        assert!(clearance > 0.03);
        let c = CancelToken::default();
        let relation = |b: &[Triangle]| certify_relation(&outer, b, clearance, &mut SeparationBudget::default(), &c);
        assert_eq!(relation(&inner).unwrap(), ShellRelation::AContainsB);
        assert_eq!(relation(&far).unwrap(), ShellRelation::Separate);
        assert!(relation(&almost_contact).is_err());
    }

    #[test]
    fn far_skinny_triangle_preserves_packed_winding_but_not_collapsed_area() {
        let p = [[9000.0_f32, 9000.0, 0.0], [1.0, 1.0, 0.0], [1.0 + f32::EPSILON, 1.0, 0.0]];
        let original = p.map(|a| Vec3::new(f64::from(a[0]), f64::from(a[1]), f64::from(a[2])));
        let (order, normal) = cad_geom::retained_triangle::stable_packed_winding(p, original).unwrap();
        assert!(order == [1, 2, 0] || order == [2, 0, 1]);
        assert!(normal[2] > 0.0);
        assert!(cad_geom::retained_triangle::stable_packed_winding([p[0], p[1], p[1]], original).is_none());
    }

    #[test]
    fn nested_graph_uses_proven_immediate_parent_not_input_order() {
        use ShellRelation::*;
        let relations = [(0, 1, AContainsB), (0, 2, AContainsB), (0, 3, Separate), (1, 2, AContainsB), (1, 3, Separate), (2, 3, Separate)];
        assert_eq!(containment_parents(4, &relations).unwrap(), vec![None, Some(0), Some(1), None]);
        let reversed = relations
            .into_iter()
            .rev()
            .map(|(a, b, r)| {
                (
                    b,
                    a,
                    match r {
                        AContainsB => BContainsA,
                        BContainsA => AContainsB,
                        Separate => Separate,
                    },
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(containment_parents(4, &reversed).unwrap(), vec![None, Some(0), Some(1), None]);
        assert!(containment_parents(3, &[(0, 1, AContainsB), (1, 2, AContainsB), (0, 2, Separate)]).is_err());
        assert!(containment_parents(3, &[(0, 1, AContainsB), (0, 2, Separate), (1, 2, BContainsA)]).is_err());
        assert!(containment_parents(3, &[(0, 1, AContainsB), (1, 2, AContainsB), (0, 2, BContainsA)]).is_err());
        assert!(containment_parents(3, &[(0, 1, AContainsB), (0, 1, AContainsB), (1, 2, AContainsB)]).is_err());
        assert!(containment_parents(2, &[]).is_err());
    }

    #[test]
    fn membership_budget_is_shared_across_disjoint_pairs_and_shell_directions() {
        let a = tetra(0.0, 1.0);
        let b = tetra(3.0, 0.1);
        let c = CancelToken::default();
        let mut measured = SeparationBudget::default();
        let initial_membership = measured.remaining().1;
        certify_pair(&a, &b, false, MIN_CLEARANCE, &mut measured, &c).unwrap();
        let pair_cost = initial_membership - measured.remaining().1;
        // The probe lies inside the shell bounds but outside its slanted
        // face: contact checks pass, and membership really scans the shell.
        assert!(pair_cost > 3 * (a.len() + b.len()));
        let mut budget = SeparationBudget { membership: MembershipBudget::new(pair_cost), ..Default::default() };
        certify_pair(&a, &b, false, MIN_CLEARANCE, &mut budget, &c).unwrap();
        assert_eq!(budget.remaining().1, 0);
        let err = certify_pair(&a, &tetra(4.0, 0.1), false, MIN_CLEARANCE, &mut budget, &c).unwrap_err();
        assert_eq!(err.code, ErrorCode::LimitExceeded);
        assert!(err.message.contains("membership"));
        assert!(budget.remaining().0 > 0);

        let mut two_shells = SeparationBudget { membership: MembershipBudget::new(pair_cost), ..Default::default() };
        let err = certify_pair(&a, &b, true, MIN_CLEARANCE, &mut two_shells, &c).unwrap_err();
        assert_eq!(err.code, ErrorCode::LimitExceeded);
        assert!(err.message.contains("membership"));
    }

    #[test]
    fn contact_near_contact_and_query_budget_fail_closed() {
        let a = tetra(0.0, 1.0);
        let c = CancelToken::default();
        for p in [2.4, 8.0 / 3.0, 8.0 / 3.0 + 0.0001] {
            assert!(certify_pair(&a, &tetra(p, 0.1), true, MIN_CLEARANCE, &mut SeparationBudget::default(), &c).is_err());
        }
        let e = certify_pair(&a, &tetra(3.0, 0.1), true, MIN_CLEARANCE, &mut SeparationBudget { queries: 0, ..Default::default() }, &c).unwrap_err();
        assert_eq!(e.code, ErrorCode::LimitExceeded);
        c.cancel();
        assert!(certify_pair(&a, &tetra(3.0, 0.1), true, MIN_CLEARANCE, &mut SeparationBudget::default(), &c).is_err());
    }
}
