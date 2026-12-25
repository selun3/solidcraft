//! Bounded GPU display reconstruction. Only the filter kernel is shared with
//! the old path tracer. Penumbra owns the BVH, camera, guides and linear film.
use super::*;
const FILTER: &str = include_str!("../../path/denoise.wgsl");

fn guide_shader(threaded_active: bool) -> Result<String> {
    let source = [SHADER, "\n", include_str!("../display_guides.wgsl"), "\n", aging_program()?, include_str!("../aging_wavefront.wgsl")].concat();
    if threaded_active {
        // The guide pass binds the beauty BVH. A stack walker would read
        // the root escape index (one past the buffer) as its first child.
        threaded_bvh::shader(&source).ok_or_else(|| "incompatible threaded BVH display guide".into())
    } else {
        Ok(source)
    }
}

pub(in crate::wavefront) struct DisplayFilter {
    guide: wgpu::ComputePipeline,
    filter: wgpu::ComputePipeline,
}
impl Run {
    pub(in crate::wavefront) fn display_filter(&self) -> Result<DisplayFilter> {
        let d = &self.gpu.device;
        let guide = guide_shader(self.threaded_active)?;
        let allocation = d.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let validation = d.push_error_scope(wgpu::ErrorFilter::Validation);
        let make = |src: &str, name: &str| {
            let module = d.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(name), source: wgpu::ShaderSource::Wgsl(src.into()) });
            d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(name),
                layout: None,
                module: &module,
                entry_point: Some(name),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let pipes = DisplayFilter { guide: make(&guide, "display_primary"), filter: make(FILTER, "atrous") };
        finish_setup_scopes(validation, allocation)?;
        Ok(pipes)
    }

    pub(in crate::wavefront) fn filter_band(&self, pipes: &DisplayFilter, camera: &[u8], width: u32, raw: &[[f32; 4]]) -> Result<Vec<[f32; 4]>> {
        use wgpu::BufferUsages as B;
        let count = u32::try_from(raw.len())?;
        let bytes = u64::from(count) * 16;
        if count == 0 || width == 0 || !count.is_multiple_of(width) || bytes * 6 > self.gpu.geometry_binding_limit() {
            return Err("invalid Penumbra filter window".into());
        }
        let mut input = Vec::new();
        input.try_reserve_exact(bytes as usize)?;
        words(&mut input, raw.iter().flatten().copied());
        let d = &self.gpu.device;
        let allocation = d.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let validation = d.push_error_scope(wgpu::ErrorFilter::Validation);
        let init = |contents: &[u8], usage| d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents, usage });
        let empty = |size, usage| d.create_buffer(&wgpu::BufferDescriptor { label: None, size, usage, mapped_at_creation: false });
        let cam = init(camera, B::UNIFORM);
        let guides = empty(bytes * 6, B::STORAGE);
        let flag = empty(4, B::STORAGE | B::COPY_SRC);
        let src = init(&input, B::STORAGE);
        let tmp = empty(bytes, B::STORAGE | B::COPY_SRC);
        let mid = empty(bytes, B::STORAGE);
        let read = empty(bytes + 4, B::MAP_READ | B::COPY_DST);
        let mut enc = d.create_command_encoder(&Default::default());
        let mut dispatch = |pipe: &wgpu::ComputePipeline, entries: &[(u32, &wgpu::Buffer)]| {
            let entries: Vec<_> = entries.iter().map(|&(binding, b)| wgpu::BindGroupEntry { binding, resource: b.as_entire_binding() }).collect();
            let bind = d.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &pipe.get_bind_group_layout(0), entries: &entries });
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(pipe);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups(count.div_ceil(64), 1, 1);
        };
        dispatch(&pipes.guide, &[(0, &cam), (1, &self.primitive_buffer), (2, &self.bvh), (8, &guides), (9, &flag)]);
        for (step, a, b) in [(1, &src, &tmp), (2, &tmp, &mid), (4, &mid, &tmp)] {
            let params = [width, count / width, step, 0, count, 1, 1f32.to_bits(), 0, 0, count, 0, 0];
            let data: Vec<_> = params.into_iter().flat_map(u32::to_le_bytes).collect();
            let uniform = init(&data, B::UNIFORM);
            dispatch(&pipes.filter, &[(0, &uniform), (1, &guides), (2, a), (3, b)]);
        }
        enc.copy_buffer_to_buffer(&tmp, 0, &read, 0, bytes);
        enc.copy_buffer_to_buffer(&flag, 0, &read, bytes, 4);
        let cmd = enc.finish();
        finish_setup_scopes(validation, allocation)?;
        let index = self.gpu.queue.submit([cmd]);
        let slice = read.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        self.wait(index)?;
        rx.recv_timeout(Duration::from_secs(5))??;
        let mapped = slice.get_mapped_range()?;
        let (pixels, error) = mapped.split_at(bytes as usize);
        if error != [0; 4] {
            return Err("Penumbra guide ray failed during display filtering".into());
        }
        let mut result = Vec::new();
        result.try_reserve_exact(raw.len())?;
        for (p, original) in pixels.as_chunks::<16>().0.iter().zip(raw) {
            let rgba: [f32; 4] = std::array::from_fn(|i| f32::from_le_bytes(p.as_chunks::<4>().0[i]));
            if rgba[3] != original[3] || rgba.iter().any(|v| !v.is_finite() || *v < 0.) {
                return Err("invalid Penumbra denoised color or changed coverage".into());
            }
            result.push(rgba);
        }
        Ok(result)
    }
}
#[test]
fn penumbra_final_shader_variants_display() {
    let stack = guide_shader(false).unwrap();
    let threaded = guide_shader(true).unwrap();
    for source in [stack.as_str(), threaded.as_str(), FILTER] {
        let module = naga::front::wgsl::parse_str(source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(source)));
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&module).unwrap();
    }
}

#[test]
fn display_guides_match_the_uploaded_bvh_layout() {
    let stack = guide_shader(false).unwrap();
    let threaded = guide_shader(true).unwrap();
    let suffix = stack.strip_prefix(SHADER).unwrap();
    assert!(suffix.contains("fn display_primary("));
    assert_eq!(threaded, threaded_bvh::shader(SHADER).unwrap() + suffix);
    assert_eq!(stack.matches("nodes[stack[count]]").count(), 2);
    assert!(!threaded.contains("nodes[stack[count]]"));
    assert_eq!(threaded.matches("nodes[cursor]").count(), 2);
}
