struct LightCluster {
    lo:vec3<f32>, mass:f32,
    hi:vec3<f32>, payload:u32,
};
fn light_cluster_proxy(cluster:LightCluster, receiver:vec3<f32>)->f32 {
    let delta=max(vec3(0.0),max(cluster.lo-receiver,receiver-cluster.hi));
    return cluster.mass/max(1.0,dot(delta,delta));
}
fn choose_tree_light(receiver:vec3<f32>,draw:f32)->LightChoice {
    // Use one existing 24-bit RNG draw. At every level partition its
    // remaining integer ranks, rather than forming a rounded product of
    // floating conditional probabilities. Each leaf's actual probability
    // is its final interval length divided by 2^24, even after rounding.
    let ranks=16777216u;
    var span=ranks;
    var rank=min(u32(draw*f32(ranks)),ranks-1u);
    var index=0u;
    loop {
        let node=studio.light_tree[index];
        let count=node.payload>>16u;
        let right=node.payload&65535u;
        if count<=1u {break;}
        let a=studio.light_tree[index+1u];
        let b=studio.light_tree[right];
        let a_count=a.payload>>16u;
        let b_count=b.payload>>16u;
        let uniform=f32(a_count)/f32(count);
        let p=light_cluster_proxy(a,receiver);
        let q=light_cluster_proxy(b,receiver);
        var left=uniform;
        if p+q>0.0 {
            left=mix(p/(p+q),uniform,0.125);
        }
        // Never erase a descendant, including black or currently hidden
        // emitters. Final shading still evaluates visibility and the BSDF.
        let left_span=clamp(u32(f32(span)*left),a_count,span-b_count);
        if rank<left_span {
            span=left_span;
            index+=1u;
        } else {
            rank-=left_span;
            span-=left_span;
            index=right;
        }
    }
    return LightChoice(studio.light_tree[index].payload&65535u,f32(ranks)/f32(span));
}
