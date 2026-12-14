@compute @workgroup_size(32)
fn primary_media_certificate(@builtin(global_invocation_id) gid:vec3<u32>) {
    let pixel=u.image.w+gid.x;
    if gid.x>=u.sampling.z || pixel>=u.image.x*u.image.y {return;}
    let pilots=u.adaptive_budget.x;
    if pilots>0u && u.image.z>=pilots && u.image.z-pilots>=u32(accumulation[2u*film_pixels()+film_index(pixel)].x) {return;}
    let address=glass_tile_address(pixel);
