//! Movement-only retime. Keep point order so expressions and per-segment
//! easing/formula slots stay attached even when several tracks move together.
use super::super::schema::motion::MotionStudyRetime;
use solidcraft_doc::motion::StudyKey;
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn retimed_keys(keys: &[StudyKey], steps: u32, op: &MotionStudyRetime) -> Result<Vec<StudyKey>, &'static str> {
    if op.keys.is_empty() || op.keys.len() > 10_000 {
        return Err("select 1…10000 movement keys");
    }
    if !op.offset.is_finite() || !op.scale.is_finite() || op.scale <= 0.0 {
        return Err("retime offset must be finite and scale must be finite and positive");
    }
    let mut tracks = BTreeMap::new();
    for (i, track) in keys.iter().enumerate() {
        let address = (track.joint, track.index);
        tracks.entry(address).and_modify(|previous| *previous = None).or_insert(Some(i));
    }
    let anchor = op.keys.iter().map(|key| key.step).filter(|step| step.is_finite()).min_by(f64::total_cmp).ok_or("no valid movement key")?;
    let last = f64::from(steps);
    let mut changed = false;
    let mut seen = BTreeSet::new();
    let mut affected = BTreeSet::new();
    let mut updated = keys.to_vec();
    for key in &op.keys {
        if !(0.0..=last).contains(&key.step) {
            return Err("movement key address is outside the study");
        }
        let track = tracks.get(&(key.joint, key.index)).and_then(|i| *i).ok_or("movement track no longer exists or is ambiguous")?;
        let source = &keys[track].points;
        if affected.insert(track) && !ordered(source) {
            return Err("movement track contains ambiguous key times");
        }
        let point = source
            .binary_search_by(|(step, _)| if *step == key.step { std::cmp::Ordering::Equal } else { step.total_cmp(&key.step) })
            .map_err(|_| "movement key no longer exists")?;
        if !seen.insert((track, point)) {
            return Err("duplicate movement key selection");
        }
        let step = if op.scale == 1.0 { key.step + op.offset } else { (key.step - anchor).mul_add(op.scale, anchor + op.offset) };
        if !(0.0..=last).contains(&step) {
            return Err("retimed key is outside the study");
        }
        changed |= step != key.step;
        updated[track].points[point].0 = step;
    }
    if !changed {
        return Err("retime would not move any keys");
    }
    if affected.into_iter().any(|i| !ordered(&updated[i].points)) {
        return Err("retimed keys would collide with or cross another key on the same track");
    }
    Ok(updated)
}

fn ordered(points: &[(f64, f64)]) -> bool {
    points.windows(2).all(|p| p[0].0 < p[1].0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::motion::MotionStudyRetimeKey;
    use solidcraft_doc::motion::StudyEasing;

    fn key(joint: u64, index: usize, step: f64) -> MotionStudyRetimeKey {
        MotionStudyRetimeKey { joint, index, step }
    }

    fn track(joint: u64, index: usize) -> StudyKey {
        StudyKey {
            joint,
            index,
            points: vec![(0.0, 0.0), (3.25, 0.23), (7.5, 0.9), (12.0, 1.7)],
            exprs: vec![None, Some("width".to_owned()), None, None],
            easings: vec![StudyEasing::Linear, StudyEasing::EaseInOut, StudyEasing::Step],
            curves: vec![Some("t".to_owned()), None, None],
        }
    }

    #[test]
    fn move_and_scale_preserve_fractional_times_and_payloads() {
        let before = vec![track(42, 0), track(42, 1), track(71, 0)];
        let mut op = MotionStudyRetime { keys: vec![key(42, 0, 3.25), key(42, 1, 7.5)], offset: 0.5, scale: 1.0 };
        let moved = retimed_keys(&before, 12, &op).unwrap();
        let mut expected = before.clone();
        expected[0].points[1].0 = 3.75;
        expected[1].points[2].0 = 8.0;
        assert_eq!(moved, expected);
        op.offset = 0.0;
        op.scale = 0.5;
        let scaled = retimed_keys(&before, 12, &op).unwrap();
        expected = before.clone();
        expected[1].points[2].0 = 5.375;
        assert_eq!(scaled, expected);
    }

    #[test]
    fn one_key_can_move_without_changing_payload_or_neighbours() {
        let before = vec![track(42, 0)];
        let op = MotionStudyRetime { keys: vec![key(42, 0, 3.25)], offset: 0.5, scale: 1.0 };
        let mut expected = before.clone();
        expected[0].points[1].0 = 3.75;
        assert_eq!(retimed_keys(&before, 12, &op).unwrap(), expected);
    }

    #[test]
    fn collisions_crossings_invalid_duplicate_and_empty_edits_fail_closed() {
        let before = vec![track(42, 0), track(42, 1)];
        let selected = vec![key(42, 0, 3.25), key(42, 1, 3.25)];
        for (offset, scale) in [(4.25, 1.0), (4.5, 1.0), (-4.0, 1.0), (0.0, 0.0), (0.0, f64::NAN), (f64::INFINITY, 1.0), (0.0, 1.0)] {
            let op = MotionStudyRetime { keys: vec![key(42, 0, 3.25), key(42, 1, 3.25)], offset, scale };
            assert!(retimed_keys(&before, 12, &op).is_err(), "{offset}, {scale}");
        }
        for keys in [vec![], vec![key(42, 0, 3.25), key(42, 0, 3.25)], vec![key(42, 0, 3.25), key(42, 1, 4.0)]] {
            let op = MotionStudyRetime { keys, offset: 0.5, scale: 1.0 };
            assert!(retimed_keys(&before, 12, &op).is_err());
        }
        assert!(retimed_keys(&before, 12, &MotionStudyRetime { keys: selected, offset: 0.5, scale: 1.0 }).is_ok());
    }
}
