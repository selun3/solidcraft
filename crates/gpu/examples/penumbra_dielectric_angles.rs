//! Exercise the production dielectric WGSL on Vulkan against Snell and Fresnel in f64.
//! Pass --software to require the CPU Vulkan adapter. Default requires hardware.
// Display-only optics, independent of geometry and saved designs.
#![allow(clippy::disallowed_methods)]
use std::{borrow::Cow, sync::mpsc, time::Duration};
use wgpu::util::DeviceExt;

const SOURCE: &str = concat!(
    include_str!("../src/wavefront/smooth_interface.wgsl"),
    r#"
@group(0) @binding(0) var<storage, read> cases: array<vec4<f32>>;
@group(0) @binding(1) var<storage, read_write> results: array<vec4<f32>>;
@compute @workgroup_size(1)
fn probe(@builtin(global_invocation_id) id: vec3<u32>) {
    let c = cases[id.x];
    let d = vec3(sqrt(max(0.0, 1.0-c.z*c.z)), 0.0, -c.z);
    let s = smooth_interface(d,vec3(0.0,0.0,1.0),c.x,c.y,c.w);
    results[id.x*2u] = vec4(s.direction,s.weight);
    results[id.x*2u+1u] = vec4(s.reflectance,select(0.0,1.0,s.transmitted),0.0,0.0);
}
"#
);

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn reference(case: [f32; 4]) -> [f64; 6] {
    let [ni, nt, ci, u] = case.map(f64::from);
    let si = (1.0 - ci * ci).sqrt();
    if ni == nt {
        return [si, 0., -ci, 1., 0., 1.];
    }
    let st = ni * si / nt;
    if st >= 1.0 {
        return [si, 0., ci, 1., 1., 0.];
    }
    let ct = (1. - st * st).sqrt();
    let r = |a: f64, b: f64| ((a - b) / (a + b)).powi(2);
    let f = (r(ni * ci, nt * ct) + r(nt * ci, ni * ct)) / 2.;
    if u < f { [si, 0., ci, 1., f, 0.] } else { [st, 0., -ct, (ni / nt).powi(2), f, 1.] }
}
fn upload(device: &wgpu::Device, data: &[u32], usage: wgpu::BufferUsages) -> wgpu::Buffer {
    let contents: Vec<_> = data.iter().flat_map(|v| v.to_le_bytes()).collect();
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: &contents, usage })
}
fn main() -> Result<()> {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(descriptor);
    let software = std::env::args().any(|a| a == "--software");
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions { force_fallback_adapter: software, ..Default::default() }))?;
    let info = adapter.get_info();
    println!("{} {:?}", info.name, info.device_type);
    if !matches!(
        (software, info.device_type),
        (true, wgpu::DeviceType::Cpu) | (false, wgpu::DeviceType::DiscreteGpu | wgpu::DeviceType::IntegratedGpu | wgpu::DeviceType::VirtualGpu)
    ) {
        return Err("unexpected Vulkan adapter".into());
    }
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))?;

    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(SOURCE)) });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &shader,
        entry_point: Some("probe"),
        compilation_options: Default::default(),
        cache: None,
    });
    let mut cases = Vec::new();
    for (ni, nt) in [(1_f32, 1.52_f32), (1.52, 1.), (1.52, 1.33), (1.33, 1.52), (1.33, 1.33)] {
        let mut cosines = vec![1., 0.9, 0.5, 0.1, 0.];
        if ni > nt {
            let critical = (1. - (nt / ni).powi(2)).sqrt();
            // Stay clear of the f32 branch ambiguity at exactly the critical angle.
            cosines.extend([critical - 0.001, critical + 0.001]);
        }
        for ci in cosines {
            for u in [0., 0.5, 0.99999] {
                cases.push([ni, nt, ci, u]);
            }
        }
    }
    let input = upload(&device, &cases.iter().flatten().map(|x| x.to_bits()).collect::<Vec<_>>(), wgpu::BufferUsages::STORAGE);
    let output = upload(&device, &vec![0; cases.len() * 8], wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
    let size = output.size();
    let readout = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let entries = [(0, &input), (1, &output)].map(|(binding, buffer)| wgpu::BindGroupEntry { binding, resource: buffer.as_entire_binding() });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &pipeline.get_bind_group_layout(0), entries: &entries });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(cases.len().try_into()?, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &readout, 0, size);
    let index = queue.submit([encoder.finish()]);
    let (tx, rx) = mpsc::channel();
    let slice = readout.slice(..);
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = tx.send(result);
    });
    device.poll(wgpu::PollType::Wait { submission_index: Some(index), timeout: Some(Duration::from_secs(10)) })?;
    rx.recv_timeout(Duration::from_secs(5))??;
    let bytes = slice.get_mapped_range()?;
    let read = |i: usize| {
        let j = i * 4;
        f32::from_le_bytes([bytes[j], bytes[j + 1], bytes[j + 2], bytes[j + 3]])
    };
    let mut worst = 0_f64;
    for (i, &case) in cases.iter().enumerate() {
        for (j, expected) in reference(case).into_iter().enumerate() {
            let got = f64::from(read(8 * i + j));
            let error = (expected - got).abs();
            if !got.is_finite() || error > 0.00002 || (j == 5 && error != 0.) {
                return Err(format!("case {case:?} channel {j}: expected {expected}, got {got}").into());
            }
            worst = worst.max(error);
        }
    }
    println!("{} cases passed, maximum absolute error {worst:e}", cases.len());
    Ok(())
}
