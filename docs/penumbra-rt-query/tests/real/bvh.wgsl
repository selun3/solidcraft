// Adapted from the unthreaded wavefront traversal. Use the same packed
// triangles and conservative slabs but count all candidates on the segment.
struct Node { lo: vec3<f32>, start: u32, hi: vec3<f32>, count: u32 }
struct Triangle {
    a: vec4<f32>, b: vec4<f32>, c: vec4<f32>,
    material: array<vec4<f32>,6>,
}
struct Segment {
    origin_end: vec4<f32>, direction_start: vec4<f32>, excluded: vec4<u32>,
}
@group(0) @binding(0) var<storage, read> nodes: array<Node>;
@group(0) @binding(1) var<storage, read> rays: array<Segment>;
@group(0) @binding(2) var<storage, read_write> results: array<vec4<u32>>;
@group(0) @binding(3) var<storage, read> triangles: array<Triangle>;

fn box_hit(node: Node, o: vec3<f32>, d: vec3<f32>, begin: f32, end: f32) -> bool {
    var near=begin; var far=end;
    let a=max(max(abs(node.lo),abs(node.hi)),abs(o));
    let pad=8e-7*max(1.0,max(a.x,max(a.y,a.z)));
    for (var k=0u;k<3u;k++) {
        if d[k] == 0.0 {
            if o[k]<node.lo[k]-pad || o[k]>node.hi[k]+pad { return false; }
        } else {
            let a=(node.lo[k]-pad-o[k])/d[k]; let b=(node.hi[k]+pad-o[k])/d[k];
            near=max(near,min(a,b));far=min(far,max(a,b));
            if far<near { return false; }
        }
    }
    return true;
}

fn triangle_hit(t: Triangle,o: vec3<f32>,d: vec3<f32>,begin:f32,end: f32) -> f32 {
    let a=t.b.xyz-t.a.xyz;let b=t.c.xyz-t.a.xyz;
    let p=cross(d,b); let det=dot(a,p);
    if abs(det)<1e-12 {return end;}
    let v=o-t.a.xyz;let u=dot(v,p)/det;
    if u<0.0 || u>1.0 {return end;}
    let q=cross(v,a);let w=dot(d,q)/det;
    if w<0.0 || u+w>1.0 {return end;}
    let dist=dot(b,q)/det;
    return select(end,dist,dist>begin && dist<end);
}

@compute @workgroup_size(64)
fn classify(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= arrayLength(&rays) { return; }
    let ray = rays[id.x];
    let o = ray.origin_end.xyz;
    let d = ray.direction_start.xyz;
    let start = ray.direction_start.w;
    let end = ray.origin_end.w;
    var best = 0xffffffffu;
    var distance = end;
    var hits = 0u;
    var stack: array<u32,32>; var count=1u;stack[0]=0u;
    while count>0u {
        count--; let node=nodes[stack[count]];
        if !box_hit(node,o,d,start,end) {continue;}
        if node.count==0u {
            if count+2u>32u {
                results[id.x]=vec4<u32>(0u);
                return;
            }
            stack[count]=node.start;stack[count+1u]=node.start+1u;count+=2u;
            continue;
        }
        for(var i=0u;i<node.count;i++) {
            let index=node.start+i;
            if index==ray.excluded.x {continue;}
            let t=triangle_hit(triangles[index],o,d,start,end);
            if t<end {
                hits+=1u;
                if t<distance || (t==distance && index<best) {
                    best=index;
                    distance=t;
                }
            }
        }
    }
    results[id.x]=vec4(best,bitcast<u32>(distance),hits,id.x+1u);
}
