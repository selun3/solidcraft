//! CPU-only deterministic audit. The temporal transform is production source;
//! the input/reference is analytic and is not a GPU, motion, or glass claim.
use cad_geom::det::DetMath;
use solidcraft_render::denoise_guard::{
    GuardError,
    temporal::{PreviousProjection, TemporalFrame, TemporalGuide, reconstruct},
};
use std::f64::consts::PI;

const W: usize = 64;
const H: usize = 40;
const N: usize = W * H;
const FRAMES: usize = 24;
const SIGMA: f32 = 0.28;
type Pixel = [f32; 4];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scene {
    Matte,
    FineTexture,
}

struct Buffers {
    truth: Vec<Pixel>,
    raw: Vec<Pixel>,
    guides: Vec<TemporalGuide>,
    error: Vec<[f32; 3]>,
}

impl Buffers {
    fn new(frame: usize, scene: Scene) -> Self {
        let signal = |x: f64| match scene {
            Scene::Matte => 4.0 + 0.35 * (x * 0.29).det_cos(),
            Scene::FineTexture => 4.0 + 0.55 * (x * PI).det_cos(),
        };
        let mut truth = Vec::new();
        let mut raw = Vec::new();
        let mut guides = Vec::new();
        let mut error = Vec::new();
        for i in 0..N {
            let (x, y) = (i % W, i / W);
            let world_x = x as f64 + frame as f64 * 0.5;
            // Guide identity/opacity change at two real discontinuities.
            let (surface, base, alpha, safe) = match y {
                8..=21 => (1, signal(world_x), 1.0, true),
                22..=31 => (2, 8.0, 1.0, true),
                32..=35 => (3, 5.0, 0.35, false),
                _ => (0, 0.0, 0.0, false),
            };
            let mut reference = [0.0; 4];
            let mut sample = [0.0; 4];
            for channel in 0..3 {
                reference[channel] = (base * [1.0, 0.8, 0.6][channel]) as f32 * alpha;
                sample[channel] = reference[channel] + alpha * SIGMA * noise((frame * N + i) as u64 * 3 + channel as u64);
            }
            reference[3] = alpha;
            sample[3] = alpha;
            truth.push(reference);
            raw.push(sample);
            guides.push(TemporalGuide { surface, depth: 3.0, normal: [0.0, 0.0, 1.0], diffuse_history_safe: safe });
            error.push([SIGMA * alpha; 3]);
        }
        Self { truth, raw, guides, error }
    }
    fn view(&self, epoch: Option<[u64; 2]>) -> TemporalFrame<'_> {
        TemporalFrame { rgba: &self.raw, guide: &self.guides, standard_error: &self.error, lighting_epoch: epoch }
    }
}

// One independently seeded sign per frame/source sample, fixed build-to-build.
fn noise(key: u64) -> f32 {
    let a = (key ^ 0x9E3779B97F4A7C15).wrapping_mul(0xBF58476D1CE4E5B9);
    let b = (a ^ (a >> 31)).wrapping_mul(0x94D049BB133111EB);
    if b.count_ones().is_multiple_of(2) { -1.0 } else { 1.0 }
}

fn projections() -> Vec<Option<PreviousProjection>> {
    (0..N).map(|i| Some(PreviousProjection { center: [(i % W) as f32 + 0.5, (i / W) as f32], depth: 3.0 })).collect()
}

fn bits(a: &[Pixel], b: &[Pixel]) {
    assert_eq!(a.len(), b.len());
    for (p, q) in a.iter().zip(b) {
        assert_eq!(p.map(f32::to_bits), q.map(f32::to_bits));
    }
}

#[derive(Default)]
struct Score {
    square: f64,
    flicker: f64,
    signed_contrast: f64,
    samples: u64,
    motion_pairs: u64,
    contrast_samples: u64,
}

impl Score {
    fn add(&mut self, images: &[Vec<Pixel>], frames: &[Buffers], frame: usize) {
        for y in 10..20 {
            for x in 3..W - 4 {
                let i = y * W + x;
                for (c, _) in images[frame][i][..3].iter().enumerate() {
                    let err = |f: usize, p: usize| f64::from(images[f][p][c]) - f64::from(frames[f].truth[p][c]);
                    self.square += err(frame, i).det_powi(2);
                    self.samples += 1;
                    if frame > 1 {
                        // Compare residuals, not raw intensity changes. Both
                        // methods use the same reprojection of reference residuals.
                        let past = 0.5 * (err(frame - 1, i) + err(frame - 1, i + 1));
                        self.flicker += (err(frame, i) - past).det_powi(2);
                        self.motion_pairs += 1;
                    }
                }
                if frame.is_multiple_of(2) {
                    let expected = frames[frame].truth[i][0] - frames[frame].truth[i + 1][0];
                    let measured = images[frame][i][0] - images[frame][i + 1][0];
                    self.signed_contrast += f64::from(measured / expected);
                    self.contrast_samples += 1;
                }
            }
        }
    }
    fn rmse(&self) -> f64 {
        (self.square / self.samples as f64).sqrt()
    }
    fn flicker(&self) -> f64 {
        (self.flicker / self.motion_pairs as f64).sqrt()
    }
    fn contrast(&self) -> f64 {
        self.signed_contrast / self.contrast_samples as f64
    }
}

fn compare(scene: Scene) -> (Score, Score) {
    let frames: Vec<_> = (0..FRAMES).map(|i| Buffers::new(i, scene)).collect();
    let raw: Vec<_> = frames.iter().map(|b| b.raw.clone()).collect();
    let mut display = raw.clone();
    let projection = projections();
    for i in 1..FRAMES {
        let passed = reconstruct([W, H], frames[i].view(Some([5, 1])), frames[i - 1].view(Some([5, 1])), &projection, &mut display[i]).unwrap();
        assert!(passed > N / 3);
        bits(&raw[i], &frames[i].raw);
        assert!(display[i].iter().zip(&raw[i]).all(|(a, b)| a[3].to_bits() == b[3].to_bits()));
        assert!(display[i].iter().any(|rgba| rgba[0] > 4.0), "linear HDR was clipped");
        // Both guide-identity edges, all glass/alpha and the empty background.
        for y in [0, 7, 8, 21, 22, 31, 32, 33, 34, 35, 36, 39] {
            bits(&display[i][y * W..(y + 1) * W], &raw[i][y * W..(y + 1) * W]);
        }
    }
    let (mut reference, mut derivative) = (Score::default(), Score::default());
    for i in 1..FRAMES {
        reference.add(&raw, &frames, i);
        derivative.add(&display, &frames, i);
    }
    (reference, derivative)
}

#[test]
fn judged_on_noise_flicker_and_fine_detail_not_one_metric() {
    let (raw, filtered) = compare(Scene::Matte);
    println!("matte,rmse={:.6}->{:.6},motion_residual={:.6}->{:.6}", raw.rmse(), filtered.rmse(), raw.flicker(), filtered.flicker());
    assert!(filtered.rmse() < raw.rmse() * 0.90);
    assert!(filtered.flicker() < raw.flicker() * 0.90);

    let (raw, filtered) = compare(Scene::FineTexture);
    println!(
        "texture,rmse={:.6}->{:.6},motion_residual={:.6}->{:.6},signed_contrast={:.6}->{:.6}",
        raw.rmse(),
        filtered.rmse(),
        raw.flicker(),
        filtered.flicker(),
        raw.contrast(),
        filtered.contrast()
    );
    // A fractional blend must not halve the contrast of subpixel detail.
    assert!((0.95..1.05).contains(&raw.contrast()));
    assert!(filtered.contrast() > raw.contrast() * 0.90);
}

#[test]
fn cut_light_and_uncertified_history_keep_current_or_leave_output_untouched() {
    let old = Buffers::new(0, Scene::Matte);
    let mut current = Buffers::new(1, Scene::Matte);
    let mut output = vec![[999.0; 4]; N];
    let projection = projections();
    for epoch in [None, Some([9, 2]), Some([10, 1])] {
        let accepted = reconstruct([W, H], current.view(epoch), old.view(Some([9, 1])), &projection, &mut output).unwrap();
        assert_eq!(accepted, 0);
        bits(&output, &current.raw);
    }
    let rejected = vec![Some(PreviousProjection { center: [f32::NAN, 4.0], depth: 3.0 }); N];
    assert_eq!(reconstruct([W, H], current.view(Some([9, 1])), old.view(Some([9, 1])), &rejected, &mut output), Ok(0));
    bits(&output, &current.raw);
    let invalid = vec![[-2.0; 4]; N];
    output.copy_from_slice(&invalid);
    current.raw[0][3] = 0.0;
    current.raw[0][0] = 0.35;
    assert_eq!(reconstruct([W, H], current.view(Some([9, 1])), old.view(Some([9, 1])), &projection, &mut output), Err(GuardError::InvalidAlpha));
    bits(&output, &invalid);
}

#[test]
fn two_x_upscale_is_separately_judged_against_pixel_integrated_truth() {
    // Linear row (reconstructible) and a half-source-pixel surface pattern
    // (not reconstructible from the box-filtered low raster). Alpha
    // remains associated and a separate channel, never a color clamp.
    let low: Vec<Pixel> = (0..32).map(|i| [4.0 + i as f32 * 0.125, 0.0, 0.0, 0.5]).collect();
    let mut error = [0.0; 4];
    let mut contrast = [0.0; 3];
    for x in 2usize..62 {
        let v = (x as f32 + 0.5) * 0.5 - 0.5;
        let f = v.fract();
        let lo = v.floor() as usize;
        let linear = low[lo].map(|mut p| {
            p *= 1.0 - f;
            p
        });
        let result = std::array::from_fn::<f32, 4, _>(|i| linear[i] + low[lo + 1][i] * f);
        let nearest = low[x / 2];
        let truth = 4.0 + v * 0.125;
        let detail = truth + if x.is_multiple_of(2) { 0.65 } else { -0.65 };
        error[0] += f64::from((nearest[0] - truth).det_powi(2));
        error[1] += f64::from((result[0] - truth).det_powi(2));
        error[2] += f64::from((nearest[0] - detail).det_powi(2));
        error[3] += f64::from((result[0] - detail).det_powi(2));
        if x.is_multiple_of(2) {
            contrast[0] += f64::from(detail - (truth + 0.0625 - 0.65));
            contrast[1] += f64::from(nearest[0] - low[x.div_ceil(2)][0]);
            contrast[2] += f64::from(result[0] - (4.0 + (v + 0.5) * 0.125));
        }
        assert_eq!(result[3].to_bits(), 0.5f32.to_bits());
        assert!(result[0] > 4.0);
    }
    let rmse = error.map(|e| (e / 60.0).sqrt());
    println!(
        "upscale,affine nearest/linear={:.6}/{:.6},thin-pattern nearest/linear={:.6}/{:.6},detail contrast linear/native={:.6}",
        rmse[0],
        rmse[1],
        rmse[2],
        rmse[3],
        contrast[2] / contrast[0]
    );
    assert!(rmse[1] < 1e-6);
    assert!(rmse[3] > 0.60 && contrast[2].abs() < contrast[0] * 0.06);
}

#[test]
fn diagonal_uncertainty_never_leaks_into_diffuse_history() {
    let center = 17 * W + 30;
    for (name, alpha, guide) in [
        ("other face", 1.0, TemporalGuide { surface: 97, depth: 3.0, normal: [0.0, 0.0, 1.0], diffuse_history_safe: true }),
        ("partial alpha", 0.25, TemporalGuide { surface: 1, depth: 3.0, normal: [0.0, 0.0, 1.0], diffuse_history_safe: true }),
        ("optical", 1.0, TemporalGuide { surface: 1, depth: 3.0, normal: [0.0, 0.0, 1.0], diffuse_history_safe: false }),
    ] {
        for previous in [false, true] {
            for dy in [-1, 1] {
                for dx in [-1, 1] {
                    let mut old = Buffers::new(0, Scene::Matte);
                    let mut current = Buffers::new(0, Scene::Matte);
                    old.raw[center][0] += 0.125;
                    let poisoned = center.checked_add_signed(dy * W as isize + dx).unwrap();
                    let frame = if previous { &mut old } else { &mut current };
                    frame.raw[poisoned][3] = alpha;
                    frame.guides[poisoned] = guide;
                    let mut output = vec![[999.0; 4]; N];
                    let mut projection = vec![None; N];
                    projection[center] = Some(PreviousProjection { center: [30.0, 17.0], depth: 3.0 });
                    let accepted = reconstruct([W, H], current.view(Some([5, 1])), old.view(Some([5, 1])), &projection, &mut output).unwrap();
                    assert_eq!(accepted, 0, "{name}, previous={previous}, corner=({dx},{dy})");
                    bits(&output, &current.raw);
                }
            }
        }
    }
}

#[test]
fn fractionally_moving_near_nyquist_patterns_keep_contrast_on_unseen_grids() {
    for (axis, frequency, dx, dy) in [([1.0, 0.0], 0.82 * PI, 0.2, 0.35), ([0.0, 1.0], 0.90 * PI, 0.4, 0.65), ([1.0, 1.0], PI, 0.5, 0.5)] {
        let signal = |x: f64, y: f64, t: f64| (frequency * (axis[0] * (x + t * dx) + axis[1] * (y + t * dy)) + 0.17).det_cos();
        let build = |t: usize| {
            let mut b = Buffers::new(t + 61, Scene::Matte);
            for (i, p) in b.raw.iter_mut().enumerate() {
                let v = signal((i % W) as f64, (i / W) as f64, t as f64);
                for (c, x) in p[..3].iter_mut().enumerate() {
                    let k = ((t + 101) * N + i) as u64 * 3 + c as u64;
                    *x = 4.0 + 0.6 * v as f32 + 0.15 * noise(k);
                }
                p[3] = 1.0;
                b.guides[i] = TemporalGuide { surface: 1, depth: 3.0, normal: [0.0, 0.0, 1.0], diffuse_history_safe: true };
                b.error[i] = [0.15; 3];
            }
            b
        };
        let old = build(0);
        let cur = build(1);
        let projection: Vec<_> =
            (0..N).map(|i| Some(PreviousProjection { center: [(i % W) as f32 + dx as f32, (i / W) as f32 + dy as f32], depth: 3.0 })).collect();
        let mut output = vec![[0.0; 4]; N];
        let count = reconstruct([W, H], cur.view(Some([5, 1])), old.view(Some([5, 1])), &projection, &mut output).unwrap();
        assert!(count > N / 3);
        let mut sum = [0.0; 3];
        for y in 4..H - 4 {
            for x in 4..W - 4 {
                let i = y * W + x;
                let v = signal(x as f64, y as f64, 1.0);
                sum[0] += 0.6 * v * v;
                sum[1] += (f64::from(cur.raw[i][0]) - 4.0) * v;
                sum[2] += (f64::from(output[i][0]) - 4.0) * v;
            }
        }
        let (raw, filtered) = (sum[1] / sum[0], sum[2] / sum[0]);
        println!("holdout freq={frequency:.4} shift=({dx:.2},{dy:.2}) contrast {raw:.6}->{filtered:.6}");
        assert!(filtered > 0.90 && filtered > 0.90 * raw);
    }
}
