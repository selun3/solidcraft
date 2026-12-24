// Penumbra Final distance predicates with the original Camera uniform.
struct OpticalVolume {
    optics: vec4<f32>, // band IORs at C, d, F and GGX roughness squared
    lo: vec4<f32>, // aligned minimum and capture-local occurrence
    hi: vec4<f32>, // w selects certified prism
    attenuation_ior: vec4<f32>, // per-mm RGB extinction and scalar IOR
    planes: array<vec4<f32>, 5>, // outward unit normal and local plane offset
};
struct Camera {
    eye: vec4<f32>, right: vec4<f32>, up: vec4<f32>, back: vec4<f32>,
    sun: vec4<f32>, sun_rgb: vec4<f32>, environment: vec4<f32>,
    dims: vec4<u32>, // width, height, seed, ordinal
    optical_meta: vec4<u32>, // count, dispersion, number of mesh shells, low straight-shadow slot mask
    optical: array<OpticalVolume, 50>,
    film_window: vec4<u32>, // full sampled width/height, tile x/y
    aging: array<vec4<f32>,40>,
    optical_upper: vec4<u32>, // high shadow slots, placement, nesting, extra directional count
    extra_suns: array<vec4<f32>,14>, // direction and RGB pairs
    solar_disk: vec4<f32>, // solid angle and 1-cos(radius), evaluated in f64

};
struct Triangle {
    a: vec4<f32>, b: vec4<f32>, c: vec4<f32>,
    color: vec4<f32>, // w is emitted radiance multiplier
    brush: vec4<f32>, // positive w: direction, negative w: turned center; abs(w) is cross roughness squared
    na: vec4<f32>, nb: vec4<f32>, nc: vec4<f32>, // authored opaque corners; na.w holds dielectric F0, nb.w passive-stage, nc.w certified receiver-front
    glass: vec4<f32>, // w>0: closed medium; w<0: recovery sheet (optical depth, -IOR); w=0: opaque coat
};

@group(0) @binding(3) var<storage, read> original: array<Triangle>;
@group(0) @binding(4) var<storage, read> paths: array<vec4<f32>>;
@group(0) @binding(5) var<uniform> camera: Camera;
const EPS: f32 = 1e-5;
fn triangle_hit(t: Triangle,o: vec3<f32>,d: vec3<f32>,end: f32) -> f32 {
    let a=t.b.xyz-t.a.xyz;let b=t.c.xyz-t.a.xyz;
    let p=cross(d,b); let det=dot(a,p);
    if abs(det)<1e-12 {return end;}
    let v=o-t.a.xyz;let u=dot(v,p)/det;
    if u<0.0 || u>1.0 {return end;}
    let q=cross(v,a);let w=dot(d,q)/det;
    if w<0.0 || u+w>1.0 {return end;}
    let dist=dot(b,q)/det;
    return select(end,dist,dist>EPS && dist<end);
}
fn shell_triangle_hit(t:Triangle,o:vec3<f32>,d:vec3<f32>,end:f32,near_shell:bool,inside:bool,origin_low:vec3<f32>,volume_origin:bool)->f32 {
    if volume_origin {
        // A certified interior collision has no producing primitive to
        // exclude. Permit the near exit, not a coincident or inward hit.
        let orientation=dot(cross(t.b.xyz-t.a.xyz,t.c.xyz-t.a.xyz),d);
        if orientation<=0.0 {return end;}
        let distance=shell_precise_triangle_distance(t,o,d,origin_low,end);
        return select(end,distance,distance>0.0 && distance<end);
    }
    let xy=select(0u,1u,abs(d.y)>abs(d.x));
    let kz=select(xy,2u,abs(d.z)>abs(d[xy]));
    let kx=(kz+1u)%3u;
    let ky=(kx+1u)%3u;
    let sx=d[kx]/d[kz]; let sy=d[ky]/d[kz];
    let a=t.a.xyz-o; let b=t.b.xyz-o; let c=t.c.xyz-o;
    let ax=a[kx]-sx*a[kz]; let ay=a[ky]-sy*a[kz];
    let bx=b[kx]-sx*b[kz]; let by=b[ky]-sy*b[kz];
    let cx=c[kx]-sx*c[kz]; let cy=c[ky]-sy*c[kz];
    let u=bx*cy-by*cx; let v=cx*ay-cy*ax; let w=ax*by-ay*bx;
    let det=u+v+w;
    let edge_scale=max(abs(u),max(abs(v),abs(w)));
    let edge_margin=min(abs(u),min(abs(v),abs(w)));
    let carried=any(origin_low!=vec3(0.0));
    var dist=end;
    if camera.optical_upper.y!=0u {
        // The projected terms subtract two distant O(scene) terms. The edge
        // uncertainty is absolute in the centered coordinates, not only a
        // relative fraction of the small projected cross products.
        let world=max(max(abs(t.a.xyz),max(abs(t.b.xyz),abs(t.c.xyz))),abs(o));
        let magnitude=max(1.0,max(world.x,max(world.y,world.z)));
        let projection_error=9.6e-7*magnitude;
        let projected=max(max(abs(ax),abs(ay)),max(max(abs(bx),abs(by)),max(abs(cx),abs(cy))));
        let edge_error=4.0*projection_error*(projected+projection_error)+8.0e-6*edge_scale;
        // Reject only when opposite projected edge signs survive the
        // origin residual and the existing projection error envelope.
        if carried {
            let radius=max(abs(origin_low.x),max(abs(origin_low.y),abs(origin_low.z)));
            let err=projection_error+2.0*radius;
            let margin=4.0*err*(projected+err)+8.0e-6*edge_scale;
            if min(u,min(v,w)) < -margin && max(u,max(v,w)) > margin {return end;}
        }
        let use_compensated=carried || det==0.0 || edge_margin<=edge_error;
        dist=end;
        if use_compensated {
            dist=shell_precise_triangle_distance(t,o,d,origin_low,end);
        } else {
            if min(u,min(v,w))<0.0 && max(u,max(v,w))>0.0 {return end;}
            dist=(u*a[kz]+v*b[kz]+w*c[kz])/(det*d[kz]);
        }
    } else {
        if det==0.0 && !carried {return end;}
        if !carried {
            if edge_margin<=8.0e-6*edge_scale {
                if shell_precise_triangle_distance(t,o,d,vec3(0.0),end)>=end {return end;}
            } else if min(u,min(v,w))<0.0 && max(u,max(v,w))>0.0 {return end;}
        }
        if carried {dist=shell_precise_triangle_distance(t,o,d,origin_low,end);}
        else {dist=(u*a[kz]+v*b[kz]+w*c[kz])/(det*d[kz]);}
    }
    if dist>EPS && dist<end {return dist;}
    if near_shell && dist>=0.0 && dist<end {
        let orientation=dot(cross(t.b.xyz-t.a.xyz,t.c.xyz-t.a.xyz),d);
        if select((orientation < 0.0),(orientation > 0.0),inside) {return dist;}
    }
    return end;
}

fn winner_distance(index:u32, slot:u32, o:vec3<f32>, d:vec3<f32>, end:f32, excluded:u32)->f32 {
    let t = original[index];
    let path = paths[slot];
    let medium = path.w;
    if camera.optical_meta.x>0u && t.glass.w>0.0 {
        let occupied = medium==t.a.w;
        let parent = select(0.0, t.brush.y, camera.optical_upper.z!=0u);
        if t.brush.x<=0.0 || index==excluded || (!occupied && medium!=parent) {return end;}
        var previous_plane=0.0;
        var previous_shell=0.0;
        if camera.optical_meta.z>0u && excluded<arrayLength(&original) {
            let prev=original[excluded];
            if prev.glass.w>0.0 && prev.brush.x>0.0 {
                previous_plane=prev.brush.x;
                previous_shell=prev.a.w;
            }
        }
        let same_previous=t.a.w==previous_shell;
        if same_previous && t.brush.x==previous_plane {return end;}
        // The bridge excludes SUBSURFACE_ORIGIN rather than aliasing MISS.
        return shell_triangle_hit(t,o,d,end,same_previous,occupied,path.xyz,false);
    }
    if t.color.w<0.0 && (medium>0.0 || camera.optical[0].planes[4].w>0.0) {return end;}
    return triangle_hit(t,o,d,end);
}
