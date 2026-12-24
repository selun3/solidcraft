//! Local candidate coverage on full geometry, independent of the product binary.
use super::*;
use std::io::Write;

pub(super) fn mesh(bytes: &[u8]) -> R<Mesh> {
    if bytes.is_empty() || bytes.len() % 144 != 0 || bytes.len() > 144 * 262144 {
        return Err("invalid 36-float triangle stream".into());
    }
    let mut local = Vec::new();
    for row in bytes.chunks_exact(144) {
        let mut tri = [[0f32; 3]; 3];
        for (xyz, v) in tri.iter_mut().zip(row.chunks_exact(16)) {
            for (dst, src) in xyz.iter_mut().zip(v.chunks_exact(4)) {
                *dst = f32::from_le_bytes(src.try_into()?);
                if !dst.is_finite() {
                    return Err("nonfinite vertex".into());
                }
            }
        }
        local.push(tri);
    }
    Ok(Mesh {
        local,
        instances: vec![[1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0.]],
    })
}

#[test]
fn vertex_stride() -> R<()> {
    let mut bytes = vec![0u8; 288];
    bytes[184..188].copy_from_slice(&7.5f32.to_le_bytes());
    assert_eq!(mesh(&bytes)?.local[1][2], [0., 0., 7.5]);
    assert!(mesh(&bytes[1..]).is_err());
    Ok(())
}

#[test]
#[ignore = "exclusive RADV plus captured rays, launched by replay_pairs.py"]
fn final_pairs() -> R<()> {
    use w::BufferUsages as B;
    let root = std::path::PathBuf::from(std::env::var_os("RT_PAIR_DIR").ok_or("set RT_PAIR_DIR")?);
    let read = |file: &str, max: u64| -> R<Vec<u8>> {
        let path = root.join(file);
        if path.metadata()?.len() > max {
            return Err("oversized input".into());
        }
        Ok(std::fs::read(path)?)
    };
    let m = mesh(&read("geometry.bin", 144 * 262144)?)?;
    let rays = read("rays.bin", 48 * 1_000_000)?;
    let count = u32::try_from(rays.len() / 48)?;
    let (device, queue) = pinned_device(m.local.len() as u32)?;
    let rt = prepare_as(&device, &queue, &m, None)?;
    let hw = hardware_input(&device, &queue, &rt, &rays, include_str!("coverage.wgsl"))?;
    let readback = device.create_buffer(&w::BufferDescriptor {
        label: None,
        size: hw.out.size(),
        usage: B::COPY_DST | B::MAP_READ,
        mapped_at_creation: false,
    });
    let mut previous = None;
    for trial in 0..5 {
        let validation = device.push_error_scope(w::ErrorFilter::Validation);
        let alloc = device.push_error_scope(w::ErrorFilter::OutOfMemory);
        let start = Instant::now();
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&w::ComputePassDescriptor::default());
            pass.set_pipeline(&hw.pipe);
            pass.set_bind_group(0, &hw.bind, &[]);
            pass.dispatch_workgroups(count.div_ceil(64), 1, 1);
        }
        encoder.copy_buffer_to_buffer(&hw.out, 0, &readback, 0, hw.out.size());
        checkpoint(
            "coverage",
            &device,
            Some(queue.submit([encoder.finish()])),
            alloc,
            validation,
        )?;
        let fence = start.elapsed().as_micros();
        let (tx, rx) = std::sync::mpsc::channel();
        let slice = readback.slice(..);
        slice.map_async(w::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        wait(&device, None)?;
        rx.recv_timeout(Duration::from_secs(2))??;
        let output = slice.get_mapped_range()?.to_vec();
        readback.unmap();
        println!(
            "trial={trial} rays={count} dispatch_copy_fence_us={fence} map_copy_us={}",
            start.elapsed().as_micros() - fence
        );
        if previous.as_ref().is_some_and(|p| p != &output) {
            return Err("unstable candidate coverage".into());
        }
        previous = Some(output);
    }
    std::fs::File::create_new(root.join("hits.bin"))?.write_all(&previous.ok_or("no readback")?)?;
    Ok(())
}
