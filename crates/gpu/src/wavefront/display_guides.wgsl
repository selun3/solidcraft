// One pinhole sample in the same camera window and BVH as the beauty.
// Six vec4s match the shared a-trous input. The second endpoint stays
// zero for opaque materials. A separate flag reports traversal failures.
@group(0) @binding(8) var<storage,read_write> display_guides: array<vec4<f32>>;
@group(0) @binding(9) var<storage,read_write> guide_error: atomic<u32>;
@compute @workgroup_size(64)
fn display_primary(@builtin(global_invocation_id) id: vec3<u32>) {
    let i=id.x;
    if i>=camera.dims.x*camera.dims.y {return;}
    let base=i*6u;
    let xy=vec2(i%camera.dims.x,i/camera.dims.x)+camera.film_window.zw;
    let uv=(vec2<f32>(xy)+0.5)/vec2<f32>(camera.film_window.xy);
    let offset=camera.right.xyz*(2.0*uv.x-1.0)+camera.up.xyz*(1.0-2.0*uv.y);
    var o=camera.eye.xyz+offset;
    var d=-camera.back.xyz;
    if camera.eye.w>0.0 {o=camera.eye.xyz; d=normalize(offset-camera.back.xyz);}
    let h=trace(o,d,FAR,false,0.0,MISS,vec3(0.0));
    if h.error!=0u {atomicStore(&guide_error,1u); return;}
    if h.index==MISS || h.index>=GLASS_SIDE_BASE {return;}
    let t=triangles[h.index];
    let g=normalize(cross(t.b.xyz-t.a.xyz,t.c.xyz-t.a.xyz));
    let p=o+d*h.distance-camera.eye.xyz;
    let z=dot(p,-camera.back.xyz);
    if !(z>0.0 && dot(g,g)>0.99 && t.a.w>0.0) {atomicStore(&guide_error,1u); return;}
    let pixel_size=2.0*length(camera.up.xyz)/f32(camera.film_window.y);
    display_guides[base]=vec4(t.color.xyz,t.a.w);
    display_guides[base+1u]=vec4(g,z);
    display_guides[base+2u]=vec4(p,pixel_size*select(1.0,z,camera.eye.w>0.0));
}
