        // A primary miss has no product energy. Count a blocked sun sample
        // in alpha only. Secondary misses retain ordinary environment light.
        if ray.value.w==0.0 && ray.d.z < -1e-5 {
            let center=camera.extra_suns[12].xyz;
            let extent=camera.extra_suns[13].xy;
            let distance=(center.z-ray.o.z)/ray.d.z;
            let xy=ray.o.xy+distance*ray.d.xy;
            if distance>0.0 && all(abs(xy-center.xy)<=extent) {
                ray.o=vec4(xy,center.z+4.0*EPS,ray.o.w);
                ray.shadow_segment=vec4(camera.sun.xyz,FAR);
                ray.state.z=2u;
            }
        }
