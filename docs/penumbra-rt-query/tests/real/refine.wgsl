// Triangle stride and compensated arithmetic from Penumbra wavefront.wgsl.
// The hardware query owns primitive selection and hit count.
struct Triangle {
    a: vec4<f32>, b: vec4<f32>, c: vec4<f32>,
    material: array<vec4<f32>,6>,
}
@group(0) @binding(3) var<storage, read> original: array<Triangle>;

fn shell_precise_sum_integer_word(x:f32,base:u32)->u32 {
    let bits=bitcast<u32>(x);
    let exp=(bits>>23u)&255u;
    let mantissa=(bits&0x7fffffu)|select(0u,0x800000u,exp!=0u);
    let at=max(exp,1u)-base;
    let shifted=mantissa<<at;
    return select(shifted,0u-shifted,(bits>>31u)!=0u);
}
fn shell_precise_dp_sum(a:f32,b:f32)->vec2<f32>{
    let s=a+b;
    // Explicit integer residual. Retaining (s - a) in floating-point code
    // is not portable under shader reassociation.
    if s==a {return vec2(s,b);}
    if s==b {return vec2(s,a);}
    if s==0.0 {return vec2(s,0.0);}
    let ea=max((bitcast<u32>(a)>>23u)&255u,1u);
    let eb=max((bitcast<u32>(b)>>23u)&255u,1u);
    let es=max((bitcast<u32>(s)>>23u)&255u,1u);
    let base=min(ea,eb);
    // Opposite-sign cancellation to a smaller exponent is exact.
    // These finite, bounded geometry inputs do not span >=31 bins
    // unless the rounded result already equals the larger input.
    if es<base || max(es,max(ea,eb))-base>=31u || es==255u {
        return vec2(s,0.0);
    }
    let low=shell_precise_sum_integer_word(a,base)+shell_precise_sum_integer_word(b,base)-shell_precise_sum_integer_word(s,base);
    return vec2(s,ldexp(f32(bitcast<i32>(low)),i32(base)-150));
}

fn shell_precise_dp_add(a:vec2<f32>,b:vec2<f32>)->vec2<f32>{
    let s=shell_precise_dp_sum(a.x,b.x);
    return shell_precise_dp_sum(s.x,s.y+(a.y+b.y));
}
fn shell_precise_dp_sub(a:vec2<f32>,b:vec2<f32>)->vec2<f32>{
    return shell_precise_dp_add(a,-b);
}

fn shell_precise_split(a:f32)->vec2<f32>{
    let upper=bitcast<f32>(bitcast<u32>(a)&0xfffff000u);
    return vec2(upper,a-upper);
}
fn shell_precise_dp_mul(a:vec2<f32>,b:vec2<f32>)->vec2<f32>{
    // Split the 24-bit significands into <=12-bit terms. The leading
    // product is exact and the residual does not depend on fused fma.
    let x=shell_precise_split(a.x);
    let y=shell_precise_split(b.x);
    let p=a.x*b.x;
    let tail=x.y*y.y-(((p-x.x*y.x)-x.y*y.x)-x.x*y.y);
    return shell_precise_dp_sum(p,tail+(a.x*b.y+a.y*b.x));
}

fn shell_precise_dp_dot(a:array<vec2<f32>,3>,b:array<vec2<f32>,3>)->vec2<f32>{
    return shell_precise_dp_add(shell_precise_dp_add(shell_precise_dp_mul(a[0],b[0]),shell_precise_dp_mul(a[1],b[1])),shell_precise_dp_mul(a[2],b[2]));
}
fn shell_precise_dp_cross(a:array<vec2<f32>,3>,b:array<vec2<f32>,3>)->array<vec2<f32>,3>{
    var c:array<vec2<f32>,3>;
    for(var k=0u;k<3u;k++){
        let i=(k+1u)%3u;
        let j=(k+2u)%3u;
        c[k]=shell_precise_dp_sub(shell_precise_dp_mul(a[i],b[j]),shell_precise_dp_mul(a[j],b[i]));
    }
    return c;
}
fn shell_precise_triangle_distance(t:Triangle,o:vec3<f32>,d:vec3<f32>,origin_low:vec3<f32>,end:f32)->f32 {
    var e:array<vec2<f32>,3>;
    var f:array<vec2<f32>,3>;
    var s:array<vec2<f32>,3>;
    var v:array<vec2<f32>,3>;
    for(var k=0u;k<3u;k++){
        e[k]=shell_precise_dp_sum(t.b[k],-t.a[k]);
        f[k]=shell_precise_dp_sum(t.c[k],-t.a[k]);
        s[k]=shell_precise_dp_sub(vec2(o[k],origin_low[k]),vec2(t.a[k],0.0));
        v[k]=vec2(d[k],0.0);
    }
    let p=shell_precise_dp_cross(v,f);
    let q=shell_precise_dp_cross(s,e);
    let det=shell_precise_dp_dot(e,p);
    let u=shell_precise_dp_dot(s,p);
    let vv=shell_precise_dp_dot(v,q);
    let w=shell_precise_dp_sub(det,shell_precise_dp_add(u,vv));
    if det.x==0.0 {return end;}
    let sign=select(-1.0,1.0,det.x>0.0);
    if sign*u.x<0.0 || sign*vv.x<0.0 || sign*w.x<0.0 {return end;}
    let result=shell_precise_dp_dot(f,q).x/det.x;
    return select(end,result,result>=0.0 && result<end);
}
