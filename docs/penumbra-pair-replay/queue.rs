use std::{borrow::Cow, time::Duration};
use wgpu::util::DeviceExt;
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    assert!(args.len() == 1 && matches!(args[0].as_str(), "radeon" | "software"));
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor { backends: wgpu::Backends::VULKAN, ..wgpu::InstanceDescriptor::new_without_display_handle() });
    let adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::VULKAN));
    let mut adapters = adapters.into_iter().filter(|a| {
        let i = a.get_info();
        if args[0] == "radeon" {
            i.vendor == 0x1002 && i.name.contains("9070 XT") && i.driver.to_lowercase().contains("radv")
        } else {
            i.device_type == wgpu::DeviceType::Cpu && i.name.to_lowercase().contains("llvmpipe")
        }
    });
    let ad = adapters.next().expect("required adapter");
    assert!(adapters.next().is_none(), "adapter authority ambiguous");
    println!("adapter {:?}", ad.get_info());
    let (d, q) = pollster::block_on(ad.request_device(&Default::default())).unwrap();
    let queries = std::fs::read("queries.bin").unwrap();
    let expected = std::fs::read("expected.bin").unwrap();
    let capture = std::env::var_os("PAIR_REPLAY_CAPTURE").is_some();
    let n = queries.len() / 144;
    assert!((1..=73728).contains(&n));
    assert_eq!(queries.len(), n * 144);
    assert_eq!(expected.len(), n * 4);
    let owners = if capture {
        let data = std::fs::read("owners.bin").unwrap();
        assert_eq!(data.len(), n * 20);
        data
    } else {
        assert_eq!(n, 4608);
        Vec::new()
    };
    let stride = if capture { 448 } else { 432 };
    // Repack each oracle row (nine padded vec3s) into two 144-byte
    // Triangle records and one 144-byte Ray. Poison unused components.
    let mut records = Vec::new();
    for (idx, row) in queries.chunks_exact(144).enumerate() {
        let mut bytes = [0x55u8; 432];
        for (i, dest) in [0, 16, 32, 144, 160, 176, 288, 384, 304].into_iter().enumerate() {
            bytes[dest..dest + 12].copy_from_slice(&row[i * 16..i * 16 + 12]);
        }
        let low = if row[112..124].iter().all(|&b| b == 0) { 1f32 } else { -1f32 };
        bytes[396..400].copy_from_slice(&low.to_le_bytes());
        if low > 0.0 {
            bytes[384..396].fill(0x55);
        }
        records.extend_from_slice(&bytes);
        if capture {
            // The fifth word is the observed winner. Never send it to the shader.
            records.extend_from_slice(&owners[idx * 20..idx * 20 + 16]);
        }
    }
    let wave = include_str!("../../crates/gpu/src/wavefront/wavefront.wgsl");
    let record = |name: &str| {
        let start = wave.find(&format!("struct {name} {{")).unwrap();
        &wave[start..start + wave[start..].find("};").unwrap() + 2]
    };
    let comparator = include_str!("normalized.wgsl").split_once("@group(0)").unwrap().0;
    let source = [record("Triangle"), record("Ray"), comparator, include_str!("queue.wgsl")].join("\n");
    let source = if capture {
        assert_eq!(source.matches("ray: Ray }").count(), 1);
        source.replace("ray: Ray }", "ray: Ray, contest: vec4<u32> }")
            .replace("fn packed_order(i:u32, order:u32)->u32 {return order;}", include_str!("ownership.wgsl"))
    } else {
        source
    };
    let m = d.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(Cow::Owned(source)) });
    let pipeline = |name| {
        d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: None,
            layout: None,
            module: &m,
            entry_point: Some(name),
            compilation_options: Default::default(),
            cache: None,
        })
    };
    let direct = pipeline("inline_order");
    let classify = pipeline("classify");
    let resolve = pipeline("resolve");
    let mut certified = Vec::new();
    let mut deferred = Vec::new();
    let all: Vec<usize> = (0..n).collect();
    for case in ["original", "empty", "full", "sparse", "tail", "wide_sparse", "wide_cluster", "wide_mixed"] {
        // Preserve recorded pixel order, including batches with zero
        // unresolved rows. Synthetic distributions require the fixture.
        if capture && case != "original" {
            break;
        }
        let indices: Vec<usize> = match case {
            "original" => all.clone(),
            "empty" => certified.iter().copied().cycle().take(all.len()).collect(),
            "full" => deferred.iter().copied().cycle().take(all.len()).collect(),
            "sparse" => (0..all.len()).map(|i| if i % 64 == 0 { deferred[i / 64] } else { certified[i % certified.len()] }).collect(),
            "wide_mixed" => all.iter().copied().cycle().take(73728).collect(),
            "wide_sparse" | "wide_cluster" => {
                let mut hard = deferred.iter().copied().cycle();
                let mut easy = certified.iter().copied().cycle();
                (0..73728)
                    .map(|i| {
                        let ambiguous = if case == "wide_sparse" { i % 64 == 0 } else { i < 1152 };
                        if ambiguous { hard.next().unwrap() } else { easy.next().unwrap() }
                    })
                    .collect()
            }
            _ => deferred.iter().copied().take(65).collect(),
        };
        let input: Vec<u8> = indices.iter().flat_map(|&i| records[i * stride..(i + 1) * stride].iter().copied()).collect();
        use wgpu::BufferUsages as U;
        let src = d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: &input, usage: U::STORAGE });
        let size = (indices.len() * 8) as u64;
        let buffer = |size, usage| d.create_buffer(&wgpu::BufferDescriptor { label: None, size, usage, mapped_at_creation: false });
        let out = buffer(size, U::STORAGE | U::COPY_SRC | U::COPY_DST);
        let dst = buffer(size + 16, U::MAP_READ | U::COPY_DST);
        let pending = buffer(16 + size / 2, U::STORAGE | U::COPY_SRC | U::COPY_DST);
        let indirect = buffer(12, U::COPY_DST | U::INDIRECT);
        let bind = |p: &wgpu::ComputePipeline, n| {
            let entries = [&src, &out, &pending]
                .into_iter()
                .enumerate()
                .map(|(i, b)| wgpu::BindGroupEntry { binding: i as u32, resource: b.as_entire_binding() })
                .collect::<Vec<_>>();
            d.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &p.get_bind_group_layout(0), entries: &entries[..n] })
        };
        let a = bind(&direct, 2);
        let b = bind(&classify, 3);
        let c = bind(&resolve, 3);
        let mut baseline = None;
        for (round, mode) in "ABABBABAAB".chars().enumerate() {
            let start = std::time::Instant::now();
            q.write_buffer(&pending, 0, &[0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]);
            let mut enc = d.create_command_encoder(&Default::default());
            enc.clear_buffer(&out, 0, None);
            {
                let mut pass = enc.begin_compute_pass(&Default::default());
                let (p, bg) = if mode == 'A' { (&direct, &a) } else { (&classify, &b) };
                pass.set_pipeline(p);
                pass.set_bind_group(0, bg, &[]);
                pass.dispatch_workgroups(indices.len().div_ceil(64) as u32, 1, 1);
            }
            if mode == 'B' {
                enc.copy_buffer_to_buffer(&pending, 0, &indirect, 0, 12);
                let mut pass = enc.begin_compute_pass(&Default::default());
                pass.set_pipeline(&resolve);
                pass.set_bind_group(0, &c, &[]);
                pass.dispatch_workgroups_indirect(&indirect, 0);
            }
            enc.copy_buffer_to_buffer(&out, 0, &dst, 0, size);
            enc.copy_buffer_to_buffer(&pending, 0, &dst, size, 16);
            let index = q.submit([enc.finish()]);
            let slice = dst.slice(..);
            let (tx, rx) = std::sync::mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |r| tx.send(r).unwrap());
            d.poll(wgpu::PollType::Wait { submission_index: Some(index), timeout: Some(Duration::from_secs(60)) }).unwrap();
            rx.recv_timeout(Duration::from_secs(3)).unwrap().unwrap();
            let us = start.elapsed().as_micros();
            let raw = slice.get_mapped_range().unwrap();
            let (rows, header) = raw.split_at(size as usize);
            let word = |s: &[u8]| u32::from_le_bytes(s[..4].try_into().unwrap());
            let mut count = 0u32;
            for (&idx, r) in indices.iter().zip(rows.chunks_exact(8)) {
                let want = word(&expected[4 * idx..]);
                assert_ne!(word(&r[4..]) & 0x80000000, 0, "unwritten result at {idx}");
                let packed = word(&r[4..]) & 0x7fffffff;
                assert_eq!(packed & 255, want, "{case} {mode} at {idx}");
                if capture {
                    let local = word(&owners[20 * idx + 16..]);
                    assert_eq!(packed >> 8, local, "ownership mismatch {mode} at {idx}");
                }
                let replay = word(r) == 4;
                if replay {
                    count += 1;
                } else {
                    assert_eq!(word(r), want);
                }
                if case == "original" && round == 0 {
                    if replay {
                        deferred.push(idx);
                    } else {
                        certified.push(idx);
                    }
                }
            }
            assert_eq!(rows, baseline.get_or_insert_with(|| rows.to_vec()).as_slice());
            if mode == 'B' {
                assert_eq!(word(header), count.div_ceil(64));
                assert_eq!(word(&header[12..]), count);
            }
            match case {
                "original" if capture => assert!(count as usize <= n),
                "original" => assert!(count > 72 && count < 4608),
                "empty" => assert_eq!(count, 0),
                "full" => assert_eq!(count, 4608),
                "sparse" => assert_eq!(count, 72),
                "wide_sparse" | "wide_cluster" => assert_eq!(count, 1152),
                "wide_mixed" => assert_eq!(count as usize, 16 * deferred.len()),
                _ => assert_eq!(count, 65),
            }
            println!("{case} {round} {mode} {count} {us}");
            drop(raw);
            dst.unmap();
        }
    }
}
