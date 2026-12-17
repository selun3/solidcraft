//! Geometry-aware compositor for externally denoised HDR RGB. The caller
//! keeps original color and alpha immutable. This component never invokes a
//! denoiser and never changes the render default.
pub mod temporal;

#[derive(Clone, Copy, Debug)]
pub struct GuidePixel {
    /// World-space occurrence/material identity; zero denotes background.
    pub surface: u32,
    pub depth: f32,
    pub normal: [f32; 3],
}

#[derive(PartialEq, Eq, Debug)]
pub enum GuardError {
    Shape,
    InvalidColor,
    InvalidAlpha,
    InvalidGuide,
}

pub fn protect(
    dimensions: [usize; 2],
    master: &[[f32; 3]],
    filtered: &[[f32; 3]],
    associated_alpha: Option<&[f32]>,
    guide: Option<&[GuidePixel]>,
) -> Result<Vec<[f32; 3]>, GuardError> {
    let [width, height] = dimensions;
    let n = width.checked_mul(height).filter(|n| (1..=33_554_432).contains(n)).ok_or(GuardError::Shape)?;
    if master.len() != n || filtered.len() != n || guide.is_some_and(|g| g.len() != n) || associated_alpha.is_some_and(|a| a.len() != n) {
        return Err(GuardError::Shape);
    }
    if master.iter().flatten().any(|v| !v.is_finite() || *v < 0.) || filtered.iter().flatten().any(|v| !v.is_finite()) {
        return Err(GuardError::InvalidColor);
    }
    let mut sparse = false;
    if let Some(alpha) = associated_alpha {
        let mut solid = 0;
        for (c, a) in master.iter().zip(alpha) {
            if !a.is_finite() || !(0. ..=1.).contains(a) || (*a == 0. && c.iter().any(|c| *c != 0.)) {
                return Err(GuardError::InvalidAlpha);
            }
            if *a == 1. {
                solid += 1;
            }
        }
        sparse = 5 * solid < n;
    }
    let Some(guide) = guide else {
        return Ok(master.to_vec());
    };
    if sparse {
        return Ok(master.to_vec());
    }
    if guide.iter().any(|g| {
        g.surface != 0
            && (!g.depth.is_finite()
                || g.depth <= 0.
                || g.normal.iter().any(|v| !v.is_finite())
                || ((g.normal.iter().map(|v| v * v).sum::<f32>()) - 1.).abs() > 0.015)
    }) {
        return Err(GuardError::InvalidGuide);
    }
    let mut levels = vec![3u8; n];
    for i in 0..n {
        let g = guide[i];
        // Sampled coverage and the center-ray guide can disagree. With alpha
        // present, protect both incomplete coverage and a covered center miss.
        if associated_alpha.is_some_and(|a| a[i] < 1. || g.surface == 0) {
            levels[i] = 0;
        }
        let near = [if i % width + 1 < width { Some(i + 1) } else { None }, if i / width + 1 < height { Some(i + width) } else { None }];
        for j in near.into_iter().flatten() {
            let h = guide[j];
            let valid_pair = g.surface != 0 && h.surface != 0;
            let dot = || g.normal.iter().zip(h.normal).map(|(x, y)| x * y).sum::<f32>();
            if g.surface != h.surface || (valid_pair && ((g.depth - h.depth).abs() > 0.035 * g.depth.min(h.depth) || dot() < 0.86)) {
                levels[i] = 0;
                levels[j] = 0;
            }
        }
    }
    for band in [0u8, 1] {
        // Only propagate the value of the previous band; no travelling the full row.
        for i in 0..n {
            if levels[i] != band {
                continue;
            }
            let x = i % width;
            let y = i / width;
            let neighbors = [(x > 0).then(|| i - 1), (x + 1 < width).then(|| i + 1), (y > 0).then(|| i - width), (y + 1 < height).then(|| i + width)];
            for j in neighbors.into_iter().flatten() {
                levels[j] = levels[j].min(band + 1);
            }
        }
    }
    let lut = [0.0, 0.4, 0.75, 1.0];
    Ok(master
        .iter()
        .zip(filtered)
        .zip(levels)
        .map(|((m, f), l)| match l {
            _ if m == f => *m,
            0 => *m,
            3 => f.map(|c| c.max(0.)),
            _ => std::array::from_fn(|i| m[i] * (1. - lut[l as usize]) + f[i].max(0.) * lut[l as usize]),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn g(surface: u32) -> GuidePixel {
        GuidePixel { surface, depth: 4., normal: [1., 0., 0.] }
    }
    #[test]
    fn keeps_seams_and_tapers_without_wrapping_rows() {
        let guide = [g(1), g(1), g(1), g(1), g(2), g(2), g(2), g(2), g(2), g(2)];
        let raw = [[10., 10., 10.]; 10];
        let r = protect([10, 1], &raw, &[[0.; 3]; 10], None, Some(&guide)).unwrap();
        assert_eq!(r.iter().map(|p| p[0]).collect::<Vec<_>>(), [0., 2.5, 6., 10., 10., 6., 2.5, 0., 0., 0.]);
        let r = protect([5, 2], &raw, &[[0.; 3]; 10], None, Some(&guide)).unwrap();
        assert_eq!(r[4], raw[4]);
    }
    #[test]
    fn sparse_and_missing_guides_never_change_a_frame() {
        let raw = [[0.; 3], [0.; 3], [0.; 3], [0.; 3], [0.; 3], [100.; 3]];
        let alpha = [0., 0., 0., 0.2, 0.2, 1.];
        assert_eq!(protect([6, 1], &raw, &[[1.; 3]; 6], Some(&alpha), Some(&[g(1); 6])).unwrap(), raw);
        assert_eq!(protect([6, 1], &raw, &[[1.; 3]; 6], None, None).unwrap(), raw);
    }
    #[test]
    fn covered_center_miss_keeps_raw_color_but_a_valid_surface_does_not() {
        let raw = [[8., -0., 0.125]];
        let filter = [[2., 3., 4.]];
        let covered_miss = protect([1, 1], &raw, &filter, Some(&[1.]), Some(&[g(0)])).unwrap();
        assert_eq!(covered_miss[0].map(f32::to_bits), raw[0].map(f32::to_bits));
        assert_eq!(protect([1, 1], &raw, &filter, Some(&[1.]), Some(&[g(1)])).unwrap(), filter);
        assert_eq!(protect([1, 1], &raw, &filter, None, Some(&[g(0)])).unwrap(), filter);
    }
    #[test]
    fn preserves_opaque_hdr_and_rejects_leaked_alpha() {
        let g = [g(1); 2];
        let raw = [[1.; 3], [2.; 3]];
        assert_eq!(protect([2, 1], &raw, &[[2.; 3], [-1., 5., 90.]], None, Some(&g)).unwrap(), [[2.; 3], [0., 5., 90.]]);
        assert_eq!(protect([2, 1], &raw, &raw, Some(&[0., 1.]), Some(&g)), Err(GuardError::InvalidAlpha));
        assert_eq!(protect([1, 1], &raw, &raw, None, None), Err(GuardError::Shape));
    }
}

#[cfg(test)]
mod temporal_tests {
    use super::GuardError;
    use super::temporal::*;

    const W: usize = 7;
    const N: usize = W * W;
    const CENTER: usize = 3 * W + 3;
    const GUIDE: TemporalGuide = TemporalGuide { surface: 20, depth: 4.0, normal: [0.0, 0.0, 1.0], diffuse_history_safe: true };
    const EPOCH: Option<[u64; 2]> = Some([42, 3]);
    const ERROR: [[f32; 3]; N] = [[0.15; 3]; N];

    fn view<'a>(rgba: &'a [[f32; 4]; N], guide: &'a [TemporalGuide; N], lighting_epoch: Option<[u64; 2]>) -> TemporalFrame<'a> {
        TemporalFrame { rgba, guide, standard_error: &ERROR, lighting_epoch }
    }

    fn motion(center: [f32; 2], depth: f32) -> [Option<PreviousProjection>; N] {
        let mut m = [None; N];
        m[CENTER] = Some(PreviousProjection { center, depth });
        m
    }

    #[test]
    fn temporal_filter_uses_reprojected_location_and_previous_camera_depth() {
        let current = [[1.0, 1.0, 1.0, 1.0]; N];
        let mut prior = [[0.5, 0.5, 0.5, 1.0]; N];
        prior[3 * W + 2][..3].fill(0.75);
        prior[3 * W + 3][..3].fill(1.25);
        let guides = [GUIDE; N];
        let old_guides = [TemporalGuide { depth: 8.0, ..GUIDE }; N];
        let mut result = [[0.; 4]; N];
        let n =
            reconstruct([W, W], view(&current, &guides, EPOCH), view(&prior, &old_guides, EPOCH), &motion([2.25, 3.0], 8.0), &mut result).unwrap();
        assert_eq!(n, 1);
        // Binomial low-pass at the two prior taps: 0.65625 and 0.71875.
        // Their 3:1 reprojection is 0.671875; apply 0.75 of its difference from the current mean.
        assert_eq!(result[CENTER], [0.75390625, 0.75390625, 0.75390625, 1.0]);
        assert_eq!(current[CENTER], [1.0; 4]);
        assert_eq!(result[CENTER + 1], current[CENTER + 1]);
    }

    #[test]
    fn temporal_filter_refuses_disocclusion_glass_partial_alpha_and_bad_motion() {
        let current = [[1.0; 4]; N];
        let mut prior = [[0.5, 0.5, 0.5, 1.0]; N];
        let guides = [GUIDE; N];
        let mut old_guides = [GUIDE; N];
        let mut result = [[0.; 4]; N];
        for (i, projection) in [(0, [3.0, 3.0]), (1, [2.5, 3.0]), (2, [3.0, 3.0]), (3, [0.0, 0.0]), (4, [f32::NAN, 1.0])] {
            match i {
                0 => old_guides[CENTER].depth = 8.0,
                1 => old_guides[CENTER].diffuse_history_safe = false,
                2 => prior[CENTER][3] = 0.5,
                _ => {}
            }
            assert_eq!(
                reconstruct([W, W], view(&current, &guides, EPOCH), view(&prior, &old_guides, EPOCH), &motion(projection, 4.0), &mut result),
                Ok(0)
            );
            assert_eq!(result, current);
            old_guides[CENTER] = GUIDE;
            prior[CENTER][3] = 1.0;
        }
    }

    #[test]
    fn temporal_filter_preserves_wink_and_retains_silhouette_identity() {
        let mut current = [[0.5, 0.5, 0.5, 1.0]; N];
        let mut prior = current;
        prior[CENTER] = [8.0, 6.0, 4.0, 1.0];
        let mut guide = [GUIDE; N];
        let mut result = [[0.; 4]; N];
        for (ae, be) in [(EPOCH, Some([42, 4])), (None, None), (EPOCH, EPOCH)] {
            // Changed lighting and uncertified lighting reject frame-wide;
            // the local channel test also rejects the authored emitter change.
            assert_eq!(reconstruct([W, W], view(&current, &guide, ae), view(&prior, &guide, be), &motion([3.0, 3.0], 4.0), &mut result), Ok(0));
            assert_eq!(result, current);
        }
        guide[CENTER + 1].surface = 21;
        current[CENTER + 1] = [0.0; 4];
        prior[CENTER] = [0.7, 0.7, 0.7, 1.0];
        assert_eq!(reconstruct([W, W], view(&current, &guide, EPOCH), view(&prior, &guide, EPOCH), &motion([3.0, 3.0], 4.0), &mut result), Ok(0));
        assert_eq!(result, current);
    }

    #[test]
    fn temporal_filter_preserves_hdr_and_does_not_write_on_validation_failure() {
        let mut current = [[f32::MAX, f32::MAX, f32::MAX, 1.0]; N];
        let prior = current;
        let guide = [GUIDE; N];
        let mut result = [[0.; 4]; N];
        assert_eq!(reconstruct([W, W], view(&current, &guide, EPOCH), view(&prior, &guide, EPOCH), &motion([3.0, 3.0], 4.0), &mut result), Ok(1));
        assert_eq!(result, current);
        current[CENTER][3] = 0.0;
        assert_eq!(
            reconstruct([W, W], view(&current, &guide, EPOCH), view(&prior, &guide, EPOCH), &motion([3.0, 3.0], 4.0), &mut result),
            Err(GuardError::InvalidAlpha)
        );
        assert_eq!(result, prior);
    }

    #[test]
    fn temporal_filter_reduces_static_diffuse_variance_with_a_known_reference() {
        // Balanced orthogonal +/- noise patterns have zero covariance. A
        // certified two-frame mean must halve squared error, not just lower
        // the mean absolute change by biasing both estimates toward black.
        let guide = [GUIDE; N];
        let m = motion([3.0, 3.0], 4.0);
        let mut a = 0.0;
        let mut b = 0.0;
        for (left, right) in [(0.8, 0.8), (0.8, 1.2), (1.2, 0.8), (1.2, 1.2)] {
            let current = [[left, left, left, 1.0]; N];
            let prior = [[right, right, right, 1.0]; N];
            let mut out = [[0.; 4]; N];
            assert_eq!(reconstruct([W, W], view(&current, &guide, EPOCH), view(&prior, &guide, EPOCH), &m, &mut out), Ok(1));
            let raw = left - 1.0;
            a += raw * raw;
            let filtered = out[CENTER][0] - 1.0;
            b += filtered * filtered;
        }
        assert!((b / a - 0.5).abs() < 1e-6);
    }
    #[test]
    fn temporal_filter_moving_sequence_reduces_noise_without_trails() {
        const SIDE: usize = 32;
        const PIXELS: usize = SIDE * SIDE;
        const NOISE: [[f32; 3]; PIXELS] = [[0.10; 3]; PIXELS];
        let mut previous_rgba = [[0.0; 4]; PIXELS];
        let mut previous_guide = [GUIDE; PIXELS];
        let mut previous_epoch = None;
        let mut previous_offset = 0;
        let mut raw_squared = 0.;
        let mut filtered_squared = 0.;
        let mut total_accepted = 0;
        let mut state = 0x572d_ef13_u32;
        for frame in 0..24 {
            let epoch = Some([40, u64::from(frame >= 12)]);
            let offset = if frame <= 11 { frame } else { 23 - frame };
            let mut raw = [[0.0; 4]; PIXELS];
            let mut guide = [TemporalGuide { surface: 0, ..GUIDE }; PIXELS];
            let mut motion = [None; PIXELS];
            for y in 7..25 {
                for x in 3 + offset..17 + offset {
                    let i = y * SIDE + x;
                    state ^= state << 13;
                    state ^= state >> 17;
                    state ^= state << 5;
                    let light = if state & 1 == 0 { 0.9 } else { 1.1 };
                    raw[i] = [light, light, light, 1.0];
                    guide[i] = GUIDE;
                    if let Some(px) = x.checked_add(previous_offset).and_then(|u| u.checked_sub(offset)) {
                        motion[i] = Some(PreviousProjection { center: [px as f32, y as f32], depth: 4.0 });
                    }
                }
            }
            // One narrow, independently timed emissive feature.
            let led = 12 * SIDE + 7 + offset;
            guide[led] = TemporalGuide { diffuse_history_safe: false, surface: 99, ..GUIDE };
            raw[led] = if frame >= 12 { [0.0, 0.0, 0.0, 1.0] } else { [4.0, 4.0, 4.0, 1.0] };
            let mut out = [[0.; 4]; PIXELS];
            let accepted = reconstruct(
                [SIDE, SIDE],
                TemporalFrame { rgba: &raw, guide: &guide, standard_error: &NOISE, lighting_epoch: epoch },
                TemporalFrame { rgba: &previous_rgba, guide: &previous_guide, standard_error: &NOISE, lighting_epoch: previous_epoch },
                &motion,
                &mut out,
            )
            .unwrap();
            assert_eq!(out[led], raw[led]);
            if frame == 0 || frame == 12 {
                assert_eq!(accepted, 0);
                assert_eq!(out, raw);
            } else {
                total_accepted += accepted;
            }
            for i in 0..PIXELS {
                assert_eq!(out[i][3].to_bits(), raw[i][3].to_bits());
                if raw[i][3] == 0.0 {
                    assert_eq!(out[i], [0.0; 4]);
                } else if i != led {
                    let a = raw[i][0] - 1.0;
                    let b = out[i][0] - 1.0;
                    raw_squared += a * a;
                    filtered_squared += b * b;
                }
            }
            previous_rgba = raw;
            previous_guide = guide;
            previous_offset = offset;
            previous_epoch = epoch;
        }
        let ratio = filtered_squared / raw_squared;
        assert!(ratio < 0.75, "all matte RGB squared-error ratio {ratio}, accepted {total_accepted}");
        assert!(total_accepted > 3000);
        println!("moving silhouette and LED sequence: {total_accepted} accepted, all-matte RGB MSE ratio {ratio:.4}");
    }
}
