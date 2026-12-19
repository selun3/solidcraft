struct NearNode { id:u32, entry:f32 };
fn opaque_experimental_entry(node:Node, o:vec3<f32>, d:vec3<f32>, end:f32)->f32 {
    var near=EPS; var far=end;
    for(var k=0u;k<3u;k++){
        if d[k]==0.0 {
            if o[k]<node.lo[k] || o[k]>node.hi[k] {return FAR;}
        } else {
            let a=(node.lo[k]-o[k])/d[k];
            let b=(node.hi[k]-o[k])/d[k];
            near=max(near,min(a,b));far=min(far,max(a,b));
            if far<near {return FAR;}
        }
    }
    return near;
}
fn opaque_experimental_close(a:f32,b:f32)->bool {
    return abs(a-b)<=1.0e-5*max(1.0,max(abs(a),abs(b)));
}
fn opaque_experimental_walk(o:vec3<f32>,d:vec3<f32>,end:f32,excluded:u32, prune:bool)->Hit {
    var hit=Hit(end,MISS,0u); var winner_ambiguous=false;
    let initial=opaque_experimental_entry(nodes[0],o,d,end);
    if initial>=FAR {return Hit(end,MISS,1u);}
    var stack:array<NearNode,32>;
    var count=1u;
    stack[0]=NearNode(0u,initial);
    while count>0u {
        count-=1u;
        let current=stack[count];
        if prune && hit.index!=MISS && current.entry>hit.distance
            && !opaque_experimental_close(current.entry,hit.distance) {continue;}
        let node=nodes[current.id];
        if node.count!=0u{
            for(var i=0u;i<node.count;i++){
                let index=node.start+i;
                if index==excluded {continue;}
                let tri=triangles[index];
                // Preserve original endpoint and observe equal hits before the strict
                // best-distance predicate could hide another first-in-layout winner.
                let distance=triangle_hit(tri,o,d,end);
                if distance>=end {continue;}
                // A flat triangle legitimately hits at its box entry. Replay
                // only for ambiguity of the eventual winner or an entry miss
                // wider than this experimental conservative slack.
                let anomalous=distance<current.entry && !opaque_experimental_close(distance,current.entry);
                let tied=hit.index!=MISS && opaque_experimental_close(distance,hit.distance);
                if distance<hit.distance {hit=Hit(distance,index,0u); winner_ambiguous=tied||anomalous;}
                else if tied {winner_ambiguous=true;}
            }
        } else {
            if count+2u>32u {return Hit(end,MISS,1u);}
            let left=max(current.entry,opaque_experimental_entry(nodes[node.start],o,d,end));
            let right=max(current.entry,opaque_experimental_entry(nodes[node.start+1u],o,d,end));
            // Match original right-first order when computed entries are equal.
            if left<right {
                if right<FAR {stack[count]=NearNode(node.start+1u,right);count+=1u;}
                if left<FAR {stack[count]=NearNode(node.start,left);count+=1u;}
            } else {
                if left<FAR {stack[count]=NearNode(node.start,left);count+=1u;}
                if right<FAR {stack[count]=NearNode(node.start+1u,right);count+=1u;}
            }
        }
    }
    if winner_ambiguous {return Hit(end,MISS,1u);}
    return hit;
}
