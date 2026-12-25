fn rt_local_ray(o:vec3<f32>, d:vec3<f32>) -> bool {
    let extent=max(abs(nodes[0].lo),abs(nodes[0].hi));
    let limit=16.0*max(1.0,max(extent.x,max(extent.y,extent.z)));
    return !any(abs(o)>vec3(limit)) && !any((d!=vec3(0.0)) & (abs(d)<vec3(1e-18)));
}

// The hardware query only proposes packed BVH leaves. Test the original
// boxes and triangles below, in the same order as the software stack.
// Unsupported rays or too many candidates restart from node zero.
fn rt_leaf_stack(o:vec3<f32>, d:vec3<f32>, end:f32, stack:ptr<function,array<u32,32>>) -> u32 {
    if camera.optical_meta.x!=0u || camera.optical_meta.z!=0u || !(end>EPS) {return MISS;}
    if !box_hit(nodes[0],o,d,end,false,false) {return 0u;}
    if !rt_local_ray(o,d) {return MISS;}
    var q:ray_query;
    rayQueryInitialize(&q,rt_scene,RayDesc(2u,255u,0.0,end,o,d));
    var total=0u;
    while rayQueryProceed(&q) {
        let hit=rayQueryGetCandidateIntersection(&q);
        let index=hit.primitive_index;
        if hit.kind!=RAY_QUERY_INTERSECTION_AABB || index>=arrayLength(&nodes) {return MISS;}
        let leaf=nodes[index];
        if leaf.count==0u || !box_hit(leaf,o,d,end,false,false) {continue;}
        // The host verified increasing triangle offsets in leaf index
        // order. Pop right children first without fetching prior nodes.
        var pos=total;
        // A full stack may still receive a duplicate. Search without
        // shifting: only a new leaf requires the software traversal.
        if total>=32u {
            while pos>0u && (*stack)[pos-1u]>index {pos--;}
            if pos>0u && (*stack)[pos-1u]==index {continue;}
            return MISS;
        }
        // Move each larger index as we read it instead of searching and
        // then reading the entire suffix again to make room.
        while pos>0u {
            let previous=(*stack)[pos-1u];
            if previous<=index {break;}
            (*stack)[pos]=previous;
            pos--;
        }
        if pos>0u && (*stack)[pos-1u]==index {
            // Procedural primitives may repeat. Undo only the shifted
            // suffix, including its last value in the spare slot.
            for (var k=pos;k<total;k++) {(*stack)[k]=(*stack)[k+1u];}
            continue;
        }
        (*stack)[pos]=index;
        total++;
    }
    return total;
}

// Opaque visibility probes only consume the presence of a blocker. A
// procedural candidate is never proof of occlusion on its own. Recheck
// the original box and bounded triangle test, including the source and
// receiver exclusions. No sorting or 32-leaf limit for these probes.
fn rt_blocker(o:vec3<f32>, d:vec3<f32>, end:f32, excluded:u32) -> Hit {
    let retry=Hit(end,MISS,1u);
    let clear=Hit(end,MISS,0u);
    if camera.optical_meta.x!=0u || camera.optical_meta.z!=0u || !(end>EPS) {return retry;}
    if !box_hit(nodes[0],o,d,end,false,false) {return clear;}
    if !rt_local_ray(o,d) {return retry;}
    var q:ray_query;
    rayQueryInitialize(&q,rt_scene,RayDesc(2u,255u,0.0,end,o,d));
    while rayQueryProceed(&q) {
        let hit=rayQueryGetCandidateIntersection(&q);
        if hit.kind!=RAY_QUERY_INTERSECTION_AABB || hit.primitive_index>=arrayLength(&nodes) {return retry;}
        let leaf=nodes[hit.primitive_index];
        if leaf.count==0u || !box_hit(leaf,o,d,end,false,false) {continue;}
        for (var i=0u;i<leaf.count;i++) {
            let index=leaf.start+i;
            if index==excluded {continue;}
            let t=triangles[index];
            if t.color.w<0.0 && camera.optical[0].planes[4].w>0.0 {continue;}
            let dist=triangle_hit(t,o,d,end);
            if dist<end {return Hit(dist,index,0u);}
        }
    }
    return clear;
}
