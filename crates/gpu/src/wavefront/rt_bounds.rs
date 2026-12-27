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

pub(super) fn boxes(tree: &[u8], triangles: usize, limit: u32, mut check: impl FnMut() -> Result<()>) -> Result<Vec<u8>> {
    let (nodes, rest) = tree.as_chunks::<{ NODE_BYTES as usize }>();
    if !rest.is_empty() || nodes.is_empty() || nodes.len() > triangles || nodes.len() > limit as usize {
        return Err("unsupported RT node count".into());
    }
    // Match the ray-origin guard in rt_leaves.wgsl. Only the provisional
    // hardware boxes expand. Penumbra rechecks the unmodified leaf.
    check()?;
    let extent = read_bounds(&nodes[0])?.iter().fold(1.0_f32, |s, x| s.max(x.abs()));
    let pad = (16.0 * extent) * 8.0e-6;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(nodes.len() * 24)?;
    // The shader orders candidates by node index. Verify that leaves in
    // this order partition the packed triangles from left to right, even
    // when the tree came from the layout cache or a refit.
    let mut next = 0;
    for (block, batch) in nodes.chunks(super::rt_host::PACK_BLOCK).enumerate() {
        if block != 0 {
            check()?;
        }
        for node in batch {
            let mut b = read_bounds(node)?;
            let count = u32::from_le_bytes(node[28..32].try_into()?) as usize;
            if count == 0 {
                b.copy_within(0..3, 3);
            } else {
                let start = u32::from_le_bytes(node[12..16].try_into()?) as usize;
                if start != next || count > 4 || count > triangles - next {
                    return Err("unsupported RT leaf range or order".into());
                }
                next += count;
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
    }
    if next != triangles {
        return Err("incomplete RT leaf partition".into());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::super::{build_layout, parallel_layout::tests::fixture};
    use super::*;

    fn boxes(tree: &[u8], triangles: usize, limit: u32) -> Result<Vec<u8>> {
        super::boxes(tree, triangles, limit, || Ok(()))
    }

    fn tree_with_ranges(ranges: &[(u32, u32)]) -> Vec<u8> {
        let mut tree = vec![0_u8; ranges.len() * 32];
        for (node, &(start, count)) in tree.chunks_exact_mut(32).zip(ranges) {
            node[12..16].copy_from_slice(&start.to_le_bytes());
            node[28..32].copy_from_slice(&count.to_le_bytes());
        }
        tree
    }

    #[test]
    fn rt_bounds_accept_median_layouts_and_reject_reversed_leaf_indices() {
        for n in (1..=129).chain([1822, 9796]) {
            let tree = build_layout(&mut fixture(n, 1)).unwrap();
            assert!(boxes(&tree, n, u32::MAX).is_ok(), "triangle count {n}");
        }
        // Nine triangles normally split 4 + 5. Splitting 5 + 4 instead
        // places the right leaf before both left descendants in storage.
        let canonical = tree_with_ranges(&[(1, 0), (0, 4), (3, 0), (4, 2), (6, 3)]);
        let reversed = tree_with_ranges(&[(1, 0), (3, 0), (5, 4), (0, 3), (3, 2)]);
        assert!(boxes(&canonical, 9, 5).is_ok());
        assert!(boxes(&reversed, 9, 5).is_err());
    }

    #[test]
    fn rt_bounds_reject_invalid_leaf_partitions() {
        for start in [0, 1, 3, u32::MAX] {
            let tree = tree_with_ranges(&[(1, 0), (0, 2), (start, 3)]);
            assert!(boxes(&tree, 5, 3).is_err(), "second leaf starts at {start}");
        }
        let tree = tree_with_ranges(&[(1, 0), (0, 2), (2, 3)]);
        assert!(boxes(&tree, 4, 3).is_err());
        assert!(boxes(&tree, 6, 3).is_err());
        assert!(boxes(&tree_with_ranges(&[(0, 5)]), 5, 1).is_err());
    }

    #[test]
    fn rt_bounds_preserve_indices_and_only_expand_leaves() {
        let mut tree = tree_with_ranges(&[(1, 0), (0, 2), (2, 3)]);
        for (i, node) in tree.chunks_exact_mut(32).enumerate() {
            node[16..20].copy_from_slice(&(4.0 - i as f32).to_le_bytes());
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
