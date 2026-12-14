//! Per-device, one-entry cache of immutable wavefront pipeline objects.
//! No buffers, bind groups, film, sample state, or scene data are retained.
use std::sync::{Arc, Mutex};

const MAX_SOURCE_BYTES: usize = 1 << 20;

pub(super) struct Pipelines {
    pub(super) layout: wgpu::BindGroupLayout,
    pub(super) primary: wgpu::ComputePipeline,
    pub(super) intersect: wgpu::ComputePipeline,
    pub(super) shade: wgpu::ComputePipeline,
    pub(super) shadow: wgpu::ComputePipeline,
    pub(super) sum: wgpu::ComputePipeline,
}

impl Pipelines {
    // Caller owns the setup validation/allocation scopes and publishes only
    // after they have both completed successfully.
    pub(super) fn new(device: &wgpu::Device, source: &str, bindings: u32) -> Self {
        let module = device
            .create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("wavefront proof"), source: wgpu::ShaderSource::Wgsl(source.into()) });
        let entries: Vec<_> = (0..bindings)
            .map(|binding| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: if binding == 0 || binding == 7 {
                        wgpu::BufferBindingType::Uniform
                    } else {
                        wgpu::BufferBindingType::Storage { read_only: binding <= 2 || binding >= 8 }
                    },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            })
            .collect();
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &entries });
        let pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        let pipe = |entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let primary = pipe("primary");
        let intersect = pipe("intersect");
        let shade = pipe("shade");
        let shadow = pipe("shadow");
        let sum = pipe("accumulate");
        Self { layout, primary, intersect, shade, shadow, sum }
    }
}

struct Entry {
    source: String,
    bindings: u32,
    pipelines: Arc<Pipelines>,
}

#[derive(Default)]
pub(super) struct PipelineCache {
    entry: Mutex<Option<Entry>>,
}

impl PipelineCache {
    pub(super) fn lookup(&self, source: &str, bindings: u32) -> Option<Arc<Pipelines>> {
        let guard = self.entry.try_lock().ok()?;
        let entry = guard.as_ref()?;
        (entry.bindings == bindings && entry.source == source).then(|| entry.pipelines.clone())
    }

    pub(super) fn publish(&self, source: &str, bindings: u32, pipelines: &Arc<Pipelines>) {
        if source.len() > MAX_SOURCE_BYTES {
            return;
        }
        let Ok(mut guard) = self.entry.try_lock() else { return };
        // A concurrent successful setup may already have populated this key.
        if guard.as_ref().is_some_and(|e| e.bindings == bindings && e.source == source) {
            return;
        }
        let mut key = String::new();
        if key.try_reserve_exact(source.len()).is_err() {
            return;
        }
        key.push_str(source);
        *guard = Some(Entry { source: key, bindings, pipelines: pipelines.clone() });
    }
}
