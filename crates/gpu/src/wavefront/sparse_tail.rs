//! Experimental selective indirect dispatch for expensive traversal passes.
//! Uses the existing incoming queue count without changing its layout or IDs.
const START_BOUNCE: u32 = 3;
pub(super) const RESERVE_BYTES: u64 = 64 * 1024;
const SHADER: &str = r#"
struct Queue { size: atomic<u32>, ids: array<u32> };
@group(0) @binding(0) var<storage, read_write> incoming: Queue;
@group(0) @binding(1) var<storage, read_write> args: array<u32, 3>;
@compute @workgroup_size(1)
fn prepare() {
    let count = min(atomicLoad(&incoming.size), arrayLength(&incoming.ids));
    args[0] = max(1u, count / 64u + u32(count % 64u != 0u));
    args[1] = 1u;
    args[2] = 1u;
}
"#;

pub(super) struct SparseTail {
    pipeline: wgpu::ComputePipeline,
    even: wgpu::BindGroup,
    odd: wgpu::BindGroup,
    args: wgpu::Buffer,
    completed_samples: u64,
    completed_prepares: u64,
}
impl SparseTail {
    pub(super) fn new(device: &wgpu::Device, q0: &wgpu::Buffer, q1: &wgpu::Buffer) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Penumbra sparse tail arguments"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("Penumbra sparse tail arguments"),
            layout: None,
            module: &module,
            entry_point: Some("prepare"),
            compilation_options: Default::default(),
            cache: None,
        });
        let args = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Penumbra indirect dispatch arguments"),
            size: 12,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::INDIRECT,
            mapped_at_creation: false,
        });
        let bind = |queue: &wgpu::Buffer| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &pipeline.get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: queue.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: args.as_entire_binding() },
                ],
            })
        };
        let even = bind(q0);
        let odd = bind(q1);
        Self { pipeline, even, odd, args, completed_samples: 0, completed_prepares: 0 }
    }
    pub(super) fn prepare(&self, encoder: &mut wgpu::CommandEncoder, bounce: u32) -> Option<&wgpu::Buffer> {
        if bounce < START_BOUNCE {
            return None;
        }
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, if bounce % 2 == 0 { &self.even } else { &self.odd }, &[]);
        pass.dispatch_workgroups(1, 1, 1);
        drop(pass);
        Some(&self.args)
    }
    pub(super) fn completed(&mut self, count: u32, depth: u32) {
        self.completed_samples += u64::from(count);
        self.completed_prepares += u64::from(count) * u64::from(depth.saturating_sub(START_BOUNCE));
    }
    pub(super) fn emit(&self) {
        eprintln!("PERF_SPARSE_TAIL,{},{},{}", self.completed_samples, self.completed_prepares, 2 * self.completed_prepares);
    }
}
