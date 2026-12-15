use crate::motion::StudyEasing;
use serde::{Deserialize, Deserializer, Serialize};
use solidcraft_viewport::Camera;

pub const MAX_CAMERA_KEYS: usize = 1000;
fn is_linear(easing: &StudyEasing) -> bool {
    easing.is_linear()
}

/// A full captured camera. Easing belongs to the outgoing segment; `step` holds
/// this view until the exact time of the next key, then cuts to that view.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StudyCameraKey {
    pub at: f64,
    pub camera: Camera,
    #[serde(default, skip_serializing_if = "is_linear")]
    pub easing: StudyEasing,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
}

pub fn validate(keys: &[StudyCameraKey]) -> Result<(), &'static str> {
    if keys.len() > MAX_CAMERA_KEYS {
        return Err("too many study camera keys");
    }
    for key in keys {
        if key.name.chars().count() > 80 || key.name.chars().any(char::is_control) {
            return Err("camera key names must be at most 80 characters without control characters");
        }
        let c = key.camera;
        if !(0.0..=1.0).contains(&key.at) || !c.is_valid() || c.distance > 1e15 || c.pitch.abs() > std::f64::consts::FRAC_PI_2 || c.fov >= 3.0 {
            return Err("study camera keys require a time in 0..=1 and a finite camera within animation bounds");
        }
    }
    for pair in keys.windows(2) {
        let [a, b] = [&pair[0], &pair[1]];
        if a.at >= b.at {
            return Err("study camera key times must be strictly increasing");
        }
        if a.easing != StudyEasing::Step
            && (a.camera.up != b.camera.up || a.camera.frame != b.camera.frame || (a.camera.fov == 0.0) != (b.camera.fov == 0.0))
        {
            return Err("a camera coordinate-frame or projection change needs a hard cut (step easing)");
        }
    }
    Ok(())
}

pub(super) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<StudyCameraKey>, D::Error> {
    let keys: Vec<StudyCameraKey> = Vec::deserialize(d)?;
    validate(&keys).map_err(serde::de::Error::custom)?;
    Ok(keys)
}

pub fn sample(keys: &[StudyCameraKey], fraction: f64) -> Option<Camera> {
    if !fraction.is_finite() {
        return None;
    }
    let right = keys.partition_point(|k| k.at <= fraction);
    if right == 0 {
        return keys.first().map(|k| k.camera);
    }
    let a = &keys[right - 1];
    let Some(b) = keys.get(right) else { return Some(a.camera) };
    if fraction == a.at || a.easing == StudyEasing::Step {
        return Some(a.camera);
    }
    let t = a.easing.apply((fraction - a.at) / (b.at - a.at));
    let lerp = |u: f64, v: f64| u * (1.0 - t) + v * t;
    let lim = std::f64::consts::FRAC_PI_2 - 1e-6;
    Some(Camera {
        target: a.camera.target * (1.0 - t) + b.camera.target * t,
        // Interpolate unwrapped turns, including authored 360°+ orbits.
        yaw: lerp(a.camera.yaw, b.camera.yaw),
        pitch: lerp(a.camera.pitch, b.camera.pitch).clamp(-lim, lim),
        roll: lerp(a.camera.roll, b.camera.roll),
        distance: lerp(a.camera.distance, b.camera.distance),
        fov: lerp(a.camera.fov, b.camera.fov),
        up: a.camera.up,
        frame: a.camera.frame,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motion::MotionStudy;

    #[test]
    fn exact_cut_boundaries_and_continuous_untwisted_orbit() {
        let a = Camera::default();
        let b = Camera { yaw: a.yaw + std::f64::consts::TAU, ..a };
        let c = Camera { fov: 0.7, ..b };
        let keys = [
            StudyCameraKey { at: 0.0, camera: a, easing: StudyEasing::Linear, name: String::new() },
            StudyCameraKey { at: 0.5, camera: b, easing: StudyEasing::Step, name: String::new() },
            StudyCameraKey { at: 1.0, camera: c, easing: StudyEasing::Linear, name: String::new() },
        ];
        assert!(validate(&keys).is_ok());
        assert_eq!(sample(&keys, 0.0), Some(a));
        assert_eq!(sample(&keys, 0.25).unwrap().yaw, (a.yaw + b.yaw) / 2.0);
        assert_eq!(sample(&keys, 0.5), Some(b));
        assert_eq!(sample(&keys, 1.0 - f64::EPSILON), Some(b));
        assert_eq!(sample(&keys, 1.0), Some(c));
        assert!(sample(&keys, f64::NAN).is_none());
        let mut invalid = keys.clone();
        invalid[1].easing = StudyEasing::Linear;
        assert!(validate(&invalid).is_err());
    }

    #[test]
    fn named_camera_keys_are_backward_compatible_and_reject_invalid_names() {
        let mut key = StudyCameraKey { at: 0.25, camera: Camera::default(), easing: StudyEasing::Linear, name: String::new() };
        let legacy = serde_json::to_value(&key).unwrap();
        assert!(legacy.get("name").is_none());
        assert_eq!(serde_json::from_value::<StudyCameraKey>(legacy).unwrap(), key);
        key.name = "Guiño lunar".into();
        assert!(validate(std::slice::from_ref(&key)).is_ok());
        assert_eq!(serde_json::from_str::<StudyCameraKey>(&serde_json::to_string(&key).unwrap()).unwrap(), key);
        key.name = "x".repeat(81);
        assert!(validate(std::slice::from_ref(&key)).is_err());
        key.name = "a\nb".into();
        assert!(validate(std::slice::from_ref(&key)).is_err());
    }

    #[test]
    fn legacy_studies_do_not_gain_fields_and_saved_camera_round_trips() {
        let old = r#"{"id":1,"name":"study","steps":24,"keys":[]}"#;
        let mut study: MotionStudy = serde_json::from_str(old).unwrap();
        assert_eq!(serde_json::to_string(&study).unwrap(), old);
        assert_eq!(study.camera_at(0.5), None);
        study.camera_keys.push(StudyCameraKey { at: 0.5, camera: Camera::default(), easing: StudyEasing::Step, name: String::new() });
        assert_eq!(serde_json::from_str::<MotionStudy>(&serde_json::to_string(&study).unwrap()).unwrap(), study);
        study.camera_keys.push(study.camera_keys[0].clone());
        assert!(serde_json::from_str::<MotionStudy>(&serde_json::to_string(&study).unwrap()).is_err());
    }
}
