//! Opt-in shader specialization. No layout or predicate arithmetic change.
const OPTICAL_START: usize = 8 * 16;
const OPTICAL_END: usize = OPTICAL_START + 16 + 50 * 9 * 16;
const UPPER: usize = OPTICAL_END + 16 + 40 * 16;
const CAMERA_BYTES: usize = UPPER + 16;

// Camera ABI: all optical words, including unused records and shadow masks,
// must be zero. Reject a different ABI, not just a nonzero volume count.
pub(super) fn opaque_camera(camera: &[u8]) -> bool {
    camera.len() == CAMERA_BYTES && camera[OPTICAL_START..OPTICAL_END].iter().all(|&b| b == 0) && camera[UPPER..].iter().all(|&b| b == 0)
}

fn replace_once(source: &str, from: &str, to: &str) -> Option<String> {
    (source.matches(from).count() == 1).then(|| source.replacen(from, to, 1))
}

pub(super) fn opaque_shader(source: &str) -> Option<String> {
    // Specialize only the canonical threaded trace. Preserve the same
    // excluded triangle, exact slab/triangle operations, distance limit,
    // strict closest-hit comparison, any-hit order and material filter.
    let start = "fn trace_filtered(o:vec3<f32>, d:vec3<f32>, end:f32, any:bool, medium:f32, excluded:u32, origin_low:vec3<f32>, only:f32) -> Hit {";
    let end = "fn cosine_direction(";
    let (prefix, rest) = source.split_once(start)?;
    let (old, suffix) = rest.split_once(end)?;
    // Refuse variants with a changed trace body, including a different BVH ABI.
    let canonical = super::threaded_bvh::shader(include_str!("wavefront.wgsl"))?;
    let (_, reference) = canonical.split_once(start)?;
    let (reference, _) = reference.split_once(end)?;
    // Pin the reviewed trace body so a future edit to the canonical WGSL
    // also falls back until the specialization is reviewed again. FNV is
    // a source-change sentinel, not a cryptographic identity.
    let fingerprint = old.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100000001b3));
    if fingerprint != 0xa3f3c5a9a3eb98b0 || old != reference || source.matches(start).count() != 1 {
        return None;
    }
    let body = r#"
    var result=Hit(end,MISS,0u);
    var cursor=0u;
    while cursor<arrayLength(&nodes) {
        let node=nodes[cursor]; cursor+=1u;
        if !box_hit(node,o,d,min(end,result.distance+0.0),false,false) {
            if node.count==0u {cursor=node.start;}
            continue;
        }
        if node.count>0u {
            for(var i=0u;i<node.count;i++) {
                let index=node.start+i;
                let t=triangles[index];
                if only!=0.0 && t.a.w!=only {continue;}
                if index==excluded || (t.color.w<0.0 && medium>0.0) {continue;}
                let dist=triangle_hit(t,o,d,result.distance);
                if dist<result.distance {
                    result=Hit(dist,index,0u);
                    if any {return result;}
                }
            }
        }
    }
    return result;
}
"#;
    Some(format!("{prefix}{start}{body}{end}{suffix}"))
}

// Preserve per-axis division, min/max order, zero-direction checks and
// early exits. No reciprocal approximation, reassociation or vector select.
pub(super) fn unrolled_slabs(source: &str) -> Option<String> {
    const LOOP: &str = r#"    for (var k=0u;k<3u;k++) {
        if d[k] == 0.0 {
            if o[k]<node.lo[k]-pad || o[k]>node.hi[k]+pad { return false; }
        } else {
            let a=(node.lo[k]-pad-o[k])/d[k]; let b=(node.hi[k]+pad-o[k])/d[k];
            near=max(near,min(a,b));far=min(far,max(a,b));
            if far<near { return false; }
        }
    }"#;
    let (_, body) = LOOP.split_once('\n')?;
    let (body, _) = body.rsplit_once('\n')?;
    let expanded = ["x", "y", "z"].map(|axis| body.replace("[k]", &format!(".{axis}"))).join("\n");
    replace_once(source, LOOP, &expanded)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_camera_guard() {
        let mut camera = vec![0; CAMERA_BYTES];
        assert!(opaque_camera(&camera));
        camera[0] = 77;
        camera[OPTICAL_END] = 10;
        assert!(opaque_camera(&camera));
        for offset in OPTICAL_START..OPTICAL_END {
            camera[offset] = 1;
            assert!(!opaque_camera(&camera));
            camera[offset] = 0;
        }
        for offset in UPPER..CAMERA_BYTES {
            camera[offset] = 1;
            assert!(!opaque_camera(&camera));
            camera[offset] = 0;
        }
        assert!(!opaque_camera(&camera[..CAMERA_BYTES - 1]));
    }
    #[test]
    fn exact_shader_markers() {
        let src = include_str!("wavefront.wgsl");
        let threaded = super::super::threaded_bvh::shader(src).unwrap();
        assert!(opaque_shader(src).is_none());
        let candidate = opaque_shader(&threaded).unwrap();
        assert!(candidate.contains("if !box_hit(node,o,d,min(end,result.distance+0.0),false,false)"));
        assert!(opaque_shader(&candidate).is_none());
        assert!(opaque_shader(&threaded.replace("let tie=4.8e-7", "let tie=9.6e-7")).is_none());
        let unrolled = unrolled_slabs(&candidate).unwrap();
        for axis in ["x", "y", "z"] {
            assert!(unrolled.contains(&format!("(node.lo.{axis}-pad-o.{axis})/d.{axis}")));
        }
        assert!(unrolled_slabs(&unrolled).is_none());
        assert!(unrolled_slabs(&format!("{src}{src}")).is_none());
    }
}

// A non-empty optical table with zero mesh slots. The caller also checks
// every glass primitive for the non-positive plane tag before packing.
pub(super) fn analytic_camera(camera: &[u8]) -> bool {
    camera.len() == CAMERA_BYTES && matches!(u32::from_le_bytes(camera[128..132].try_into().unwrap()), 1..=50) && camera[136..140] == [0; 4]
}

pub(super) fn analytic_shader(source: &str) -> Option<String> {
    // Keep analytic boundary tests, contacts, opaque exclusions and the full
    // shading / shadow code. Analytic glass triangles always fail brush.x<=0.
    let src = replace_once(source, "let mesh_scene=camera.optical_meta.z>0u;", "let mesh_scene=false;")?;
    replace_once(&src, "let shell=camera.optical_meta.x>0u && t.glass.w>0.0;", "if t.glass.w>0.0 {continue;}\n                let shell=false;")
}

#[cfg(test)]
#[test]
fn analytic_only() {
    let mut camera = vec![0; CAMERA_BYTES];
    assert!(!analytic_camera(&camera));
    camera[128] = 1;
    assert!(analytic_camera(&camera));
    camera[136] = 1;
    assert!(!analytic_camera(&camera));
    assert!(!analytic_camera(&camera[..140]));
    let src = include_str!("wavefront.wgsl");
    let result = analytic_shader(src).unwrap();
    assert!(result.contains("let hit=glass_boundary("));
    assert!(analytic_shader(&result).is_none());
    assert!(analytic_shader(&format!("{src}{src}")).is_none());
}
