//! One broad-phase box per packed node, so a procedural primitive index
//! addresses the original node buffer directly. Inner nodes collapse to
//! a point and are ignored by the shader even if the ray visits them.
use super::{NODE_BYTES, Result};

fn read_bounds(node: &[u8; NODE_BYTES as usize]) -> Result<[f32; 6]> {
    let mut bounds = [0.0; 6];
    for (dst, slot) in bounds.iter_mut().zip([0, 4, 8, 16, 20, 24]) {
        *dst = f32::from_le_bytes(node[slot..slot + 4].try_into()?);
    }
    if !bounds.iter().all(|v| v.is_finite()) || (0..3).any(|k| bounds[k] > bounds[k + 3]) {
        return Err("invalid ray-query node bounds".into());
    }
    Ok(bounds)
}

pub(super) fn boxes(tree: &[u8], triangles: usize, limit: u32) -> Result<Vec<u8>> {
    let (nodes, rest) = tree.as_chunks::<{ NODE_BYTES as usize }>();
    if !rest.is_empty() || nodes.is_empty() || nodes.len() > triangles || nodes.len() > limit as usize {
        return Err("unsupported RT node count".into());
    }
    // Match the ray-origin guard in rt_leaves.wgsl. Only the provisional
    // hardware boxes expand. Penumbra rechecks the unmodified leaf.
    let extent = read_bounds(&nodes[0])?.iter().fold(1.0_f32, |s, x| s.max(x.abs()));
    let pad = (16.0 * extent) * 8.0e-6;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(nodes.len() * 24)?;
    for node in nodes {
        let mut b = read_bounds(node)?;
        if node[28..32] == [0; 4] {
            b.copy_within(0..3, 3);
        } else {
            for k in 0..3 {
                b[k] -= pad;
                b[k + 3] += pad;
            }
        }
        for x in b {
            if !x.is_finite() {
                return Err("expanded RT bounds overflowed".into());
            }
            bytes.extend_from_slice(&x.to_le_bytes());
        }
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rt_bounds_preserve_indices_and_only_expand_leaves() {
        let mut tree = vec![0_u8; 3 * 32];
        for (i, node) in tree.chunks_exact_mut(32).enumerate() {
            node[12..16].copy_from_slice(&1u32.to_le_bytes());
            node[16..20].copy_from_slice(&(4.0 - i as f32).to_le_bytes());
            node[28..32].copy_from_slice(&(i as u32).to_le_bytes());
        }
        let bytes = boxes(&tree, 5, 3).unwrap();
        assert_eq!(bytes.len(), 72);
        assert_eq!(&bytes[..24], &[0; 24]);
        let word = |i: usize| f32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        for (i, hi) in [(24, 3.0), (48, 2.0)] {
            assert!(word(i) < 0.0 && word(i + 12) > hi && word(i + 12) < hi + 0.001);
            assert!(word(i + 8) < 0.0 && word(i + 20) > 0.0);
        }
        for invalid in [&[][..], &tree[..95], &tree[1..]] {
            assert!(boxes(invalid, 5, 3).is_err());
        }
        assert!(boxes(&tree, 5, 2).is_err());
        assert!(boxes(&tree, 2, 3).is_err());
        for bad in [f32::NAN, f32::INFINITY, -1.0] {
            tree[48..52].copy_from_slice(&bad.to_le_bytes());
            assert!(boxes(&tree, 5, 3).is_err());
        }
    }
}
