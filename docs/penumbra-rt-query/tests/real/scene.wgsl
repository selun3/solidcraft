enable wgpu_ray_query;

struct Segment {
    origin_end: vec4<f32>,
    direction_start: vec4<f32>,
    excluded: vec4<u32>,
}

@group(0) @binding(0) var scene: acceleration_structure;
@group(0) @binding(1) var<storage, read> rays: array<Segment>;
@group(0) @binding(2) var<storage, read_write> results: array<vec4<u32>>;

@compute @workgroup_size(64)
fn classify(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= arrayLength(&rays) { return; }
    let ray = rays[id.x];
    let start = ray.direction_start.w;
    let end = ray.origin_end.w;
    var best = 0xffffffffu;
    var distance = end;
    var count = 0u;
    var q: ray_query;
    // Force non-opaque candidates. An opaque commit could prematurely
    // terminate at the excluded source. Count the complete segment instead.
    rayQueryInitialize(&q, scene, RayDesc(2u, 255u, start, end, ray.origin_end.xyz, ray.direction_start.xyz));
    while rayQueryProceed(&q) {
        let h = rayQueryGetCandidateIntersection(&q);
        if h.kind == 1u && h.primitive_index != ray.excluded.x && h.t > start && h.t < end {
            count += 1u;
            // Identical distances have a deterministic ID for this geometric
            // benchmark. A renderer would still have to resolve ownership.
            if h.t < distance || (h.t == distance && h.primitive_index < best) {
                best = h.primitive_index;
                distance = h.t;
            }
        }
    }
    results[id.x] = vec4(best, bitcast<u32>(distance), count, id.x + 1u);
}
