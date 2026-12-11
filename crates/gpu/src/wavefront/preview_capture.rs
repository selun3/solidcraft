//! Experimental matched pinhole capture with immutable scene-linear master.
//! A single lowering is shared by the independent camera guides and the
//! beauty pass; callers do not attach cached guide maps from another job.
use super::{
    ImageRequest, JobOptions, ProductScene, Result, camera, check_request, core, core_setup_error, device_error, invalid, lighting, lower_scene,
};
use solidcraft_render::{
    denoise_guard::{GuidePixel, protect},
    job::CancelToken,
};
use std::sync::Arc;

#[derive(Debug)]
pub struct MatchedMattePreview {
    dimensions: [usize; 2],
    master: Vec<[f32; 4]>,
    guide: Vec<GuidePixel>,
}

impl MatchedMattePreview {
    pub fn dimensions(&self) -> [usize; 2] {
        self.dimensions
    }
    /// Coverage-premultiplied scene-linear RGBA, before display transforms.
    pub fn master(&self) -> &[[f32; 4]] {
        &self.master
    }
    /// Run an explicitly selected RGB backend against this capture only.
    /// No replacement or mutable borrow of the master or coverage is exposed.
    /// This does not indicate that a backend has passed visual quality gates.
    pub fn protected_derivative(
        &self,
        cancel: &CancelToken,
        filter: impl FnOnce([usize; 2], &[[f32; 3]]) -> Result<Vec<[f32; 3]>>,
    ) -> Result<Vec<[f32; 4]>> {
        cancel.check()?;
        let mut color = Vec::new();
        let mut alpha = Vec::new();
        color.try_reserve_exact(self.master.len()).map_err(|_| invalid("preview RGB allocation failed"))?;
        alpha.try_reserve_exact(self.master.len()).map_err(|_| invalid("preview alpha allocation failed"))?;
        for &[r, g, b, a] in &self.master {
            color.push([r, g, b]);
            alpha.push(a);
        }
        let mut derivative = Vec::new();
        derivative.try_reserve_exact(self.master.len()).map_err(|_| invalid("preview derivative allocation failed"))?;
        // Never feed an essentially subpixel/transparent object to the backend:
        // it cannot improve a coverage-limited frame and could leak HDR light.
        if alpha.iter().filter(|a| **a == 1.).count() * 5 < alpha.len() {
            derivative.extend_from_slice(&self.master);
            return Ok(derivative);
        }
        let filtered = filter(self.dimensions, &color)?;
        cancel.check()?;
        if filtered == color {
            derivative.extend_from_slice(&self.master);
            return Ok(derivative);
        }
        let result = protect(self.dimensions, &color, &filtered, Some(&alpha), Some(&self.guide))
            .map_err(|e| invalid(format!("unsafe denoised preview: {e:?}")))?;
        for ([r, g, b], a) in result.into_iter().zip(alpha) {
            derivative.push([r, g, b, a]);
        }
        Ok(derivative)
    }
}

/// Standalone opt-in pilot; does not register with the render job host.
/// Matched geometry requires one immutable, already captured product scene.
/// Limited to simple matte, pinhole captures (<=65,536 px, <=25,000 tris,
/// <=32 spp). Ordinary rendering allocates none of these additional buffers.
#[doc(hidden)]
pub fn capture_matched_matte_preview(
    scene: &ProductScene,
    request: &ImageRequest,
    o: JobOptions,
    cancel: &CancelToken,
) -> Result<MatchedMattePreview> {
    capture_matte(scene, request, o, cancel, false)
}
fn capture_matte(
    scene: &ProductScene,
    request: &ImageRequest,
    o: JobOptions,
    cancel: &CancelToken,
    stable_scene_catalog: bool,
) -> Result<MatchedMattePreview> {
    cancel.check()?;
    check_request(request, o)?;
    let pixels = u64::from(request.width) * u64::from(request.height);
    if pixels > 65_536
        || o.samples > 32
        || scene.meshes.len() > 1024
        || o.lens.is_some()
        || request.textures.is_some()
        || scene.has_transmission()
        || scene.meshes.iter().any(|m| m.surface.is_some() || m.faces.iter().any(|f| f.surface.is_some()))
    {
        return Err(invalid("matched guide preview needs a bounded matte pinhole request"));
    }
    let tris = scene.meshes.iter().fold(0usize, |n, m| n.saturating_add(m.mesh.triangle_count()));
    if !(1..=25_000).contains(&tris) {
        return Err(invalid("matched guide preview requires 1..25000 triangles"));
    }
    let (studio, d, rgb) = lighting(o, request.camera.target)?;
    let params = camera(request, o, &studio, d, rgb, &[])?;
    let lights = core::pack_lights(Some(&studio)).map_err(|e| invalid(e.to_string()))?;
    let geometry = lower_scene(scene, request.camera.target, tris, false, &mut [], cancel)?;
    let mut matched = Vec::new();
    matched.try_reserve_exact(geometry.len()).map_err(|_| invalid("matched geometry allocation failed"))?;
    matched.extend_from_slice(&geometry);
    let gpu = Arc::new(core::Device::open().map_err(device_error)?);
    let guide = gpu.capture_guide_catalog(&params, matched, pixels as u32, stable_scene_catalog).map_err(core_setup_error)?;
    cancel.check()?;
    if request.environment.is_some() {
        return Err(invalid("matched matte guide does not support HDRI"));
    }
    if o.aging.active() {
        return Err(invalid("matched matte guide does not support aging"));
    }
    let mut run =
        core::Run::new(gpu, params, lights, None, geometry, pixels as u32, o.max_depth, None, None, None, false, None).map_err(core_setup_error)?;
    for _ in 0..o.samples {
        cancel.check()?;
        run.pass().map_err(device_error)?;
    }
    let master = run.snapshot().map_err(device_error)?;
    cancel.check()?;
    if master.len() != pixels as usize || guide.len() != master.len() {
        return Err(invalid("matched capture produced invalid shape"));
    }
    Ok(MatchedMattePreview { dimensions: [request.width as usize, request.height as usize], master, guide })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn hit(surface: u32) -> GuidePixel {
        GuidePixel { surface, depth: 4., normal: [1., 0., 0.] }
    }
    #[test]
    fn original_hdr_and_alpha_are_kept_when_filter_is_bad() {
        let local = MatchedMattePreview {
            dimensions: [2, 1],
            master: vec![[2., 4., 8., 1.], [0., 0., 0., 0.]],
            guide: vec![hit(1), GuidePixel { surface: 0, depth: 0., normal: [0.; 3] }],
        };
        let err = local.protected_derivative(&Default::default(), |_, _| Ok(vec![[3., 3., 3.]]));
        assert!(err.is_err());
        let d = local.protected_derivative(&Default::default(), |_, _| Ok(vec![[7.; 3], [100.; 3]])).unwrap();
        assert_eq!(d, local.master());
        assert_eq!(local.master()[0], [2., 4., 8., 1.]);
    }
    #[test]
    fn sparse_or_cancelled_never_runs_filter() {
        let local = MatchedMattePreview { dimensions: [3, 1], master: vec![[0.2, 0.3, 0.4, 0.5]; 3], guide: vec![hit(1); 3] };
        let cancelled = CancelToken::default();
        cancelled.cancel();
        assert!(local.protected_derivative(&cancelled, |_, _| panic!("called")).is_err());
        assert_eq!(local.protected_derivative(&Default::default(), |_, _| panic!("called")).unwrap(), local.master());
    }
}

/// A matched camera-motion pilot. The independently sampled raw current
/// master remains immutable; the derivative is selected explicitly.
#[derive(Debug)]
pub struct MatchedTemporalMattePair {
    pub current: MatchedMattePreview,
    pub previous: MatchedMattePreview,
    pub derivative: Vec<[f32; 4]>,
    pub accepted: usize,
}

/// Isolated, opt-in client of the temporal compositor. One immutable scene,
/// one world-space lighting rig, pinhole cameras, and one matte bounce certify
/// that geometry or indirect-light changes cannot contaminate the history.
/// Each frame uses two independent seeds, up to 16 samples each. A caller must
/// explicitly identify consecutive frames; never pass a cut or seek as a pair.
#[doc(hidden)]
pub fn capture_temporal_matte_pair(
    scene: &ProductScene,
    current: &ImageRequest,
    previous: &ImageRequest,
    mut options: JobOptions,
    cancel: &CancelToken,
) -> Result<MatchedTemporalMattePair> {
    use solidcraft_geom::Vec3Geom;
    use solidcraft_render::denoise_guard::temporal::{PreviousProjection, TemporalFrame, TemporalGuide, reconstruct};
    if current.width != previous.width
        || current.height != previous.height
        || current.camera.fov <= 0.0
        || previous.camera.fov <= 0.0
        || options.max_depth != 1
        || !(2..=16).contains(&options.samples)
        || scene.meshes.iter().any(|m| !m.faces.is_empty())
    {
        return Err(invalid("temporal matte preview needs matched perspective frames, one bounce, 2..16 spp and whole-body matte appearances"));
    }
    let seed = options.seed;
    let mut sample = |request, stride: u32| -> Result<_> {
        options.seed = seed.wrapping_add(stride.wrapping_mul(0x9e37_79b9));
        let mut a = capture_matte(scene, request, options, cancel, true)?;
        options.seed = seed.wrapping_add((stride + 1).wrapping_mul(0x9e37_79b9));
        let b = capture_matte(scene, request, options, cancel, true)?;
        let mut standard_error = preview_map(&a.master, |_| [0.0f32; 3])?;
        for ((a, b), e) in a.master.iter_mut().zip(b.master).zip(&mut standard_error) {
            for ((x, y), error) in a.iter().zip(b.iter()).zip(e) {
                *error = (0.5 * (f64::from(*x) - f64::from(*y)).abs()) as f32;
            }
            for (x, y) in a.iter_mut().zip(b) {
                *x = (0.5 * (f64::from(*x) + f64::from(y))) as f32;
            }
        }
        Ok((a, standard_error))
    };
    let (a, ea) = sample(current, 0)?;
    let (b, eb) = sample(previous, 2)?;
    cancel.check()?;
    let convert =
        |g: &GuidePixel| TemporalGuide { surface: u64::from(g.surface), depth: g.depth, normal: g.normal, diffuse_history_safe: g.surface != 0 };
    let ga = preview_map(&a.guide, convert)?;
    let gb = preview_map(&b.guide, convert)?;
    let [width, height] = a.dimensions;
    let (w, h) = (f64::from(current.width), f64::from(current.height));
    let af = -current.camera.back();
    let bf = -previous.camera.back();
    let mut i = 0usize;
    let map = preview_map(&a.guide, |g| {
        let index = i;
        i += 1;
        if g.surface == 0 {
            return None;
        }
        let (origin, dir) = current.camera.ray((index % width) as f64 + 0.5, (index / width) as f64 + 0.5, w, h);
        let cosine = dir.dot(af);
        if cosine <= 0.0 {
            return None;
        }
        let world = origin + dir * (f64::from(g.depth) / cosine);
        let depth = (world - previous.camera.eye()).dot(bf);
        let (x, y, _) = previous.camera.to_screen(world, w, h, 1.0)?;
        Some(PreviousProjection { center: [(x - 0.5) as f32, (y - 0.5) as f32], depth: depth as f32 })
    })?;
    let mut derivative = preview_map(&a.master, |_| [0.0; 4])?;
    let accepted = reconstruct(
        [width, height],
        TemporalFrame { rgba: &a.master, guide: &ga, standard_error: &ea, lighting_epoch: Some([0, 0]) },
        TemporalFrame { rgba: &b.master, guide: &gb, standard_error: &eb, lighting_epoch: Some([0, 0]) },
        &map,
        &mut derivative,
    )
    .map_err(|e| invalid(format!("unsafe temporal matte preview: {e:?}")))?;
    cancel.check()?;
    Ok(MatchedTemporalMattePair { current: a, previous: b, derivative, accepted })
}

fn preview_map<T, V>(input: &[T], map: impl FnMut(&T) -> V) -> Result<Vec<V>> {
    let mut output = Vec::new();
    output.try_reserve_exact(input.len()).map_err(|_| invalid("temporal preview allocation failed"))?;
    output.extend(input.iter().map(map));
    Ok(output)
}
