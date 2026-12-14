//! Navigation window on the duration of a clip (0..=1). This affects visibility
//! only: it never changes the playhead, a key, or the separate export range.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TimelineRange {
    start: f64,
    end: f64,
    min_span: f64,
}

impl Default for TimelineRange {
    fn default() -> Self {
        Self::new(1.0 / 1000.0)
    }
}

impl TimelineRange {
    /// For a frame-based timeline, use at least one frame as the minimum span.
    /// Guard against degenerate floating point ranges and untrusted input.
    pub(crate) fn new(min_span: f64) -> Self {
        Self { start: 0.0, end: 1.0, min_span: if min_span.is_finite() { min_span.clamp(1.0e-6, 1.0) } else { 1.0 } }
    }

    pub(crate) fn start(self) -> f64 {
        self.start
    }
    pub(crate) fn end(self) -> f64 {
        self.end
    }
    pub(crate) fn span(self) -> f64 {
        self.end - self.start
    }

    /// Revalidate the minimum span when a study duration is edited.
    pub(crate) fn set_duration(&mut self, frames: u32) {
        self.min_span = 1.0 / f64::from(frames.max(1));
        self.place(self.start, self.span().max(self.min_span));
    }

    pub(crate) fn fit(&mut self) {
        self.start = 0.0;
        self.end = 1.0;
    }

    pub(crate) fn pan(&mut self, delta_normalized: f64) {
        if delta_normalized.is_finite() {
            self.place(self.start + delta_normalized, self.span());
        }
    }

    pub(crate) fn set_start(&mut self, position: f64) {
        if position.is_finite() {
            self.start = position.clamp(0.0, (self.end - self.min_span).max(0.0));
        }
    }

    pub(crate) fn set_end(&mut self, position: f64) {
        if position.is_finite() {
            self.end = position.clamp((self.start + self.min_span).min(1.0), 1.0);
        }
    }

    /// Zoom in at factor > 1, out at factor < 1. Anchor is in the full clip
    /// domain and keeps its pixel position except when the clip boundary wins.
    pub(crate) fn zoom_at(&mut self, anchor: f64, factor: f64) {
        if !anchor.is_finite() || !factor.is_finite() || factor <= 0.0 {
            return;
        }
        let fraction = (anchor.clamp(self.start, self.end) - self.start) / self.span();
        let new_span = (self.span() / factor).clamp(self.min_span, 1.0);
        self.place(anchor.clamp(self.start, self.end) - fraction * new_span, new_span);
    }

    pub(crate) fn domain_at(self, visible_fraction: f64) -> Option<f64> {
        visible_fraction.is_finite().then(|| self.start + self.span() * visible_fraction.clamp(0.0, 1.0))
    }

    /// None means offscreen: never paint or snap a key clamped to the edge.
    pub(crate) fn fraction_of(self, domain: f64) -> Option<f64> {
        (self.start..=self.end).contains(&domain).then(|| (domain - self.start) / self.span())
    }

    fn place(&mut self, requested_start: f64, span: f64) {
        // A right-clamped window has an exact terminal endpoint.
        self.start = requested_start.clamp(0.0, 1.0 - span);
        self.end = if self.start == 1.0 - span { 1.0 } else { self.start + span };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-12, "{a} ≠ {b}");
    }

    #[test]
    fn shorter_clip_enlarges_the_window_to_one_frame() {
        let mut r = TimelineRange::new(1.0 / 528.0);
        r.zoom_at(0.9, 500.0);
        r.set_duration(10);
        near(r.span(), 0.1);
        assert!(r.start() >= 0.0 && r.end() <= 1.0);
        r.set_duration(1);
        assert_eq!((r.start(), r.end()), (0.0, 1.0));
    }

    #[test]
    fn edges_zoom_independently_and_cannot_cross() {
        let mut r = TimelineRange::new(0.1);
        r.set_start(0.25);
        r.set_end(0.75);
        r.set_start(0.9);
        near(r.start(), 0.65);
        near(r.end(), 0.75);
        r.set_end(0.1);
        near(r.end(), 0.75);
        r.set_start(-20.0);
        assert_eq!(r.start(), 0.0);
    }

    #[test]
    fn center_drag_preserves_span_and_clamps_to_exact_clip_ends() {
        let mut r = TimelineRange::default();
        r.set_start(0.25);
        r.set_end(0.5);
        r.pan(0.125);
        assert_eq!((r.start(), r.end()), (0.375, 0.625));
        r.pan(f64::MAX);
        assert_eq!((r.start(), r.end()), (0.75, 1.0));
        r.pan(-999.0);
        assert_eq!((r.start(), r.end()), (0.0, 0.25));
    }

    #[test]
    fn zoom_preserves_anchor_pixel_and_fit_restores_full_domain() {
        let mut r = TimelineRange::default();
        r.zoom_at(0.3, 2.0);
        near(r.fraction_of(0.3).unwrap(), 0.3);
        near(r.span(), 0.5);
        near(r.domain_at(0.3).unwrap(), 0.3);
        assert!(r.fraction_of(0.0).is_none());
        assert!(r.fraction_of(1.0).is_none());
        r.fit();
        assert_eq!((r.start(), r.end()), (0.0, 1.0));
    }

    #[test]
    fn zoom_cannot_hide_a_single_frame_or_poison_the_window() {
        let mut r = TimelineRange::new(1.0 / 528.0);
        r.zoom_at(0.99, f64::MAX);
        near(r.span(), 1.0 / 528.0);
        let q = r;
        r.set_start(f64::NAN);
        r.set_end(f64::NEG_INFINITY);
        r.pan(f64::INFINITY);
        r.zoom_at(0.4, -5.0);
        r.zoom_at(0.4, f64::NAN);
        assert_eq!(q, r);
        assert!(r.domain_at(f64::NAN).is_none());
    }
}
