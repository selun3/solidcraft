struct Info { count:u32, base:u32, next_count:u32, dispatch_next:u32 };
struct Next { groups:atomic<u32>, y:u32,z:u32, counter:atomic<u32> };
@group(0) @binding(0) var<uniform> info:Info;
@group(0) @binding(1) var<storage, read_write> out:array<u32>;
@group(0) @binding(2) var<storage, read_write> next:Next;
fn eval(i:u32){
 let at=i+info.base;
 let x=out[at];
 out[at]=((x^0xa93549efu)+i)*0x7feb352du;
}
@compute @workgroup_size(64)
fn stage_pass(@builtin(global_invocation_id) id:vec3<u32>){
 if id.x>=info.count{return;}
 eval(id.x);
}
@compute @workgroup_size(64)
fn producer(@builtin(global_invocation_id) id:vec3<u32>){
 if id.x>=info.count{return;}
 eval(id.x);
 if id.x<info.next_count{
  // Both arms reserve the same next queue slots. Only the last arm needing
  // a new workgroup writes the bound used by the indirect consumer.
  let idx=atomicAdd(&next.counter,1u);
  if info.dispatch_next!=0u && idx%64u==0u {atomicMax(&next.groups,idx/64u+1u);}
 }
}
