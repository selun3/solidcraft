    // The certificate prepass stores full primary-ray bits and exact numeric metadata.
    // Scratch 0..2 is read before the normal optical request can overwrite it.
    let address=glass_tile_address(pixel);
    let eye_and_valid=accumulation[address];
    let direction_and_leaf=accumulation[address+1u];
    let metadata=accumulation[address+2u];
    if eye_and_valid.w!=1.0 || metadata.z!=1738.0 {
        return medium_failure(vec3<f32>(0.0),0.0,pixel,0u,4u);
    }
    var rng=u32(metadata.x)|(u32(metadata.y)<<16u);
    var ordinal=u.image.z;
    var salt=0u;
    if u.adaptive_budget.x>0u {
        if ordinal<u.adaptive_budget.x {salt=0xa511e9b3u;}
        else {ordinal-=u.adaptive_budget.x;}
    }
    var stratified=false;
    let primary=CameraRay(eye_and_valid.xyz,direction_and_leaf.xyz);
