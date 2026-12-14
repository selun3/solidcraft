use std::{error::Error, fs, time::Duration};
use wgpu::{self as w, util::DeviceExt};
type R<T> = Result<T, Box<dyn Error>>;
fn wait(d: &w::Device) -> R<()> {
    d.poll(w::PollType::Wait { submission_index: None, timeout: Some(Duration::from_secs(30)) })?;
    Ok(())
}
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
        .ok_or("Radeon not found")?;
    println!("adapter {:?}", a.get_info());
    let (d, q) = pollster::block_on(a.request_device(&w::DeviceDescriptor {
        required_limits: w::Limits::downlevel_defaults(),
        required_features: w::Features::TIMESTAMP_QUERY | w::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS,
        ..Default::default()
    }))?;
    let mk = |size, usage| d.create_buffer(&w::BufferDescriptor { label: None, size, usage, mapped_at_creation: false });
    let n = 32768_u32;
    let out = mk(n as u64 * 8 * 4, w::BufferUsages::STORAGE | w::BufferUsages::COPY_SRC | w::BufferUsages::COPY_DST);
    let rd = mk(out.size(), w::BufferUsages::MAP_READ | w::BufferUsages::COPY_DST);
    let states = [0, 1].map(|_| {
        d.create_buffer_init(&w::util::BufferInitDescriptor {
            label: None,
            contents: &[0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0],
            usage: w::BufferUsages::STORAGE | w::BufferUsages::INDIRECT | w::BufferUsages::COPY_DST,
        })
    });
    let qt = d.create_query_set(&w::QuerySetDescriptor { label: None, ty: w::QueryType::Timestamp, count: 2 });
    let timed = mk(16, w::BufferUsages::QUERY_RESOLVE | w::BufferUsages::COPY_SRC);
    let tr = mk(16, w::BufferUsages::MAP_READ | w::BufferUsages::COPY_DST);
    let m = d.create_shader_module(w::ShaderModuleDescriptor { label: None, source: w::ShaderSource::Wgsl(include_str!("probe.wgsl").into()) });
    let mkpipe = |name| {
        d.create_compute_pipeline(&w::ComputePipelineDescriptor {
            label: None,
            layout: None,
            module: &m,
            entry_point: Some(name),
            compilation_options: Default::default(),
            cache: None,
        })
    };
    let stage = mkpipe("stage_pass");
    let prod = mkpipe("producer");
    let mapped = |b: &w::Buffer| -> R<Vec<u8>> {
        let sl = b.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        sl.map_async(w::MapMode::Read, move |x| {
            let _ = tx.send(x);
        });
        wait(&d)?;
        rx.recv_timeout(Duration::from_secs(3))??;
        let v = sl.get_mapped_range()?.to_vec();
        b.unmap();
        Ok(v)
    };
    let cases = fs::read_to_string("medians.txt")?.lines().map(str::parse::<u32>).collect::<std::result::Result<Vec<_>, _>>()?;
    assert_eq!(cases.len(), 16);
    for (case, counts) in [cases[..8].to_vec(), cases[8..].to_vec(), vec![32768, 32768, 24576, 20480, 1024, 511, 63, 0]].into_iter().enumerate() {
        let mut times = [Vec::new(), Vec::new(), Vec::new()];
        let mut reference = None;
        for mode in [0, 1, 2, 2, 1, 0, 1, 0, 2, 2, 0, 1] {
            let tail = match mode {
                1 => 1,
                2 => 3,
                _ => 9,
            };
            let src = counts
                .iter()
                .enumerate()
                .map(|(i, &count)| {
                    let next = counts.get(i + 1).copied().unwrap_or(0);
                    assert!(count <= n && next <= count);
                    let bytes = [count, i as u32 * n, next, u32::from(i + 1 >= tail)].into_iter().flat_map(u32::to_le_bytes).collect::<Vec<_>>();
                    d.create_buffer_init(&w::util::BufferInitDescriptor { label: None, contents: &bytes, usage: w::BufferUsages::UNIFORM })
                })
                .collect::<Vec<_>>();
            let stage_g = (0..8)
                .map(|i| {
                    d.create_bind_group(&w::BindGroupDescriptor {
                        label: None,
                        layout: &stage.get_bind_group_layout(0),
                        entries: &[
                            w::BindGroupEntry { binding: 0, resource: src[i].as_entire_binding() },
                            w::BindGroupEntry { binding: 1, resource: out.as_entire_binding() },
                        ],
                    })
                })
                .collect::<Vec<_>>();
            let prod_g = (0..8)
                .map(|i| {
                    d.create_bind_group(&w::BindGroupDescriptor {
                        label: None,
                        layout: &prod.get_bind_group_layout(0),
                        entries: &[
                            w::BindGroupEntry { binding: 0, resource: src[i].as_entire_binding() },
                            w::BindGroupEntry { binding: 1, resource: out.as_entire_binding() },
                            w::BindGroupEntry { binding: 2, resource: states[(i + 1) % 2].as_entire_binding() },
                        ],
                    })
                })
                .collect::<Vec<_>>();
            let mut c = d.create_command_encoder(&Default::default());
            c.clear_buffer(&out, 0, None);
            c.write_timestamp(&qt, 0);
            for _ in 0..15 {
                for bounce in 0..8 {
                    let next = &states[(bounce + 1) % 2];
                    c.clear_buffer(next, 0, Some(4));
                    c.clear_buffer(next, 12, Some(4));
                    let args = &states[bounce % 2];
                    let indirect = bounce >= tail;
                    for j in 0..3 {
                        let mut p = c.begin_compute_pass(&Default::default());
                        if j == 2 {
                            p.set_pipeline(&prod);
                            p.set_bind_group(0, &prod_g[bounce], &[]);
                        } else {
                            p.set_pipeline(&stage);
                            p.set_bind_group(0, &stage_g[bounce], &[]);
                        }
                        if indirect {
                            p.dispatch_workgroups_indirect(args, 0);
                        } else {
                            p.dispatch_workgroups(n / 64, 1, 1);
                        }
                    }
                }
            }
            c.write_timestamp(&qt, 1);
            c.resolve_query_set(&qt, 0..2, &timed, 0);
            c.copy_buffer_to_buffer(&timed, 0, &tr, 0, 16);
            c.copy_buffer_to_buffer(&out, 0, &rd, 0, out.size());
            q.submit([c.finish()]);
            let r = mapped(&rd)?;
            let t = mapped(&tr)?;
            let t1 = u64::from_le_bytes(t[0..8].try_into()?);
            let t2 = u64::from_le_bytes(t[8..16].try_into()?);
            assert!(t2 > t1);
            times[mode].push((t2 - t1) as f64 * f64::from(q.get_timestamp_period()) / 1e6 / 15.);
            if reference.is_none() {
                assert_eq!(mode, 0);
                let count = r.chunks_exact(4).filter(|v| v != &[0, 0, 0, 0]).count();
                assert_eq!(count, counts.iter().sum::<u32>() as usize);
                reference = Some(r);
            } else {
                assert_eq!(r, reference.as_ref().unwrap().as_slice());
            }
        }
        println!("case={case} counts={counts:?} exact_output=12/12 arm_ms={times:?}");
    }
    Ok(())
}
