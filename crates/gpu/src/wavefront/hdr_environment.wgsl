struct HdrTexel {
    rgb: vec3<f32>, pdf: f32, threshold: f32, alternate: u32, pad: vec2<u32>,
};
struct HdrMap {
    header: vec4<u32>,
    transform: vec4<f32>, // cos(rotation), sin(rotation), intensity, reserved
    entries: array<HdrTexel>,
};
@group(0) @binding(HDR_BINDING) var<storage,read> hdr_map: HdrMap;

// Reduce the smaller/larger ratio to [-tan(pi/8), tan(pi/8)].
// The first omitted term is bounded by tan(pi/8)^19 / 19.
fn hdr_quadrant(b:f32,a:f32)->f32 {
    let r=min(a,b)/max(a,b);
    let shift=r>0.41421356237;
    let u=select(r,(r-1.0)/(r+1.0),shift);
    let t=-u*u;
    let p=1.0/3.0+t*(1.0/5.0+t*(1.0/7.0+t*(1.0/9.0+t*(1.0/11.0+t*(1.0/13.0+t*(1.0/15.0+t/17.0))))));
    let v=select(0.0,0.25*PI,shift)+u*(1.0+t*p);
    return select(v,0.5*PI-v,b>a);
}

// Blend from the closer endpoint so equal channels remain exact.
fn hdr_lerp(a:vec3<f32>,b:vec3<f32>,t:f32)->vec3<f32> {
    return select(a+(b-a)*t,b+(a-b)*(1.0-t),t>0.5);
}

// One row of texel-centred interpolation, periodic across the seam.
fn hdr_row(x:f32,row:u32)->vec3<f32> {
    let w=hdr_map.header.x;
    let u=abs(x)+0.5;
    let i=u32(floor(u));
    let left=(i+w-1u)%w;
    let right=i%w;
    let a=hdr_map.entries[row*w+select(left,w-1u-left,x<0.0)].rgb;
    let b=hdr_map.entries[row*w+select(right,w-1u-right,x<0.0)].rgb;
    return hdr_lerp(a,b,fract(u));
}

fn hdr_filtered(phi:f32,d:vec3<f32>)->vec3<f32> {
    let dims=hdr_map.header.xy;
    let column=phi*f32(dims.x)/(2.0*PI);
    let absolute=select(column,0.5*f32(dims.x)-column,d.x<0.0);
    let x=select(absolute,-absolute,d.y<0.0);
    // Work in the nearer polar hemisphere to avoid subtracting two almost equal cosines.
    let theta=hdr_quadrant(length(d.xy),abs(d.z));
    let step_angle=PI/f32(dims.y);
    let j=min(u32(theta/step_angle),dims.y-1u);
    let south=d.z<0.0;
    let row=select(j,dims.y-1u-j,south);
    let center=hdr_row(x,row);
    let lo=f32(j)*step_angle;
    let hi=lo+step_angle;
    let from_lo=2.0*sin(0.5*(theta+lo))*sin(0.5*(theta-lo));
    let from_hi=2.0*sin(0.5*(theta+hi))*sin(0.5*(hi-theta));
    let toward_pole=from_lo<from_hi;
    let dist=max(0.0,min(from_lo,from_hi));
    let dz=2.0*sin(lo+0.5*step_angle)*sin(0.5*step_angle);
    if toward_pole && j==0u {
        let start=select(0u,hdr_map.header.z-2u,south);
        let polar=vec3<f32>(bitcast<vec2<f32>>(hdr_map.entries[start].pad),bitcast<f32>(hdr_map.entries[start+1u].pad.x));
        return hdr_lerp(center,polar,max(0.0,1.0-2.0*dist/dz));
    }
    if dims.y==1u {return center;}
    let neighbor=select(row+1u,row-1u,toward_pole!=south);
    let angle=lo+select(1.5,-0.5,toward_pole)*step_angle;
    let other_dz=2.0*sin(angle)*sin(0.5*step_angle);
    let weight=max(0.0,0.5-dist/min(dz,other_dz));
    if weight==0.0 {return center;}
    return hdr_lerp(center,hdr_row(x,neighbor),weight);
}

fn evaluate_hdr(direction:vec3<f32>)->vec3<f32> {
    let a=hdr_map.transform.x;
    let b=hdr_map.transform.y;
    let d=vec3<f32>(a*direction.x+b*direction.y,-b*direction.x+a*direction.y,direction.z);
    // atan2(0,0) is undefined at the poles. Use the seam longitude there.
    var phi=0.0;
    if hdr_map.header.w!=0u {
        if d.x!=0.0 || d.y!=0.0 {phi=hdr_quadrant(abs(d.y),abs(d.x));}
        return hdr_filtered(phi,d)*hdr_map.transform.z;
    }
    if d.x!=0.0 || d.y!=0.0 {phi=atan2(d.y,d.x);}
    if phi<0.0 {phi+=2.0*PI;}
    let dims=hdr_map.header.xy;
    let x=min(u32(phi*f32(dims.x)/(2.0*PI)),dims.x-1u);
    let y=min(u32(acos(clamp(d.z,-1.0,1.0))*f32(dims.y)/PI),dims.y-1u);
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
    let z=mix(cos(PI*f32(row)/f32(dims.y)),cos(PI*f32(row+1u)/f32(dims.y)),random(rng));
    let phi=2.0*PI*(f32(col)+random(rng))/f32(dims.x);
    let r=sqrt(max(0.0,1.0-z*z));
    let d=vec3<f32>(r*cos(phi),r*sin(phi),z);
    let a=hdr_map.transform.x;
    let b=hdr_map.transform.y;
    let world=vec3<f32>(a*d.x-b*d.y,b*d.x+a*d.y,d.z);
    if hdr_map.header.w!=0u {return HdrDraw(world,evaluate_hdr(world),texel.pdf);}
    return HdrDraw(world,texel.rgb*hdr_map.transform.z,texel.pdf);
}
