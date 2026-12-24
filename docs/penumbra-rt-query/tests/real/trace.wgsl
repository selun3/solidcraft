
// Invoke the actual production trace. Keep the queue indirection and
// capture its return before crossing recovery, scattering or shading.
@group(0) @binding(10) var<storage, read_write> trace_results: array<vec4<u32>>;
@compute @workgroup_size(64)
fn capture_trace(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x>=atomicLoad(&incoming.size){return;}
    let i=incoming.ids[id.x]; var ray=rays[i];
    let low=select(vec3(0.0),ray.shadow_segment.xyz,ray.shadow_segment.w<0.0);
    var h=trace(ray.o.xyz,ray.d.xyz,FAR,false,ray.medium.w,ray.state.y,low);
    trace_results[id.x]=vec4(bitcast<u32>(h.distance),h.index,h.error,id.x+1u);
}
