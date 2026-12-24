//! Replay an unmodified production trace on a frozen full queue. Captured
//! WGSL is never a shader input, even when it matches the reviewed variant.
use super::*;
use parity::{bounded, verify_hash};
use std::path::Path;
use w::BufferUsages as B;

macro_rules! wave {
    ($file:literal) => {
        include_str!(concat!(
            "../../../../crates/gpu/src/wavefront/",
            $file,
            ".wgsl"
        ))
    };
}

// Mirror the HDR + unthreaded + inactive aging composition in core.rs.
fn source() -> R<String> {
    let main = wave!("wavefront").replace(
        "const HDR_ENABLED: bool = false;",
        "const HDR_ENABLED: bool = true;",
    );
    let hdr = wave!("hdr_environment").replace("HDR_BINDING", "8");
    let (aging, _) = wave!("../path/aging")
        .split_once("fn aged_surface(")
        .ok_or("missing aging marker")?;
    Ok([
        &main[..],
        "\n",
        wave!("smooth_interface"),
        "\n",
        wave!("rough_interface"),
        "\n",
        &hdr,
        aging,
        wave!("aging_wavefront"),
    ]
    .concat())
}

fn word(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

// A digest is not a safety check on a traversal graph. Require one rooted
// unthreaded tree and bounded leaves before a GPU can follow any links.
fn validate_tree(bytes: &[u8], triangles: usize) -> R<()> {
    if bytes.is_empty() || bytes.len() % 32 != 0 || bytes.len() > triangles * 64 {
        return Err("invalid BVH length".into());
    }
    let mut visited = vec![false; bytes.len() / 32];
    let mut covered = vec![false; triangles];
    let mut stack = vec![(0usize, 1usize)];
    while let Some((id, depth)) = stack.pop() {
        if depth > 32 || id >= visited.len() || visited[id] {
            return Err("invalid BVH link".into());
        }
        visited[id] = true;
        let node = &bytes[id * 32..id * 32 + 32];
        let index = word(node, 12) as usize;
        let count = word(node, 28) as usize;
        if count == 0 {
            if index >= visited.len() {
                return Err("bad child".into());
            }
            stack.push((index, depth + 1));
            stack.push((index + 1, depth + 1));
        } else {
            if count > 4 || index >= triangles || count > triangles - index {
                return Err("bad leaf".into());
            }
            for flag in &mut covered[index..index + count] {
                if *flag {
                    return Err("duplicate primitive".into());
                }
                *flag = true;
            }
        }
    }
    if visited.contains(&false) || covered.contains(&false) {
        return Err("incomplete BVH".into());
    }
    Ok(())
}

#[test]
fn rejects_cycles_and_duplicate_leaves() {
    let mut bytes = [0u8; 96];
    assert!(validate_tree(&bytes, 2).is_err());
    bytes[12] = 1;
    bytes[60] = 1;
    bytes[92] = 1;
    assert!(validate_tree(&bytes, 2).is_err());
    bytes[76] = 1;
    assert!(validate_tree(&bytes, 2).is_ok());
}

#[test]
fn trace_matches_production_intersect_prefix() -> R<()> {
    let hook = include_str!("trace.wgsl");
    let start = hook.find("    if id.x>=").ok_or("dispatch guard")?;
    let end = hook.find("    trace_results[").ok_or("trace output")?;
    assert!(source()?.contains(&hook[start..end]));
    Ok(())
}

struct Frozen {
    nodes: Vec<u8>,
    rays: Vec<u8>,
    incoming: Vec<u8>,
    shader: String,
}

fn load(root: &Path, work: &Path, camera: &[u8], triangles: usize, count: usize) -> R<Frozen> {
    let manifest = String::from_utf8(bounded(root, "manifest.json", 65536)?)?;
    let summary = String::from_utf8(bounded(work, "queue.json", 65536)?)?;
    verify_hash(&summary, "manifest_sha256", manifest.as_bytes())?;
    let mut shader = source()?;
    verify_hash(&manifest, "source.wgsl", shader.as_bytes())?;
    if bounded(root, "source.wgsl", 2_000_000)? != shader.as_bytes() {
        return Err("unsupported production shader variant".into());
    }
    shader.push_str(include_str!("trace.wgsl"));
    let nodes = bounded(root, "nodes.bin", (triangles * 64) as u64)?;
    verify_hash(&manifest, "nodes.bin", &nodes)?;
    validate_tree(&nodes, triangles)?;
    let pixels = u64::from(word(camera, 112)) * u64::from(word(camera, 116));
    if pixels == 0 || pixels > 500_000 || word(camera, 128) > 50 {
        return Err("invalid or oversized camera".into());
    }
    let before = bounded(root, "before.bin", pixels * 144)?;
    let slots = bounded(work, "slots.bin", pixels * 16)?;
    let pixel = bounded(root, "pixel.bin", pixels * 4)?;
    verify_hash(&manifest, "before.bin", &before)?;
    verify_hash(&manifest, "pixel.bin", &pixel)?;
    verify_hash(&summary, "slots.bin", &slots)?;
    if before.len() != count * 144 || slots.len() != count * 16 || pixel.len() != count * 4 {
        return Err("requires a complete representable queue".into());
    }
    let mut rays = vec![0u8; pixels as usize * 144];
    let mut seen = vec![false; pixels as usize];
    let mut incoming = (count as u32).to_le_bytes().to_vec();
    for (i, map) in slots.chunks_exact(16).enumerate() {
        let id = word(map, 4) as usize;
        if id >= seen.len()
            || seen[id]
            || word(&pixel, i * 4) as usize != id
            || word(map, 12) as usize != i + 1
        {
            return Err("unsupported slot projection".into());
        }
        seen[id] = true;
        rays[id * 144..id * 144 + 144].copy_from_slice(&before[i * 144..i * 144 + 144]);
        incoming.extend_from_slice(&map[4..8]);
    }
    Ok(Frozen {
        nodes,
        rays,
        incoming,
        shader,
    })
}

// Frozen from rt-host 681b1a37733768a9804d6e36ffbbe74485142dee.
mod hybrid {
    //! Compose the experimental ray-query variant after lighting and recovery.
    //! The existing trace_filtered remains the authority for ambiguous hits.
    const DISPATCH: &str = "    return trace_filtered(o,d,end,any,medium,excluded,origin_low,0.0);";

    pub(super) fn compose(source: &str, binding: u32) -> Option<String> {
        if !(8..=10).contains(&binding)
            || source.matches(DISPATCH).count() != 1
            || source.contains("wgpu_ray_query")
        {
            return None;
        }
        let body = source.replacen(
            DISPATCH,
            "    let candidate=rt_candidate(o,d,end,medium,excluded,origin_low);
    if candidate.error==0u {return candidate;}
    return trace_filtered(o,d,end,any,medium,excluded,origin_low,0.0);",
            1,
        );
        let query = include_str!("rt_query.wgsl");
        Some(format!(
            "enable wgpu_ray_query;\n{body}\n@group(0) @binding({binding}) var rt_scene: acceleration_structure;\n{query}"
        ))
    }
}

fn hybrid_source(base: &str, routes: bool) -> R<String> {
    let mut source = hybrid::compose(base, 9).ok_or("invalid hybrid dispatch")?;
    if routes {
        // Diagnostic pass only. Annotate the high bit of the result ordinal
        // whenever trace takes the retry path, keeping all hit words intact.
        let retry = "    if candidate.error==0u {return candidate;}";
        let stamp = "h.error,id.x+1u";
        if source.matches(retry).count() != 1 || source.matches(stamp).count() != 1 {
            return Err("unsupported diagnostic markers".into());
        }
        source = source
            .replace(retry, &format!("{retry}\n    retry_stamp=0x80000000u;"))
            .replace(stamp, "h.error,(id.x+1u)|retry_stamp");
        source.push_str("\nvar<private> retry_stamp:u32;\n");
    }
    Ok(source)
}

#[test]
fn diagnostic_instrumentation_is_opt_in() -> R<()> {
    let base = source()? + include_str!("trace.wgsl");
    assert!(!hybrid_source(&base, false)?.contains("retry_stamp"));
    assert!(hybrid_source(&base, true)?.contains("retry_stamp=0x80000000u"));
    Ok(())
}

pub(super) fn pipeline(
    device: &w::Device,
    queue: &w::Queue,
    work: &Path,
    camera: &[u8],
    geometry: &[u8],
    count: usize,
    hybrid: Option<(&RtGeometry, bool)>,
) -> R<Hw> {
    let root =
        std::path::PathBuf::from(std::env::var_os("RT_SIDECAR_DIR").ok_or("set RT_SIDECAR_DIR")?);
    let start = Instant::now();
    let mut frozen = load(&root, work, camera, geometry.len() / 144, count)?;
    if let Some((_, routes)) = hybrid {
        frozen.shader = hybrid_source(&frozen.shader, routes)?;
    }
    let prepare = start.elapsed().as_micros();
    let validation = device.push_error_scope(w::ErrorFilter::Validation);
    let alloc = device.push_error_scope(w::ErrorFilter::OutOfMemory);
    let input = |contents: &[u8], usage| {
        device.create_buffer_init(&w::util::BufferInitDescriptor {
            label: None,
            contents,
            usage,
        })
    };
    let cam = input(camera, B::UNIFORM);
    let tri = input(geometry, B::STORAGE);
    let nodes = input(&frozen.nodes, B::STORAGE);
    let rays = input(&frozen.rays, B::STORAGE);
    let incoming = input(&frozen.incoming, B::STORAGE);
    let out = device.create_buffer(&w::BufferDescriptor {
        label: None,
        size: count as u64 * 16,
        usage: B::STORAGE | B::COPY_DST | B::COPY_SRC,
        mapped_at_creation: false,
    });
    checkpoint(
        "trace upload",
        device,
        Some(queue.submit([])),
        alloc,
        validation,
    )?;
    let upload = start.elapsed().as_micros() - prepare;
    let validation = device.push_error_scope(w::ErrorFilter::Validation);
    let alloc = device.push_error_scope(w::ErrorFilter::OutOfMemory);
    let module = device.create_shader_module(w::ShaderModuleDescriptor {
        label: Some("Penumbra production trace"),
        source: w::ShaderSource::Wgsl(frozen.shader.into()),
    });
    let pipe = device.create_compute_pipeline(&w::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &module,
        entry_point: Some("capture_trace"),
        compilation_options: Default::default(),
        cache: None,
    });
    let mut entries: Vec<_> = [
        (0, &cam),
        (1, &tri),
        (2, &nodes),
        (3, &rays),
        (4, &incoming),
        (10, &out),
    ]
    .into_iter()
    .map(|(binding, b)| w::BindGroupEntry {
        binding,
        resource: b.as_entire_binding(),
    })
    .collect();
    if let Some((rt, _)) = hybrid {
        entries.push(w::BindGroupEntry {
            binding: 9,
            resource: rt.tlas.as_binding(),
        });
    }
    let bind = device.create_bind_group(&w::BindGroupDescriptor {
        label: None,
        layout: &pipe.get_bind_group_layout(0),
        entries: &entries,
    });
    checkpoint(
        "trace pipeline",
        device,
        Some(queue.submit([])),
        alloc,
        validation,
    )?;
    let total = start.elapsed().as_micros();
    println!(
        "arm={} nodes={} queue={} verify_restore_us={prepare} upload_fence_us={upload} pipeline_bind_us={} setup_us={total}",
        match hybrid {
            None => "0",
            Some((_, false)) => "1",
            Some((_, true)) => "diagnostic",
        },
        frozen.nodes.len() / 32,
        count,
        total - prepare - upload
    );
    Ok(Hw { pipe, bind, out })
}

pub(super) fn check(hits: &[u8], count: u32) -> R<()> {
    if hits.len() != count as usize * 16 {
        return Err("trace length mismatch".into());
    }
    for (i, row) in hits.chunks_exact(16).enumerate() {
        let distance = f32::from_bits(word(row, 0));
        if word(row, 12) as usize != i + 1 || !distance.is_finite() || distance < 0.0 {
            return Err(format!("invalid trace slot {i}").into());
        }
    }
    Ok(())
}
