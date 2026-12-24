//! Geometric nearest ID and distance among all triangles on a captured segment.
use super::*;
use std::io::Write;
use std::path::Path;
use w::BufferUsages as B;

fn word(row: &[u8], i: usize) -> u32 {
    let k = 4 * i;
    u32::from_le_bytes([row[k], row[k + 1], row[k + 2], row[k + 3]])
}

fn scalar(row: &[u8], i: usize) -> f32 {
    f32::from_bits(word(row, i))
}

pub(super) fn check_input(rays: &[u8], triangles: u32) -> R<u32> {
    if rays.is_empty() || rays.len() % 48 != 0 || rays.len() > 48_000_000 {
        return Err("invalid segment stream length".into());
    }
    for ray in rays.chunks_exact(48) {
        let exclude = word(ray, 8);
        if !(0..8).all(|i| scalar(ray, i).is_finite())
            || !(4..7).any(|i| scalar(ray, i) != 0.0)
            || scalar(ray, 7) < 0.0
            || scalar(ray, 7) >= scalar(ray, 3)
            || (exclude != NONE && exclude >= triangles)
            || ray[36..].iter().any(|b| *b != 0)
        {
            return Err("invalid segment, exclusion or reserved fields".into());
        }
    }
    Ok(u32::try_from(rays.len() / 48)?)
}

fn check_hits(rays: &[u8], hits: &[u8], triangles: u32) -> R<()> {
    if hits.len() != rays.len() / 3 {
        return Err("incomplete scene output".into());
    }
    for (i, (ray, hit)) in rays.chunks_exact(48).zip(hits.chunks_exact(16)).enumerate() {
        let id = word(hit, 0);
        let distance = scalar(hit, 1);
        let count = word(hit, 2);
        let valid = if id == NONE {
            count == 0 && distance == scalar(ray, 3)
        } else {
            count > 0
                && id < triangles
                && id != word(ray, 8)
                && distance > scalar(ray, 7)
                && distance < scalar(ray, 3)
        };
        if !valid || word(hit, 3) as usize != i + 1 {
            return Err(format!("invalid scene hit {i}").into());
        }
    }
    Ok(())
}

#[test]
fn segment_contract() -> R<()> {
    let mut ray = [0u8; 48];
    ray[12..16].copy_from_slice(&12f32.to_le_bytes());
    ray[24..28].copy_from_slice(&1f32.to_le_bytes());
    assert_eq!(check_input(&ray, 2)?, 1);
    let mut hit = [0u8; 16];
    hit[4..8].copy_from_slice(&3f32.to_le_bytes());
    hit[8] = 1;
    hit[12] = 1;
    assert!(check_hits(&ray, &hit, 2).is_err()); // excluded primitive zero
    hit[0] = 1;
    check_hits(&ray, &hit, 2)?;
    hit[..4].copy_from_slice(&NONE.to_le_bytes());
    hit[4..8].copy_from_slice(&12f32.to_le_bytes());
    hit[8] = 0;
    check_hits(&ray, &hit, 2)?;
    hit[12] = 0;
    assert!(check_hits(&ray, &hit, 2).is_err());
    ray[28..32].copy_from_slice(&12f32.to_le_bytes());
    assert!(check_input(&ray, 2).is_err());
    Ok(())
}

fn readback(device: &w::Device, buffer: &w::Buffer) -> R<Vec<u8>> {
    let (tx, rx) = std::sync::mpsc::channel();
    let slice = buffer.slice(..);
    slice.map_async(w::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    wait(device, None)?;
    rx.recv_timeout(Duration::from_secs(2))??;
    let output = slice.get_mapped_range()?.to_vec();
    buffer.unmap();
    Ok(output)
}

fn fallback(root: &Path, reason: &str) -> R<()> {
    println!("scene_device_fallback={reason}");
    writeln!(
        std::fs::File::create_new(root.join("fallback.txt"))?,
        "{reason}"
    )?;
    Ok(())
}

#[test]
#[ignore = "exclusive RADV plus captured scene, launched by scene.py"]
fn full_scene() -> R<()> {
    let root =
        std::path::PathBuf::from(std::env::var_os("RT_SCENE_DIR").ok_or("set RT_SCENE_DIR")?);
    if root.join("scene.bin").exists() || root.join("fallback.txt").exists() {
        return Err("use a fresh scene directory".into());
    }
    let read = |file: &str, max: u64| -> R<Vec<u8>> {
        let path = root.join(file);
        if path.metadata()?.len() > max {
            return Err("oversized scene input".into());
        }
        Ok(std::fs::read(path)?)
    };
    let read_start = Instant::now();
    let m = coverage::mesh(&read("geometry.bin", 144 * 262144)?)?;
    let triangles = u32::try_from(m.local.len())?;
    let rays = read("rays.bin", 48_000_000)?;
    let count = check_input(&rays, triangles)?;
    println!(
        "files_decode_validate_us={}",
        read_start.elapsed().as_micros()
    );
    if std::env::var("RT_FORCE_FALLBACK").as_deref() == Ok("1") {
        return fallback(&root, "forced");
    }
    let setup = Instant::now();
    let (device, queue) = match pinned_device(triangles) {
        Ok(pair) => pair,
        Err(reason) => return fallback(&root, &reason.to_string()),
    };
    let init_us = setup.elapsed().as_micros();
    let rt = prepare_as(&device, &queue, &m, None)?;
    let hw = hardware_input(&device, &queue, &rt, &rays, include_str!("scene.wgsl"))?;
    println!(
        "triangles={triangles} rays={count} device_us={init_us} setup_including_device_us={}",
        setup.elapsed().as_micros()
    );
    let bytes = measure(
        &device, &queue, &hw.pipe, &hw.bind, &hw.out, &rays, triangles,
    )?;
    println!("blas_builds=1 tlas_builds=1");
    std::fs::File::create_new(root.join("scene.bin"))?.write_all(&bytes)?;
    Ok(())
}

pub(super) fn measure(
    device: &w::Device,
    queue: &w::Queue,
    pipe: &w::ComputePipeline,
    bind: &w::BindGroup,
    out: &w::Buffer,
    rays: &[u8],
    triangles: u32,
) -> R<Vec<u8>> {
    let count = check_input(rays, triangles)?;
    let start = Instant::now();
    let buffer = |size, usage| {
        device.create_buffer(&w::BufferDescriptor {
            label: None,
            size,
            usage,
            mapped_at_creation: false,
        })
    };
    let output = buffer(out.size(), B::COPY_DST | B::MAP_READ);
    let stamps = device.create_query_set(&w::QuerySetDescriptor {
        label: None,
        ty: w::QueryType::Timestamp,
        count: 18,
    });
    let resolve = buffer(18 * 8, B::QUERY_RESOLVE | B::COPY_SRC);
    let ticks = buffer(18 * 8, B::COPY_DST | B::MAP_READ);
    wait(device, Some(queue.submit([])))?;
    println!("timing_buffers_fence_us={}", start.elapsed().as_micros());
    let mut previous = None;
    for copy in [false, true] {
        let mut host = Vec::new();
        for trial in 0..9 {
            let validation = device.push_error_scope(w::ErrorFilter::Validation);
            let alloc = device.push_error_scope(w::ErrorFilter::OutOfMemory);
            let start = Instant::now();
            let mut enc = device.create_command_encoder(&Default::default());
            {
                let mut pass = enc.begin_compute_pass(&w::ComputePassDescriptor {
                    label: None,
                    timestamp_writes: Some(w::ComputePassTimestampWrites {
                        query_set: &stamps,
                        beginning_of_pass_write_index: Some(trial * 2),
                        end_of_pass_write_index: Some(trial * 2 + 1),
                    }),
                });
                pass.set_pipeline(pipe);
                pass.set_bind_group(0, bind, &[]);
                pass.dispatch_workgroups(count.div_ceil(64), 1, 1);
            }
            if copy {
                enc.copy_buffer_to_buffer(out, 0, &output, 0, out.size());
            }
            checkpoint(
                "scene",
                device,
                Some(queue.submit([enc.finish()])),
                alloc,
                validation,
            )?;
            let fence = start.elapsed().as_micros();
            host.push(fence);
            if copy {
                let hits = readback(device, &output)?;
                println!(
                    "copy=true trial={trial} map_copy_us={}",
                    start.elapsed().as_micros() - fence
                );
                check_hits(rays, &hits, triangles)?;
                if previous.as_ref().is_some_and(|p| p != &hits) {
                    return Err("unstable scene readback".into());
                }
            }
        }
        // Resolve timestamps in a separate submission. Keep the final output
        // of the no-copy series as the reference for all copied dispatches.
        let mut enc = device.create_command_encoder(&Default::default());
        enc.resolve_query_set(&stamps, 0..18, &resolve, 0);
        enc.copy_buffer_to_buffer(&resolve, 0, &ticks, 0, ticks.size());
        if !copy {
            enc.copy_buffer_to_buffer(out, 0, &output, 0, out.size());
        }
        wait(device, Some(queue.submit([enc.finish()])))?;
        if !copy {
            let hits = readback(device, &output)?;
            check_hits(rays, &hits, triangles)?;
            previous = Some(hits);
        }
        let timing = readback(device, &ticks)?;
        let mut gpu = Vec::new();
        for (i, pair) in timing.chunks_exact(16).enumerate() {
            let begin = u64::from_le_bytes(pair[..8].try_into()?);
            let end = u64::from_le_bytes(pair[8..].try_into()?);
            if end <= begin {
                return Err("nonpositive dispatch time".into());
            }
            let ns = (end - begin) as f64 * f64::from(queue.get_timestamp_period());
            gpu.push(ns);
            println!(
                "copy={copy} trial={i} gpu_ns={ns:.0} dispatch_fence_us={}",
                host[i]
            );
        }
        if gpu.len() != 9 {
            return Err("incomplete timestamp readback".into());
        }
        gpu[1..].sort_by(f64::total_cmp);
        host[1..].sort_unstable();
        println!(
            "copy={copy} steady_dispatches=8 steady_gpu_median_ns={:.0} steady_fence_median_us={:.1}",
            (gpu[4] + gpu[5]) * 0.5,
            (host[4] + host[5]) as f64 * 0.5
        );
    }
    previous.ok_or_else(|| "no readback".into())
}
