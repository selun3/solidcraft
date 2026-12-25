//! Named study annotations. They never alter export In/Out or solver state.
use super::TimelineRange;
use crate::{SolveApp, ui_kit};
use solidcraft_engine::doc::motion::{MotionStudy, StudyMarker, validate_markers};
#[derive(Default)]
pub(super) struct State {
    pub(super) open: bool,
    selected: Option<f64>,
    draft: String,
    caption: bool,
    duration: f64,
    step: f64,
    error: Option<String>,
}
impl State {
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }
    pub(super) fn selected(&self) -> Option<f64> {
        self.selected
    }
    pub(super) fn sync_duration(&mut self, before: &[StudyMarker], after: &[StudyMarker]) {
        // A resize submits every marker. Only a change to the selected caption
        // supersedes its duration draft. The start field may itself be unsaved.
        let Some(step) = self.selected else { return };
        let duration = |markers: &[StudyMarker]| markers.iter().find(|m| m.step == step).and_then(|m| m.caption_duration);
        if let Some(length) = duration(after)
            && duration(before) != Some(length)
        {
            self.duration = length;
        }
    }
    pub(super) fn select(&mut self, marker: &StudyMarker, cursor: &mut f64, range: &mut TimelineRange, steps: u32) {
        // A visible caption can begin outside the current window. Follow an
        // explicit selection once, without following playback or manual pans.
        *cursor = marker.step;
        let position = marker.step / f64::from(steps.max(1));
        if range.fraction_of(position).is_none() {
            range.pan(position - (range.start() + range.end()) * 0.5);
        }
        self.open = true;
        self.selected = Some(marker.step);
        self.step = marker.step;
        self.draft = marker.name.clone();
        self.caption = marker.caption_duration.is_some();
        self.duration = marker.caption_duration.unwrap_or(48.0);
        self.error = None;
    }
    pub(super) fn begin(&mut self, at: f64) {
        self.open = true;
        self.selected = None;
        self.step = at;
        self.draft.clear();
        self.caption = false;
        self.duration = 48.0;
        self.error = None;
    }
    pub(super) fn controls(
        &mut self,
        app: &SolveApp,
        ui: &mut egui::Ui,
        study: &MotionStudy,
        cursor: &mut f64,
        range: &mut TimelineRange,
        enabled: bool,
    ) -> Option<Vec<StudyMarker>> {
        ui.strong(tr!(app, "animation.markers.edit"));
        if ui_kit::text_button(ui, tr!(app, "animation.markers.add"), enabled).clicked() {
            self.begin(*cursor);
        }
        for (i, marker) in study.markers.iter().enumerate() {
            let label = match marker.caption_duration {
                Some(length) => format!("{} · {:.3}–{:.3} s", marker.name, marker.step / 24.0, (marker.step + length) / 24.0),
                None => format!("{} · {:.3} s", marker.name, marker.step / 24.0),
            };
            let id = format!("animation:marker:select:{i}");
            let item = ui.add_enabled_ui(enabled, |ui| ui_kit::list_picker(ui, &id, &label, self.selected == Some(marker.step))).inner;
            crate::scenario::publish_target(&id, item.rect);
            if item.clicked() {
                self.select(marker, cursor, range, study.steps);
            }
        }
        let mut save = false;
        let mut remove = false;
        ui.add_enabled_ui(enabled, |ui| {
            ui_kit::text_field(ui, &mut self.draft, tr!(app, "animation.markers.name"));
            ui_kit::number_field(ui, &mut self.step, 0.0..=f64::from(study.steps), 1.0, " f");
            let remaining = f64::from(study.steps) - self.step;
            let toggle = ui_kit::checkbox(ui, tr!(app, "animation.markers.caption"), &mut self.caption);
            crate::scenario::publish_target("animation:marker:caption", toggle.rect);
            if self.caption {
                ui.label(tr!(app, "animation.markers.duration"));
                self.duration = self.duration.clamp(1.0, remaining.max(1.0));
                let field = ui_kit::number_field(ui, &mut self.duration, 1.0..=remaining.max(1.0), 1.0, " f");
                crate::scenario::publish_target("animation:marker:duration", field.rect);
            }
            ui.horizontal_wrapped(|ui| {
                let apply = ui_kit::text_button(ui, tr!(app, "ui.apply"), !self.draft.trim().is_empty());
                crate::scenario::publish_target("animation:marker:apply", apply.rect);
                save = apply.clicked();
                let delete = ui_kit::text_button(ui, tr!(app, "ui.delete"), self.selected.is_some());
                crate::scenario::publish_target("animation:marker:delete", delete.rect);
                remove = delete.clicked();
            });
        });
        if save || remove {
            let mut markers = study.markers.clone();
            if let Some(step) = self.selected {
                let Some(i) = markers.iter().position(|m| m.step == step) else {
                    self.error = Some("The marker no longer exists.".into());
                    return None;
                };
                markers.remove(i);
            }
            if save {
                markers.push(StudyMarker {
                    step: self.step,
                    name: self.draft.trim().to_owned(),
                    caption_duration: self.caption.then_some(self.duration),
                });
            }
            markers.sort_by(|a, b| a.step.total_cmp(&b.step));
            match validate_markers(study.steps, &markers) {
                Ok(()) => {
                    self.selected = save.then_some(self.step);
                    self.error = None;
                    return Some(markers);
                }
                Err(e) => self.error = Some(e.into()),
            }
        }
        if let Some(error) = &self.error {
            ui.label(error);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caption_draft_follows_only_changes_to_the_selected_caption() {
        let first = StudyMarker { step: 2.5, name: "First".into(), caption_duration: Some(4.0) };
        let second = StudyMarker { step: 12.0, name: "Second".into(), caption_duration: Some(4.0) };
        let mut editor =
            State { selected: Some(first.step), step: 3.0, draft: "Unsaved name".into(), caption: true, duration: 6.5, ..Default::default() };
        let before = [first, second];
        let mut after = before.clone();
        after[1].caption_duration = Some(6.0);
        editor.sync_duration(&before, &after);
        assert_eq!(editor.duration, 6.5);
        let mut resized = after.clone();
        resized[0].caption_duration = Some(5.0);
        editor.sync_duration(&after, &resized);
        assert_eq!(editor.duration, 5.0);
        assert_eq!(editor.step, 3.0);
        assert_eq!(editor.draft, "Unsaved name");
        assert_eq!(editor.selected(), Some(2.5));
        editor.sync_duration(&resized, &resized[1..]);
        assert_eq!(editor.duration, 5.0);
        editor.begin(2.5);
        editor.duration = 7.0;
        editor.sync_duration(&after, &resized);
        assert_eq!(editor.duration, 7.0);
    }

    #[test]
    fn marker_selection_reveals_offscreen_caption_start_without_changing_zoom() {
        let mut editor = State::default();
        let mut cursor = 5.0;
        let mut range = TimelineRange::default();
        range.set_duration(24);
        range.set_start(4.0 / 24.0);
        range.set_end(10.0 / 24.0);
        let caption = StudyMarker { step: 2.0, name: "First".into(), caption_duration: Some(4.0) };
        let original = range;
        for step in [4.0, 7.5, 10.0] {
            editor.select(&StudyMarker { step, ..caption.clone() }, &mut cursor, &mut range, 24);
            assert_eq!(range, original);
        }
        // Click inside the visible tail of [2,6) with only [4,10] in view.
        editor.select(&caption, &mut cursor, &mut range, 24);
        assert_eq!(editor.selected(), Some(2.0));
        assert_eq!(cursor, 2.0);
        assert_eq!(range.start(), 0.0);
        assert!((range.end() * 24.0 - 6.0).abs() < 1e-12);
        // Pan intentionally away, then explicitly reselect that same item.
        range.pan(0.5);
        assert!(range.fraction_of(cursor / 24.0).is_none());
        editor.select(&caption, &mut cursor, &mut range, 24);
        assert_eq!(range.start(), 0.0);
        for step in [12.5, 24.0, 0.0] {
            let bookmark = StudyMarker { step, name: "Bookmark".into(), caption_duration: None };
            editor.select(&bookmark, &mut cursor, &mut range, 24);
            assert_eq!(editor.selected(), Some(step));
            assert_eq!(cursor, step);
            assert!(range.fraction_of(step / 24.0).is_some());
            assert!((range.span() - original.span()).abs() < 1e-12);
        }
    }
}
