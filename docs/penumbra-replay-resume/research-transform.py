from pathlib import Path
w=Path('work/crates/gpu/src/wavefront')
p=w/'core.rs';s=p.read_text()
def repl(s,a,b):
 if s.count(a)!=1: raise RuntimeError(f'unmatched {a!r}: {s.count(a)}')
 return s.replace(a,b,1)
a='pub fn dual()->bool{CONFIG.load(Ordering::SeqCst)&8!=0}'
s=repl(s,a,a+'''
pub fn witness_resume()->bool{
    CONFIG.load(Ordering::SeqCst)&16!=0 && replay_on() && !dual()
        && std::env::var("ASTRA").as_deref()==Ok("B")
        && std::env::var("RESUME_WITNESS").as_deref()==Ok("1")
}
''')
s=repl(s,'limits.max_storage_buffers_per_shader_stage = preferred.min(','limits.max_storage_buffers_per_shader_stage = (preferred+u32::from(std::env::var("RESUME_WITNESS").as_deref()==Ok("1"))).min(')
s=repl(s,'replay_enabled:bool, rt_active:bool)->Self','replay_enabled:bool, rt_active:bool, resumable:bool)->Self')
k='        if rt_active {entries.push'
s=repl(s,k,'''        if resumable {entries.push(wgpu::BindGroupLayoutEntry {
            binding:14,visibility:wgpu::ShaderStages::COMPUTE,
            ty:wgpu::BindingType::Buffer {ty:wgpu::BufferBindingType::Storage {read_only:false},has_dynamic_offset:false,min_binding_size:None},count:None
        });}
'''+k)
k='        let replay_enabled=retained_crossing && super::core::replay_on();'
s=repl(s,k,k+'''
        let resumable=retained_crossing && witness_resume();
        let resume_tickets=resumable.then(||empty("private replay checkpoints", u64::from(pixels)*32, B::STORAGE));
        if resumable { eprintln!("private_resume_checkpoint enabled bytes={}",u64::from(pixels)*32); }
''')
s=repl(s,'(u32::from(dual())<<9);','(u32::from(dual())<<9) | (u32::from(resumable)<<10);')
s=repl(s,'replay_enabled,private_rt.is_some()))','replay_enabled,private_rt.is_some(),resumable))')
k='            if let Some(tlas)=private_rt.as_ref() {'
s=repl(s,k,'''            if let Some(tickets)=resume_tickets.as_ref() {
                entries.push(wgpu::BindGroupEntry{binding:14,resource:tickets.as_entire_binding()});
            }
'''+k)
p.write_text(s)
p=w/'retained_crossing.rs';s=p.read_text()
k='    let mut trace=s[a..b].to_owned();'
s=repl(s,k,k+'''
    let exact=trace.clone();
    let resumable=super::core::witness_resume();
''')
k='    let mode=std::env::var("TEST_MODE").unwrap_or_default();'
s=repl(s,k,'''    if resumable {
        resume_probe(s,&mut replay,exact)?;
    }
'''+k)
s+='''
fn resume_probe(s:&mut String,replay:&mut String,mut exact:String)->Result<()> {
    const F: &str="var h=fast_filtered(ray.o.xyz,ray.d.xyz,FAR,false,ray.medium.w,ray.state.y,low,0.0,precise_departure);";
    const R: &str="var h=trace_filtered(ray.o.xyz,ray.d.xyz,FAR,false,ray.medium.w,ray.state.y,low,0.0,precise_departure);";
    let tail=s.find("fn fast_filtered(").ok_or("missing fast trace")?;
    let (a,b)=s.split_at(tail);
    let mut fast=a.to_owned();
    replace_once(&mut fast,F,&format!("resume_lane=i; {F}"))?;
    replace_once(&mut fast,"if order==4u {rays[i].state.w|=REPLAY;return;}","if order==4u {resume_tickets[i].valid=0u;rays[i].state.w|=REPLAY;return;}")?;
    let mut trace=b.to_owned();
    replace_once(&mut trace,"if order==4u {return Hit(end,MISS,REPLAY);}","if order==4u {resume_tickets[resume_lane]=ResumeTicket(1u,cursor-1u,i,result.distance,result.index,result.error,best_shell,select(0u,1u,best_orientation));return Hit(end,MISS,REPLAY);}")?;
    *s=fast+&trace;
    replace_once(replay,R,&format!("{R}"))?;
    replace_once(replay,R,"var h=resume_filtered(ray.o.xyz,ray.d.xyz,FAR,false,ray.medium.w,ray.state.y,low,0.0,precise_departure,i);")?;
    replace_once(&mut exact,"fn trace_filtered(","fn resume_filtered(")?;
    replace_once(&mut exact,"precise_departure:bool) -> Hit {","precise_departure:bool,lane:u32) -> Hit {")?;
    replace_once(&mut exact,"    var result=Hit(end,MISS,0u);",r#"    let ticket=resume_tickets[lane];
    resume_tickets[lane].valid=0u;
    var candidate_resume=false;
    if ticket.valid==1u && ticket.leaf<arrayLength(&nodes) && ticket.index<arrayLength(&triangles) {
        let leaf=nodes[ticket.leaf];
        candidate_resume=leaf.count>0u && ticket.slot<leaf.count;
    }
    if !candidate_resume {return trace_filtered(o,d,end,any,medium,excluded,origin_low,only,precise_departure);}
    var result=Hit(ticket.distance,ticket.index,ticket.err);"#)?;
    let ana=exact.find("    for (var slot=0u;").ok_or("missing analytic prefix")?;
    let end=exact.find("    var previous_plane").ok_or("missing previous plane")?;
    exact.replace_range(ana..end,"");
    replace_once(&mut exact,"    var best_shell=0.0;","    var best_shell=ticket.shell;")?;
    replace_once(&mut exact,"    var best_orientation=false;","    var best_orientation=ticket.orientation==1u;")?;
    replace_once(&mut exact,"    var cursor=0u;","    var cursor=ticket.leaf;")?;
    replace_once(&mut exact,"for(var i=0u;i<node.count;i++)","for(var i=select(0u,ticket.slot,cursor-1u==ticket.leaf);i<node.count;i++)")?;
    s.push_str(r#"
struct ResumeTicket {valid:u32,leaf:u32,slot:u32,distance:f32,index:u32,err:u32,shell:f32,orientation:u32}
@group(0) @binding(14) var<storage,read_write> resume_tickets:array<ResumeTicket>;
var<private> resume_lane:u32;
"#);
    s.push_str(&exact);
    Ok(())
}
'''
s=s.replace('    replace_once(replay,R,&format!("{R}"))?;\n','')
p.write_text(s)
p=Path('same-device.sample.rs');s=p.read_text();k='4*u32::from(tag.contains("safe"))';s=repl(s,k,k+'+16*u32::from(tag.contains("resume"))');p.write_text(s)
