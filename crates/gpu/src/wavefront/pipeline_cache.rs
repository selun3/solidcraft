//! Per-device, bounded cache of immutable wavefront pipeline objects.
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

fn compile_stages<T, E>(check: impl Fn(&'static str) -> Result<(), E>, compile: impl Fn(&'static str) -> T) -> Result<[T; 5], E> {
    let pipe = |entry| -> Result<T, E> {
        check(entry)?;
        Ok(compile(entry))
    };
    let stages = [pipe("primary")?, pipe("intersect")?, pipe("shade")?, pipe("shadow")?, pipe("accumulate")?];
    check("pipeline_complete")?;
    Ok(stages)
}

impl Pipelines {
    // Caller owns the setup validation/allocation scopes and publishes only
    // after they have both completed successfully.
    pub(super) fn new<E>(device: &wgpu::Device, source: &str, bindings: u32, check: impl Fn(&'static str) -> Result<(), E>) -> Result<Self, E> {
        check("shader")?;
        let module = device
            .create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("wavefront proof"), source: wgpu::ShaderSource::Wgsl(source.into()) });
        check("layout")?;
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
        let [primary, intersect, shade, shadow, sum] = compile_stages(check, pipe)?;
        Ok(Self { layout, primary, intersect, shade, shadow, sum })
    }
}

struct Entry<T> {
    source: String,
    bindings: u32,
    pipelines: Arc<T>,
}

// Newest insertion first. Two slots suffice for alternating opaque and
// optical variants. Never retain more source bytes than the one-slot path.
struct Entries<T>([Option<Entry<T>>; 2]);

impl<T> Default for Entries<T> {
    fn default() -> Self {
        Self([None, None])
    }
}

impl<T> Entries<T> {
    fn lookup(&self, source: &str, bindings: u32) -> Option<Arc<T>> {
        self.0.iter().flatten().find(|e| e.bindings == bindings && e.source == source).map(|e| e.pipelines.clone())
    }

    fn publish(&mut self, source: &str, bindings: u32, pipelines: &Arc<T>, pair: bool) {
        // A concurrent successful setup may already have populated this key.
        if source.len() > MAX_SOURCE_BYTES || self.lookup(source, bindings).is_some() {
            return;
        }
        let mut key = String::new();
        if key.try_reserve_exact(source.len()).is_err() {
            return;
        }
        key.push_str(source);
        let previous = self.0[0].replace(Entry { source: key, bindings, pipelines: pipelines.clone() });
        self.0[1] = previous.filter(|e| pair && e.source.len() <= MAX_SOURCE_BYTES - source.len());
    }
}

#[derive(Default)]
pub(super) struct PipelineCache {
    entries: Mutex<Entries<Pipelines>>,
}

impl PipelineCache {
    pub(super) fn lookup(&self, source: &str, bindings: u32) -> Option<Arc<Pipelines>> {
        self.entries.try_lock().ok()?.lookup(source, bindings)
    }

    pub(super) fn publish(&self, source: &str, bindings: u32, pipelines: &Arc<Pipelines>) {
        let pair = std::env::var_os("SOLIDCRAFT_EXPERIMENTAL_PIPELINE_PAIR").is_some_and(|v| v == "1");
        if let Ok(mut guard) = self.entries.try_lock() {
            guard.publish(source, bindings, pipelines, pair);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipeline_build_checks_every_entry_before_work_and_before_publication() {
        use std::cell::RefCell;
        let events = RefCell::new(Vec::new());
        let built = compile_stages(
            |step| {
                events.borrow_mut().push((step, false));
                Ok::<_, ()>(())
            },
            |step| {
                events.borrow_mut().push((step, true));
                step
            },
        )
        .unwrap();
        assert_eq!(built, ["primary", "intersect", "shade", "shadow", "accumulate"]);
        let mut expected = built.into_iter().flat_map(|step| [(step, false), (step, true)]).collect::<Vec<_>>();
        expected.push(("pipeline_complete", false));
        assert_eq!(events.into_inner(), expected);
    }

    #[test]
    fn cancelled_pipeline_build_drops_partial_stages_before_returning() {
        use std::cell::Cell;
        struct Stage<'a>(&'a Cell<usize>);
        impl Drop for Stage<'_> {
            fn drop(&mut self) {
                self.0.set(self.0.get() + 1);
            }
        }
        for stop in 0..=5 {
            let built = Cell::new(0);
            let dropped = Cell::new(0);
            let result = compile_stages(
                |_| if built.get() == stop { Err("cancelled") } else { Ok(()) },
                |_| {
                    built.set(built.get() + 1);
                    Stage(&dropped)
                },
            );
            assert!(matches!(result, Err("cancelled")));
            assert_eq!(built.get(), stop);
            assert_eq!(dropped.get(), stop);
        }
    }

    #[test]
    fn pipeline_pair_matches_both_keys_and_preserves_live_handles_on_eviction() {
        let mut entries = Entries::default();
        let a = Arc::new(1);
        let b = Arc::new(2);
        entries.publish("opaque", 8, &a, true);
        entries.publish("optical", 8, &b, true);
        entries.publish("opaque", 8, &b, true);
        let live = entries.lookup("opaque", 8).unwrap();
        assert!(Arc::ptr_eq(&live, &a));
        assert!(entries.lookup("opaque", 9).is_none());
        assert!(entries.lookup("opaque ", 8).is_none());
        entries.publish("opaque", 9, &b, true);
        assert!(entries.lookup("opaque", 8).is_none());
        assert!(entries.lookup("optical", 8).is_some());
        assert!(entries.lookup("opaque", 9).is_some());
        drop(entries);
        assert!(Arc::ptr_eq(&live, &a));
    }

    #[test]
    fn pipeline_pair_obeys_combined_key_budget_and_single_slot_control() {
        let mut entries = Entries::default();
        let p = Arc::new(1);
        let large = "x".repeat(MAX_SOURCE_BYTES - 1);
        entries.publish("a", 8, &p, true);
        entries.publish(&large, 8, &p, true);
        assert!(entries.lookup("a", 8).is_some());
        entries.publish("bb", 8, &p, true);
        assert!(entries.lookup(&large, 8).is_none());
        entries.publish(&"x".repeat(MAX_SOURCE_BYTES + 1), 8, &p, true);
        assert!(entries.lookup("bb", 8).is_some());
        entries.publish("c", 8, &p, false);
        assert!(entries.lookup("bb", 8).is_none());
        assert!(entries.lookup("c", 8).is_some());
    }
}
