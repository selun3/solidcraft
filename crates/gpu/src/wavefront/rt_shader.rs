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

// Leaf queries can still run on recovery sheets. Only remove the
// transmission branch when the compiled switch is false AND both
// shadow masks are zero. The run must recheck opaque_camera on reset.
pub(super) fn opaque_leaf_shadow(source: &mut String, camera: &[u8]) -> bool {
    const BRANCH: &str = "    if RECOVERY_SHEETS || (camera.optical_meta.w|camera.optical_upper.x)!=0u {
        let visibility=straight_shadow_visibility(ray.o.xyz,ray.shadow_segment.xyz,ray.shadow_segment.w,ray.state.y);
        ray.state.w|=visibility.error;
        ray.value=vec4(ray.value.xyz+ray.shadow.xyz*visibility.transmission,ray.value.w);
    } else {";
    if !super::traversal_specialization::opaque_camera(camera)
        || !source.lines().any(|line| line == "const RECOVERY_SHEETS: bool = false;")
        || !source.contains("fn rt_opaque(")
    {
        return false;
    }
    let mut matches = source.match_indices(BRANCH);
    let Some((start, _)) = matches.next() else { return false };
    if matches.next().is_some() {
        return false;
    }
    source.replace_range(start..start + BRANCH.len(), "    {");
    true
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
    fn rt_opaque_leaf_shadow_preserves_binary_visibility_and_rejects_uncertain_inputs() {
        let base = super::super::SHADER;
        let original = compose_leaves(base, 8).unwrap();
        let module = validate(&original);
        assert!(shadow_calls(&module, "straight_shadow_visibility"));
        let (members, bytes) = module
            .types
            .iter()
            .find_map(|(_, ty)| match &ty.inner {
                naga::TypeInner::Struct { members, span } if ty.name.as_deref() == Some("Camera") => Some((members, *span)),
                _ => None,
            })
            .unwrap();
        let offset = |name| members.iter().find(|m| m.name.as_deref() == Some(name)).unwrap().offset as usize;
        let meta = offset("optical_meta");
        let upper = offset("optical_upper");
        let mut camera = vec![0u8; bytes as usize];
        let recovery = original.replace("const RECOVERY_SHEETS: bool = false;", "const RECOVERY_SHEETS: bool = true;");
        let changed = original.replace("camera.optical_upper.x)!=0u", "camera.optical_upper.y)!=0u");
        for mut source in [recovery, changed, original.repeat(2), compose(base, 8).unwrap()] {
            let before = source.clone();
            assert!(!opaque_leaf_shadow(&mut source, &camera));
            assert_eq!(source, before);
        }
        let mut source = original.clone();
        assert!(!opaque_leaf_shadow(&mut source, &camera[..camera.len() - 1]));
        for offset in [meta, meta + 8, meta + 12, meta + 15, upper, upper + 3] {
            camera[offset] = 1;
            assert!(!opaque_leaf_shadow(&mut source, &camera));
            assert_eq!(source, original);
            camera[offset] = 0;
        }
        // Tile origin is allowed to change. The two shadow masks cannot.
        camera[offset("film_window") + 8] = 1;
        let binary = "let h=trace(ray.o.xyz,ray.shadow_segment.xyz,ray.shadow_segment.w,true";
        for binding in 8..=10 {
            let mut source = compose_leaves(base, binding).unwrap();
            let suffix = source.split_once(binary).unwrap().1.to_owned();
            assert!(opaque_leaf_shadow(&mut source, &camera));
            assert_eq!(source.split_once(binary).unwrap().1, suffix);
            assert!(!source.contains("let visibility=straight_shadow_visibility("));
            assert!(!opaque_leaf_shadow(&mut source, &camera));
            let module = validate(&source);
            assert!(!shadow_calls(&module, "straight_shadow_visibility"));
            assert!(shadow_calls(&module, "trace"));
        }
    }

    fn shadow_calls(module: &naga::Module, name: &str) -> bool {
        let shadow = module.entry_points.iter().find(|entry| entry.name == "shadow").unwrap();
        shadow
            .function
            .expressions
            .iter()
            .any(|(_, expr)| matches!(expr, naga::Expression::CallResult(f) if module.functions[*f].name.as_deref() == Some(name)))
    }

    fn validate(code: &str) -> naga::Module {
        let source = [code, "\n", super::super::aging_program().unwrap(), include_str!("aging_wavefront.wgsl")].concat();
        let module = naga::front::wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&module).unwrap();
        module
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
                validate(&code);
            }
        }
    }
}
