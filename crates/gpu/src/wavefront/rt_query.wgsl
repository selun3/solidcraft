// The hardware query proposes a primitive. Keep the existing distance
// predicates and return a private retry signal for the canonical BVH.
// No error bit from this helper is propagated into a film.
fn rt_candidate(o:vec3<f32>, d:vec3<f32>, end:f32, medium:f32, excluded:u32, low:vec3<f32>) -> Hit {
    let retry=Hit(end,MISS,1u);
    // BLAS geometry does not represent analytic volumes, compensated
    // starts, or scattering events inside a volume.
    if camera.optical_meta.x==0u || camera.optical_meta.x!=camera.optical_meta.z || any(low!=vec3(0.0)) ||
        (excluded!=MISS && excluded>=arrayLength(&triangles)) || !(end>EPS) {
        return retry;
    }
    var q:ray_query;
    // Force non-opaque candidates. An opaque commit could hide the next
    // surface when the first intersection is the producing triangle.
    rayQueryInitialize(&q,rt_scene,RayDesc(2u,255u,0.0,end,o,d));
    var first=end;
    var second=end;
    var index=MISS;
    var margin=0.0;
    while rayQueryProceed(&q) {
        let hit=rayQueryGetCandidateIntersection(&q);
        if hit.kind!=1u || hit.primitive_index==excluded {continue;}
        if hit.t<first {
            second=first;
            first=hit.t;
            index=hit.primitive_index;
            let uv=hit.barycentrics;
            margin=min(min(uv.x,uv.y),1.0-uv.x-uv.y);
        } else {
            second=min(second,hit.t);
        }
    }
    // A hardware miss near the silhouette can still be a hit under
    // Penumbra's predicates. Only a positive shell proposal may bypass
    // the original traversal, even when the ray starts in air.
    if index==MISS {return retry;}
    // A close pair, seam or grazing contact requires the original
    // traversal order, orientation and ownership rules.
    if first<=EPS || second-first<=8.0e-6*max(1.0,first) || margin<=8.0e-6 {
        return retry;
    }
    let t=triangles[index];
    // An air ray can reach an opaque surface behind a missed silhouette.
    // Re-testing the proposed triangle alone cannot establish that it was
    // the first eligible hit. Keep opaque and recovery-sheet ownership in
    // the original BVH, including primary and secondary intersections.
    if !(t.glass.w>0.0) {return retry;}
    let occupied=medium==t.a.w;
    let parent=select(0.0,t.brush.y,camera.optical_upper.z!=0u);
    if t.brush.x<=0.0 || (!occupied && medium!=parent) {return retry;}
    var same_previous=false;
    if excluded<arrayLength(&triangles) {
        let prev=triangles[excluded];
        same_previous=prev.glass.w>0.0 && prev.brush.x>0.0 && prev.a.w==t.a.w;
        if same_previous && prev.brush.x==t.brush.x {return retry;}
    }
    let distance=shell_triangle_hit(t,o,d,end,same_previous,occupied,low,false);
    if !(distance<end) || abs(distance-first)>8.0e-6*max(1.0,first) {return retry;}
    return Hit(distance,index,0u);
}
