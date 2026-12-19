//! Validated MP4 export window over the original native timeline.
use std::ops::Range;

pub(super) const MAX_MP4_FRAMES: usize = 3600;

/// Timeline ticks are 24 fps. Output uses an inclusive in and exclusive out;
/// the inclusive solver endpoint is separate and is not written to the movie.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ExportSpan {
    timeline_frames: usize,
    first: usize,
    end: usize,
}

impl ExportSpan {
    pub(super) fn new(timeline_frames: usize, output: Option<Range<usize>>) -> Result<Self, &'static str> {
        if !(2..=MAX_MP4_FRAMES).contains(&timeline_frames) {
            return Err("MP4 export requires a timeline of 2–3600 frames.");
        }
        let Range { start: first, end } = output.unwrap_or(0..timeline_frames);
        if first >= end || end > timeline_frames {
            return Err("The export range must satisfy 0 ≤ In < Out ≤ the timeline end.");
        }
        Ok(Self { timeline_frames, first, end })
    }

    #[cfg(test)]
    pub(super) fn timeline_frames(self) -> usize {
        self.timeline_frames
    }

    pub(super) fn solver_pose_count(self) -> usize {
        self.timeline_frames + 1
    }

    pub(super) fn output(self) -> Range<usize> {
        self.first..self.end
    }

    pub(super) fn output_frames(self) -> usize {
        self.end - self.first
    }

    pub(super) fn output_index(self, timeline_index: usize) -> Option<usize> {
        self.output().contains(&timeline_index).then(|| timeline_index - self.first)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_clip_keeps_the_existing_endpoint_and_count() {
        let span = ExportSpan::new(528, None).unwrap();
        assert_eq!(span.timeline_frames(), 528);
        assert_eq!(span.solver_pose_count(), 529);
        assert_eq!(span.output(), 0..528);
        assert_eq!(span.output_frames(), 528);
        assert_eq!(span.output_index(527), Some(527));
        assert_eq!(span.output_index(528), None);
    }

    #[test]
    fn trim_keeps_absolute_timing_and_counts_progress_from_zero() {
        let span = ExportSpan::new(528, Some(360..480)).unwrap();
        assert_eq!(span.solver_pose_count(), 529);
        assert_eq!(span.output_frames(), 120); // Exactly five seconds at 24 fps.
        assert_eq!(span.output(), 360..480);
        assert_eq!(span.output_index(359), None);
        assert_eq!(span.output_index(360), Some(0));
        assert_eq!(span.output_index(479), Some(119));
        assert_eq!(span.output_index(480), None);
    }

    #[test]
    fn single_frame_and_exact_final_exclusive_bound_are_valid() {
        let span = ExportSpan::new(528, Some(527..528)).unwrap();
        assert_eq!(span.output_frames(), 1);
        assert_eq!(span.output_index(527), Some(0));
        assert_eq!(ExportSpan::new(3600, Some(3599..3600)).unwrap().solver_pose_count(), 3601);
    }

    #[test]
    fn empty_reversed_out_of_clip_and_unbounded_ranges_are_errors() {
        for range in [4..4, Range { start: 5, end: 4 }, 8..9, 0..usize::MAX] {
            assert!(ExportSpan::new(8, Some(range)).is_err());
        }
        for full in [0, 1, 3601, usize::MAX] {
            assert!(ExportSpan::new(full, None).is_err());
        }
    }
}
