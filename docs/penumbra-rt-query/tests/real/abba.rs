//! Shared-device ABBA on complete open segments, not a material renderer.
use super::*;
use std::io::Write;

// The captured buffer has already been partitioned. A second sort would
// permute coincident faces and break the primitive IDs in rays.bin.
fn nodes(m: &Mesh) -> Vec<u8> {
    fn build(rows: &mut Vec<[u32; 8]>, slot: usize, tris: &[[[f32; 3]; 3]], base: usize) {
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        for v in tris.iter().flatten() {
            for i in 0..3 {
                lo[i] = lo[i].min(v[i]);
                hi[i] = hi[i].max(v[i]);
            }
        }
        let (start, count) = if tris.len() <= 4 {
            (base, tris.len())
        } else {
            let child = rows.len();
            rows.extend([[0; 8]; 2]);
            let mid = tris.len() / 2;
            build(rows, child, &tris[..mid], base);
            build(rows, child + 1, &tris[mid..], base + mid);
            (child, 0)
        };
        rows[slot] = [
            lo[0].to_bits(),
            lo[1].to_bits(),
            lo[2].to_bits(),
            start as u32,
            hi[0].to_bits(),
            hi[1].to_bits(),
            hi[2].to_bits(),
            count as u32,
        ];
    }
    let mut rows = vec![[0; 8]];
    build(&mut rows, 0, &m.local, 0);
    rows.into_iter()
        .flatten()
        .flat_map(u32::to_le_bytes)
        .collect()
}

#[test]
fn odd_split_preserves_original_indices() {
    let m = fixture(9);
    let bytes = nodes(&m);
    let pairs: Vec<_> = bytes
        .chunks_exact(32)
        .map(|row| (row[12], row[28]))
        .collect();
    assert_eq!(pairs, [(1, 0), (0, 4), (3, 0), (4, 2), (6, 3)]);
}

fn software(device: &w::Device, queue: &w::Queue, m: &Mesh, geo: &[u8], rays: &[u8]) -> R<Hw> {
    use w::BufferUsages as B;
    let start = Instant::now();
    let tree = nodes(m);
    let build = start.elapsed().as_micros();
    let validation = device.push_error_scope(w::ErrorFilter::Validation);
    let alloc = device.push_error_scope(w::ErrorFilter::OutOfMemory);
    let input = |contents: &[u8]| {
        device.create_buffer_init(&w::util::BufferInitDescriptor {
            label: None,
            contents,
            usage: B::STORAGE,
        })
    };
    let triangles = input(geo);
    let nodes = input(&tree);
    let segments = input(rays);
    let out = device.create_buffer(&w::BufferDescriptor {
        label: None,
        size: rays.len() as u64 / 3,
        usage: B::STORAGE | B::COPY_SRC | B::COPY_DST,
        mapped_at_creation: false,
    });
    checkpoint(
        "BVH upload",
        device,
        Some(queue.submit([])),
        alloc,
        validation,
    )?;
    let upload = start.elapsed().as_micros() - build;
    let validation = device.push_error_scope(w::ErrorFilter::Validation);
    let alloc = device.push_error_scope(w::ErrorFilter::OutOfMemory);
    let module = device.create_shader_module(w::ShaderModuleDescriptor {
        label: None,
        source: w::ShaderSource::Wgsl(include_str!("bvh.wgsl").into()),
    });
    let pipe = device.create_compute_pipeline(&w::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &module,
        entry_point: Some("classify"),
        compilation_options: Default::default(),
        cache: None,
    });
    let entries: Vec<_> = [&nodes, &segments, &out, &triangles]
        .into_iter()
        .enumerate()
        .map(|(i, b)| w::BindGroupEntry {
            binding: i as u32,
            resource: b.as_entire_binding(),
        })
        .collect();
    let bind = device.create_bind_group(&w::BindGroupDescriptor {
        label: None,
        layout: &pipe.get_bind_group_layout(0),
        entries: &entries,
    });
    checkpoint(
        "BVH pipeline",
        device,
        Some(queue.submit([])),
        alloc,
        validation,
    )?;
    let total = start.elapsed().as_micros();
    println!(
        "arm=A nodes={} build_us={build} upload_fence_us={upload} pipeline_bind_us={} setup_us={total}",
        tree.len() / 32,
        total - build - upload
    );
    Ok(Hw { pipe, bind, out })
}

#[test]
#[ignore = "exclusive RADV plus scene.py --prepare inputs"]
fn enumeration() -> R<()> {
    let root =
        std::path::PathBuf::from(std::env::var_os("RT_SCENE_DIR").ok_or("set RT_SCENE_DIR")?);
    for path in ["scene.bin", "bvh.bin", "fallback.txt"] {
        if root.join(path).exists() {
            return Err("use a fresh scene directory".into());
        }
    }
    let read = |file: &str, max: u64| -> R<Vec<u8>> {
        let path = root.join(file);
        if path.metadata()?.len() > max {
            return Err("oversized input".into());
        }
        Ok(std::fs::read(path)?)
    };
    let geo = read("geometry.bin", 144 * 262144)?;
    let m = coverage::mesh(&geo)?;
    let triangles = u32::try_from(m.local.len())?;
    let rays = read("rays.bin", 48_000_000)?;
    let count = scene::check_input(&rays, triangles)?;
    let start = Instant::now();
    let (device, queue) = pinned_device(triangles)?;
    println!(
        "triangles={triangles} rays={count} device_us={}",
        start.elapsed().as_micros()
    );
    let a = software(&device, &queue, &m, &geo, &rays)?;
    let start = Instant::now();
    let rt = prepare_as(&device, &queue, &m, None)?;
    let b = hardware_input(&device, &queue, &rt, &rays, include_str!("scene.wgsl"))?;
    println!(
        "arm=B setup_us={} blas_builds=1 tlas_builds=1",
        start.elapsed().as_micros()
    );
    let results = scene::measure(&device, &queue, &[&a, &b], &rays, triangles)?;
    for (name, bytes) in ["bvh.bin", "scene.bin"].into_iter().zip(results) {
        std::fs::File::create_new(root.join(name))?.write_all(&bytes)?;
    }
    Ok(())
}
