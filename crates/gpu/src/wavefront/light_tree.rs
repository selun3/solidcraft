use super::core::{LIGHT_CAP, Light, V3, cross, dot};

pub(super) const NODES: usize = LIGHT_CAP * 2;
const NODE_BYTES: usize = 32;

#[derive(Clone, Copy, Default)]
struct Node {
    lo: V3,
    hi: V3,
    mass: f64,
    meta: u32,
}

#[derive(Clone, Copy)]
struct Emitter {
    node: Node,
    center: V3,
}

impl Emitter {
    fn new(index: usize, light: Light) -> Self {
        let (center, extent, mass) = match light {
            Light::Rectangle { position, half_u, half_v, radiance } => {
                let n = cross(half_u, half_v);
                let peak = radiance.into_iter().fold(0.0, f32::max);
                (position, std::array::from_fn(|k| half_u[k].abs() + half_v[k].abs()), f64::from(peak) * 4.0 * f64::from(dot(n, n).sqrt()))
            }
            Light::Punctual { position, strength, reference_sq, .. } => {
                (position, [0.0; 3], f64::from(strength.into_iter().fold(0.0, f32::max)) * f64::from(reference_sq))
            }
        };
        Self {
            center,
            node: Node {
                lo: std::array::from_fn(|k| center[k] - extent[k]),
                hi: std::array::from_fn(|k| center[k] + extent[k]),
                mass,
                meta: (1 << 16) | index as u32,
            },
        }
    }
}

fn build(lights: &mut [Emitter], nodes: &mut [Node], cursor: &mut usize) -> usize {
    let index = *cursor;
    *cursor += 1;
    let [first, rest @ ..] = lights else { return index };
    let mut node = first.node;
    for p in rest {
        for k in 0..3 {
            node.lo[k] = node.lo[k].min(p.node.lo[k]);
            node.hi[k] = node.hi[k].max(p.node.hi[k]);
        }
        node.mass += p.node.mass;
    }
    if lights.len() > 1 {
        let scale: V3 = std::array::from_fn(|k| node.hi[k] - node.lo[k]);
        let mut axis = 0;
        for k in 1..3 {
            if scale[k] > scale[axis] {
                axis = k;
            }
        }
        // Stable ties are deliberate: input order is the original light ID.
        lights.sort_by(|a, b| a.center[axis].total_cmp(&b.center[axis]).then(a.node.meta.cmp(&b.node.meta)));
        let split = lights.len() / 2;
        let (a, b) = lights.split_at_mut(split);
        build(a, nodes, cursor);
        let right = build(b, nodes, cursor);
        node.meta = ((lights.len() as u32) << 16) | right as u32;
    }
    nodes[index] = node;
    index
}

pub(super) fn write(lights: &[Light], data: &mut Vec<u8>) {
    debug_assert!(lights.len() <= LIGHT_CAP, "light packing must validate the capacity first");
    let mut nodes = [Node::default(); NODES];
    let mut primitives: Vec<_> = lights.iter().copied().enumerate().map(|(i, v)| Emitter::new(i, v)).collect();
    if !primitives.is_empty() {
        build(&mut primitives, &mut nodes, &mut 0);
    }
    // Common scale keeps f32 node weights finite even when the authored
    // intensities span many orders. Rounding only changes the proposal.
    let scale = nodes[0].mass;
    data.reserve(NODES * NODE_BYTES);
    for node in nodes {
        let mass = if scale > 0.0 { (node.mass / scale) as f32 } else { 0.0 };
        for component in node.lo.into_iter().chain([mass]).chain(node.hi) {
            data.extend(component.to_le_bytes());
        }
        data.extend(node.meta.to_le_bytes());
    }
}

/// Keep the default shader layout and emitter buffer exact. Only explicit
/// qualification appends these records, after the authored emission prefix.
pub(super) fn compose(source: &str) -> Option<String> {
    let member = "// PENUMBRA_FINITE_TREE_MEMBER";
    let choice = "// PENUMBRA_FINITE_TREE_CHOICE";
    if source.matches(member).count() != 1 || source.matches(choice).count() != 1 {
        return None;
    }
    let mut source =
        source.replace(member, "light_tree: array<LightCluster,32>,").replace(choice, "if n>=5u { return choose_tree_light(hit,draw); }");
    source.push('\n');
    source.push_str(include_str!("light_tree.wgsl"));
    Some(source)
}

/// Charge one CPU copy, one staging copy and one device-owned copy.
pub(super) const PREPARATION_BYTES: u64 = 3 * (NODES * NODE_BYTES) as u64;

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf(i: usize, x: f32, power: f32) -> Emitter {
        Emitter::new(
            i,
            Light::Punctual { position: [x, 0.0, 0.0], strength: [power; 3], reference_sq: 4.0, minimum_sq: 1.0, axis: [0.0; 3], cone: None },
        )
    }

    #[test]
    fn tree_retains_original_emitter_ids_and_handles_zero_power_and_ties() {
        let mut lights: Vec<_> = (0..LIGHT_CAP).map(|i| leaf(i, (i % 3) as f32, (i % 2) as f32)).collect();
        let mut nodes = [Node::default(); NODES];
        let mut nodes_used = 0;
        build(&mut lights, &mut nodes, &mut nodes_used);
        assert_eq!(nodes_used, 2 * LIGHT_CAP - 1);
        assert_eq!(nodes[0].lo, [0.0; 3]);
        assert_eq!(nodes[0].hi, [2.0, 0.0, 0.0]);
        assert_eq!(nodes[0].mass, 32.0);
        let mut ids: Vec<_> = nodes[..nodes_used].iter().filter(|n| n.meta >> 16 == 1).map(|n| n.meta & 65535).collect();
        ids.sort_unstable();
        assert_eq!(ids, (0..LIGHT_CAP as u32).collect::<Vec<_>>());
        for (i, n) in nodes[..nodes_used].iter().enumerate().filter(|(_, n)| n.meta >> 16 > 1) {
            let a = nodes[i + 1];
            let b = nodes[(n.meta & 65535) as usize];
            assert_eq!(n.meta >> 16, (a.meta >> 16) + (b.meta >> 16));
            assert_eq!(n.mass, a.mass + b.mass);
            for k in 0..3 {
                assert!(n.lo[k] <= a.lo[k].min(b.lo[k]));
                assert!(n.hi[k] >= a.hi[k].max(b.hi[k]));
            }
        }
    }

    #[test]
    fn packing_uses_32_bytes_per_node_and_empty_tail_is_zero() {
        let mut bytes = vec![0x5a; 16];
        write(&[Light::Rectangle { position: [1.0; 3], half_u: [2.0, 0.0, 0.0], half_v: [0.0, 3.0, 0.0], radiance: [4.0; 3] }], &mut bytes);
        assert_eq!(bytes.len(), 16 + NODES * NODE_BYTES);
        assert_eq!(&bytes[..16], &[0x5a; 16]);
        assert_eq!(&bytes[28..32], &1.0_f32.to_le_bytes());
        assert_eq!(&bytes[44..48], &(1_u32 << 16).to_le_bytes());
        assert!(bytes[48..].iter().all(|&b| b == 0));
    }
}
