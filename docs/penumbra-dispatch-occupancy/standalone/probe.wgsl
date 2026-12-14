struct Info { live_count:u32, base:u32, max_groups:u32,pad:u32 };
@group(0) @binding(0) var<uniform> info:Info;
@group(0) @binding(1) var<storage, read_write> out:array<u32>;
@group(0) @binding(2) var<storage, read_write> groups:array<u32>;
@compute @workgroup_size(1)
fn derive_args(){
  let count=info.live_count;
  // Do not overflow when rounding; the shader does not accept a queue
  // longer than the tested tile capacity. The app must enforce this too.
  let rounded=count/64u+select(0u,1u,count%64u!=0u);
  groups[0]=min(info.max_groups,rounded);groups[1]=1u;groups[2]=1u;
}
@compute @workgroup_size(64)
fn stage_pass(@builtin(global_invocation_id) id:vec3<u32>){
 if id.x>=info.live_count{return;}
 let at=id.x+info.base;
 let x=out[at];
 out[at]=((x^0xa93549efu)+id.x)*0x7feb352du;
}
