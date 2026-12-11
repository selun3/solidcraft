//! Two-transmission specular connections through a stopped sphere in air.
//! See Zeltner et al., SIGGRAPH 2020, §§3,4 (doi:10.1145/3386569.3392408).
//! This special case does not use a Newton basin probability: in the admitted
//! aperture the meridional map is injective, so an endpoint has at most one path.
use crate::{
    Refused, det,
    vector::{add, dot, length_and_unit, scaled, sub},
};

type V = [f64; 3];
fn axis_tangent(a: V) -> Result<V, Refused> {
    let v = if a[0].abs() < 0.75 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    length_and_unit(sub(v, scaled(a, dot(v, a))))
        .map(|(_, t)| t)
        .ok_or(Refused)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SphereConnection {
    pub entry: V,
    pub exit: V,
    pub receiver_direction: V,
    pub emitter_direction: V,
    pub inside_mm: f64,
    pub incidence_cosine: f64,
    pub refracted_cosine: f64,
    /// d(receiver solid angle)/d(emitter area), in sr/mm². This does not
    /// include receiver cosine, Fresnel, Beer, visibility, or source PDF.
    pub solid_angle_per_mm2: f64,
}

/// Trace the specified branch between two exterior endpoints. The physical stop
/// absorbs paths whose impact parameter exceeds radius/4. The supported
/// normalized receiver distance and axial emitter coordinate are [1.05, 1.25],
/// the homogeneous IOR is [1, 1.8], and both interfaces are smooth.
/// `Ok(None)` means the stop or emitter front-face test excludes the path;
/// `Err` means the input is outside the model or cannot be represented.
pub fn connect_stopped_sphere(
    center: V,
    radius: f64,
    ior: f64,
    receiver: V,
    emitter: V,
    emitter_normal: V,
) -> Result<Option<SphereConnection>, Refused> {
    if !center
        .into_iter()
        .chain(receiver)
        .chain(emitter)
        .chain(emitter_normal)
        .all(f64::is_finite)
        || !radius.is_finite()
        || radius <= 0.0
        || !(1.0..=1.8).contains(&ior)
    {
        return Err(Refused);
    }
    let (distance, axis) = length_and_unit(sub(center, receiver)).ok_or(Refused)?;
    let a = distance / radius;
    let (_, normal) = length_and_unit(emitter_normal).ok_or(Refused)?;
    if !(1.05..=1.25).contains(&a) {
        return Err(Refused);
    }
    let source = scaled(sub(emitter, center), radius.recip());
    let z = dot(source, axis);
    if !(1.05..=1.25).contains(&z) {
        return Err(Refused);
    }
    let offset = sub(source, scaled(axis, z));
    let (rho, tangent) = if offset == [0.0; 3] {
        (0.0, axis_tangent(axis)?)
    } else {
        length_and_unit(offset).ok_or(Refused)?
    };
    // Incidence i, refracted angle q, exit normal phi, exit direction psi.
    let angular = |theta: f64| {
        let p = a * det::sin(theta);
        let i = det::asin(p);
        let q = det::asin(p / ior);
        (p, i, q, theta - i + 2.0 * q, theta - 2.0 * i + 2.0 * q)
    };
    let position = |theta: f64| {
        let (_, _, _, phi, psi) = angular(theta);
        det::sin(phi) + (z - det::cos(phi)) * det::tan(psi)
    };
    let mut lo = 0.0;
    let mut hi = det::asin(0.25 / a);
    // In this envelope phi in [0,.5], |psi|<.26, phi'>.83, psi'>-.47.
    // In x'=phi'*(cos(phi)+sin(phi)*tan(psi))+(z-cos(phi))*sec²(psi)*psi',
    // the first term exceeds .62 and the second is above -.20. Bisection
    // stays in this branch and avoids an azimuth coordinate seam entirely.
    if rho > position(hi) {
        return Ok(None);
    }
    hi = hi.min(rho / 0.42);
    let theta = if rho == 0.0 {
        0.0
    } else {
        for _ in 0..52 {
            let mid = (lo + hi) * 0.5;
            if position(mid) < rho {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        (lo + hi) * 0.5
    };
    let (p, i, q, phi, psi) = angular(theta);
    let make = |angle: f64| {
        add(
            scaled(tangent, det::sin(angle)),
            scaled(axis, det::cos(angle)),
        )
    };
    let exit_direction = make(psi);
    let emission_cosine = -dot(normal, exit_direction);
    if emission_cosine <= 0.0 {
        return Ok(None);
    }
    let ip = a * det::cos(theta) / det::cos(i);
    let qp = a * det::cos(theta) / (ior * det::cos(q));
    let phi_p = 1.0 - ip + 2.0 * qp;
    let psi_p = 1.0 - 2.0 * ip + 2.0 * qp;
    let lambda = (z - det::cos(phi)) / det::cos(psi);
    // dP/dtheta + lambda * dD/dtheta, evaluated before projection on the
    // emitter; its component perpendicular to D gives the meridional factor.
    let meridian = phi_p * det::cos(phi - psi) + lambda * psi_p;
    let azimuth = if rho == 0.0 {
        meridian
    } else {
        rho / det::sin(theta)
    };
    let jacobian = emission_cosine / (radius * radius * meridian * azimuth);
    let entry = add(center, scaled(make(theta - i), -radius));
    let exit = add(center, scaled(make(phi), radius));
    let inside_mm = 2.0 * radius * det::cos(q);
    if !entry.into_iter().chain(exit).all(f64::is_finite)
        || !jacobian.is_finite()
        || jacobian <= 0.0
        || !inside_mm.is_finite()
        || p > 0.25 + 8.0 * f64::EPSILON
    {
        return Err(Refused);
    }
    Ok(Some(SphereConnection {
        entry,
        exit,
        receiver_direction: make(theta),
        emitter_direction: exit_direction,
        inside_mm,
        incidence_cosine: det::cos(i),
        refracted_cosine: det::cos(q),
        solid_angle_per_mm2: jacobian,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vector::{cross, length};
    const C: V = [0.0; 3];
    const R: V = [0.0, 0.0, -1.19];
    const N: V = [0.0, 0.0, -1.0];

    fn ray_transmit(d: V, n: V, eta: f64) -> V {
        let c = -dot(d, n);
        assert!(c >= 0.0);
        let ct = (1.0 - eta * eta * (1.0 - c * c)).sqrt();
        add(scaled(d, eta), scaled(n, eta * c - ct))
    }

    #[test]
    fn lens_path_matches_independent_quadratic_intersections_and_snell() {
        for a in [1.05, 1.19, 1.25] {
            for z in [1.05, 1.19, 1.25] {
                for ior in [1.0, 1.25, 1.52, 1.8] {
                    for [x, y] in [[0.0, 0.0], [1e-10, 0.0], [0.15, 0.044], [-0.01, 0.18]] {
                        let receiver = [0.0, 0.0, -a];
                        let emitter = [x, y, z];
                        let q = connect_stopped_sphere(C, 1.0, ior, receiver, emitter, N)
                            .unwrap()
                            .unwrap();
                        let d = q.receiver_direction;
                        let h = dot(receiver, d);
                        let near = -h - (h * h - dot(receiver, receiver) + 1.0).sqrt();
                        let v = add(receiver, scaled(d, near));
                        let inside = ray_transmit(d, v, ior.recip());
                        let chord = -2.0 * dot(v, inside);
                        let far = add(v, scaled(inside, chord));
                        let out = ray_transmit(inside, scaled(far, -1.0), ior);
                        assert!(length(sub(v, q.entry)) < 2e-14);
                        assert!(length(sub(far, q.exit)) < 2e-14);
                        assert!(length(sub(out, q.emitter_direction)) < 2e-14);
                        assert!(length(cross(sub(emitter, far), out)) < 2e-14);
                        assert!((chord - q.inside_mm).abs() < 2e-14);
                    }
                }
            }
        }
    }

    #[test]
    fn area_factor_matches_direction_differentials_on_tilted_rectangle() {
        let n = [0.6, 0.0, -0.8];
        let u = [0.8, 0.0, 0.6];
        let v = [0.0, 1.0, 0.0];
        let dx = 1e-5;
        let f = |p, eta| {
            connect_stopped_sphere(C, 1.0, eta, R, p, n)
                .unwrap()
                .unwrap()
        };
        for p in [[0.0, 0.0, 1.12], [0.12, -0.05, 1.16], [1e-10, -1e-10, 1.2]] {
            for eta in [1.0, 1.48, 1.8] {
                let centre = f(p, eta);
                let tangent = |t| {
                    let a = f(add(p, scaled(t, dx)), eta).receiver_direction;
                    let b = f(add(p, scaled(t, -dx)), eta).receiver_direction;
                    scaled(sub(a, b), 0.5 / dx)
                };
                let rate = dot(cross(tangent(u), tangent(v)), centre.receiver_direction).abs();
                assert!((rate / centre.solid_angle_per_mm2 - 1.0).abs() < 2e-8);
                if eta == 1.0 {
                    let d = sub(p, R);
                    let free = -dot(n, d) / det::powi(length(d), 3);
                    assert!((free / centre.solid_angle_per_mm2 - 1.0).abs() < 2e-14);
                }
            }
        }
    }

    #[test]
    fn geometry_is_reciprocal_across_source_receiver_reversal_and_azimuth_seam() {
        let n = [0.0, 0.0, 1.0];
        let f = |source| {
            connect_stopped_sphere(C, 1.0, 1.48, R, source, N)
                .unwrap()
                .unwrap()
        };
        let a = f([-0.08, 1e-10, 1.16]);
        let b = f([-0.08, -1e-10, 1.16]);
        assert_eq!(
            a.solid_angle_per_mm2.to_bits(),
            b.solid_angle_per_mm2.to_bits()
        );
        assert_eq!(a.entry[1], -b.entry[1]);
        for source in [[-0.08, 0.0, 1.16], [0.15, 0.022, 1.16], [0.0, 0.0, 1.16]] {
            let a = f(source);
            let back = connect_stopped_sphere(C, 1.0, 1.48, source, R, n)
                .unwrap()
                .unwrap();
            assert!(length(sub(a.entry, back.exit)) < 2e-14);
            assert!(length(sub(a.exit, back.entry)) < 2e-14);
            let forward = a.solid_angle_per_mm2 * dot(n, a.receiver_direction);
            let reversed = back.solid_angle_per_mm2 * dot(N, back.receiver_direction);
            assert!((forward / reversed - 1.0).abs() < 3e-14);
        }
    }

    #[test]
    fn axis_and_rim_are_stable_and_unsupported_geometry_is_not_a_zero_sample() {
        let centre = connect_stopped_sphere(C, 1.0, 1.5, R, [0.0, 0.0, 1.19], N)
            .unwrap()
            .unwrap();
        assert_eq!(centre.entry, [0.0, 0.0, -1.0]);
        assert_eq!(centre.exit, [0.0, 0.0, 1.0]);
        assert_eq!(centre.inside_mm, 2.0);
        assert!(
            connect_stopped_sphere(C, 1.0, 1.5, R, [1.0, 0.0, 1.19], N)
                .unwrap()
                .is_none()
        );
        assert!(
            connect_stopped_sphere(C, 1.0, 1.5, R, [0.0, 0.0, 1.19], [0.0, 0.0, 1.0])
                .unwrap()
                .is_none()
        );
        for p in [[0.0, 0.0, 1.0], [f64::NAN, 0.0, 1.19], [0.0, 0.0, -1.19]] {
            assert_eq!(connect_stopped_sphere(C, 1.0, 1.5, R, p, N), Err(Refused));
        }
    }
}
