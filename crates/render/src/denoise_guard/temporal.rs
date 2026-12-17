//! Conservative, opt-in two-frame reconstruction of scene-linear diffuse RGB.
//!
//! Inspired by Schied et al., *Spatiotemporal Variance-Guided Filtering*
//! (HPG 2017), https://research.nvidia.com/labs/rtr/publication/schied2017spatiotemporal/.
//! This is an independent, narrower implementation: it has no spatial blur,
//! feedback loop, lighting sampling, or inferred history behind glass.

use super::GuardError;

#[derive(Clone, Copy, Debug)]
pub struct TemporalGuide {
    /// Stable nonzero token covering occurrence, face, and material revision.
    pub surface: u64,
    /// Positive linear camera depth in a consistent unit.
    pub depth: f32,
    /// Unit world-space normal, unaffected by camera movement.
    pub normal: [f32; 3],
    /// False for transparency, glossy/specular, emissive, or uncertain paths.
    /// This is a transport certification, not just the first hit's material.
    pub diffuse_history_safe: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct PreviousProjection {
    /// Pixel centers are integral. The image origin is the top left.
    pub center: [f32; 2],
    /// Depth of this point in the previous camera, not its current depth.
    pub depth: f32,
}

pub struct TemporalFrame<'a> {
    /// Linear premultiplied master. It is never changed by reconstruction.
    pub rgba: &'a [[f32; 4]],
    pub guide: &'a [TemporalGuide],
    /// Per-channel standard error of the raw pixel estimate, in linear RGB.
    pub standard_error: &'a [[f32; 3]],
    /// A caller-certified lighting and visibility epoch. No certificate means
    /// no history; edits, cuts, light changes, and uncertain indirect lighting
    /// must invalidate this epoch even where surface identity is unchanged.
    pub lighting_epoch: Option<[u64; 2]>,
}

fn valid(guide: TemporalGuide) -> bool {
    guide.diffuse_history_safe
        && guide.surface != 0
        && guide.depth.is_finite()
        && guide.depth > 0.0
        && (guide.normal.iter().map(|n| n * n).sum::<f32>() - 1.0).abs() <= 0.015
}

fn compatible(a: TemporalGuide, b: TemporalGuide, predicted_depth: f32) -> bool {
    valid(a)
        && valid(b)
        && a.surface == b.surface
        && (a.normal.iter().zip(b.normal).map(|(x, y)| x * y).sum::<f32>() >= 0.97)
        && predicted_depth.is_finite()
        && predicted_depth > 0.0
        && (b.depth - predicted_depth).abs() <= 0.01 * b.depth.min(predicted_depth)
}

fn interior(frame: &TemporalFrame<'_>, index: usize, width: usize, height: usize) -> bool {
    let (x, y) = (index % width, index / width);
    if x == 0 || y == 0 || x + 1 == width || y + 1 == height {
        return false;
    }
    let g = frame.guide[index];
    // Certified center samples alone do not prove subpixel coverage. In
    // particular, the four axial neighbors can all be matte beside a diagonal
    // silhouette or specular edge. Require matching guides and opaque alpha
    // across the complete one-pixel footprint in both frames.
    (y - 1..=y + 1).all(|row| {
        (x - 1..=x + 1).all(|col| {
            let neighbor = row * width + col;
            frame.rgba[neighbor][3] == 1.0 && compatible(g, frame.guide[neighbor], g.depth)
        })
    })
}

// Fractional reprojection can erase detail even within a single matte
// surface. Only transfer the low-frequency correction from that history;
// retain the current frame's residual. The separable binomial footprint
// annihilates alternating rows or columns and uses only certified taps.
fn low_pass(frame: &TemporalFrame<'_>, index: usize, width: usize) -> [f64; 3] {
    let offsets =
        [index - width - 1, index - width, index - width + 1, index - 1, index, index + 1, index + width - 1, index + width, index + width + 1];
    let weights = [1., 2., 1., 2., 4., 2., 1., 2., 1.];
    std::array::from_fn(|c| offsets.into_iter().zip(weights).map(|(i, weight)| weight * f64::from(frame.rgba[i][c])).sum::<f64>() / 16.)
}

/// Writes a separate display derivative for explicitly opted-in clients.
/// Append-only/raw EXR consumers retain their original input. The supplied
/// output is untouched on validation failure. Returns the number of pixels
/// that accepted history. Both frames and all guides must describe one raster.
pub fn reconstruct(
    dimensions: [usize; 2],
    current: TemporalFrame<'_>,
    previous: TemporalFrame<'_>,
    projections: &[Option<PreviousProjection>],
    output: &mut [[f32; 4]],
) -> Result<usize, GuardError> {
    let [width, height] = dimensions;
    let n = width.checked_mul(height).filter(|n| (1..=33_554_432).contains(n)).ok_or(GuardError::Shape)?;
    for frame in [&current, &previous] {
        if frame.rgba.len() != n || frame.guide.len() != n || frame.standard_error.len() != n {
            return Err(GuardError::Shape);
        }
        for pixel in frame.rgba {
            if pixel[..3].iter().any(|v| !v.is_finite() || *v < 0.0) {
                return Err(GuardError::InvalidColor);
            }
            if !(0.0..=1.0).contains(&pixel[3]) || (pixel[3] == 0.0 && pixel[..3].iter().any(|v| *v != 0.0)) {
                return Err(GuardError::InvalidAlpha);
            }
        }
        if frame.standard_error.iter().flatten().any(|e| !e.is_finite() || *e < 0.0) {
            return Err(GuardError::InvalidColor);
        }
    }
    if projections.len() != n || output.len() != n {
        return Err(GuardError::Shape);
    }
    output.copy_from_slice(current.rgba);
    if current.lighting_epoch.is_none() || current.lighting_epoch != previous.lighting_epoch || width < 3 || height < 3 {
        return Ok(0);
    }
    let mut accepted = 0;
    for (i, projection) in projections.iter().enumerate() {
        let Some(p) = projection else { continue };
        let [x, y] = p.center;
        if !(0.0..=(width - 1) as f32).contains(&x) || !(0.0..=(height - 1) as f32).contains(&y) || !interior(&current, i, width, height) {
            continue;
        }
        let (ix, iy) = (x.floor() as usize, y.floor() as usize);
        // Use positive bilinear taps only; an integral projection must not
        // reject an unrelated zero-weight tap beyond the image or silhouette.
        let (fx, fy) = (f64::from(x - ix as f32), f64::from(y - iy as f32));
        let taps = [(ix, iy, (1.0 - fx) * (1.0 - fy)), (ix + 1, iy, fx * (1.0 - fy)), (ix, iy + 1, (1.0 - fx) * fy), (ix + 1, iy + 1, fx * fy)];
        let fractional = fx != 0.0 || fy != 0.0;
        let mut history = [0.0; 3];
        let mut error = [0.0; 3];
        let mut safe = true;
        for (u, v, weight) in taps {
            if weight == 0.0 {
                continue;
            }
            if u >= width || v >= height {
                safe = false;
                break;
            }
            let j = v * width + u;
            if !compatible(current.guide[i], previous.guide[j], p.depth) || !interior(&previous, j, width, height) {
                safe = false;
                break;
            }
            for c in 0..3 {
                history[c] += weight * f64::from(previous.rgba[j][c]);
                // A weighted sum of standard errors is conservative even with
                // correlated neighboring samples.
                error[c] += weight * f64::from(previous.standard_error[j][c]);
            }
        }
        if !safe {
            continue;
        }
        // Reject outliers per channel; brightness-only tests miss color shifts.
        let consistent = (0..3).all(|c| {
            let raw = f64::from(current.rgba[i][c]);
            let epsilon = 4.0 * (f64::from(current.standard_error[i][c]) + error[c]);
            (raw - history[c]).abs() <= epsilon
        });
        if consistent {
            let rgb: [f64; 3] = if fractional {
                // Only reconstruct after every tap and radiance check passes.
                // Reuse the same tap/accumulation order for bit-exact results.
                let mut low_history = [0.0; 3];
                for (u, v, weight) in taps {
                    if weight != 0.0 {
                        for (total, sample) in low_history.iter_mut().zip(low_pass(&previous, v * width + u, width)) {
                            *total += weight * sample;
                        }
                    }
                }
                let low_current = low_pass(&current, i, width);
                std::array::from_fn(|c| f64::from(current.rgba[i][c]) + 0.75 * (low_history[c] - low_current[c]))
            } else {
                std::array::from_fn(|c| 0.5 * (f64::from(current.rgba[i][c]) + history[c]))
            };
            // Do not clamp a signed reconstruction or silently overflow a
            // radiance channel. An unsafe correction leaves the raw pixel.
            if rgb.iter().all(|v| (0.0..=f64::from(f32::MAX)).contains(v)) {
                for (dst, v) in output[i][..3].iter_mut().zip(rgb) {
                    *dst = v as f32;
                }
                accepted += 1;
            }
        }
    }
    Ok(accepted)
}
