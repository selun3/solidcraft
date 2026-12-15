//! Qualification-only sequence policy. The animation caller must provide
//! stable occurrence keys for the complete sampled sequence, not packed BVH
//! indices. No frame or image data is retained, and no document is modified.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Certified { parent: Option<u64> },
    Sheet,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Observation {
    pub key: u64,
    pub mode: Mode,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PlanError {
    Catalog,
    Parent,
    Cycle,
    NoFrames,
    FrameCount,
}

pub(super) struct SequencePlanner {
    catalog: Vec<u64>,
    groups: Vec<usize>,
    needs_sheet: Vec<bool>,
    frames: u64,
}

pub(super) struct FrozenRecovery {
    catalog: Vec<u64>,
    forced: Vec<u64>,
    frames: u64,
}

fn ordered(catalog: &[u64], observations: &[Observation]) -> Result<Vec<Observation>, PlanError> {
    if catalog.len() != observations.len() {
        return Err(PlanError::Catalog);
    }
    let mut result = observations.to_vec();
    result.sort_unstable_by_key(|o| o.key);
    if !catalog.iter().copied().eq(result.iter().map(|o| o.key)) {
        return Err(PlanError::Catalog);
    }
    let mut parents = vec![None; catalog.len()];
    for (i, o) in result.iter().enumerate() {
        if let Mode::Certified { parent: Some(key) } = o.mode {
            let p = catalog.binary_search(&key).map_err(|_| PlanError::Parent)?;
            if p == i || !matches!(result[p].mode, Mode::Certified { .. }) {
                return Err(PlanError::Parent);
            }
            parents[i] = Some(p);
        }
    }
    // The per-frame input is a forest. Reject an invalid observation
    // atomically before changing the accumulated plan.
    for i in 0..parents.len() {
        let mut current = i;
        for depth in 0..=parents.len() {
            if let Some(p) = parents[current] {
                if depth == parents.len() {
                    return Err(PlanError::Cycle);
                }
                current = p;
            } else {
                break;
            }
        }
    }
    Ok(result)
}

impl SequencePlanner {
    pub(super) fn new(mut catalog: Vec<u64>) -> Result<Self, PlanError> {
        if catalog.len() > 1024 {
            return Err(PlanError::Catalog);
        }
        catalog.sort_unstable();
        if catalog.windows(2).any(|p| p[0] == p[1]) {
            return Err(PlanError::Catalog);
        }
        let n = catalog.len();
        Ok(Self { catalog, groups: (0..n).collect(), needs_sheet: vec![false; n], frames: 0 })
    }

    fn root(&mut self, mut index: usize) -> usize {
        while self.groups[index] != index {
            self.groups[index] = self.groups[self.groups[index]];
            index = self.groups[index];
        }
        index
    }

    pub(super) fn observe(&mut self, observations: &[Observation]) -> Result<(), PlanError> {
        let frame = ordered(&self.catalog, observations)?;
        let frames = self.frames.checked_add(1).ok_or(PlanError::FrameCount)?;
        for (i, o) in frame.into_iter().enumerate() {
            match o.mode {
                Mode::Sheet => self.needs_sheet[i] = true,
                Mode::Certified { parent: Some(key) } => {
                    let p = self.catalog.binary_search(&key).expect("validated parent");
                    let (a, b) = (self.root(i), self.root(p));
                    self.groups[a.max(b)] = a.min(b);
                }
                Mode::Certified { parent: None } => (),
            }
        }
        self.frames = frames;
        Ok(())
    }

    pub(super) fn freeze(mut self) -> Result<FrozenRecovery, PlanError> {
        if self.frames == 0 {
            return Err(PlanError::NoFrames);
        }
        let mut group_sheet = vec![false; self.catalog.len()];
        for i in 0..self.catalog.len() {
            if self.needs_sheet[i] {
                let p = self.root(i);
                group_sheet[p] = true;
            }
        }
        let mut forced = Vec::new();
        for i in 0..self.catalog.len() {
            if group_sheet[self.root(i)] {
                forced.push(self.catalog[i]);
            }
        }
        Ok(FrozenRecovery { catalog: self.catalog, forced, frames: self.frames })
    }
}

impl FrozenRecovery {
    pub(super) fn forced_sheets(&self) -> &[u64] {
        &self.forced
    }
    pub(super) fn frame_count(&self) -> u64 {
        self.frames
    }

    /// Apply one immutable plan to every pose. The sorted mode/parent
    /// signature may be compared exactly to reject incompatible history.
    /// A later unplanned sheet is an explicit replan/cut, not a silent
    /// promotion of a new recovery mode mid-clip.
    pub(super) fn signature(&self, observations: &[Observation]) -> Result<Vec<Observation>, PlanError> {
        let mut frame = ordered(&self.catalog, observations)?;
        for o in &mut frame {
            let forced = self.forced.binary_search(&o.key).is_ok();
            if forced {
                o.mode = Mode::Sheet;
            } else if matches!(o.mode, Mode::Sheet) {
                return Err(PlanError::Catalog);
            } else if let Mode::Certified { parent: Some(p) } = o.mode
                && self.forced.binary_search(&p).is_ok()
            {
                return Err(PlanError::Parent);
            }
        }
        Ok(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn cert(key: u64, parent: Option<u64>) -> Observation {
        Observation { key, mode: Mode::Certified { parent } }
    }
    fn sheet(key: u64) -> Observation {
        Observation { key, mode: Mode::Sheet }
    }

    #[test]
    fn one_contact_freezes_only_the_connected_optical_group() {
        let clean = [cert(1, None), cert(2, Some(1)), cert(3, None), cert(4, None)];
        let move_parent = [cert(3, None), cert(2, Some(3)), cert(1, None), cert(4, None)];
        let contact = [sheet(3), cert(2, None), cert(1, None), cert(4, None)];
        let mut p = SequencePlanner::new(vec![4, 2, 1, 3]).unwrap();
        for f in [&clean, &move_parent, &contact, &clean] {
            p.observe(f).unwrap();
        }
        let plan = p.freeze().unwrap();
        assert_eq!(plan.frame_count(), 4);
        assert_eq!(plan.forced_sheets(), &[1, 2, 3]);
        assert_eq!(plan.signature(&clean).unwrap(), plan.signature(&contact).unwrap());
        assert_eq!(plan.signature(&clean).unwrap()[3], cert(4, None));
    }

    #[test]
    fn independent_certified_media_do_not_get_degraded() {
        let a = [cert(5, None), cert(8, Some(5))];
        let b = [cert(8, None), cert(5, None)];
        let mut p = SequencePlanner::new(vec![5, 8]).unwrap();
        p.observe(&a).unwrap();
        p.observe(&b).unwrap();
        let plan = p.freeze().unwrap();
        assert!(plan.forced_sheets().is_empty());
        assert_ne!(plan.signature(&a).unwrap(), plan.signature(&b).unwrap());
        assert!(plan.signature(&[sheet(5), cert(8, None)]).is_err());
    }

    #[test]
    fn invalid_frames_do_not_mutate_plan() {
        let mut p = SequencePlanner::new(vec![1, 2]).unwrap();
        assert_eq!(p.observe(&[sheet(1), cert(2, Some(1))]), Err(PlanError::Parent));
        assert_eq!(p.observe(&[cert(1, Some(2)), cert(2, Some(1))]), Err(PlanError::Cycle));
        assert_eq!(p.observe(&[sheet(1), sheet(3)]), Err(PlanError::Catalog));
        assert_eq!(p.observe(&[sheet(1), sheet(1)]), Err(PlanError::Catalog));
        p.observe(&[cert(1, None), cert(2, None)]).unwrap();
        let plan = p.freeze().unwrap();
        assert_eq!(plan.frame_count(), 1);
        assert!(plan.forced_sheets().is_empty());
    }
    #[test]
    fn sequence_order_does_not_change_frozen_group() {
        let frames = [
            [cert(1, None), cert(2, Some(1)), cert(3, None)],
            [cert(1, None), cert(2, Some(3)), cert(3, None)],
            [sheet(1), cert(2, None), cert(3, None)],
        ];
        let make = |reverse: bool| {
            let mut p = SequencePlanner::new(vec![3, 1, 2]).unwrap();
            let order = if reverse { [2, 1, 0] } else { [0, 1, 2] };
            for i in order {
                p.observe(&frames[i]).unwrap();
            }
            p.freeze().unwrap()
        };
        assert_eq!(make(false).forced_sheets(), make(true).forced_sheets());
        assert!(SequencePlanner::new(vec![1, 1]).is_err());
        assert!(matches!(SequencePlanner::new(vec![1]).unwrap().freeze(), Err(PlanError::NoFrames)));
    }
}
