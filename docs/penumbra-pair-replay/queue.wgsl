// Inputs use the current wavefront records. Only the vertices and the
// compensated ray enter the predicate. Captures add a separate contest record.
struct Pair { first: Triangle, second: Triangle, ray: Ray }
struct Pending { groups: atomic<u32>, y:u32, z:u32, count:atomic<u32>, ids:array<u32> }
@group(0) @binding(0) var<storage, read> pairs:array<Pair>;
@group(0) @binding(1) var<storage, read_write> orders:array<vec2<u32>>;
@group(0) @binding(2) var<storage, read_write> pending:Pending;

fn packed_order(i:u32, order:u32)->u32 {return order;}

fn vertices(t:Triangle)->XTri {
    return XTri(bitcast<vec3<u32>>(t.a.xyz),bitcast<vec3<u32>>(t.b.xyz),bitcast<vec3<u32>>(t.c.xyz));
}
fn unpack_pair(i:u32)->XQuery {
    let ray=pairs[i].ray;
    let low=select(vec3(0.0),ray.shadow_segment.xyz,ray.shadow_segment.w<0.0);
    return XQuery(vertices(pairs[i].first),vertices(pairs[i].second),
        bitcast<vec3<u32>>(ray.o.xyz),bitcast<vec3<u32>>(low),bitcast<vec3<u32>>(ray.d.xyz));
}

@compute @workgroup_size(64)
fn inline_order(@builtin(global_invocation_id) id:vec3<u32>) {
    if id.x>=arrayLength(&pairs) {return;}
    let q=unpack_pair(id.x);
    let fast=normalized_order(q);
    var result=fast;
    if fast==4u {result=exact_event_order(q);}
    orders[id.x]=vec2(fast,packed_order(id.x,result)|0x80000000u);
}

@compute @workgroup_size(64)
fn classify(@builtin(global_invocation_id) id:vec3<u32>) {
    if id.x>=arrayLength(&pairs) {return;}
    let fast=normalized_order(unpack_pair(id.x));
    orders[id.x]=vec2(fast,select(packed_order(id.x,fast)|0x80000000u,0u,fast==4u));
    if fast==4u {
        let slot=atomicAdd(&pending.count,1u);
        pending.ids[slot]=id.x;
        if slot%64u==0u {atomicAdd(&pending.groups,1u);}
    }
}

@compute @workgroup_size(64)
fn resolve(@builtin(global_invocation_id) id:vec3<u32>) {
    if id.x>=atomicLoad(&pending.count) {return;}
    let i=pending.ids[id.x];
    orders[i]=vec2(4u,packed_order(i,exact_event_order(unpack_pair(i)))|0x80000000u);
}
