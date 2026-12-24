//! Re-evaluate only the RT winner, using frozen Penumbra path metadata.
use super::*;
use sha2::{Digest, Sha256};
use std::path::Path;

pub(super) struct Sidecar {
    pub(super) camera: Vec<u8>,
    pub(super) paths: Vec<u8>,
    pub(super) shader: String,
}

pub(super) fn bounded(root: &Path, name: &str, bound: u64) -> R<Vec<u8>> {
    let path = root.join(name);
    if path.metadata()?.len() > bound {
        return Err(format!("oversized {name}").into());
    }
    Ok(std::fs::read(path)?)
}

// Accept the exact line-based hash record format emitted by the unpacker
// and queue projector. The Python verifier separately decodes both manifests.
pub(super) fn verify_hash(manifest: &str, key: &str, data: &[u8]) -> R<()> {
    let expected = format!(r#""{key}": "{:x}""#, Sha256::digest(data));
    if manifest
        .lines()
        .filter(|s| s.trim().trim_end_matches(',') == expected)
        .count()
        != 1
    {
        return Err(format!("missing or changed {key} digest").into());
    }
    Ok(())
}

fn project(before: &[u8], slots: &[u8], rays: &[u8]) -> R<Vec<u8>> {
    if slots.len() % 16 != 0 || before.len() != slots.len() / 16 * 144 || rays.len() % 48 != 0 {
        return Err("invalid path projection lengths".into());
    }
    let mut paths = Vec::with_capacity(rays.len() / 3);
    let mut low_count = 0;
    let mut media = 0;
    for (index, (ray, map)) in before
        .chunks_exact(144)
        .zip(slots.chunks_exact(16))
        .enumerate()
    {
        let slot = u32::from_le_bytes(map[..4].try_into()?) as usize;
        let projected = u32::from_le_bytes(map[12..].try_into()?) as usize;
        if slot != index + 1 || map[8..12] != ray[116..120] {
            return Err("sidecar slot or exclusion mismatch".into());
        }
        if projected == 0 {
            continue;
        }
        if projected != paths.len() / 16 + 1 || projected > rays.len() / 48 {
            return Err("invalid compact slot".into());
        }
        let query = &rays[(projected - 1) * 48..projected * 48];
        if query[..12] != ray[..12]
            || query[16..28] != ray[16..28]
            || query[32..36] != ray[116..120]
        {
            return Err("ray differs from captured origin, direction or primitive".into());
        }
        let shadow = f32::from_le_bytes(ray[108..112].try_into()?);
        let medium = f32::from_le_bytes(ray[140..].try_into()?);
        if !shadow.is_finite() || !medium.is_finite() {
            return Err("nonfinite path state".into());
        }
        let mut carried = false;
        for xyz in ray[96..108].chunks_exact(4) {
            let residual = if shadow < 0.0 {
                f32::from_le_bytes(xyz.try_into()?)
            } else {
                0.0
            };
            if !residual.is_finite() {
                return Err("nonfinite carried origin".into());
            }
            carried |= residual != 0.0;
            paths.extend_from_slice(&residual.to_le_bytes());
        }
        paths.extend_from_slice(&medium.to_le_bytes());
        low_count += usize::from(carried);
        media += usize::from(medium != 0.);
    }
    if paths.len() != rays.len() / 3 {
        return Err("incomplete compact queue".into());
    }
    println!(
        "projected_paths={} carried_low={low_count} nonzero_medium={media}",
        paths.len() / 16
    );
    Ok(paths)
}

pub(super) fn load(work: &Path, geo: &[u8], rays: &[u8], raw: &str) -> R<Sidecar> {
    let root =
        std::path::PathBuf::from(std::env::var_os("RT_SIDECAR_DIR").ok_or("set RT_SIDECAR_DIR")?);
    let queue = String::from_utf8(bounded(work, "queue.json", 65536)?)?;
    let manifest = String::from_utf8(bounded(&root, "manifest.json", 65536)?)?;
    verify_hash(&queue, "manifest_sha256", manifest.as_bytes())?;
    let slots = bounded(work, "slots.bin", 16_000_000)?;
    let before = bounded(&root, "before.bin", 144_000_000)?;
    let camera = bounded(&root, "camera.bin", 8256)?;
    let source = String::from_utf8(bounded(&root, "source.wgsl", 2_000_000)?)?;
    verify_hash(&queue, "slots.bin", &slots)?;
    verify_hash(&queue, "rays.bin", rays)?;
    verify_hash(&manifest, "geometry.bin", geo)?;
    verify_hash(&manifest, "before.bin", &before)?;
    verify_hash(&manifest, "camera.bin", &camera)?;
    verify_hash(&manifest, "source.wgsl", source.as_bytes())?;
    if camera.len() != 8256 {
        return Err("unsupported camera layout".into());
    }
    let paths = project(&before, &slots, rays)?;
    // Never compile source text supplied by a capture. Require its predicates
    // and ABI to match the reviewed static code before accepting its flags.
    let spec = include_str!("parity.wgsl");
    let precise = include_str!("refine.wgsl");
    let first = "fn shell_precise_sum_integer_word";
    let block = &precise[precise.find(first).ok_or("missing compensation")?..];
    for (begin, end) in [
        ("struct OpticalVolume", "struct Triangle"),
        ("struct Triangle", "@group(0)"),
        ("const EPS:", "fn triangle_hit"),
        ("fn triangle_hit", "fn shell_triangle_hit"),
        ("fn shell_triangle_hit", "fn winner_distance"),
    ] {
        let section = &spec[spec.find(begin).ok_or("missing predicate start")?
            ..spec.find(end).ok_or("missing predicate end")?];
        if !source.contains(section.trim()) {
            return Err(format!("incompatible sidecar at {begin}").into());
        }
    }
    if !source.contains(block.trim()) {
        return Err("changed compensated predicate".into());
    }
    let output = "    results[id.x] = vec4(best, bitcast<u32>(distance), count, id.x + 1u);";
    let header = "enable wgpu_ray_query;";
    if raw.matches(output).count() != 1 || raw.matches(header).count() != 1 {
        return Err("unexpected RT shader".into());
    }
    let shader=raw.replace(header,&format!("{header}\n{spec}\n{block}")).replace(output,&format!(r#"    if best != 0xffffffffu {{
        distance = winner_distance(best, id.x, ray.origin_end.xyz, ray.direction_start.xyz, end, ray.excluded.x);
    }}
{output}"#));
    Ok(Sidecar {
        camera,
        paths,
        shader,
    })
}

#[test]
fn residual_is_only_carried_for_negative_shadow_tag() -> R<()> {
    let mut before = [0u8; 144];
    before[96..100].copy_from_slice(&0.01f32.to_le_bytes());
    before[140..].copy_from_slice(&3f32.to_le_bytes());
    let mut map = [0u8; 16];
    map[0] = 1;
    map[12] = 1;
    let rays = [0u8; 48];
    let packed = project(&before, &map, &rays)?;
    assert_eq!(&packed[..12], &[0; 12]);
    assert_eq!(&packed[12..], &3f32.to_le_bytes());
    before[108..112].copy_from_slice(&(-1f32).to_le_bytes());
    assert_eq!(&project(&before, &map, &rays)?[..4], &0.01f32.to_le_bytes());
    map[8] = 42;
    assert!(project(&before, &map, &rays).is_err());
    Ok(())
}
