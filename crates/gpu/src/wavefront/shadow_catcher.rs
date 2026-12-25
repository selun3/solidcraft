//! A camera-only horizontal receiver. Never add triangles to product
//! geometry: a secondary segment must see exactly the no-stage scene.
use super::{ImageRequest, ProductScene, Result, Vec3, bounded, invalid, scene_error, vec4};
use solidcraft_render::job::ShadowCatcher;

pub(super) fn validate(scene: &ProductScene, request: &ImageRequest, panel: ShadowCatcher) -> Result<()> {
    if !request.transparent_background
        || request.environment.is_some()
        || request.studio_weights.is_some()
        || request.raytrace.is_some()
        || request.textures.is_some()
        || scene.has_transmission()
        || scene.meshes.iter().any(|m| m.opacity != 1.0 || m.faces.iter().any(|face| face.opacity != 1.0))
    {
        return Err(invalid("Penumbra shadow catcher requires transparent output, opaque untextured bodies and implicit sunlight"));
    }
    let z = panel.center_mm[2];
    let floor = z - request.camera.target.z;
    // Keep the 4*EPS visibility offset below the nearest product even
    // after conversion to the camera-relative f32 transport frame.
    let gap = 0.0001 + 8.0 * f64::from(f32::EPSILON) * floor.abs();
    if scene.bounds.is_empty()
        || !scene.bounds.min.z.is_finite()
        || scene.bounds.min.z - z <= gap
        || request.camera.eye().z - z <= gap
        || request.camera.basis().2.z <= 1e-5
    {
        return Err(scene_error("Penumbra shadow catcher requires a downward view and positive clearance below the product"));
    }
    Ok(())
}

// The implicit sun uses no extra directional pairs. The last unused pair
// stores the rectangle; a real light's RGB.w is always zero. Keep the
// existing camera ABI, including the final solar disk word.
pub(super) fn pack(camera: &mut Vec<u8>, panel: ShadowCatcher, target: Vec3) -> Result<()> {
    let [x, y, z] = panel.center_mm;
    let [u, v] = panel.half_extent_mm;
    let center = Vec3::new(x, y, z) - target;
    bounded(center + Vec3::new(u, v, 0.0))?;
    bounded(center - Vec3::new(u, v, 0.0))?;
    vec4(camera, bounded(center)?, 0.0);
    vec4(camera, [u as f32, v as f32, panel.opacity as f32], 1.0);
    Ok(())
}

pub(super) fn active(camera: &[u8]) -> bool {
    camera.last_chunk::<20>().is_some_and(|tail| tail.starts_with(&1.0f32.to_le_bytes()))
}

// No extra branch in the normal pipelines. Reuse the current shadow
// intersector and its error handling, including the any-hit predicate.
pub(super) fn shader(source: &str) -> Option<String> {
    let accumulate = "    film[i]+=vec4(ray.value.xyz,select(1.0,ray.value.w,camera.environment.w>0.0));";
    if source.matches(accumulate).count() != 1 {
        return None;
    }
    // The second plane's x component is reserved for recovery diagnostics.
    // Product samples are opaque. A receiver hit changes only combined alpha.
    let source = source.replace(
        accumulate,
        &format!(
            "{accumulate}
    if ray.state.z!=2u && ray.value.w>0.0 {{
        film[camera.dims.x*camera.dims.y+i].y+=1.0;
    }}"
        ),
    );
    let miss = "        if ray.value.w>0.0 || camera.environment.w==0.0 {";
    let visible = "        if h.index==MISS && h.error==0u {ray.value=vec4(ray.value.xyz+ray.shadow.xyz,ray.value.w);}";
    if source.matches(miss).count() != 1 || source.matches(visible).count() != 1 || source.contains("ray.state.z=2u;") {
        return None;
    }
    let source = source.replace(miss, &format!("{}{miss}", include_str!("shadow_catcher.wgsl")));
    Some(source.replace(
        visible,
        "        if ray.state.z==2u {
            if h.index!=MISS && h.error==0u {ray.value.w=camera.extra_suns[13].z;}
        } else if h.index==MISS && h.error==0u {ray.value=vec4(ray.value.xyz+ray.shadow.xyz,ray.value.w);}",
    ))
}

/// Reuse the same product plane for provisional and final presentations.
pub(super) fn coverage(active: bool, len: usize) -> Result<Option<Vec<f32>>> {
    if !active {
        return Ok(None);
    }
    let mut values = Vec::new();
    values.try_reserve_exact(len).map_err(|e| super::JobError::new(super::ErrorCode::AllocationFailed, e.to_string()))?;
    values.resize(len, 0.0);
    Ok(Some(values))
}

pub(super) fn film_stride(recovery: bool, receiver: bool) -> u64 {
    if recovery || receiver { 32 } else { 16 }
}

/// Film and mapped copy share the extra plane with recovery. The host pays
/// for the full P vector only when it also retains a linear master.
pub(super) fn scratch_stride(recovery: bool, receiver: bool, exr: bool) -> u64 {
    240 + 2 * (film_stride(recovery, receiver) - 16) + if receiver && !exr { 4 } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn receiver_coverage_only_charges_missing_planes() {
        assert!(coverage(false, usize::MAX).unwrap().is_none());
        let p = coverage(true, 15).unwrap().unwrap();
        assert_eq!(p.len(), 15);
        assert_eq!(p.capacity(), 15);
        for recovery in [false, true] {
            let ordinary = if recovery { 272 } else { 240 };
            for exr in [false, true] {
                assert_eq!(scratch_stride(recovery, false, exr), ordinary);
                assert_eq!(scratch_stride(recovery, true, exr), if exr { 272 } else { 276 });
            }
            assert_eq!(film_stride(recovery, true), 32);
        }
    }
}
