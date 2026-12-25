//! Compose the experimental ray-query variant after lighting and recovery.
//! The existing trace_filtered remains the authority for ambiguous hits.
const DISPATCH: &str = "    return trace_filtered(o,d,end,any,medium,excluded,origin_low,0.0);";

pub(super) fn compose(source: &str, binding: u32) -> Option<String> {
    if !(8..=10).contains(&binding) || source.matches(DISPATCH).count() != 1 || source.contains("wgpu_ray_query") {
        return None;
    }
    let body = source.replacen(
        DISPATCH,
        "    let candidate=rt_candidate(o,d,end,medium,excluded,origin_low);
    if candidate.error==0u {return candidate;}
    return trace_filtered(o,d,end,any,medium,excluded,origin_low,0.0);",
        1,
    );
    let query = include_str!("rt_query.wgsl");
    Some(format!("enable wgpu_ray_query;\n{body}\n@group(0) @binding({binding}) var rt_scene: acceleration_structure;\n{query}"))
}

// Replace only the initial stack. All hit tests, exclusions, tie breaks
// and closest-hit pruning stay in the original shader.
pub(super) fn compose_leaves(source: &str, binding: u32) -> Option<String> {
    const STACK: &str = "    var stack: array<u32,32>; var count=1u;stack[0]=0u;";
    if !(8..=10).contains(&binding) || source.matches(STACK).count() != 1 || source.contains("wgpu_ray_query") {
        return None;
    }
    let body = source.replacen(
        STACK,
        "    var stack: array<u32,32>;
    var count=rt_leaf_stack(o,d,end,&stack);
    if count==MISS {count=1u;stack[0]=0u;}",
        1,
    );
    let query = include_str!("rt_leaves.wgsl");
    Some(format!("enable wgpu_ray_query;\n{body}\n@group(0) @binding({binding}) var rt_scene: acceleration_structure;\n{query}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rt_requires_one_canonical_dispatch_and_one_new_binding() {
        for compose in [compose, compose_leaves] {
            let base = super::super::SHADER;
            assert!(compose("", 8).is_none());
            assert!(compose(&[base, base].concat(), 8).is_none());
            assert!(compose(base, 7).is_none());
            assert!(compose(base, 11).is_none());
            for binding in 8..=10 {
                let code = compose(base, binding).unwrap();
                assert!(compose(&code, binding).is_none());
                assert!(code.contains(&format!("@binding({binding}) var rt_scene:")));
                let source = [code.as_str(), "\n", super::super::aging_program().unwrap(), include_str!("aging_wavefront.wgsl")].concat();
                let module = naga::front::wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
                naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&module).unwrap();
            }
        }
    }
}
