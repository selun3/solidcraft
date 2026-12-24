use std::{
    error::Error,
    time::{Duration, Instant},
};
use wgpu::{self as w, util::DeviceExt};
type R<T> = Result<T, Box<dyn Error>>;
const N: usize = 4096;
const NONE: u32 = u32::MAX;
const SIZES: [u32; 3] = [131_072, 524_288, 2_258_676];
struct Mesh {
    local: Vec<[[f32; 3]; 3]>,
    instances: Vec<[f32; 12]>,
}
type Q = ([f32; 3], [f32; 3], f32, u32);
fn wait(device: &w::Device, s: Option<w::SubmissionIndex>) -> R<()> {
    device.poll(w::PollType::Wait {
        submission_index: s,
        timeout: Some(Duration::from_secs(8)),
    })?;
    Ok(())
}
fn checkpoint(
    label: &str,
    device: &w::Device,
    idx: Option<w::SubmissionIndex>,
    alloc: w::ErrorScopeGuard,
    validation: w::ErrorScopeGuard,
) -> R<()> {
    let waited = if idx.is_some() {
        wait(device, idx)
    } else {
        Ok(())
    };
    let allocation = pollster::block_on(alloc.pop());
    let invalid = pollster::block_on(validation.pop());
    if let Some(e) = allocation {
        return Err(format!("{label}: {e}").into());
    }
    if let Some(e) = invalid {
        return Err(format!("{label}: {e}").into());
    }
    waited.map_err(|e| format!("{label}: {e}").into())
}
struct RtGeometry {
    local: Vec<[[f32; 3]; 3]>,
    verts: w::Buffer,
    blas: w::Blas,
    tlas: w::Tlas,
    capacity: usize,
    size: w::BlasTriangleGeometrySizeDescriptor,
}
fn prepare_as(
    device: &w::Device,
    queue: &w::Queue,
    m: &Mesh,
    previous: Option<RtGeometry>,
) -> R<RtGeometry> {
    let validation = device.push_error_scope(w::ErrorFilter::Validation);
    let alloc = device.push_error_scope(w::ErrorFilter::OutOfMemory);
    let start = Instant::now();
    let reuse = previous
        .as_ref()
        .is_some_and(|x| x.local == m.local && x.capacity == m.instances.len());
    let mut rt = match (reuse, previous) {
        (true, Some(x)) => x,
        _ => {
            let vb = m
                .local
                .iter()
                .flatten()
                .flatten()
                .copied()
                .flat_map(f32::to_le_bytes)
                .collect::<Vec<_>>();
            let verts = device.create_buffer_init(&w::util::BufferInitDescriptor {
                label: None,
                contents: &vb,
                usage: w::BufferUsages::BLAS_INPUT,
            });
            let size = w::BlasTriangleGeometrySizeDescriptor {
                vertex_format: w::VertexFormat::Float32x3,
                vertex_count: 3 * m.local.len() as u32,
                index_format: None,
                index_count: None,
                flags: w::AccelerationStructureGeometryFlags::empty(),
            };
            let blas = device.create_blas(
                &w::CreateBlasDescriptor {
                    label: None,
                    flags: w::AccelerationStructureFlags::PREFER_FAST_TRACE,
                    update_mode: w::AccelerationStructureUpdateMode::Build,
                },
                w::BlasGeometrySizeDescriptors::Triangles {
                    descriptors: vec![size.clone()],
                },
            );
            let tlas = device.create_tlas(&w::CreateTlasDescriptor {
                label: None,
                max_instances: m.instances.len() as u32,
                flags: w::AccelerationStructureFlags::PREFER_FAST_TRACE,
                update_mode: w::AccelerationStructureUpdateMode::Build,
            });
            RtGeometry {
                local: m.local.clone(),
                verts,
                blas,
                tlas,
                capacity: m.instances.len(),
                size,
            }
        }
    };
    for (i, tr) in m.instances.iter().enumerate() {
        rt.tlas[i] = Some(w::TlasInstance::new(&rt.blas, *tr, i as u32, 255));
    }
    checkpoint(
        "AS allocations",
        device,
        Some(queue.submit([])),
        alloc,
        validation,
    )?;
    let upload_us = start.elapsed().as_micros();
    let build = Instant::now();
    let v = device.push_error_scope(w::ErrorFilter::Validation);
    let a = device.push_error_scope(w::ErrorFilter::OutOfMemory);
    let mut enc = device.create_command_encoder(&Default::default());
    if reuse {
        enc.build_acceleration_structures(std::iter::empty::<&w::BlasBuildEntry<'_>>(), [&rt.tlas]);
    } else {
        let b = w::BlasBuildEntry {
            blas: &rt.blas,
            geometry: w::BlasGeometries::TriangleGeometries(vec![w::BlasTriangleGeometry {
                size: &rt.size,
                vertex_buffer: &rt.verts,
                first_vertex: 0,
                vertex_stride: 12,
                index_buffer: None,
                first_index: None,
                transform_buffer: None,
                transform_buffer_offset: None,
            }]),
        };
        enc.build_acceleration_structures([&b], [&rt.tlas]);
    }
    checkpoint(
        "AS build fence",
        device,
        Some(queue.submit([enc.finish()])),
        a,
        v,
    )?;
    println!(
        "hardware_setup_fenced_host_us={} geometry_pack_alloc_upload_us={upload_us} as_build_fence_us={} blas_reused={reuse} tlas_rebuilt=true",
        start.elapsed().as_micros(),
        build.elapsed().as_micros()
    );
    Ok(rt)
}
struct Hw {
    pipe: w::ComputePipeline,
    bind: w::BindGroup,
    out: w::Buffer,
}
fn hardware(device: &w::Device, queue: &w::Queue, rt: &RtGeometry, qs: &[Q]) -> R<Hw> {
    let input = qs
        .iter()
        .flat_map(|&(o, d, end, ex)| {
            [
                o[0].to_bits(),
                o[1].to_bits(),
                o[2].to_bits(),
                end.to_bits(),
                d[0].to_bits(),
                d[1].to_bits(),
                d[2].to_bits(),
                0,
                ex,
                rt.local.len() as u32,
                0,
                0,
            ]
        })
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>();
    hardware_input(device, queue, rt, &input, include_str!("probe.wgsl"))
}

fn hardware_input(
    device: &w::Device,
    queue: &w::Queue,
    rt: &RtGeometry,
    input: &[u8],
    shader: &str,
) -> R<Hw> {
    hardware_with_geometry(device, queue, rt, input, shader, None)
}

fn hardware_with_geometry(
    device: &w::Device,
    queue: &w::Queue,
    rt: &RtGeometry,
    input: &[u8],
    shader: &str,
    original: Option<&[u8]>,
) -> R<Hw> {
    hardware_with_context(device, queue, rt, input, shader, original, None)
}

fn hardware_with_context(
    device: &w::Device,
    queue: &w::Queue,
    rt: &RtGeometry,
    input: &[u8],
    shader: &str,
    original: Option<&[u8]>,
    context: Option<(&[u8], &[u8])>,
) -> R<Hw> {
    if input.is_empty() || input.len() % 48 != 0 {
        return Err("invalid ray records".into());
    }
    let start = Instant::now();
    let v = device.push_error_scope(w::ErrorFilter::Validation);
    let a = device.push_error_scope(w::ErrorFilter::OutOfMemory);
    let module = device.create_shader_module(w::ShaderModuleDescriptor {
        label: None,
        source: w::ShaderSource::Wgsl(shader.into()),
    });
    let pipe = device.create_compute_pipeline(&w::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &module,
        entry_point: Some("classify"),
        compilation_options: Default::default(),
        cache: None,
    });
    let pipeline_us = start.elapsed().as_micros();
    let ib = device.create_buffer_init(&w::util::BufferInitDescriptor {
        label: None,
        contents: input,
        usage: w::BufferUsages::STORAGE,
    });
    let out = device.create_buffer(&w::BufferDescriptor {
        label: None,
        size: input.len() as u64 / 48 * 16,
        usage: w::BufferUsages::STORAGE | w::BufferUsages::COPY_SRC | w::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let geometry = original.map(|bytes| {
        device.create_buffer_init(&w::util::BufferInitDescriptor {
            label: Some("winner triangle lookup"),
            contents: bytes,
            usage: w::BufferUsages::STORAGE,
        })
    });
    let mut entries = vec![
        w::BindGroupEntry {
            binding: 0,
            resource: rt.tlas.as_binding(),
        },
        w::BindGroupEntry {
            binding: 1,
            resource: ib.as_entire_binding(),
        },
        w::BindGroupEntry {
            binding: 2,
            resource: out.as_entire_binding(),
        },
    ];
    if let Some(buffer) = &geometry {
        entries.push(w::BindGroupEntry {
            binding: 3,
            resource: buffer.as_entire_binding(),
        });
    }
    let state = context.map(|(paths, camera)| {
        let upload = |contents, usage| {
            device.create_buffer_init(&w::util::BufferInitDescriptor {
                label: Some("frozen path state"),
                contents,
                usage,
            })
        };
        (
            upload(paths, w::BufferUsages::STORAGE),
            upload(camera, w::BufferUsages::UNIFORM),
        )
    });
    if let Some((paths, camera)) = &state {
        entries.push(w::BindGroupEntry {
            binding: 4,
            resource: paths.as_entire_binding(),
        });
        entries.push(w::BindGroupEntry {
            binding: 5,
            resource: camera.as_entire_binding(),
        });
    }
    let bind = device.create_bind_group(&w::BindGroupDescriptor {
        label: None,
        layout: &pipe.get_bind_group_layout(0),
        entries: &entries,
    });
    checkpoint("HW pipeline", device, Some(queue.submit([])), a, v)?;
    println!(
        "hardware_pipeline_buffer_fenced_host_us={} pipeline_create_host_us={pipeline_us} ray_upload_bind_fence_us={}",
        start.elapsed().as_micros(),
        start.elapsed().as_micros() - pipeline_us
    );
    Ok(Hw { pipe, bind, out })
}
type Pass<'a> = (&'a w::ComputePipeline, &'a w::BindGroup);
fn run_test(
    device: &w::Device,
    queue: &w::Queue,
    plan: &[Pass<'_>],
    out: &w::Buffer,
    expected: &[[u8; 2]],
    name: &str,
    ts: bool,
    n: u32,
) -> R<usize> {
    use sha2::{Digest, Sha256};
    use w::BufferUsages as B;
    let v = device.push_error_scope(w::ErrorFilter::Validation);
    let a = device.push_error_scope(w::ErrorFilter::OutOfMemory);
    let mk = |size, usage| {
        device.create_buffer(&w::BufferDescriptor {
            label: None,
            size,
            usage,
            mapped_at_creation: false,
        })
    };
    let queries = ts.then(|| {
        device.create_query_set(&w::QuerySetDescriptor {
            label: None,
            ty: w::QueryType::Timestamp,
            count: n * 2,
        })
    });
    let res = ts.then(|| mk(n as u64 * 16, B::QUERY_RESOLVE | B::COPY_SRC));
    let res_rb = ts.then(|| mk(n as u64 * 16, B::MAP_READ | B::COPY_DST));
    let read = mk(N as u64 * 16, B::MAP_READ | B::COPY_DST);
    let start = Instant::now();
    let mut enc = device.create_command_encoder(&Default::default());
    for j in 0..n {
        for (i, (pipe, b)) in plan.iter().enumerate() {
            let timestamp_writes =
                queries
                    .as_ref()
                    .map(|query_set| w::ComputePassTimestampWrites {
                        query_set,
                        beginning_of_pass_write_index: (i == 0).then_some(j * 2),
                        end_of_pass_write_index: (i + 1 == plan.len()).then_some(j * 2 + 1),
                    });
            let mut p = enc.begin_compute_pass(&w::ComputePassDescriptor {
                label: None,
                timestamp_writes,
            });
            p.set_pipeline(pipe);
            p.set_bind_group(0, *b, &[]);
            p.dispatch_workgroups(N as u32 / 64, 1, 1);
        }
    }
    if let (Some(q), Some(r), Some(rb)) = (&queries, &res, &res_rb) {
        enc.resolve_query_set(q, 0..n * 2, r, 0);
        enc.copy_buffer_to_buffer(r, 0, rb, 0, n as u64 * 16);
    }
    enc.copy_buffer_to_buffer(out, 0, &read, 0, N as u64 * 16);
    checkpoint(
        "benchmark submit and fence",
        device,
        Some(queue.submit([enc.finish()])),
        a,
        v,
    )?;
    let wall = start.elapsed().as_micros();
    let get = |b: &w::Buffer| -> R<Vec<u8>> {
        let (tx, rx) = std::sync::mpsc::channel();
        let sl = b.slice(..);
        sl.map_async(w::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        wait(device, None)?;
        rx.recv_timeout(Duration::from_secs(2))??;
        Ok(sl.get_mapped_range()?.to_vec())
    };
    let buf = get(&read)?;
    let mut vis = Vec::new();
    for p in buf.chunks_exact(16) {
        if p[0] > 3 || p[4] > 3 || p[1..4] != [0; 3] || p[5..] != [0; 11] {
            return Err("software or hardware shader diagnostic".into());
        }
        vis.push([p[0], p[4]]);
    }
    assert_eq!(vis.len(), expected.len());
    let deferred = vis.iter().filter(|v| v[1] == 3).count();
    println!("mixed_fallback={deferred}");
    let diff = vis.iter().zip(expected).filter(|(x, y)| x != y).count();
    let sha = format!("{:x}", Sha256::digest(vis.as_flattened()));
    if let Some(buf) = &res_rb {
        let mut ns = get(buf)?
            .chunks_exact(16)
            .map(|p| {
                let a = u64::from_le_bytes(p[0..8].try_into()?);
                let b = u64::from_le_bytes(p[8..16].try_into()?);
                if b <= a {
                    return Err("nonpositive device elapsed time".into());
                };
                Ok((b - a) as f64 * f64::from(queue.get_timestamp_period()))
            })
            .collect::<R<Vec<f64>>>()?;
        ns.sort_by(f64::total_cmp);
        println!(
            "trial={name} dispatch_batches={n} rays_per_batch={N} gpu_p50_ns={:.0} gpu_p95_ns={:.0} gpu_total_ns={:.0} submit_and_copy_host_us={wall} difference={diff} sha={sha}",
            ns[ns.len() / 2],
            ns[(ns.len() * 95).div_ceil(100) - 1],
            ns.iter().sum::<f64>()
        );
    } else {
        println!(
            "trial={name} dispatch_batches={n} rays_per_batch={N} no_gpu_timestamps=true submit_and_copy_host_us={wall} difference={diff} sha={sha}"
        );
    }
    Ok(diff)
}
fn fixture(n: u32) -> Mesh {
    let mut local = Vec::with_capacity(n as usize);
    for primitive in 0..n {
        let i = primitive / 2;
        let x = (i % 2048) as f32 * 2.;
        let y = (i / 2048) as f32 * 2.;
        // Each cell has an optical face and a second opaque face.
        // Vary the separation independently of the eight query classes.
        let z = if primitive % 2 == 0 {
            0.0
        } else {
            [0.0, -0.0001, 0.0001, -f32::EPSILON][(i / 8 % 4) as usize]
        };
        local.push([[x, y, z], [x + 1., y, z], [x, y + 1., z]]);
    }
    Mesh {
        local,
        instances: vec![[1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0.]],
    }
}
fn queries(n: u32, phase: u32, dx: f32) -> (Vec<Q>, Vec<[u8; 2]>) {
    (0..N as u32)
        .map(|k| {
            let i = k.wrapping_mul(1_048_583).wrapping_add(phase * 82_069) % (n / 2);
            let sx = (i % 2048) as f32 * 2. + dx;
            let sy = (i / 2048) as f32 * 2.;
            let ox = sx + if k % 8 == 1 { 1.375 } else { 0.25 };
            let cap = if k % 8 == 3 { 0.5 } else { 1.25 };
            let (excluded, expected) = match k % 8 {
                1 | 3 => (NONE, 0),
                2 | 6 => (2 * i, 1),
                4 | 5 => (2 * i + 1, 2),
                _ => (NONE, 3),
            };
            (
                ([ox, sy + 0.25, 1.], [0., 0., -1.], cap, excluded),
                [
                    expected,
                    if expected == 3 {
                        match i / 8 % 4 {
                            1 => 2, // optical in front
                            2 => 1, // opaque in front
                            _ => 3, // contact or one ULP: require fallback
                        }
                    } else {
                        expected
                    },
                ],
            )
        })
        .unzip()
}
#[test]
fn fixture_classes() {
    for n in SIZES {
        let m = fixture(n);
        assert_eq!(m.local.len(), n as usize);
        for phase in 0..5 {
            let (q, e) = queries(n, phase, 0.);
            assert_eq!(q.len(), N);
            for route in 1..=3 {
                assert!(e.contains(&[3, route]));
            }
            for class in 0..4 {
                assert_eq!(e.iter().filter(|v| v[0] == class).count(), N / 4);
            }
        }
    }
    println!("fixture sizes and oracle classes PASS");
}

#[test]
#[ignore = "requires an idle RADV RX 9070 XT and explicit experimental feature opt-in"]
fn classify_contacts() -> R<()> {
    let (device, queue) = pinned_device(SIZES[2])?;
    for n in SIZES {
        println!(
            "geometry_begin triangles={n} vertex_payload_bytes={}",
            36 * u64::from(n)
        );
        let mut m = fixture(n);
        let rt = prepare_as(&device, &queue, &m, None)?;
        for phase in 0..4 {
            let (q, e) = queries(n, phase, 0.);
            let h = hardware(&device, &queue, &rt, &q)?;
            assert_eq!(
                run_test(
                    &device,
                    &queue,
                    &[(&h.pipe, &h.bind)],
                    &h.out,
                    &e,
                    &format!("static_{n}_{phase}"),
                    true,
                    32
                )?,
                0
            );
        }
        m.instances[0][3] = 0.5;
        let rt = prepare_as(&device, &queue, &m, Some(rt))?;
        let (q, e) = queries(n, 4, 0.5);
        let h = hardware(&device, &queue, &rt, &q)?;
        assert_eq!(
            run_test(
                &device,
                &queue,
                &[(&h.pipe, &h.bind)],
                &h.out,
                &e,
                &format!("moved_{n}"),
                true,
                32
            )?,
            0
        );
        // Move the entire optical layer behind the origins. A stale BLAS must fail.
        for tri in m.local.iter_mut().step_by(2) {
            for vertex in tri {
                vertex[2] += 2.0;
            }
        }
        let rt = prepare_as(&device, &queue, &m, Some(rt))?;
        let (q, mut e) = queries(n, 0, 0.5);
        for mask in &mut e {
            *mask = [mask[0] & 1; 2];
        }
        let h = hardware(&device, &queue, &rt, &q)?;
        assert_eq!(
            run_test(
                &device,
                &queue,
                &[(&h.pipe, &h.bind)],
                &h.out,
                &e,
                &format!("changed_{n}"),
                true,
                32
            )?,
            0
        );
    }
    println!("native_scale_qualified");
    Ok(())
}

fn pinned_device(highest: u32) -> R<(w::Device, w::Queue)> {
    assert_eq!(std::env::var("RT_WITNESS_EXCLUSIVE").as_deref(), Ok("1"));
    let mut desc = w::InstanceDescriptor::new_without_display_handle();
    desc.backends = w::Backends::VULKAN;
    let instance = w::Instance::new(desc);
    let mut set = pollster::block_on(instance.enumerate_adapters(w::Backends::VULKAN))
        .into_iter()
        .filter(|a| {
            let i = a.get_info();
            i.vendor == 0x1002
                && i.device == 0x7550
                && i.name.contains("RX 9070 XT")
                && i.driver.to_ascii_lowercase().contains("radv")
        });
    let adapter = set.next().ok_or("pinned Radeon missing")?;
    if set.next().is_some() {
        return Err("multiple matching adapters".into());
    }
    let info = adapter.get_info();
    let caps = adapter.limits();
    println!(
        "adapter={:?} driver={} {} api_max_blas={} api_max_buffer={}",
        info.name,
        info.driver,
        info.driver_info,
        caps.max_blas_primitive_count,
        caps.max_buffer_size
    );
    // wgpu validation conservatively counts vertex_count for unindexed BLAS.
    let vertex_envelope = highest
        .checked_mul(3)
        .ok_or("unindexed RT limit overflow")?;
    if caps.max_blas_primitive_count < vertex_envelope
        || caps.max_buffer_size < 36 * u64::from(highest)
    {
        return Err("scene exceeds adapter limits".into());
    }
    let feat = w::Features::EXPERIMENTAL_RAY_QUERY | w::Features::TIMESTAMP_QUERY;
    if !adapter.features().contains(feat) {
        return Err("ray queries or timestamps unavailable".into());
    }
    let limits = w::Limits {
        max_blas_geometry_count: 1,
        max_tlas_instance_count: 1,
        max_blas_primitive_count: vertex_envelope,
        max_acceleration_structures_per_shader_stage: 1,
        max_buffers_and_acceleration_structures_per_shader_stage: 7,
        max_storage_buffers_per_shader_stage: 6,
        ..w::Limits::downlevel_defaults()
    };
    // SAFETY: this isolated opt-in probe requires the experimental Vulkan ray query feature checked above.
    let (device, queue) = pollster::block_on(adapter.request_device(&w::DeviceDescriptor {
        label: Some("isolated large BLAS benchmark"),
        required_features: feat,
        required_limits: limits,
        experimental_features: unsafe { w::ExperimentalFeatures::enabled() },
        ..Default::default()
    }))?;
    Ok((device, queue))
}

#[path = "real/coverage.rs"]
mod coverage;

#[path = "real/scene.rs"]
mod scene;

#[path = "real/abba.rs"]
mod abba;

#[path = "real/parity.rs"]
mod parity;

#[path = "real/production.rs"]
mod production;
