// Only called for audited, same-shell candidates. Near a crossing, the
// current medium determines the valid orientation. Reject an unranked
// geometric result outside that window rather than guessing an owner.
fn packed_order(i:u32, order:u32)->u32 {
    let c=pairs[i].contest;
    let dist=bitcast<vec2<f32>>(c.xy);
    let tie=4.8e-7*max(1.0,dist.x);
    let ambiguous=abs(dist.y-dist.x)<=tie && c.z!=c.w;
    let winner=select(order,1u+c.w,ambiguous);
    return order | (winner<<8u);
}
