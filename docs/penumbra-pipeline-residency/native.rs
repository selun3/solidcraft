// Native isolated witness using the exact runtime pipeline-cache module.
// No application, private geometry, or installed executable is loaded.
#[path = "../../crates/gpu/src/wavefront/pipeline_cache.rs"]
mod pipeline_cache;
use pipeline_cache::{PipelineCache, Pipelines};
use std::{
    error::Error,
    sync::Arc,
    time::{Duration, Instant},
};
use wgpu as w;
type R<T> = Result<T, Box<dyn Error + Send + Sync>>;

fn wait(d: &w::Device) -> R<()> {
    d.poll(w::PollType::Wait { submission_index: None, timeout: Some(Duration::from_secs(30)) })?;
    Ok(())
}
fn compile(d: &w::Device, src: &str, bindings: u32) -> R<Arc<Pipelines>> {
    let allocation = d.push_error_scope(w::ErrorFilter::OutOfMemory);
    let validation = d.push_error_scope(w::ErrorFilter::Validation);
    let p = Arc::new(Pipelines::new(d, src, bindings, false, |_| Ok::<(), std::convert::Infallible>(()))?);
    let validation = validation.pop();
    let allocation = allocation.pop();
    if let Some(e) = pollster::block_on(allocation).or(pollster::block_on(validation)) {
        return Err(e.into());
    }
    Ok(p)
}
fn run(d: &w::Device, q: &w::Queue, p: &Pipelines, seed: u32) -> R<u32> {
    use w::BufferUsages as B;
    use w::util::DeviceExt;
    let buf = |usage| d.create_buffer_init(&w::util::BufferInitDescriptor { label: None, contents: &[0; 16], usage });
    let params = buf(B::UNIFORM);
    let tri = buf(B::STORAGE);
    let nodes = buf(B::STORAGE);
    let rays = buf(B::STORAGE);
    let q0 = buf(B::STORAGE);
    let q1 = buf(B::STORAGE);
    let film = d.create_buffer_init(&w::util::BufferInitDescriptor { label: None, contents: &seed.to_le_bytes(), usage: B::STORAGE | B::COPY_SRC });
    let studio = buf(B::UNIFORM);
    let read = d.create_buffer(&w::BufferDescriptor { label: None, size: 4, usage: B::MAP_READ | B::COPY_DST, mapped_at_creation: false });
    let all = [&params, &tri, &nodes, &rays, &q0, &q1, &film, &studio];
    let entries: Vec<_> = all.iter().enumerate().map(|(i, b)| w::BindGroupEntry { binding: i as u32, resource: b.as_entire_binding() }).collect();
    let group = d.create_bind_group(&w::BindGroupDescriptor { label: None, layout: &p.layout, entries: &entries });
    let mut enc = d.create_command_encoder(&Default::default());
    for pipe in [&p.primary, &p.intersect, &p.shade, &p.shadow, &p.sum] {
        let mut pass = enc.begin_compute_pass(&Default::default());
        pass.set_pipeline(pipe);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(1, 1, 1);
    }
    enc.copy_buffer_to_buffer(&film, 0, &read, 0, 4);
    q.submit([enc.finish()]);
    let slice = read.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(w::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    wait(d)?;
    rx.recv_timeout(Duration::from_secs(5))??;
    let value = u32::from_le_bytes(slice.get_mapped_range()?[..4].try_into()?);
    read.unmap();
    Ok(value)
}
const PROBE: &str = r#"
@group(0) @binding(6) var<storage,read_write> film:array<u32>;
@compute @workgroup_size(1) fn primary(){film[0]+=1u;}
@compute @workgroup_size(1) fn intersect(){film[0]*=3u;}
@compute @workgroup_size(1) fn shade(){film[0]+=7u;}
@compute @workgroup_size(1) fn shadow(){film[0]^=13u;}
@compute @workgroup_size(1) fn accumulate(){film[0]+=11u;}
"#;

fn main() -> R<()> {
    let mut id = w::InstanceDescriptor::new_without_display_handle();
    id.backends = w::Backends::VULKAN;
    let instance = w::Instance::new(id);
    let a = pollster::block_on(instance.enumerate_adapters(w::Backends::VULKAN))
        .into_iter()
        .find(|a| {
            let i = a.get_info();
            i.vendor == 0x1002 && i.device == 0x7550 && i.backend == w::Backend::Vulkan
        })
        .ok_or("Radeon RX 9070 XT not found")?;
    println!("adapter {:?}", a.get_info());
    let (d, q) = pollster::block_on(a.request_device(&w::DeviceDescriptor {
        required_limits: w::Limits {
            max_storage_buffers_per_shader_stage: 8.min(a.limits().max_storage_buffers_per_shader_stage),
            ..w::Limits::downlevel_defaults()
        },
        ..Default::default()
    }))?;
    let cache = PipelineCache::default();
    let p = compile(&d, PROBE, 8)?;
    assert!(cache.lookup(PROBE, 8).is_none());
    cache.publish(PROBE, 8, &p);
    let hit = cache.lookup(PROBE, 8).ok_or("missing hit")?;
    assert!(Arc::ptr_eq(&p, &hit));
    assert!(cache.lookup(PROBE, 9).is_none());
    let other = format!("{PROBE}\n// other variant");
    assert!(cache.lookup(&other, 8).is_none());
    for seed in [0u32, 1, 42, 1234567] {
        let reference = ((seed + 1) * 3 + 7 ^ 13) + 11;
        assert_eq!(run(&d, &q, &p, seed)?, reference);
        assert_eq!(run(&d, &q, &hit, seed)?, reference);
    }
    let p2 = compile(&d, &other, 8)?;
    cache.publish(&other, 8, &p2);
    assert!(cache.lookup(PROBE, 8).is_none());
    assert!(Arc::ptr_eq(&p2, &cache.lookup(&other, 8).ok_or("missing replacement")?));
    assert_eq!(run(&d, &q, &hit, 42)?, ((42 + 1) * 3 + 7 ^ 13) + 11);
    println!("probe: 9 independent dispatch chains exact; hit, source/layout miss, replacement and live old handle passed");

    // Assemble the base real shader just as Run::new does (no optional
    // textures/HDR/caustics, aging branch disabled but definitions present).
    let mut shader = concat!(
        include_str!("../../crates/gpu/src/wavefront/wavefront.wgsl"),
        "\n",
        include_str!("../../crates/gpu/src/wavefront/smooth_interface.wgsl"),
        "\n",
        include_str!("../../crates/gpu/src/wavefront/rough_interface.wgsl"),
        "\n",
        include_str!("../../crates/gpu/src/wavefront/hdr_stub.wgsl")
    )
    .to_owned();
    shader.push_str(include_str!("../../crates/gpu/src/path/aging.wgsl").split_once("fn aged_surface(").ok_or("aging marker absent")?.0);
    shader.push_str(include_str!("../../crates/gpu/src/wavefront/aging_wavefront.wgsl"));
    let real = PipelineCache::default();
    for (run, reuse) in [false, true, true, false].into_iter().enumerate() {
        let start = Instant::now();
        let p = if reuse { real.lookup(&shader, 8) } else { None };
        let hit = p.is_some();
        let p = match p {
            Some(p) => p,
            None => compile(&d, &shader, 8)?,
        };
        if reuse || run == 0 {
            real.publish(&shader, 8, &p);
        }
        println!("PIPELINE_CSV,{run},{reuse},{hit},{:.6}", start.elapsed().as_secs_f64() * 1000.);
        std::hint::black_box(p);
    }
    assert!(real.lookup(&shader, 8).is_some());
    assert!(real.lookup(&shader, 9).is_none());
    assert!(real.lookup(&shader.replace("const AGING_ENABLED: bool = false;", "const AGING_ENABLED: bool = true;"), 8).is_none());
    println!("actual base Penumbra shader: all five pipelines valid; exact source and layout key verified");
    Ok(())
}
