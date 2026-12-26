//! Optional replacement for the four-byte copy clear before each bounce.
//! Direct intersection always has invocation zero, even for an empty queue.
//! Its outgoing buffer is distinct from incoming, and only the following
//! shade pass appends work. Keep the two passes and their storage dependency.
const ENTRY: &str = "fn intersect(@builtin(global_invocation_id) id: vec3<u32>) {\n";
const EARLY_OUT: &str = "    if id.x>=atomicLoad(&incoming.size){return;}";
const RESET: &str = "    if id.x==0u {atomicStore(&outgoing.size,0u);}\n";

pub(super) fn shader(source: &str, pixels: u32, sparse: bool, adaptive: bool) -> Option<String> {
    if pixels == 0 || sparse || adaptive || source.matches(ENTRY).count() != 1 {
        return None;
    }
    let (_, body) = source.split_once(ENTRY)?;
    let (intersection, _) = body.split_once("fn shell_dp_sum(")?;
    if !intersection.starts_with(EARLY_OUT)
        || intersection.contains("outgoing")
        || !source.contains("struct Queue { size: atomic<u32>, ids: array<u32> };")
        || !source.contains("@binding(5) var<storage, read_write> outgoing: Queue;")
    {
        return None;
    }
    Some(source.replacen(ENTRY, &format!("{ENTRY}{RESET}"), 1))
}

#[cfg(test)]
mod tests {
    use super::super::{SHADER, aging_program, rt_shader};
    use super::*;

    #[test]
    fn intersect_reset_requires_a_nonempty_direct_dispatch_and_known_queue() {
        for (pixels, sparse, adaptive) in [(0, false, false), (1, true, false), (63, false, true)] {
            assert!(shader(SHADER, pixels, sparse, adaptive).is_none());
        }
        for changed in [
            [SHADER, SHADER].concat(),
            SHADER.replace(EARLY_OUT, "    return;"),
            SHADER.replace("fn shell_dp_sum(", "fn changed("),
            SHADER.replace("size: atomic<u32>", "size: u32"),
            SHADER.replace("@binding(5)", "@binding(7)"),
            SHADER.replacen(ENTRY, &format!("{ENTRY}{EARLY_OUT}\n{RESET}"), 1),
        ] {
            assert!(shader(&changed, 64, false, false).is_none());
        }
        let direct = shader(SHADER, 1, false, false).unwrap();
        assert_eq!(direct.matches(RESET).count(), 1);
        assert!(direct.contains(&format!("{ENTRY}{RESET}{EARLY_OUT}")));
        assert_eq!(direct.replace(RESET, ""), SHADER);
        assert!(shader(&direct, 65, false, false).is_none());
    }

    #[test]
    fn intersect_reset_validates_for_ordinary_and_both_query_paths() {
        let direct = shader(SHADER, 65, false, false).unwrap();
        let leaves = rt_shader::compose_leaves(&direct, 8).unwrap();
        let fixed = rt_shader::fixed_leaf_meta(&leaves).unwrap();
        let triangles = rt_shader::compose(&direct, 8).unwrap();
        for code in [direct, leaves, fixed, triangles] {
            assert!(code.contains(&format!("{ENTRY}{RESET}{EARLY_OUT}")));
            let source = [code.as_str(), "\n", aging_program().unwrap(), include_str!("../aging_wavefront.wgsl")].concat();
            let module = naga::front::wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
            naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&module).unwrap();
        }
    }
}
