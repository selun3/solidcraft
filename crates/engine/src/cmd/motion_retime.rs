//! Movement-only retime. Keep point order so expressions and per-segment
//! easing/formula slots stay attached even when several tracks move together.
use super::super::schema::motion::{MotionStudyDuplicate, MotionStudyRetime};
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

/// Copy exact native key payloads. Keep authored segments attached to their
/// two endpoints. New connections are linear; splitting an authored easing
/// or formula segment (original or copied) is refused instead of losing it.
pub(super) fn duplicated_keys(keys: &[StudyKey], steps: u32, op: &MotionStudyDuplicate) -> Result<Vec<StudyKey>, &'static str> {
    if op.keys.is_empty() || op.keys.len() > 10_000 || !op.offset.is_finite() || op.offset == 0.0 {
        return Err("select 1…10000 movement keys and a finite nonzero copy offset");
    }
    let last = f64::from(steps);
    let mut tracks = BTreeMap::new();
    for (i, track) in keys.iter().enumerate() {
        tracks.entry((track.joint, track.index)).and_modify(|previous| *previous = None).or_insert(Some(i));
    }
    let mut selected = BTreeMap::<usize, BTreeSet<usize>>::new();
    for key in &op.keys {
        if !(0.0..=last).contains(&key.step) || !(0.0..=last).contains(&(key.step + op.offset)) {
            return Err("movement key or its copy is outside the study");
        }
        let track = tracks.get(&(key.joint, key.index)).and_then(|i| *i).ok_or("movement track no longer exists or is ambiguous")?;
        let source = &keys[track].points;
        if !selected.contains_key(&track) && (!ordered(source) || source.iter().any(|p| !(0.0..=last).contains(&p.0))) {
            return Err("movement track contains invalid or ambiguous key times");
        }
        let point = source
            .binary_search_by(|(step, _)| if *step == key.step { std::cmp::Ordering::Equal } else { step.total_cmp(&key.step) })
            .map_err(|_| "movement key no longer exists")?;
        if !selected.entry(track).or_default().insert(point) {
            return Err("duplicate movement key selection");
        }
    }
    let mut updated = keys.to_vec();
    for (index, copied) in selected {
        let before = &keys[index];
        if before.points.len().saturating_add(copied.len()) > 10_000 {
            return Err("movement track would exceed 10000 points");
        }
        // (destination step, source point index, is a copy)
        let mut placements: Vec<_> = before.points.iter().enumerate().map(|(i, p)| (p.0, i, false)).collect();
        placements.extend(copied.iter().map(|&i| (before.points[i].0 + op.offset, i, true)));
        placements.sort_by(|a, b| a.0.total_cmp(&b.0));
        if placements.windows(2).any(|p| p[1].0 - p[0].0 < 1e-12) {
            return Err("copied movement keys would collide");
        }
        let mut original_segments = BTreeSet::new();
        let mut copied_segments = BTreeSet::new();
        let after = &mut updated[index];
        after.points = placements.iter().map(|&(step, i, _)| (step, before.points[i].1)).collect();
        after.exprs = placements.iter().map(|&(_, i, _)| before.expr(i).map(str::to_owned)).collect();
        after.easings.clear();
        after.curves.clear();
        for pair in placements.windows(2) {
            let (_, a, copy_a) = pair[0];
            let (_, b, copy_b) = pair[1];
            if copy_a == copy_b && b == a + 1 {
                if copy_a {
                    copied_segments.insert(a);
                } else {
                    original_segments.insert(a);
                }
                after.easings.push(before.easing(a));
                after.curves.push(before.curve(a).map(str::to_owned));
            } else {
                after.easings.push(Default::default());
                after.curves.push(None);
            }
        }
        for i in 0..before.points.len().saturating_sub(1) {
            if (!before.easing(i).is_linear() || before.curve(i).is_some())
                && (!original_segments.contains(&i) || (copied.contains(&i) && copied.contains(&(i + 1)) && !copied_segments.contains(&i)))
            {
                return Err("copy would split an authored easing or formula segment");
            }
        }
        after.normalize_exprs();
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
            animation_muted: true,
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
    fn duplicate_preserves_unselected_tracks_and_allows_linear_insertion() {
        let mut a = track(42, 0);
        a.easings.clear();
        a.curves.clear();
        let other = track(42, 1);
        let before = vec![a, other.clone()];
        let op = MotionStudyDuplicate { keys: vec![key(42, 0, 3.25)], offset: 1.0 };
        let after = duplicated_keys(&before, 12, &op).unwrap();
        assert!(after[0].animation_muted);
        assert_eq!(after[0].points[2], (4.25, 0.23));
        assert_eq!(after[0].expr(2), Some("width"));
        assert_eq!(after[1], other);
        let mut mixed = op;
        mixed.keys.push(key(42, 1, 0.0));
        assert!(duplicated_keys(&before, 12, &mixed).is_err());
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
