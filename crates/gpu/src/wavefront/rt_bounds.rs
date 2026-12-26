//! Perfect median trees need only one hardware box per leaf. Other
//! layouts retain direct node indices and collapse inner boxes to points.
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

// build_node reserves a sibling pair at each inner node in preorder.
// For leaf pair p, the parent is at depth d. Each right turn skips a
// complete subtree with 2^k - 1 inner nodes. Summing over the set bits
// of p gives 2*p - popcount(p). Verify every index before using the
// inverse map in rt_leaves.wgsl, including cached and refitted layouts.
fn leaf_node(rank: usize, parent_depth: usize) -> usize {
    let pair = rank / 2;
    let parent = parent_depth + 2 * pair - pair.count_ones() as usize;
    1 + 2 * parent + (rank & 1)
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
    // A node count of 2^k - 1 is necessary but not sufficient.
    // The entire node array is bound at its exact packed length. The
    // shader uses the same predicate on arrayLength(&nodes).
    let compact = nodes.len() > 1 && (nodes.len() + 1).is_power_of_two();
    let expected = if compact { nodes.len().div_ceil(2) } else { nodes.len() };
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(expected * 24)?;
    let mut rank = 0;
    // Keep checking the complete left-to-right triangle partition.
    let mut next = 0;
    for (index, node) in nodes.iter().enumerate() {
        let mut b = read_bounds(node)?;
        let count = u32::from_le_bytes(node[28..32].try_into()?) as usize;
        if count == 0 {
            if compact {
                continue;
            }
            b.copy_within(0..3, 3);
        } else {
            let start = u32::from_le_bytes(node[12..16].try_into()?) as usize;
            if start != next || count > 4 || count > triangles - next {
                return Err("unsupported RT leaf range or order".into());
            }
            if compact {
                let depth = nodes.len().count_ones() as usize - 2;
                if rank >= expected || leaf_node(rank, depth) != index {
                    return Err("unsupported RT leaf placement".into());
                }
                rank += 1;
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
    if next != triangles || (compact && rank != expected) {
        return Err("incomplete RT leaf partition".into());
    }
    if std::env::var_os("PENUMBRA_BENCH_DIAGNOSTICS").is_some() {
        eprintln!("PERF_ROUTE,leaf_boxes,nodes={},boxes={expected}", nodes.len());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::super::{build_layout, parallel_layout::tests::fixture};
    use super::*;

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
    fn rt_compact_leaf_indices_match_sibling_allocation_at_each_depth() {
        for depth in 1..=16 {
            let leaves = 1 << depth;
            let n = 3 * leaves;
            let tree = build_layout(&mut fixture(n, 1)).unwrap();
            let payload = boxes(&tree, n, u32::MAX).unwrap();
            assert_eq!(payload.len(), leaves * 24);
            for rank in 0..leaves {
                let index = leaf_node(rank, depth - 1);
                let node = &tree[index * 32..][..32];
                assert_eq!(node[12..16], (rank as u32 * 3).to_le_bytes());
                assert_eq!(node[28..32], 3_u32.to_le_bytes());
            }
        }
    }

    #[test]
    fn rt_compact_leaf_indices_refuse_invalid_shapes_and_preserve_irregular_layouts() {
        let wrong = tree_with_ranges(&[(1, 0), (0, 2), (3, 0), (2, 2), (5, 0), (4, 2), (6, 2)]);
        assert!(boxes(&wrong, 8, 7).is_err());
        let irregular = tree_with_ranges(&[(1, 0), (0, 4), (3, 0), (4, 2), (6, 3)]);
        let payload = boxes(&irregular, 9, 5).unwrap();
        assert_eq!(payload.len(), 5 * 24);
        assert_eq!(&payload[..24], &[0; 24]);
        assert_eq!(&payload[48..72], &[0; 24]);
    }

    #[test]
    fn rt_bounds_only_expand_leaves() {
        let mut tree = tree_with_ranges(&[(1, 0), (0, 2), (2, 3)]);
        for (i, node) in tree.chunks_exact_mut(32).enumerate() {
            node[16..20].copy_from_slice(&(4.0 - i as f32).to_le_bytes());
        }
        let bytes = boxes(&tree, 5, 3).unwrap();
        assert_eq!(bytes.len(), 48);
        let word = |i: usize| f32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        for (i, hi) in [(0, 3.0), (24, 2.0)] {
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
