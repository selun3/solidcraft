struct HdrTexel {
    rgb: vec3<f32>, pdf: f32, threshold: f32, alternate: u32, pad: vec2<u32>,
};
struct HdrMap {
    header: vec4<u32>,
    transform: vec4<f32>, // cos(rotation), sin(rotation), intensity, reserved
    entries: array<HdrTexel>,
};
@group(0) @binding(HDR_BINDING) var<storage,read> hdr_map: HdrMap;

// Opposing slopes indicate an extremum. Each retained slope is bounded by both differences.
fn hdr_minmod(l:vec3<f32>,r:vec3<f32>)->vec3<f32> {
    return select(vec3<f32>(0.0),sign(l)*min(abs(l),abs(r)),sign(l)==sign(r));
}
// Centered offsets in longitude and z integrate to zero over the cell.
// The unmodified source therefore remains the exact proposal cell average.
fn hdr_filtered(u:f32,t:f32,col:u32,row:u32)->vec3<f32> {
    let dims=hdr_map.header.xy;
    let w=dims.x;
    let i=row*w+col;
    let center=hdr_map.entries[i].rgb;
    let left=hdr_map.entries[row*w+(col+w-1u)%w].rgb;
    let right=hdr_map.entries[row*w+(col+1u)%w].rgb;
    let top=hdr_map.entries[max(row,1u)*w-w+col].rgb;
    let bottom=hdr_map.entries[min(row+1u,dims.y-1u)*w+col].rgb;
    return max(vec3<f32>(0.0),center+hdr_minmod(center-left,right-center)*u+hdr_minmod(center-top,bottom-center)*t);
}

fn evaluate_hdr(direction:vec3<f32>)->vec3<f32> {
    let a=hdr_map.transform.x;
    let b=hdr_map.transform.y;
    let d=vec3<f32>(a*direction.x+b*direction.y,-b*direction.x+a*direction.y,direction.z);
    // atan2(0,0) is undefined at the poles. Use the seam longitude there.
    var phi=0.0;
    if d.x!=0.0 || d.y!=0.0 {phi=atan2(d.y,d.x);}
    if phi<0.0 {phi+=2.0*PI;}
    let dims=hdr_map.header.xy;
    let x=min(u32(phi*f32(dims.x)/(2.0*PI)),dims.x-1u);
    let y=min(u32(acos(clamp(d.z,-1.0,1.0))*f32(dims.y)/PI),dims.y-1u);
    if hdr_map.header.w!=0u {
        let step_angle=PI/f32(dims.y);
        let south=d.z<0.0;
        let row=y;
        let j=select(row,dims.y-1u-row,south);
        let lo=f32(j)*step_angle;
        let theta=acos(clamp(abs(d.z),0.0,1.0));
        let from_lo=2.0*sin(0.5*(theta+lo))*sin(0.5*(theta-lo));
        let dz=2.0*sin(lo+0.5*step_angle)*sin(0.5*step_angle);
        let t=clamp(from_lo/dz,0.0,1.0)-0.5;
        let u=clamp(phi*f32(dims.x)/(2.0*PI)-f32(x),0.0,1.0)-0.5;
        return hdr_filtered(u,select(t,-t,south),x,y)*hdr_map.transform.z;
    }
    return hdr_map.entries[y*dims.x+x].rgb*hdr_map.transform.z;
}

fn sample_hdr(rng:ptr<function,u32>)->HdrDraw {
    let dims=hdr_map.header.xy;
    let count=hdr_map.header.z;
    let first=min(u32(random(rng)*f32(count)),count-1u);
    let proposal=hdr_map.entries[first];
    let i=select(proposal.alternate,first,random(rng)<proposal.threshold);
    let texel=hdr_map.entries[i];
    let row=i/dims.x;
    let col=i%dims.x;
    let v=random(rng);
    let u=random(rng);
    let z=mix(cos(PI*f32(row)/f32(dims.y)),cos(PI*f32(row+1u)/f32(dims.y)),v);
    let phi=2.0*PI*(f32(col)+u)/f32(dims.x);
    let r=sqrt(max(0.0,1.0-z*z));
    let d=vec3<f32>(r*cos(phi),r*sin(phi),z);
    let a=hdr_map.transform.x;
    let b=hdr_map.transform.y;
    let world=vec3<f32>(a*d.x-b*d.y,b*d.x+a*d.y,d.z);
    if hdr_map.header.w!=0u {return HdrDraw(world,hdr_filtered(u-0.5,v-0.5,col,row)*hdr_map.transform.z,texel.pdf);}
    return HdrDraw(world,texel.rgb*hdr_map.transform.z,texel.pdf);
}
