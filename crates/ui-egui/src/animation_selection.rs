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
    pub(super) fn from_keys(keys: Vec<MovementKey>) -> Self {
        Self { keys }
    }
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
    /// Select authored points, including individual keys in dense paint bins.
    /// On overflow keep the previous selection rather than silently losing keys.
    pub(super) fn marquee<'a>(&mut self, tracks: impl IntoIterator<Item = (u64, usize, &'a [(f64, f64)])>, lo: f64, hi: f64, additive: bool) -> bool {
        if !lo.is_finite() || !hi.is_finite() || lo > hi {
            return false;
        }
        let mut next = if additive { self.keys.clone() } else { Vec::new() };
        let address = |k: &MovementKey| (k.joint, k.dof, if k.step == 0.0 { 0 } else { k.step.to_bits() });
        let mut seen: std::collections::BTreeSet<_> = next.iter().map(address).collect();
        for (joint, dof, points) in tracks {
            let from = points.partition_point(|p| p.0 < lo);
            let to = points.partition_point(|p| p.0 <= hi);
            for &(step, _) in points.get(from..to).unwrap_or_default() {
                let key = MovementKey { joint, dof, step };
                if step.is_finite() && seen.insert(address(&key)) {
                    if next.len() == 10_000 {
                        return false;
                    }
                    next.push(key);
                }
            }
        }
        self.keys = next;
        true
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
    fn marquee_selects_every_exact_key_across_tracks_including_dense_keys() {
        let a = [(0., 0.), (2.25, 0.), (2.2501, 0.), (4., 0.)];
        let b = [(2.25, 0.), (3., 0.), (5., 0.)];
        let mut s = Selection::default();
        s.replace(k(9, 0.0));
        assert!(s.marquee([(1, 0, a.as_slice()), (2, 0, b.as_slice())], 2.25, 3.0, false));
        assert_eq!(s.keys(), &[k(1, 2.25), k(1, 2.2501), k(2, 2.25), k(2, 3.0)]);
        assert!(s.marquee([(1, 0, a.as_slice())], 2.25, 4., true));
        assert_eq!(s.keys(), &[k(1, 2.25), k(1, 2.2501), k(2, 2.25), k(2, 3.0), k(1, 4.)]);
        let before = s.keys().to_vec();
        let many: Vec<_> = (0..10001).map(|i| (f64::from(i), 0.0)).collect();
        assert!(!s.marquee([(1, 0, many.as_slice())], 0., 10000., false));
        assert_eq!(s.keys(), before);
        assert!(s.marquee([(1, 0, a.as_slice())], 8., 10., false));
        assert!(s.keys().is_empty());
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
