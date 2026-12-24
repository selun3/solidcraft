//! An additional directional source, animated in world space (Z up).
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LightKey {
    pub step: f64,
    pub intensity: f64,
    /// Unwrapped degrees, so 0 to 360 produces one full turn.
    pub azimuth: f64,
    pub elevation: f64,
}

pub fn validate(keys: &[LightKey], steps: u32) -> Result<(), &'static str> {
    if keys.len() > 4096 {
        return Err("at most 4096 light keys");
    }
    let mut last = -1.;
    for key in keys {
        if !(0.0..=f64::from(steps)).contains(&key.step) || key.step <= last {
            return Err("light keys must be strictly ordered inside the study");
        }
        if !(0.0..=64.0).contains(&key.intensity) || !(-36000.0..=36000.0).contains(&key.azimuth) || !(-90.0..=90.0).contains(&key.elevation) {
            return Err("invalid light intensity, azimuth or elevation");
        }
        last = key.step;
    }
    Ok(())
}

pub fn sample(keys: &[LightKey], step: f64) -> Option<LightKey> {
    if !step.is_finite() {
        return None;
    }
    let i = keys.partition_point(|k| k.step <= step);
    let Some(left) = i.checked_sub(1).map(|p| keys[p]) else {
        return keys.first().map(|k| LightKey { step, ..*k });
    };
    let Some(right) = keys.get(i) else {
        return Some(LightKey { step, ..left });
    };
    let t = (step - left.step) / (right.step - left.step);
    let mix = |a: f64, b: f64| a + (b - a) * t;
    Some(LightKey {
        step,
        intensity: mix(left.intensity, right.intensity),
        azimuth: mix(left.azimuth, right.azimuth),
        elevation: mix(left.elevation, right.elevation),
    })
}

impl LightKey {
    pub fn direction(self) -> [f64; 3] {
        let (s, c) = self.azimuth.to_radians().sin_cos();
        let (z, r) = self.elevation.to_radians().sin_cos();
        [c * r, s * r, z]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn study_light_absolute_time_and_validation() {
        let a = LightKey { step: 2.5, intensity: 0., azimuth: 0., elevation: 0. };
        let b = LightKey { step: 10.5, intensity: 8., azimuth: 360., elevation: 0. };
        assert!(validate(&[a, b], 11).is_ok());
        assert_eq!(sample(&[], 3.), None);
        for (t, power) in [(0., 0.), (2.5, 0.), (6.5, 4.), (10.5, 8.), (11., 8.)] {
            let k = sample(&[a, b], t).unwrap();
            assert_eq!((k.step, k.intensity), (t, power));
        }
        assert!((sample(&[a, b], 6.5).unwrap().direction()[0] + 1.).abs() < 1e-12);
        for k in [
            a,
            LightKey { intensity: 65., ..b },
            LightKey { elevation: 91., ..b },
            LightKey { step: f64::NAN, ..b },
            LightKey { azimuth: f64::INFINITY, ..b },
        ] {
            assert!(validate(&[a, k], 11).is_err());
        }
        assert!(validate(&[a, b], 10).is_err());
    }
}
