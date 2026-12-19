//! A selection addresses real native Movement keys; never a binned paint marker.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct MovementKey {
    pub(super) joint: u64,
    pub(super) dof: usize,
    pub(super) step: f64,
}
impl MovementKey {
    pub(super) fn track(self) -> (u64, usize) {
        (self.joint, self.dof)
    }
}

#[derive(Default)]
pub(super) struct Selection {
    keys: Vec<MovementKey>,
}
impl Selection {
    pub(super) fn keys(&self) -> &[MovementKey] {
        &self.keys
    }
    pub(super) fn clear(&mut self) {
        self.keys.clear();
    }
    pub(super) fn replace(&mut self, key: MovementKey) {
        self.keys.clear();
        self.keys.push(key);
    }
    pub(super) fn toggle(&mut self, key: MovementKey) {
        if let Some(i) = self.keys.iter().position(|k| *k == key) {
            self.keys.remove(i);
        } else if self.keys.len() < 10_000 {
            self.keys.push(key);
        }
    }
    pub(super) fn extend_range(&mut self, key: MovementKey, points: &[(f64, f64)]) {
        let Some(anchor) = self.keys.iter().rev().find(|k| k.track() == key.track()).copied() else {
            self.replace(key);
            return;
        };
        let (lo, hi) = (anchor.step.min(key.step), anchor.step.max(key.step));
        for &(step, _) in points {
            if (lo..=hi).contains(&step) {
                let address = MovementKey { step, ..key };
                if !self.keys.contains(&address) && self.keys.len() < 10_000 {
                    self.keys.push(address);
                }
            }
        }
    }
    pub(super) fn after_retime(&mut self, offset: f64, scale: f64) {
        let Some(anchor) = self.keys.iter().map(|k| k.step).min_by(f64::total_cmp) else {
            return;
        };
        for key in &mut self.keys {
            key.step = if scale == 1.0 { key.step + offset } else { (key.step - anchor).mul_add(scale, anchor + offset) };
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn k(joint: u64, step: f64) -> MovementKey {
        MovementKey { joint, dof: 0, step }
    }
    #[test]
    fn exact_fractional_selection_range_and_toggle() {
        let mut s = Selection::default();
        s.replace(k(1, 2.25));
        s.extend_range(k(1, 8.5), &[(0., 0.), (2.25, 0.), (4.5, 0.), (8.5, 0.)]);
        assert_eq!(s.keys(), &[k(1, 2.25), k(1, 4.5), k(1, 8.5)]);
        s.toggle(k(1, 4.5));
        s.toggle(k(2, 4.5));
        assert_eq!(s.keys(), &[k(1, 2.25), k(1, 8.5), k(2, 4.5)]);
        s.after_retime(0.5, 1.0);
        assert_eq!(s.keys(), &[k(1, 2.75), k(1, 9.), k(2, 5.)]);
        s.clear();
        assert!(s.keys().is_empty());
    }
}
