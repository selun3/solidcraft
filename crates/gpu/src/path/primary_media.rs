//! A dedicated nested-photon camera program preserves both its optical
//! certificate and the established numeric program for all other paths.
use super::gpu;
use solidcraft_render::job::Result;

const PATH: &str = include_str!("path.wgsl");
const RAY_START: &str = "    var ordinal = u.image.z;";
const RAY_END: &str = "    var o = primary.origin;";
const BOUNCE_START: &str = "    for (var bounce = 0u;";
const CONTINUATION: &str = "        // Closed-glass continuations";
const INIT: &str = "    var reference=select(hit_index+1u,u32(first.interior.w),entering);";
const INIT_CERTIFIED: &str = r#"    return initialize_certified_reference(select(hit_index+1u,u32(first.interior.w),entering),stack,count,wavelength);
}
fn initialize_certified_reference(initial_reference:u32,stack:ptr<function,array<Medium,MEDIUM_CAPACITY>>,count:ptr<function,u32>,wavelength:f32)->bool {
    var reference=initial_reference;"#;

/// A source invariant violation errors explicitly rather than silently tracing
/// uncertified primary paths. This source is never used by other legacy modes.
pub(super) fn certified_shader(mapped_source: &str) -> Result<String> {
    let (before, after) = split_unique(mapped_source, PATH)?;
    let (helper, sample) = split_unique(PATH, "fn sample_path_lane(")?;
    let (init_head, init_tail) = split_unique(helper, INIT)?;
    let (sample_head, rest) = split_unique(sample, RAY_START)?;
    let (ray_draws, body) = split_unique(rest, RAY_END)?;
    let (ray_head, ray_tail) = split_unique(ray_draws, "    var stratified = false;\n")?;
    let (body_head, old_initial) = split_unique(body, BOUNCE_START)?;
    let (_, transport) = split_unique(old_initial, CONTINUATION)?;

    Ok([
        before,
        init_head,
        INIT_CERTIFIED,
        init_tail,
        "fn sample_path_lane(",
        sample_head,
        include_str!("primary_camera_reader.wgsl"),
        RAY_END,
        body_head,
        include_str!("primary_media_reader.wgsl"),
        "    for (var bounce = 0u; bounce < u.sampling.y; bounce += 1u) {\n",
        CONTINUATION,
        transport,
        "\n",
        include_str!("primary_certificate_head.wgsl"),
        RAY_START,
        ray_head,
        ray_tail,
        include_str!("primary_certificate_tail.wgsl"),
        "\n",
        after,
    ]
    .concat())
}

fn split_unique<'a>(source: &'a str, needle: &str) -> Result<(&'a str, &'a str)> {
    let (before, after) = source.split_once(needle).ok_or_else(|| gpu("missing certified optical shader composition point"))?;
    if after.contains(needle) {
        return Err(gpu("ambiguous certified optical shader composition point"));
    }
    Ok((before, after))
}
