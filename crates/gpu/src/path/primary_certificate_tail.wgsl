    let certificate=origin_boundary(primary.origin,primary.direction);
    var reference=0u;
    if certificate.valid && certificate.hit.triangle!=0xffffffffu {
        let first=triangle(certificate.hit.triangle);
        let outward=unit(cross(first.p1.xyz-first.p0.xyz,first.p2.xyz-first.p0.xyz));
        reference=select(certificate.hit.triangle+1u,u32(first.interior.w),dot(outward,primary.direction)<0.0);
    }
    accumulation[address]=vec4<f32>(primary.origin,select(0.0,1.0,certificate.valid));
    accumulation[address+1u]=vec4<f32>(primary.direction,f32(reference));
    accumulation[address+2u]=vec4<f32>(f32(rng&65535u),f32(rng>>16u),1738.0,0.0);
}
