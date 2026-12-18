//! CPU-only witness: single traversal through a plane-parallel Cauchy dielectric.
//! The fixed ray angle receives flat spectral power per nm; no radiance transport,
//! coatings, reflected orders, or CIE color conversion are implied.
use cad_geom::det::DetMath;
const LO: f64 = 400.;
const HI: f64 = 700.;
const SENSOR: [(f64, f64); 3] = [(610., 65.), (540., 58.), (460., 58.)];

#[derive(Clone, Copy, Debug)]
struct Slab {
    a: f64,
    b_um2: f64,
    depth: f64,
    exterior_sin: f64,
    absorption: f64,
}

impl Slab {
    fn index(self, nm: f64) -> f64 {
        self.a + self.b_um2 / (nm * 1e-3).det_powi(2)
    }
    fn valid(self) -> bool {
        [self.a, self.b_um2, self.depth, self.exterior_sin, self.absorption].into_iter().all(f64::is_finite)
            && self.a > 0.
            && self.b_um2 >= 0.
            && self.depth > 0.
            && (0. ..1.).contains(&self.exterior_sin)
            && self.absorption >= 0.
            && self.index(LO).is_finite()
    }
    fn shift_and_power(self, nm: f64) -> Option<(f64, f64)> {
        let n = self.index(nm);
        let s = self.exterior_sin;
        // A ray may be supercritical when the slab IOR is below the exterior.
        // Return no transmitted sample, not a ray with a clamped angle.
        if !(n.is_finite() && n > s) {
            return None;
        }
        let co = ((1. - s) * (1. + s)).sqrt();
        let k = ((n - s) * (n + s)).sqrt();
        let ci = k / n;
        let rs = (co - k) / (co + k);
        let rp = (n * co - ci) / (n * co + ci);
        let unpolarized = 0.5 * ((1. - rs * rs).det_powi(2) + (1. - rp * rp).det_powi(2));
        let shift = self.depth * (s / k);
        let power = unpolarized * (-self.absorption * (self.depth / ci)).det_exp();
        (shift.is_finite() && (0. ..=1.).contains(&power)).then_some((shift, power))
    }
    /// Analytic preimage of a slit in the emitter-parallel sensor plane, clipped
    /// to our spectrum. Requires exact monotone Cauchy model and valid endpoint data.
    fn support(self, slit: [f64; 2]) -> Option<[f64; 2]> {
        if !self.valid() || !slit.into_iter().all(f64::is_finite) || slit[0] >= slit[1] {
            return None;
        }
        let (first, _) = self.shift_and_power(LO)?;
        if self.exterior_sin == 0. || self.b_um2 == 0. {
            return (slit[0] <= first && first <= slit[1]).then_some([LO, HI]);
        }
        let last = self.shift_and_power(HI).map_or(f64::INFINITY, |p| p.0);
        let lower = slit[0].max(first);
        let upper = slit[1].min(last);
        if lower >= upper {
            return None;
        }
        let invert = |x: f64| {
            let n = (self.depth * self.exterior_sin / x).det_hypot(self.exterior_sin);
            let d = n - self.a;
            (1e3 * (self.b_um2 / d).sqrt()).clamp(LO, HI)
        };
        let a = if lower <= first { LO } else { invert(lower) };
        let b = if upper >= last { HI } else { invert(upper) };
        (a.is_finite() && b.is_finite() && a < b).then_some([a, b])
    }
}
fn tent(nm: f64, center: f64, half: f64) -> f64 {
    (1. - ((nm - center) / half).abs()).max(0.)
}
fn primitive(x: f64, c: f64, h: f64) -> f64 {
    let v = ((x - c) / h).clamp(-1., 1.);
    if v < 0. { 0.5 * h * (1. + v).det_powi(2) } else { h * (1. - 0.5 * (1. - v).det_powi(2)) }
}
fn hash(mut k: u64) -> u64 {
    k = k.wrapping_add(0x9e3779b97f4a7c15);
    k = (k ^ (k >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    k = (k ^ (k >> 27)).wrapping_mul(0x94d049bb133111eb);
    k ^ (k >> 31)
}
fn unit(k: u64) -> f64 {
    (hash(k) >> 11) as f64 * 2f64.det_powi(-53)
}
fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}
/// Permuted strata with continuous jitter. Every completed fixed packet visits
/// all strata once; use complete packets, not independent early stopping on a
/// noisy partial prefix, for the validated estimator.
fn wavelength(seed: u64, pixel: u64, packet: u64, i: u32, n: u32) -> (f64, f64) {
    assert!(n > 0 && i < n);
    let key = hash(seed) ^ hash(pixel.rotate_left(17)) ^ hash(packet.rotate_left(33));
    let offset = (hash(key) % u64::from(n)) as u32;
    let mut mul = (hash(key ^ 12) % u64::from(n)) as u32;
    while gcd(mul, n) != 1 {
        mul = (mul + 1) % n;
    }
    let stratum = (u64::from(offset) + u64::from(i) * u64::from(mul)) % u64::from(n);
    let jitter = unit(key ^ hash(u64::from(i)));
    let u = (stratum as f64 + jitter) / f64::from(n);
    ((LO + (HI - LO) * u).min(HI.next_down()), 1. / (HI - LO))
}
fn estimate(slab: Slab, slit: [f64; 2], n: u32, seed: u64) -> [f64; 3] {
    assert!(slab.valid() && slit.into_iter().all(f64::is_finite) && slit[0] < slit[1]);
    let mut sum = [0.; 3];
    for i in 0..n {
        let (nm, pdf) = wavelength(seed, 0, 0, i, n);
        if let Some((x, power)) = slab.shift_and_power(nm)
            && slit[0] <= x
            && x <= slit[1]
        {
            for (acc, (c, h)) in sum.iter_mut().zip(SENSOR) {
                *acc += power * tent(nm, c, h) / pdf;
            }
        }
    }
    sum.map(|x| x / f64::from(n))
}
/// Oracle: analytic slit endpoints and analytic integration for the nondispersive
/// case. Otherwise use piecewise composite Simpson, splitting at every sensor
/// knot, checked independently by resolution refinement in the fixture.
fn oracle(slab: Slab, slit: [f64; 2], steps: u32) -> [f64; 3] {
    let Some([a, b]) = slab.support(slit) else {
        return [0.; 3];
    };
    if slab.b_um2 == 0. {
        let power = slab.shift_and_power(LO).unwrap().1;
        return SENSOR.map(|(c, h)| power * (primitive(b, c, h) - primitive(a, c, h)));
    }
    assert!(steps > 0 && steps.is_multiple_of(2));
    SENSOR.map(|(c, h)| {
        let mut integral = 0.;
        let cuts = [c - h, c, c + h];
        let mut lo = a;
        for hi in cuts.into_iter().filter(|x| a < *x && *x < b).chain([b]) {
            let dx = (hi - lo) / f64::from(steps);
            let mut sum = 0.;
            for i in 0..=steps {
                let w = lo + f64::from(i) * dx;
                let weight = if i == 0 || i == steps {
                    1.
                } else if i.is_multiple_of(2) {
                    2.
                } else {
                    4.
                };
                sum += weight * tent(w, c, h) * slab.shift_and_power(w).map_or(0., |p| p.1);
            }
            integral += sum * dx / 3.;
            lo = hi;
        }
        integral
    })
}
const DISC: Slab = Slab { a: 1.49, b_um2: 0.006, depth: 20., exterior_sin: std::f64::consts::FRAC_1_SQRT_2, absorption: 0.007 };
fn slit_for(s: Slab, band: [f64; 2]) -> [f64; 2] {
    band.map(|w| s.shift_and_power(w).unwrap().0)
}
fn fixture(band: [f64; 2], n: u32) -> ([f64; 3], f64) {
    let aperture = slit_for(DISC, band);
    let ref_ = oracle(DISC, aperture, 512);
    let energy = ref_.iter().map(|x| x * x).sum::<f64>();
    let error =
        (0..128).map(|seed| estimate(DISC, aperture, n, seed).into_iter().zip(ref_).map(|(x, y)| (x - y).det_powi(2)).sum::<f64>()).sum::<f64>();
    (ref_, (error / (128. * energy)).sqrt())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn integer_strata_cover_domain_and_have_normalized_pdf() {
        for n in [1, 3, 7, 16, 96, 257] {
            let mut counts = vec![0; n as usize];
            for i in 0..n {
                let (nm, p) = wavelength(34, 90, 7, i, n);
                assert!((LO..HI).contains(&nm));
                assert_eq!(p * (HI - LO), 1.);
                let j = ((nm - LO) / (HI - LO) * f64::from(n)).floor() as usize;
                counts[j] += 1;
            }
            assert!(counts.into_iter().all(|n| n == 1));
        }
    }
    #[test]
    fn constant_normal_incidence_matches_fresnel_beer_and_sensor_area() {
        let s = Slab { a: 1.5, b_um2: 0., depth: 2., exterior_sin: 0., absorption: 0.1 };
        let power = 0.96_f64.det_powi(2) * (-0.2_f64).det_exp();
        assert!((s.shift_and_power(550.).unwrap().1 - power).abs() < 2e-15);
        let expected = SENSOR.map(|(_, h)| power * h);
        for (x, y) in oracle(s, [-0.1, 0.1], 64).into_iter().zip(expected) {
            assert!((x - y).abs() < 1e-12);
        }
        assert_eq!(oracle(s, [0.05, 0.1], 64), [0.; 3]);
    }
    #[test]
    fn geometric_aperture_inverse_and_refinement() {
        for band in [[493., 505.], [440., 665.], [400., 429.]] {
            let slit = slit_for(DISC, band);
            for (x, y) in DISC.support(slit).unwrap().into_iter().zip(band) {
                assert!((x - y).abs() < 1e-8);
            }
            for (x, y) in oracle(DISC, slit, 256).into_iter().zip(oracle(DISC, slit, 1024)) {
                assert!((x - y).abs() < 1e-9);
            }
        }
    }
    #[test]
    fn critical_or_nonfinite_rays_are_not_clamped() {
        let s = Slab { a: 0.4, b_um2: 0., ..DISC };
        assert!(s.shift_and_power(500.).is_none());
        assert!(DISC.shift_and_power(f64::NAN).is_none());
    }
    #[test]
    fn rare_band_converges_with_more_samples() {
        let (_, e1) = fixture([493., 505.], 96);
        let (_, e2) = fixture([493., 505.], 768);
        assert!(e1 < 0.3 && e2 < 0.05 && e2 < e1 * 0.4, "{e1} {e2}");
    }
}
