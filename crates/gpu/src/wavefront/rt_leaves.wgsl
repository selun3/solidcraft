// A procedural query returns potential leaves in arbitrary order. A
// proposal must pass both original predicates. Visibility only consumes
// a yes/no answer. Closest-hit rays restart the software walk if the
// answer could depend on visit order, including recovery tie breaks.
fn rt_opaque(o:vec3<f32>, d:vec3<f32>, end:f32, visibility:bool, excluded:u32) -> Hit {
    let retry=Hit(end,MISS,1u);
    var best=Hit(end,MISS,0u);
    if camera.optical_meta.x!=0u || camera.optical_meta.z!=0u || !(end>EPS) {return retry;}
    if !box_hit(nodes[0],o,d,end,false,false) {return best;}
    let extent=max(abs(nodes[0].lo),abs(nodes[0].hi));
    let limit=16.0*max(1.0,max(extent.x,max(extent.y,extent.z)));
    if any(abs(o)>vec3(limit)) || any((d!=vec3(0.0)) & (abs(d)<vec3(1e-18))) {return retry;}
    var q:ray_query;
    rayQueryInitialize(&q,rt_scene,RayDesc(2u,255u,0.0,end,o,d));
    var winner=MISS;
    var far=end;
    while rayQueryProceed(&q) {
        let hit=rayQueryGetCandidateIntersection(&q);
        let id=hit.primitive_index;
        if hit.kind!=RAY_QUERY_INTERSECTION_AABB || id>=arrayLength(&nodes) {return retry;}
        let leaf=nodes[id];
        if leaf.count==0u || !box_hit(leaf,o,d,end,false,false) {continue;}
        for (var i=0u;i<leaf.count;i++) {
            let index=leaf.start+i;
            // Procedural leaves may repeat. Never compare a hit to itself.
            if index==excluded || index==best.index {continue;}
            let tri=triangles[index];
            if tri.color.w<0.0 && camera.optical[0].planes[4].w>0.0 {continue;}
            // Keep the full segment to see equal distances in either order.
            let distance=triangle_hit(tri,o,d,end);
            if !(distance<end) {continue;}
            if visibility {return Hit(distance,index,0u);}
            if best.index!=MISS && abs(best.distance-distance)<=8.0e-6*max(1.0,distance) {return retry;}
            if distance<best.distance {
                best=Hit(distance,index,0u);
                winner=id;
            }
        }
        // A confirmed procedural hit can shorten the remaining hardware
        // walk. Keep twice the tie window and stay inside half the padding
        // applied by rt_bounds::boxes. If either test fails, leave the
        // query alone. Only the original triangle test supplies film depth.
        if winner==id {
            let cutoff=best.distance+1.6e-5*max(1.0,best.distance);
            let point=o+d*cutoff;
            let inset=vec3(limit*4.0e-6);
            if cutoff<far && all(point>=leaf.lo-inset) && all(point<=leaf.hi+inset) {
                rayQueryGenerateIntersection(&q,cutoff);
                far=cutoff;
            }
        }
    }
    // A hit reconstructed just before its own slab may be pruned if a
    // different leaf was visited first. Replay such rays from node zero.
    if winner!=MISS && !box_hit(nodes[winner],o,d,best.distance,false,false) {return retry;}
    return best;
}
