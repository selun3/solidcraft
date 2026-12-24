enable wgpu_ray_query;

struct Witness {
    origin_end: vec4<f32>,
    direction: vec4<f32>,
    ids: vec4<u32>,
}

@group(0) @binding(0) var scene: acceleration_structure;
@group(0) @binding(1) var<storage, read> rays: array<Witness>;
@group(0) @binding(2) var<storage, read_write> results: array<vec4<u32>>;

@compute @workgroup_size(64)
fn classify(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= arrayLength(&rays) { return; }
    let ray = rays[id.x];
    var mask = 0u;
    var a = ray.origin_end.w;
    var b = ray.origin_end.w;
    var q: ray_query;
    // Query the entire captured mesh, not a BLAS made of just the two faces.
    // No commit: other geometry must not hide a member of this local pair.
    rayQueryInitialize(&q, scene, RayDesc(2u, 255u, 0.0, ray.origin_end.w, ray.origin_end.xyz, ray.direction.xyz));
    while rayQueryProceed(&q) {
        let h = rayQueryGetCandidateIntersection(&q);
        if h.kind == 1u && h.t > 0.0 && h.t < ray.origin_end.w {
            if h.primitive_index == ray.ids.x {
                mask |= 1u;
                a = min(a, h.t);
            }
            if h.primitive_index == ray.ids.y {
                mask |= 2u;
                b = min(b, h.t);
            }
        }
    }
    results[id.x] = vec4(mask, bitcast<u32>(a), bitcast<u32>(b), id.x + 1u);
}
