//! Experimental canonical-order stackless BVH. No additional GPU binding.
//! In preorder (right before left), an internal node's start is its
//! exclusive subtree end. Leaves retain their original primitive interval.
const STRIDE: usize = 32;
const MAX_TREE_BYTES: usize = 64 << 20;

// The caller charges the extra output allocation in the job's admission.
// The old tree remains valid until a complete conversion succeeds.
pub(super) fn reserve_bytes(triangles: u64) -> u64 {
    triangles.saturating_mul(2 * STRIDE as u64).min(MAX_TREE_BYTES as u64)
}

fn word(node: &[u8; STRIDE], offset: usize) -> u32 {
    u32::from_le_bytes(node[offset..offset + 4].try_into().expect("fixed node word"))
}
#[cfg(test)]
fn set_start(node: &mut [u8; STRIDE], start: u32) {
    node[12..16].copy_from_slice(&start.to_le_bytes());
}

pub(super) fn convert(tree: &[u8], triangles: usize) -> Option<Vec<u8>> {
    if tree.is_empty() || tree.len() > MAX_TREE_BYTES || triangles == 0 || !tree.len().is_multiple_of(STRIDE) {
        return None;
    }
    let (nodes, _) = tree.as_chunks::<STRIDE>();
    let mut result = Vec::new();
    result.try_reserve_exact(tree.len()).ok()?;
    let mut expected_end = triangles;
    fn visit(nodes: &[[u8; STRIDE]], output: &mut Vec<u8>, at: usize, depth: usize, expected_end: &mut usize) -> Option<()> {
        // Original stack has 32 slots. Preserve its valid depth envelope.
        if depth >= 32 || output.len() / STRIDE >= nodes.len() {
            return None;
        }
        let node = *nodes.get(at)?;
        let start = word(&node, 12) as usize;
        let count = word(&node, 28) as usize;
        let offset = output.len();
        output.extend_from_slice(&node);
        if count == 0 {
            if start <= at || start.checked_add(1)? >= nodes.len() {
                return None;
            }
            // Canonical stack pushes left then right, hence visits right first.
            visit(nodes, output, start + 1, depth + 1, expected_end)?;
            visit(nodes, output, start, depth + 1, expected_end)?;
            let escape = u32::try_from(output.len() / STRIDE).ok()?;
            output[offset + 12..offset + 16].copy_from_slice(&escape.to_le_bytes());
        } else {
            // Generated median leaves partition the original packed primitives.
            // Requiring the reverse contiguous partition also rejects shared
            // subtrees, duplicate leaves, gaps, and invalid leaf intervals.
            if count > 4 || start.checked_add(count)? != *expected_end {
                return None;
            }
            *expected_end = start;
        }
        Some(())
    }
    visit(nodes, &mut result, 0, 0, &mut expected_end)?;
    (result.len() == tree.len() && expected_end == 0).then_some(result)
}

// Only replace exact current-source markers. Future composed shader variants
// that modify this walk fail closed instead of pairing mismatched node ABI.
pub(super) fn shader(source: &str) -> Option<String> {
    let replacements = [
        (
            "    var stack: array<u32,32>; var count=1u;stack[0]=0u;\n    while count>0u {\n        count--; let node=nodes[stack[count]];",
            "    var cursor=0u;\n    while cursor<arrayLength(&nodes) {\n        let node=nodes[cursor]; cursor+=1u;",
        ),
        (
            "        if !box_hit(node,o,d,min(end,result.distance+pad),near_shell,mesh_scene) {continue;}",
            "        if !box_hit(node,o,d,min(end,result.distance+pad),near_shell,mesh_scene) {\n            if node.count==0u {cursor=node.start;}\n            continue;\n        }",
        ),
        (
            "        } else {\n            if count+2u>32u {return Hit(FAR,MISS,1u);}\n            stack[count]=node.start;stack[count+1u]=node.start+1u;count+=2u;\n        }",
            "        }",
        ),
        (
            r"    var stack:array<u32,32>; var count=1u;stack[0]=0u;
    while count>0u {
        count--;let node=nodes[stack[count]];
        if !box_hit(node,o,d,end,true,true){continue;}
        if node.count==0u {
            if count+2u>32u{return Hit(end,MISS,1u);}
            stack[count]=node.start;stack[count+1u]=node.start+1u;count+=2u;
            continue;
        }",
            r"    var cursor=0u;
    while cursor<arrayLength(&nodes) {
        let node=nodes[cursor]; cursor+=1u;
        if !box_hit(node,o,d,end,true,true) {
            if node.count==0u {cursor=node.start;}
            continue;
        }
        if node.count==0u {continue;}",
        ),
    ];
    let mut result = source.to_owned();
    for (from, to) in replacements {
        if result.matches(from).count() != 1 {
            return None;
        }
        result = result.replacen(from, to, 1);
    }
    // A new unconverted walker cannot safely read the threaded node ABI.
    (result.matches("nodes[").count() == 2 && result.matches("nodes[cursor]").count() == 2).then_some(result)
}

#[cfg(test)]
mod tests {
    use super::super::{build_layout, parallel_layout::tests::fixture};
    use super::*;

    fn walk(tree: &[u8], threaded: bool, seed: u32) -> Vec<(u32, u32)> {
        let (nodes, _) = tree.as_chunks::<STRIDE>();
        let mut stack = vec![0usize];
        let mut cursor = 0usize;
        let mut result = Vec::new();
        // The same node-bound predicate in both orders, independent of start.
        // Changes with current accepted leaf count to model progressive pruning.
        let hit = |node: &[u8; STRIDE], count: usize| {
            let hash = word(node, 0).rotate_left(7) ^ word(node, 16) ^ seed ^ count as u32;
            hash % 5 != 0
        };
        loop {
            let at = if threaded {
                if cursor >= nodes.len() {
                    break;
                }
                let at = cursor;
                cursor += 1;
                at
            } else {
                let Some(at) = stack.pop() else { break };
                at
            };
            let node = &nodes[at];
            let start = word(node, 12);
            let count = word(node, 28);
            if !hit(node, result.len()) {
                if threaded && count == 0 {
                    cursor = start as usize;
                }
                continue;
            }
            if count > 0 {
                result.push((start, count));
            } else if !threaded {
                stack.push(start as usize);
                stack.push(start as usize + 1);
            }
        }
        result
    }

    #[test]
    fn exact_actual_builder_order_and_pruning() {
        for n in (1..=129).chain([257, 1023, 8193, 66_048]) {
            for mode in 0..4 {
                let mut triangles = fixture(n, mode);
                let tree = build_layout(&mut triangles).unwrap();
                let converted = convert(&tree, n).unwrap();
                assert_eq!(converted.len(), tree.len());
                for seed in 0..16 {
                    assert_eq!(walk(&tree, false, seed), walk(&converted, true, seed), "{n}/{mode}/{seed}");
                }
            }
        }
    }

    #[test]
    fn malformed_tree_falls_back() {
        let mut triangles = fixture(13, 0);
        let tree = build_layout(&mut triangles).unwrap();
        assert!(convert(&tree, 12).is_none());
        assert!(convert(&tree[..tree.len() - 1], 13).is_none());
        assert!(convert(&[], 13).is_none());
        assert!(convert(&tree, 0).is_none());
        let mut invalid = tree.clone();
        let (nodes, _) = invalid.as_chunks_mut::<STRIDE>();
        set_start(&mut nodes[0], 0);
        assert!(convert(&invalid, 13).is_none());
        let mut invalid = tree.clone();
        let (nodes, _) = invalid.as_chunks_mut::<STRIDE>();
        set_start(&mut nodes[0], u32::MAX);
        assert!(convert(&invalid, 13).is_none());
    }

    #[test]
    fn actual_shader_markers_are_unique() {
        let src = include_str!("wavefront.wgsl");
        let rewritten = shader(src).unwrap();
        assert!(!rewritten.contains("stack[count]"));
        assert!(rewritten.contains("cursor=node.start"));
        assert!(shader(&rewritten).is_none());
        assert!(shader(&format!("{src}{src}")).is_none());
    }
}
