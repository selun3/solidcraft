// Optional dielectric extensions. Legacy materials do not execute these draws
// or allocate their extra packed material lane.
var<private> transport_wavelength: f32=0.0;
var<private> transport_medium_id: f32=0.0;
var<private> transport_medium_ior: f32=1.0;
var<private> transport_medium_sigma: vec3<f32>=vec3<f32>(0.0);
var<private> transport_medium_scatter: f32=0.0;
var<private> transport_source_triangle: u32=0xffffffffu;
var<private> transport_connection_origin: vec3<f32>=vec3<f32>(0.0);
var<private> transport_connection_origin_low: vec3<f32>=vec3<f32>(0.0);
var<private> transport_boundary_connection: bool=false;
fn glass_wavelength(channel: u32) -> f32 {
    return array<f32,3>(610.0,550.0,460.0)[channel];
}
fn glass_ior(base: f32, abbe: f32, wavelength: f32) -> f32 {
    if abbe<=0.0 || wavelength<=0.0 {return base;}
    let f=486.1327;let c=656.2725;let d=587.5618;
    let b=((base-1.0)/abbe)/(1.0/(f*f)-1.0/(c*c));
    return base+b*(1.0/(wavelength*wavelength)-1.0/(d*d));
}
// Real characteristic matrix of a coherent, lossless single film. The
// incident and substrate admittances are real: the caller has already
// handled substrate total internal reflection. Retain the film's
// longitudinal square (negative for an evanescent field).
fn glass_film_power(incident: f32, substrate: f32, scale: f32, longitudinal_sq: f32, c: f32, s_over_q: f32) -> f32 {
    let exterior = incident*substrate*scale*s_over_q;
    let film = longitudinal_sq*s_over_q/scale;
    let a = (incident-substrate)*c;
    let b = exterior-film;
    let d = (incident+substrate)*c;
    let e = exterior+film;
    return clamp((a*a+b*b)/(d*d+e*e),0.0,1.0);
}
fn glass_film(cosine: f32, ni: f32, nt: f32, nf: f32, thickness: f32, wavelength: f32) -> vec2<f32> {
    let bare=dielectric(cosine,ni,nt);
    if thickness<=0.0 || nf==ni || nf==nt {return bare.xy;}
    if bare.z<0.0 || cosine==0.0 {return vec2<f32>(1.0);}
    let longitudinal_sq=nf*nf-ni*ni*max(0.0,1.0-cosine*cosine);
    let wave_number=2.0*PI*thickness/wavelength;
    let phase=wave_number*sqrt(abs(longitudinal_sq));
    let phase_sq=phase*phase;
    var c: f32;
    var s_over_q: f32;
    if longitudinal_sq>=0.0 {
        c=cos(phase);
        // sinc(phase) keeps sin(phase)/q finite at the film critical angle.
        if phase<0.01 {
            s_over_q=wave_number*(1.0-phase_sq/6.0+phase_sq*phase_sq/120.0);
        } else {
            s_over_q=wave_number*sin(phase)/phase;
        }
    } else {
        // Divide the whole matrix by cosh(phase); even a very thick film
        // then has finite entries. sinh(phase)/cosh(phase)=tanh(phase).
        c=1.0;
        if phase<0.01 {
            s_over_q=wave_number*(1.0-phase_sq/3.0+2.0*phase_sq*phase_sq/15.0);
        } else {
            let decay=exp(-2.0*phase);
            s_over_q=wave_number*((1.0-decay)/(1.0+decay))/phase;
        }
    }
    return vec2<f32>(
        glass_film_power(ni*cosine,nt*bare.z,1.0,longitudinal_sq,c,s_over_q),
        glass_film_power(cosine/ni,bare.z/nt,nf*nf,longitudinal_sq,c,s_over_q)
    );
}

fn glass_reflection(t: Triangle, cosine: f32, ni: f32, nt: f32, wavelength: f32) -> vec3<f32> {
    let bare=dielectric(cosine,ni,nt);
    if t.glass.z<=0.0 {return vec3<f32>((bare.x+bare.y)*0.5);}
    if wavelength>0.0 {
        let f=glass_film(cosine,ni,nt,t.glass.w,t.glass.z,wavelength);
        return vec3<f32>((f.x+f.y)*0.5);
    }
    var result=vec3<f32>(0.0);
    for(var channel=0u;channel<3u;channel+=1u) {
        let f=glass_film(cosine,ni,nt,t.glass.w,t.glass.z,glass_wavelength(channel));
        result[channel]=(f.x+f.y)*0.5;
    }
    return result;
}
fn glass_sheet(t: Triangle, f: vec3<f32>, cosine: f32, ni: f32, nt: f32, wavelength: f32) -> Sheet {
    if t.glass.z<=0.0 {return sheet(t,f);}
    if f.z<0.0 {return Sheet(vec3<f32>(1.0),vec3<f32>(0.0));}
    var attenuation=vec3<f32>(1.0);
    if t.parameters.w>0.0 {
        if f.z==0.0 {atomicOr(&failures[7],2u);return Sheet(vec3<f32>(0.0),vec3<f32>(0.0));}
        attenuation=exp(-t.optics.xyz*(t.parameters.w/f.z));
    }
    var result=Sheet(vec3<f32>(0.0),vec3<f32>(0.0));
    for(var channel=0u;channel<3u;channel+=1u) {
        let lambda=select(glass_wavelength(channel),wavelength,wavelength>0.0);
        let coated=glass_film(cosine,ni,nt,t.glass.w,t.glass.z,lambda);
        let s=sheet_polarization(coated.x,attenuation);
        let p=sheet_polarization(coated.y,attenuation);
        result.reflection[channel]=(s.reflection[channel]+p.reflection[channel])*0.5;
        result.transmission[channel]=(s.transmission[channel]+p.transmission[channel])*0.5;
    }
    return result;
}
fn glass_smith_weight(nv: f32, nl: f32, alpha: f32) -> f32 {
    let cv=abs(nv);let cl=abs(nl);
    if cv<=0.0 || cl<=0.0 {return 0.0;}
    let sv=sqrt(cv*cv+alpha*alpha*max(0.0,1.0-cv*cv));
    let sl=sqrt(cl*cl+alpha*alpha*max(0.0,1.0-cl*cl));
    // Height-correlated G2/G1 without squared tangent division or inf/inf.
    if cv>=cl {let ratio=cl/cv;return ratio*(cv+sv)/(sv*ratio+sl);}
    return (cv+sv)/(sv+sl*(cv/cl));
}
fn glass_visible_normal(n: vec3<f32>, view: vec3<f32>, alpha: f32, variates: vec2<f32>) -> vec3<f32> {
    let axis=select(vec3<f32>(0.0,0.0,1.0),vec3<f32>(1.0,0.0,0.0),abs(n.z)>=0.9);
    let x=unit(cross(axis,n));let y=cross(n,x);
    let v=vec3<f32>(dot(view,x),dot(view,y),dot(view,n));
    let stretched=unit(vec3<f32>(alpha*v.xy,v.z));
    let length_squared=dot(stretched.xy,stretched.xy);
    var t1=vec3<f32>(1.0,0.0,0.0);
    if length_squared>0.0 {t1=vec3<f32>(-stretched.y,stretched.x,0.0)/sqrt(length_squared);}
    let t2=cross(stretched,t1);
    let radius=sqrt(variates.x);let phi=2.0*PI*variates.y;
    let a=radius*cos(phi);var b=radius*sin(phi);
    let s=(1.0+stretched.z)*0.5;
    b=(1.0-s)*sqrt(max(0.0,1.0-a*a))+s*b;
    let normal=a*t1+b*t2+sqrt(max(0.0,1.0-a*a-b*b))*stretched;
    let h=unit(vec3<f32>(alpha*normal.xy,max(0.0,normal.z)));
    return unit(x*h.x+y*h.y+n*h.z);
}
struct GlassEvent {direction:vec3<f32>,weight:vec3<f32>,transmitted:bool,valid:bool};
fn glass_rough_active(t:Triangle,ni:f32,nt:f32)->bool {
    return t.glass.x>0.0 && !(ni==nt && (t.glass.z<=0.0 || t.glass.w==ni));
}
fn glass_macro_normal(incident:vec3<f32>,normal:vec3<f32>,geometric:vec3<f32>,ni:f32,nt:f32)->vec3<f32> {
    if glass_geometric_normals() {return geometric;}
    let f=dielectric(clamp(dot(normal,-incident),0.0,1.0),ni,nt);
    let transmitted=refract(incident,normal,ni/nt);
    if (f.z>=0.0 && dot(transmitted,geometric)>=0.0) || dot(reflect(incident,normal),geometric)<=0.0 {return geometric;}
    return normal;
}
fn glass_interface(t:Triangle,incident:vec3<f32>,macro_normal:vec3<f32>,geometric:vec3<f32>,ni:f32,nt:f32,wavelength:f32,radiance:bool,stratum:u32,strata:u32,rng:ptr<function,u32>) -> GlassEvent {
    var normal=macro_normal;
    let rough=glass_rough_active(t,ni,nt);
    if rough && dot(macro_normal,-incident)<=0.0 {return GlassEvent(incident,vec3<f32>(0.0),false,false);}
    if rough {normal=glass_visible_normal(macro_normal,-incident,t.glass.x*t.glass.x,vec2<f32>(random(rng),random(rng)));}
    let f=dielectric(clamp(dot(normal,-incident),0.0,1.0),ni,nt);
    let reflection=glass_reflection(t,clamp(dot(normal,-incident),0.0,1.0),ni,nt,wavelength);
    let probability=dot(reflection,vec3<f32>(1.0/3.0));
    var branch=random(rng);
    if strata>1u {branch=(f32(stratum)+branch)/f32(strata);*rng^=(stratum+1u)*0x85ebca6bu;}
    let reflected=branch<probability;
    var outgoing=reflect(incident,normal);var weight=vec3<f32>(0.0);
    if reflected {
        if dot(outgoing,geometric)<=0.0 {return GlassEvent(outgoing,weight,false,false);}
        weight=reflection/probability;
    } else {
        outgoing=unit(refract(incident,normal,ni/nt));
        if f.z<0.0 || dot(outgoing,geometric)>=0.0 {return GlassEvent(outgoing,weight,true,false);}
        weight=(vec3<f32>(1.0)-reflection)/(1.0-probability);
        if radiance {weight*=(ni/nt)*(ni/nt);}
    }
    if rough {weight*=glass_smith_weight(dot(macro_normal,-incident),dot(macro_normal,outgoing),t.glass.x*t.glass.x);}
    return GlassEvent(outgoing,weight,!reflected,true);
}
struct GlassSheetWalk {direction:vec3<f32>,weight:vec3<f32>,consumed:u32,valid:bool};
fn glass_rough_sheet(t:Triangle,incident:vec3<f32>,normal:vec3<f32>,outside:f32,inside:f32,wavelength:f32,radiance:bool,remaining:u32,stratum:u32,strata:u32,rng:ptr<function,u32>) -> GlassSheetWalk {
    var direction=incident;var weight=vec3<f32>(1.0);var internal=false;
    for(var event=0u;event<remaining;event+=1u) {
        let macro_normal=select(-normal,normal,dot(direction,normal)<0.0);
        let ni=select(outside,inside,internal);let nt=select(inside,outside,internal);
        let sampled=glass_interface(t,direction,macro_normal,macro_normal,ni,nt,wavelength,radiance,stratum,select(1u,strata,event==0u),rng);
        if !sampled.valid {return GlassSheetWalk(sampled.direction,vec3<f32>(0.0),event+1u,false);}
        direction=sampled.direction;weight*=sampled.weight;
        if (!internal && !sampled.transmitted) || (internal && sampled.transmitted) {return GlassSheetWalk(direction,weight,event+1u,true);}
        internal=true;
        let cosine=abs(dot(direction,normal));
        if cosine==0.0 {return GlassSheetWalk(direction,vec3<f32>(0.0),event+1u,false);}
        if t.parameters.w>0.0 {weight*=exp(-t.optics.xyz*(t.parameters.w/cosine));}
        if !any(weight>vec3<f32>(0.0)) {return GlassSheetWalk(direction,weight,event+1u,false);}
    }
    return GlassSheetWalk(direction,vec3<f32>(0.0),remaining,false);
}
