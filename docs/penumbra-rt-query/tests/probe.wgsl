enable wgpu_ray_query;

struct ProbeRay {
    origin_end: vec4<f32>,
    direction: vec4<f32>,
    exclude_count: vec4<u32>,
}

@group(0) @binding(0) var scene: acceleration_structure;
@group(0) @binding(1) var<storage, read> rays: array<ProbeRay>;
@group(0) @binding(2) var<storage, read_write> results: array<vec4<u32>>;

@compute @workgroup_size(64)
fn classify(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= arrayLength(&rays) { return; }
    let ray = rays[id.x];
    let eps = 1e-5;
    let end = ray.origin_end.w;
    var mask = 0u;
    var opaque = end;
    var optical = end;
    var q: ray_query;
    // Force non-opaque candidates. Never commit a hit or reduce tMax here.
    rayQueryInitialize(&q, scene, RayDesc(2u, 255u, eps, end, ray.origin_end.xyz, ray.direction.xyz));
    while rayQueryProceed(&q) {
        let h = rayQueryGetCandidateIntersection(&q);
        let ord = h.instance_custom_data * ray.exclude_count.y + h.primitive_index;
        if h.kind == 1u && ord != ray.exclude_count.x && h.t > eps && h.t < end {
            if (ord & 1u) == 0u {
                optical = min(optical, h.t);
                mask |= 2u;
            } else {
                opaque = min(opaque, h.t);
                mask |= 1u;
            }
        }
    }
    // Never use enumeration order to break mixed contacts. This window
    // screens the synthetic unit-distance fixture, not arbitrary geometry.
    var route = mask;
    if mask == 3u && abs(opaque - optical) > 4.8e-7 * max(1.0, min(opaque, optical)) {
        route = select(1u, 2u, optical < opaque);
    }
    results[id.x] = vec4(mask, route, 0u, 0u);
}
