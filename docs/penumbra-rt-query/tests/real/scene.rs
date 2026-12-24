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
    check_segments(rays, triangles, false)
}

pub(super) fn check_segments(rays: &[u8], triangles: u32, full: bool) -> R<u32> {
    if rays.is_empty() || rays.len() % 48 != 0 || rays.len() > 48_000_000 {
        return Err("invalid segment stream length".into());
    }
    for ray in rays.chunks_exact(48) {
        let exclude = word(ray, 8);
        if !(0..8).all(|i| scalar(ray, i).is_finite())
            || !(4..7).any(|i| scalar(ray, i) != 0.0)
            || scalar(ray, 7) < 0.0
            || scalar(ray, 7) >= scalar(ray, 3)
            || (!full && exclude != NONE && exclude >= triangles)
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

pub(super) fn readback(device: &w::Device, buffer: &w::Buffer) -> R<Vec<u8>> {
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
    let bytes = measure(&device, &queue, &[&hw], &rays, triangles, 0)?
        .pop()
        .ok_or("no output")?;
    println!("blas_builds=1 tlas_builds=1");
    std::fs::File::create_new(root.join("scene.bin"))?.write_all(&bytes)?;
    Ok(())
}

pub(super) fn measure(
    device: &w::Device,
    queue: &w::Queue,
    arms: &[&Hw],
    rays: &[u8],
    triangles: u32,
    trace_arms: usize,
) -> R<Vec<Vec<u8>>> {
    let count = check_segments(rays, triangles, trace_arms == 2)?;
    let schedule = match arms.len() {
        1 => vec![0; 9],
        2 => schedule(),
        _ => return Err("unsupported arm count".into()),
    };
    let samples = schedule.len() as u32;
    let size = rays.len() as u64 / 3;
    let start = Instant::now();
    let buffer = |size, usage| {
        device.create_buffer(&w::BufferDescriptor {
            label: None,
            size,
            usage,
            mapped_at_creation: false,
        })
    };
    let output = buffer(size, B::COPY_DST | B::MAP_READ);
    let stamps = device.create_query_set(&w::QuerySetDescriptor {
        label: None,
        ty: w::QueryType::Timestamp,
        count: samples * 2,
    });
    let resolve = buffer(u64::from(samples) * 16, B::QUERY_RESOLVE | B::COPY_SRC);
    let ticks = buffer(resolve.size(), B::COPY_DST | B::MAP_READ);
    wait(device, Some(queue.submit([])))?;
    println!("timing_buffers_fence_us={}", start.elapsed().as_micros());
    let mut previous = vec![None; arms.len()];
    for copy in [false, true] {
        let mut host = Vec::new();
        for (index, &arm) in schedule.iter().enumerate() {
            let trial = index as u32;
            let Hw { pipe, bind, out } = arms[arm];
            if arms.len() == 2 {
                // Invalidate prior ordinals outside the measured submission.
                let mut reset = device.create_command_encoder(&Default::default());
                reset.clear_buffer(out, 0, None);
                wait(device, Some(queue.submit([reset.finish()])))?;
            }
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
                enc.copy_buffer_to_buffer(out, 0, &output, 0, size);
            }
            checkpoint(
                "scene",
                device,
                Some(queue.submit([enc.finish()])),
                alloc,
                validation,
            )?;
            let fence = start.elapsed().as_micros();
            host.push(fence as f64);
            // ABBA audits every dispatch. In the no-copy series keep this
            // extra submit and map strictly outside the measured fence.
            if copy || arms.len() == 2 || trial + 1 == samples {
                if !copy {
                    let mut enc = device.create_command_encoder(&Default::default());
                    enc.copy_buffer_to_buffer(out, 0, &output, 0, size);
                    wait(device, Some(queue.submit([enc.finish()])))?;
                }
                let hits = readback(device, &output)?;
                println!(
                    "arm={arm} copy={copy} trial={trial} post_fence_readback_us={}",
                    start.elapsed().as_micros() - fence
                );
                if arm < trace_arms {
                    production::check(&hits, count)?;
                } else {
                    check_hits(rays, &hits, triangles)?;
                }
                if previous[arm].as_ref().is_some_and(|p| p != &hits) {
                    return Err("unstable scene readback".into());
                }
                previous[arm] = Some(hits);
            }
        }
        let mut enc = device.create_command_encoder(&Default::default());
        enc.resolve_query_set(&stamps, 0..samples * 2, &resolve, 0);
        enc.copy_buffer_to_buffer(&resolve, 0, &ticks, 0, ticks.size());
        wait(device, Some(queue.submit([enc.finish()])))?;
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
                "arm={} copy={copy} trial={i} gpu_ns={ns:.0} ns_per_ray={:.4} dispatch_fence_us={}",
                schedule[i],
                ns / f64::from(count),
                host[i]
            );
        }
        if gpu.len() != schedule.len() {
            return Err("incomplete timestamp readback".into());
        }
        if arms.len() == 2 {
            report(copy, &schedule[2..], &gpu[2..], &host[2..]);
        } else {
            println!(
                "copy={copy} steady_dispatches=8 steady_gpu_median_ns={:.0} steady_fence_median_us={:.1}",
                median(&gpu[1..]),
                median(&host[1..])
            );
        }
    }
    previous
        .into_iter()
        .map(|p| p.ok_or_else(|| "no readback".into()))
        .collect()
}

fn schedule() -> Vec<usize> {
    let mut result = vec![0, 1];
    for _ in 0..3 {
        result.extend([0, 1, 1, 0, 1, 0, 0, 1]);
    }
    result
}

fn median(values: &[f64]) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    (sorted[(sorted.len() - 1) / 2] + sorted[sorted.len() / 2]) * 0.5
}

fn report(copy: bool, order: &[usize], gpu: &[f64], host: &[f64]) {
    let mut paired = Vec::new();
    for (block, arms) in order.chunks_exact(4).enumerate() {
        let mut ns = [0.0; 2];
        let mut us = [0.0; 2];
        for (j, &arm) in arms.iter().enumerate() {
            ns[arm] += gpu[block * 4 + j];
            us[arm] += host[block * 4 + j];
        }
        paired.push((ns[1] - ns[0]) / 2.0);
        println!(
            "copy={copy} block={block} order={arms:?} a_gpu_sum_ns={} b_gpu_sum_ns={} a_fence_sum_us={} b_fence_sum_us={} b_minus_a_ns={}",
            ns[0], ns[1], us[0], us[1], paired[block]
        );
    }
    for arm in 0..2 {
        let select = |data: &[f64]| {
            data.iter()
                .zip(order)
                .filter_map(|(&value, &a)| (a == arm).then_some(value))
                .collect::<Vec<_>>()
        };
        let times = select(gpu);
        let med = median(&times);
        let mad = median(&times.iter().map(|v| (v - med).abs()).collect::<Vec<_>>());
        println!(
            "copy={copy} arm={arm} steady_dispatches={} steady_gpu_median_ns={med} gpu_mad_ns={mad} steady_fence_median_us={}",
            times.len(),
            median(&select(host))
        );
    }
    println!("copy={copy} paired_b_minus_a_median_ns={}", median(&paired));
}

#[test]
fn paired_blocks_exclude_warmup_and_reverse_order() {
    let order = schedule();
    assert_eq!(&order[..2], &[0, 1]);
    assert_eq!(order.len(), 26);
    for (i, block) in order[2..].chunks_exact(4).enumerate() {
        let a = i % 2;
        assert_eq!(block, [a, 1 - a, 1 - a, a]);
    }
    assert_eq!(median(&[7., 2., 9., 5.]), 6.);
}
