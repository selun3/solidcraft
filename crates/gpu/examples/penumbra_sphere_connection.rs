//! Diagnostic Penumbra receiver: first transmitted branch of a spherical lens.
//! Usage: cargo run -p solidcraft-gpu --example penumbra_sphere_connection -- OUT.ppm
use cad_geom::{
    det,
    sphere_connection::connect_stopped_sphere,
    vector::{cross, dot, length, scaled},
};
use solidcraft_render::transmission::fresnel;
use std::{error::Error, fs::File, io::Write, path::Path};

type R<T> = Result<T, Box<dyn Error>>;
type V = [f64; 3];
const CENTER: V = [0.0; 3];
const SOURCE_NORMAL: V = [0.0, 0.0, -1.0];
const SOURCE_Z: f64 = 11.6;
const SOURCE_HALF: f64 = 1.25;
const RADIUS: f64 = 10.0;
const ABSORPTION_PER_MM: f64 = 0.007;

fn add(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] + b[i])
}

fn emission(x: f64, y: f64) -> f64 {
    let q = [x, y].map(|v| v / SOURCE_HALF);
    if q.into_iter().any(|v| v.abs() >= 1.0) {
        return 0.0;
    }
    q.into_iter().map(|v| det::powi(det::cos(std::f64::consts::FRAC_PI_2 * v), 2)).product()
}

fn first_transmission(cosine: f64, ior: f64, inside_mm: f64) -> R<f64> {
    // At both spherical interfaces the plane of incidence is the same.
    // The polarization-weighted *sum of products*, not the square of the
    // unpolarized average, is the power of the two transmitted events.
    let f = fresnel(cosine, 1.0, ior)?;
    let fresnel_pair = (det::powi(1.0 - f.s, 2) + det::powi(1.0 - f.p, 2)) * 0.5;
    Ok(fresnel_pair * det::exp(-ABSORPTION_PER_MM * inside_mm))
}

fn endpoint_quadrature(receiver: V, ior: f64, grid: u32) -> R<f64> {
    let step = (2.0 * SOURCE_HALF) / f64::from(grid);
    let mut irradiance = 0.0;
    for row in 0..grid {
        for col in 0..grid {
            let [x, y] = [col, row].map(|i| (f64::from(i) + 0.5) * step - SOURCE_HALF);
            let Some(path) = connect_stopped_sphere(CENTER, RADIUS, ior, receiver, [x, y, SOURCE_Z], SOURCE_NORMAL)? else { continue };
            irradiance += emission(x, y)
                * first_transmission(path.incidence_cosine, ior, path.inside_mm)?
                * path.receiver_direction[2].max(0.0)
                * path.solid_angle_per_mm2;
        }
    }
    Ok(irradiance * step * step)
}

fn refract(d: V, n: V, ratio: f64) -> V {
    let c = -dot(d, n);
    let ct = (1.0 - ratio * ratio * (1.0 - c * c)).sqrt();
    add(scaled(d, ratio), scaled(n, ratio * c - ct))
}

/// Independent first-branch reference: shoot a source-unaware cone of receiver
/// directions, intersect the sphere via its quadratic, and trace vector Snell.
fn direction_quadrature(receiver: V, ior: f64, grid: u32) -> R<f64> {
    let (_, axis) = cad_geom::vector::length_and_unit(scaled(receiver, -1.0)).ok_or("receiver at sphere center")?;
    let (_, u) = cad_geom::vector::length_and_unit(cross([0.0, 1.0, 0.0], axis)).ok_or("cannot construct transverse frame")?;
    let v = cross(axis, u);
    let cmin = (1.0 - det::powi((0.25 * RADIUS) / length(receiver), 2)).sqrt();
    let mut irradiance = 0.0;
    for row in 0..grid {
        let c = cmin + (1.0 - cmin) * (f64::from(row) + 0.5) / f64::from(grid);
        let s = (1.0 - c * c).sqrt();
        for col in 0..grid {
            let azimuth = std::f64::consts::TAU * (f64::from(col) + 0.5) / f64::from(grid);
            let (azimuth_sin, azimuth_cos) = det::sin_cos(azimuth);
            let d = add(scaled(axis, c), add(scaled(u, s * azimuth_cos), scaled(v, s * azimuth_sin)));
            let h = dot(receiver, d);
            let t = -h - (h * h - dot(receiver, receiver) + RADIUS * RADIUS).sqrt();
            let entry = add(receiver, scaled(d, t));
            let n = scaled(entry, RADIUS.recip());
            let inside = refract(d, n, ior.recip());
            let chord = -2.0 * dot(entry, inside);
            let exit = add(entry, scaled(inside, chord));
            let out = refract(inside, scaled(exit, -RADIUS.recip()), ior);
            let hit = add(exit, scaled(out, (SOURCE_Z - exit[2]) / out[2]));
            irradiance += emission(hit[0], hit[1]) * first_transmission(-dot(d, n), ior, chord)? * d[2].max(0.0);
        }
    }
    Ok(irradiance * std::f64::consts::TAU * (1.0 - cmin) / (f64::from(grid) * f64::from(grid)))
}

fn validate() -> R<()> {
    for receiver in [[0.0, 0.0, -11.6], [0.42, -0.83, -11.6], [1.32, 0.6, -11.6]] {
        for ior in [1.0, 1.52, 1.78] {
            let endpoint = endpoint_quadrature(receiver, ior, 32)?;
            let reference = direction_quadrature(receiver, ior, 256)?;
            let relative = (endpoint / reference - 1.0).abs();
            if !relative.is_finite() || relative > 0.002 {
                return Err(format!("receiver {receiver:?} ior {ior}: endpoint {endpoint}, reference {reference}, relative {relative}").into());
            }
            println!("receiver {receiver:?} ior {ior}: endpoint={endpoint:.8} forward={reference:.8} rel={relative:.4e}");
        }
    }
    Ok(())
}

fn render(out: &Path) -> R<()> {
    const SIDE: u32 = 64;
    let mut file = File::create(out)?;
    writeln!(file, "P6\n{} {}\n255", 2 * SIDE, SIDE)?;
    // Fixed gain and transfer for both views: index matched on the left,
    // a glass sphere on the right, with the same finite source and pupil.
    for y in 0..SIDE {
        for x in 0..2 * SIDE {
            let [u, v] = [x % SIDE, y].map(|i| ((f64::from(i) + 0.5) / f64::from(SIDE) * 2.0 - 1.0) * 1.7);
            let e = endpoint_quadrature([u, v, -11.6], if x < SIDE { 1.0 } else { 1.52 }, 9)?;
            let p = ((e * 110.0).sqrt().clamp(0.0, 1.0) * 255.0).round() as u8;
            file.write_all(&[p; 3])?;
        }
    }
    Ok(())
}

fn main() -> R<()> {
    let output = std::env::args_os().nth(1).ok_or("supply an output PPM path")?;
    validate()?;
    render(Path::new(&output))
}

#[cfg(test)]
mod native_visibility {
    use super::*;
    use solidcraft_kernel_api::Vec3;
    use solidcraft_render::{
        job::CancelToken,
        raytrace::{BuildLimits, Bvh, BvhBuilder, MAX_BUILD_STEP, Ray, TraceError, Triangle, WorkBudget},
    };

    // This fixture owns the complete D-T-T-L path family exclusively: no
    // BSDF continuation, photons, direct shortcut, or second lens estimator.
    // The certified analytic sphere is NOT also inserted in the BVH.
    struct Scene {
        blockers: Bvh,
        cancel: CancelToken,
    }

    fn xyz(p: V) -> Vec3 {
        Vec3::new(p[0], p[1], p[2])
    }

    fn visible(scene: &Scene, a: V, b: V, work: &mut WorkBudget) -> Result<bool, TraceError> {
        let d = std::array::from_fn(|i| b[i] - a[i]);
        let ray = Ray::new(xyz(a), xyz(d), 0.0_f64.next_up(), length(d).next_down())?;
        scene.blockers.any_hit(&ray, work, &scene.cancel).map(|blocked| !blocked)
    }

    fn sample(scene: &Scene, xy: [f64; 2], work: &mut WorkBudget) -> R<f64> {
        let receiver = [0.0, 0.0, -11.6];
        let emitter = [xy[0], xy[1], SOURCE_Z];
        // Uniform rectangle, selected with probability one. Conditional
        // area density is the sole endpoint proposal, in mm^-2.
        assert!(xy.into_iter().all(|v| v.abs() < SOURCE_HALF));
        let pdf = (2.0 * SOURCE_HALF).powi(-2);
        scene.cancel.check()?;
        let Some(p) = connect_stopped_sphere(CENTER, RADIUS, 1.52, receiver, emitter, SOURCE_NORMAL)? else { return Ok(0.0) };
        for [a, b] in [[receiver, p.entry], [p.entry, p.exit], [p.exit, emitter]] {
            if !visible(scene, a, b, work)? {
                return Ok(0.0);
            }
        }
        Ok(emission(xy[0], xy[1])
            * first_transmission(p.incidence_cosine, 1.52, p.inside_mm)?
            * p.receiver_direction[2].max(0.0)
            * p.solid_angle_per_mm2
            / pdf)
    }

    fn scene(blocker_z: f64) -> R<Scene> {
        let cancel = CancelToken::default();
        let triangle = Triangle::new([Vec3::new(-4.0, -3.0, blocker_z), Vec3::new(4.0, -3.0, blocker_z), Vec3::new(0.0, 4.0, blocker_z)])?;
        let mut builder = BvhBuilder::new(vec![triangle], BuildLimits::default(), &cancel)?;
        while !builder.step(MAX_BUILD_STEP, &cancel)?.complete {}
        Ok(Scene { blockers: builder.finish()?, cancel })
    }

    #[test]
    fn native_triangle_bvh_bounds_all_three_segments_and_propagates_failures() -> R<()> {
        for z in [-10.8, 0.0, 10.8] {
            assert_eq!(sample(&scene(z)?, [0.0, 0.0], &mut WorkBudget::new(10000)?)?, 0.0);
        }
        let behind = scene(12.0)?;
        let mut work = WorkBudget::new(100_000)?;
        let n = 32;
        let mut mean = 0.0;
        for row in 0..n {
            for col in 0..n {
                let xy = [col, row].map(|i| ((f64::from(i) + 0.5) / f64::from(n) * 2.0 - 1.0) * SOURCE_HALF);
                mean += sample(&behind, xy, &mut work)?;
            }
        }
        mean /= f64::from(n * n);
        assert!(mean > 0.0);
        assert!((mean - endpoint_quadrature([0.0, 0.0, -11.6], 1.52, n)?).abs() < 1e-14);
        assert!(sample(&scene(10.8)?, [0.0, 0.0], &mut WorkBudget::new(1)?).is_err());
        behind.cancel.cancel();
        assert!(sample(&behind, [0.0, 0.0], &mut work).is_err());
        Ok(())
    }
}
