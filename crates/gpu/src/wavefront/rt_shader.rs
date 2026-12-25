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

// Keep trace_filtered intact for filtered segments and ambiguous proposals.
pub(super) fn compose_leaves(source: &str, binding: u32) -> Option<String> {
    if !(8..=10).contains(&binding) || source.matches(DISPATCH).count() != 1 || source.contains("wgpu_ray_query") {
        return None;
    }
    let body = source.replacen(
        DISPATCH,
        "    if medium==0.0 && all(origin_low==vec3(0.0)) && (excluded==MISS || excluded<arrayLength(&triangles)) {
        let candidate=rt_opaque(o,d,end,any,excluded);
        if candidate.error==0u {return candidate;}
    }
    return trace_filtered(o,d,end,any,medium,excluded,origin_low,0.0);",
        1,
    );
    let query = include_str!("rt_leaves.wgsl");
    Some(format!("enable wgpu_ray_query;\n{body}\n@group(0) @binding({binding}) var rt_scene: acceleration_structure;\n{query}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rt_streaming_leaves_keep_ambiguous_and_filtered_segments_on_the_original_walk() {
        let base = super::super::SHADER;
        let code = compose_leaves(base, 8).unwrap();
        let (_, gate) =
            code.split_once("if medium==0.0 && all(origin_low==vec3(0.0)) && (excluded==MISS || excluded<arrayLength(&triangles)) {").unwrap();
        let (proposal, rest) = gate.split_once(DISPATCH).unwrap();
        assert!(proposal.contains("if candidate.error==0u {return candidate;}"));
        let original = base.split_once(DISPATCH).unwrap().1;
        assert!(rest.starts_with(original));
        assert!(compose_leaves(&base.replace(DISPATCH, ""), 8).is_none());
        assert!(!compose(base, 8).unwrap().contains("rt_opaque("));
    }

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
