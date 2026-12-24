//! Persisted immutable camera source plus editable absolute placements.
use crate::{
    motion_preset_plan::{Channel, ClipPlacement, EditOperation, Interval, Owner, StoredPlacement, stage_edit},
    study_camera::{self, StudyCameraKey},
};
use serde::{Deserialize, Serialize};
use solidcraft_viewport::Camera;
use std::collections::BTreeSet;

const MAX_CLIPS: usize = 64;
const MAX_SOURCE_KEYS: usize = 128;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub id: u64,
    pub name: String,
    pub duration: f64,
    #[serde(deserialize_with = "study_camera::deserialize")]
    pub keys: Vec<StudyCameraKey>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Crossfade {
    pub left: u64,
    pub right: u64,
    pub duration: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraClips {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub crossfades: Vec<Crossfade>,
    pub study: u64,
    /// Never recycle a formerly saved ID. A boundary keyed by two clip IDs must
    /// not bind to a different placement after delete and reimport.
    pub next: u64,
    pub sources: Vec<Source>,
    pub clips: Vec<ClipPlacement>,
}

impl CameraClips {
    pub fn empty(study: u64) -> Self {
        Self { crossfades: Vec::new(), study, next: 1, sources: Vec::new(), clips: Vec::new() }
    }

    pub fn validate(&self, steps: u32) -> Result<(), &'static str> {
        if self.study == 0 || self.next == 0 || self.clips.len() > MAX_CLIPS || self.sources.len() > MAX_CLIPS {
            return Err("invalid camera clip identities or capacity");
        }
        let mut ids = BTreeSet::new();
        for src in &self.sources {
            if src.id == 0
                || src.id >= self.next
                || !ids.insert(src.id)
                || src.name.trim().is_empty()
                || src.name.len() > 128
                || src.name.chars().any(char::is_control)
                || !(src.duration.is_finite() && src.duration > 0.0 && src.duration <= f64::from(steps))
                || !(2..=MAX_SOURCE_KEYS).contains(&src.keys.len())
                || src.keys[0].at != 0.0
                || src.keys.last().is_none_or(|k| k.at != 1.0)
            {
                return Err("invalid authored camera clip source");
            }
            study_camera::validate(&src.keys)?;
        }
        if self.sources.iter().any(|src| !self.clips.iter().any(|clip| clip.source_id == src.id)) {
            return Err("unreferenced camera clip source");
        }
        for (index, clip) in self.clips.iter().enumerate() {
            if clip.id == 0
                || clip.id >= self.next
                || !ids.insert(clip.id)
                || clip.visible.end > f64::from(steps)
                || !self.sources.iter().any(|src| src.id == clip.source_id && src.duration == clip.source_duration)
                || clip.resized_with_holds(clip.visible, &[]).is_err()
                || self.clips[..index].iter().any(|old| clip.visible.start < old.visible.end && old.visible.start < clip.visible.end)
            {
                return Err("invalid, overlapping, or orphaned camera clip");
            }
        }
        let mut incoming = BTreeSet::new();
        for fade in &self.crossfades {
            let left = self.clips.iter().find(|c| c.id == fade.left).ok_or("missing outgoing camera clip")?;
            let right = self.clips.iter().find(|c| c.id == fade.right).ok_or("missing incoming camera clip")?;
            if !incoming.insert(fade.right)
                || left.visible.end != right.visible.start
                || !(2.0..=right.visible.end - right.visible.start).contains(&fade.duration)
            {
                return Err("a crossfade needs adjacent clips and at least two frames inside the incoming clip");
            }
        }
        Ok(())
    }

    pub fn set_crossfade(&self, steps: u32, left: u64, right: u64, duration: Option<f64>) -> Result<Self, &'static str> {
        self.validate(steps)?;
        let mut out = self.clone();
        out.crossfades.retain(|f| f.left != left || f.right != right);
        if let Some(duration) = duration {
            out.crossfades.push(Crossfade { left, right, duration });
        } else if out.crossfades.len() == self.crossfades.len() {
            return Err("camera crossfade no longer exists");
        }
        out.validate(steps)?;
        Ok(out)
    }

    /// The incoming camera follows its original curve. Hold the outgoing view
    /// at the cut, rendering both against the same animated assembly pose.
    pub fn crossfade_at(&self, tick: f64) -> Option<(Camera, f64)> {
        self.crossfades.iter().find_map(|fade| {
            let left = self.clips.iter().find(|c| c.id == fade.left)?;
            let mix = (tick - left.visible.end) / fade.duration;
            if !(0.0..1.0).contains(&mix) {
                return None;
            }
            let source = self.sources.iter().find(|src| src.id == left.source_id)?;
            Some((study_camera::sample(&source.keys, left.terminal_tick()? / source.duration)?, mix))
        })
    }

    pub fn insert(&self, steps: u32, at: f64, mut src: Source) -> Result<Self, &'static str> {
        self.validate(steps)?;
        let mut out = self.clone();
        let id = out.next.checked_add(1).ok_or("camera clip IDs exhausted")?;
        out.next = id.checked_add(1).ok_or("camera clip IDs exhausted")?;
        src.id = self.next;
        let clip = ClipPlacement {
            id,
            source_id: src.id,
            source_origin: at,
            source_duration: src.duration,
            visible: Interval { start: at, end: at + src.duration },
        };
        out.sources.push(src);
        out.clips.push(clip);
        out.validate(steps)?;
        Ok(out)
    }

    pub fn edit(&self, steps: u32, owner: Owner, id: u64, change: edit::Change) -> Result<Self, &'static str> {
        self.validate(steps)?;
        if owner.study != self.study {
            return Err("camera clip owner changed");
        }
        let mut out = self.clone();
        let placements: Vec<_> = self.clips.iter().map(|clip| StoredPlacement { clip: *clip, footprint: vec![Channel::Camera] }).collect();
        let plan = match change {
            edit::Change::Trim { start, end } => EditOperation::TrimOrHold { visible: Interval { start, end } },
            edit::Change::Move { start } => EditOperation::Move { new_start: start },
            edit::Change::Cut { at } => {
                let fresh = out.next;
                out.next = fresh.checked_add(1).ok_or("camera clip IDs exhausted")?;
                EditOperation::Cut { at, new_right_id: fresh }
            }
        };
        out.clips = stage_edit(owner, owner, &placements, &[], id, plan)
            .map_err(|_| "camera clip edit exceeds its valid range or overlaps another camera clip")?
            .into_iter()
            .map(|item| item.clip)
            .collect();
        out.validate(steps)?;
        Ok(out)
    }

    /// Reuse the same source and exact time mapping, including trims and holds.
    /// The inspector also calls this to check availability without cloning keys.
    pub fn duplicate_placement(&self, steps: u32, id: u64, at: f64) -> Result<ClipPlacement, &'static str> {
        if self.clips.len() >= MAX_CLIPS || self.next == u64::MAX {
            return Err("camera clip capacity exhausted");
        }
        let original = self.clips.iter().find(|c| c.id == id).ok_or("camera clip no longer exists")?;
        let mut copy = crate::motion_preset_plan::move_clip(*original, at).map_err(|_| "cannot shift camera clip exactly")?;
        if copy.visible.end > f64::from(steps) || self.clips.iter().any(|c| copy.visible.start < c.visible.end && c.visible.start < copy.visible.end)
        {
            return Err("duplicate exceeds the study or overlaps a camera clip");
        }
        // Holds use the first or last sampled integer frame. A fractional
        // shift can move that frame to a different point on the source curve.
        if original.playback_tick(original.visible.start) != copy.playback_tick(copy.visible.start)
            || original.terminal_tick() != copy.terminal_tick()
        {
            return Err("duplicate would change a held camera frame");
        }
        copy.id = self.next;
        Ok(copy)
    }

    pub fn duplicate(&self, steps: u32, id: u64, at: f64) -> Result<Self, &'static str> {
        self.validate(steps)?;
        let copy = self.duplicate_placement(steps, id, at)?;
        let mut out = self.clone();
        out.clips.push(copy);
        out.next += 1;
        out.validate(steps)?;
        Ok(out)
    }

    pub fn remove(&self, steps: u32, id: u64) -> Result<Self, &'static str> {
        let mut out = self.clone();
        let before = out.clips.len();
        out.clips.retain(|clip| clip.id != id);
        if out.clips.len() == before {
            return Err("camera clip no longer exists");
        }
        out.crossfades.retain(|fade| fade.left != id && fade.right != id);
        out.sources.retain(|src| out.clips.iter().any(|clip| clip.source_id == src.id));
        out.validate(steps)?;
        Ok(out)
    }

    /// No clip output outside the owned half-open range; callers preserve the
    /// exact existing base view, and sample another lane independently.
    pub fn camera_at(&self, tick: f64) -> Option<Camera> {
        self.clips.iter().find_map(|clip| {
            let time = clip.playback_tick(tick)?;
            let source = self.sources.iter().find(|source| source.id == clip.source_id)?;
            study_camera::sample(&source.keys, time / source.duration)
        })
    }
}

pub mod edit {
    #[derive(Clone, Copy, Debug)]
    pub enum Change {
        Trim { start: f64, end: f64 },
        Move { start: f64 },
        Cut { at: f64 },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motion::StudyEasing;

    fn start() -> Source {
        let start = Camera::default();
        let other = Camera { yaw: start.yaw + 0.6, ..start };
        Source {
            id: 0,
            name: "Orbit in place".into(),
            duration: 7.5,
            keys: vec![
                StudyCameraKey { at: 0.0, camera: start, easing: StudyEasing::Step, name: String::new() },
                StudyCameraKey { at: 0.45, camera: other, easing: StudyEasing::Linear, name: String::new() },
                StudyCameraKey { at: 1.0, camera: start, easing: StudyEasing::Linear, name: String::new() },
            ],
        }
    }

    #[test]
    fn crossfade_uses_absolute_adjacent_ids_and_legacy_films_stay_unchanged() {
        let film = CameraClips::empty(14).insert(24, 0.0, start()).unwrap().insert(24, 7.5, start()).unwrap();
        let legacy = serde_json::to_value(&film).unwrap();
        assert!(legacy.get("crossfades").is_none());
        assert_eq!(serde_json::from_value::<CameraClips>(legacy).unwrap(), film);
        for duration in [1.0, 7.51, f64::NAN] {
            assert!(film.set_crossfade(24, 2, 4, Some(duration)).is_err());
        }
        assert!(film.set_crossfade(24, 4, 2, Some(3.0)).is_err());
        let faded = film.set_crossfade(24, 2, 4, Some(4.0)).unwrap();
        let reopened: CameraClips = serde_json::from_slice(&serde_json::to_vec(&faded).unwrap()).unwrap();
        reopened.validate(24).unwrap();
        assert_eq!(reopened.crossfade_at(7.49), None);
        assert_eq!(reopened.crossfade_at(7.5), Some((start().keys[2].camera, 0.0)));
        assert_eq!(reopened.crossfade_at(9.5), Some((start().keys[2].camera, 0.5)));
        assert_eq!(reopened.crossfade_at(11.5), None);
        let owner = Owner { document: 1, study: 14, revision: 3 };
        assert!(reopened.edit(24, owner, 4, edit::Change::Move { start: 9.0 }).is_err());
        assert!(reopened.remove(24, 2).unwrap().crossfades.is_empty());
        assert_eq!(reopened.set_crossfade(24, 2, 4, None).unwrap(), film);
    }

    #[test]
    fn duplicate_shares_source_preserves_trim_and_hold_and_rejects_conflicts() {
        let film = CameraClips::empty(14).insert(24, 4.25, start()).unwrap();
        let owner = Owner { document: 1, study: 14, revision: 3 };
        let id = film.clips[0].id;
        let film = film.edit(24, owner, id, edit::Change::Trim { start: 5.25, end: 13.0 }).unwrap();
        for at in [5.25, 12.99, 17.0, f64::NAN] {
            assert!(film.duplicate(24, id, at).is_err());
        }
        assert!(film.duplicate(24, id + 1, 13.0).is_err());
        assert!(film.duplicate(24, id, 13.0).is_err());
        let copied = film.duplicate(24, id, 13.25).unwrap();
        assert_eq!(copied.sources, film.sources);
        assert_eq!(copied.clips[0], film.clips[0]);
        assert_eq!(copied.clips[1].id, film.next);
        let remaining = copied.remove(24, id).unwrap();
        for offset in [0.0, 3.5, 7.5, 7.75] {
            assert_eq!(remaining.camera_at(13.25 + offset), film.camera_at(5.25 + offset));
        }
    }

    #[test]
    fn local_native_camera_curve_round_trips_and_half_open_cut_is_identical() {
        let before = CameraClips::empty(14).insert(24, 4.25, start()).unwrap();
        let owner = Owner { document: 1, study: 14, revision: 3 };
        let id = before.clips[0].id;
        assert!(before.camera_at(4.0).is_none());
        assert!(before.camera_at(11.75).is_none());
        let cut = before.edit(24, owner, id, edit::Change::Cut { at: 7.625 }).unwrap();
        assert_eq!(cut.clips.len(), 2);
        assert_eq!(cut.sources, before.sources);
        let reopened: CameraClips = serde_json::from_slice(&serde_json::to_vec(&cut).unwrap()).unwrap();
        assert_eq!(reopened, cut);
        for at in [4.25, 7.625_f64.next_down(), 7.625, 7.625_f64.next_up(), 9.5, 11.75] {
            assert_eq!(reopened.camera_at(at), before.camera_at(at), "{at}");
        }
        let grown = before.edit(24, owner, id, edit::Change::Trim { start: 2.0, end: 14.0 }).unwrap();
        assert_eq!(grown.camera_at(2.0), before.camera_at(5.0));
        assert_eq!(grown.camera_at(13.0), before.camera_at(11.0));
        let moved = before.edit(24, owner, id, edit::Change::Move { start: 5.25 }).unwrap();
        assert_eq!(moved.camera_at(10.0), before.camera_at(9.0));
        assert!(before.insert(24, 11.5, start()).is_err());
    }
}
