//! An editable world-space directional source for the Penumbra video path.
use crate::{SolveApp, ui_kit};
use solidcraft_engine::doc::{
    motion::MotionStudy,
    study_light::{LightKey, sample},
};

fn at(study: &MotionStudy, step: f64) -> LightKey {
    sample(&study.light_keys, step).unwrap_or(LightKey { step, intensity: 1.4, azimuth: 45., elevation: 45. })
}

#[derive(Default)]
pub(super) struct State {
    draft: Option<LightKey>,
}

impl State {
    pub(super) fn select(&mut self, study: &MotionStudy, step: f64) {
        self.draft = Some(at(study, step));
    }

    pub(super) fn controls(&mut self, app: &SolveApp, ui: &mut egui::Ui, study: &MotionStudy, cursor: f64, editable: bool) -> Option<Vec<LightKey>> {
        let key = self.draft.get_or_insert_with(|| at(study, cursor));
        if key.step != cursor {
            *key = at(study, cursor);
        }
        let existing = study.light_keys.iter().position(|k| k.step == cursor);
        let mut save = false;
        let mut remove = false;
        ui.strong(format!("{} · Penumbra MP4", tr!(app, "render.tree_lights")));
        ui.add_enabled_ui(editable, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("{} {cursor:.2}", tr!(app, "animation.camera.frame")));
                let apply = ui_kit::text_button(ui, tr!(app, "ui.apply"), true);
                crate::scenario::publish_target("animation:light:apply", apply.rect);
                save = apply.clicked();
                let delete = ui_kit::text_button(ui, tr!(app, "ui.delete"), existing.is_some());
                crate::scenario::publish_target("animation:light:delete", delete.rect);
                remove = delete.clicked();
            });
            for (id, label, value, bounds, speed, suffix) in [
                ("intensity", tr!(app, "render.light_intensity"), &mut key.intensity, 0.0..=64.0, 0.1, ""),
                ("azimuth", tr!(app, "render.light_azimuth"), &mut key.azimuth, -36000.0..=36000.0, 1.0, "°"),
                ("elevation", tr!(app, "render.light_elevation"), &mut key.elevation, -90.0..=90.0, 1.0, "°"),
            ] {
                ui.horizontal_wrapped(|ui| {
                    ui.label(label);
                    let field = ui_kit::number_field(ui, value, bounds, speed, suffix);
                    crate::scenario::publish_target(&format!("animation:light:{id}"), field.rect);
                });
            }
        });
        if !save && !remove {
            return None;
        }
        let mut keys = study.light_keys.clone();
        if let Some(i) = existing {
            keys.remove(i);
        }
        if save {
            let i = keys.partition_point(|k| k.step < cursor);
            keys.insert(i, *key);
        }
        self.draft = None;
        Some(keys)
    }
}
