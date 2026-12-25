//! Named study annotations. They never alter export In/Out or solver state.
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
    pub(super) fn sync_duration(&mut self, length: f64) {
        // Preserve unsaved label and start-frame edits during a timeline resize.
        self.duration = length;
    }
    pub(super) fn select(&mut self, marker: &StudyMarker) {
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
                *cursor = marker.step;
                self.select(marker);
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
                ui_kit::number_field(ui, &mut self.duration, 1.0..=remaining.max(1.0), 1.0, " f");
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
