//! Native authored camera track editor. The inspection camera is never replaced by a capture.
use crate::{
    SolveApp,
    ui_kit::{self, BackingTooltipExt as _},
};
use solidcraft_engine::doc::{
    motion::{MotionStudy, StudyEasing},
    study_camera::{StudyCameraKey, validate},
};

#[derive(Default)]
pub(super) struct State {
    pub(super) open: bool,
    pub(super) review: bool,
    selected: Option<f64>,
    draft: Option<StudyCameraKey>,
    error: Option<String>,
}
impl State {
    pub(super) fn reset_selection(&mut self) {
        self.open = false;
        self.selected = None;
        self.draft = None;
        self.error = None;
    }
    pub(super) fn select(&mut self, key: &StudyCameraKey) {
        self.open = true;
        self.selected = Some(key.at);
        self.draft = Some(key.clone());
        self.error = None;
    }
    pub(super) fn selected_step(&self, last: f64) -> Option<f64> {
        self.selected.map(|at| at * last)
    }
    fn replace(&mut self, study: &MotionStudy, replace: Option<f64>, key: StudyCameraKey) -> Option<Vec<StudyCameraKey>> {
        let mut keys = study.camera_keys.clone();
        if let Some(at) = replace {
            let Some(i) = keys.iter().position(|k| k.at == at) else {
                self.error = Some("The camera key no longer exists.".into());
                return None;
            };
            keys.remove(i);
        }
        let at = keys.partition_point(|k| k.at < key.at);
        if keys.get(at).is_some_and(|k| k.at == key.at) {
            self.error = Some("A camera key already exists at that time.".into());
            return None;
        }
        keys.insert(at, key.clone());
        if let Err(e) = validate(&keys) {
            self.error = Some(e.into());
            return None;
        }
        self.select(&key);
        Some(keys)
    }
    pub(super) fn show(&mut self, app: &SolveApp, ui: &mut egui::Ui, study: &MotionStudy, cursor: f64, enabled: bool) -> Option<Vec<StudyCameraKey>> {
        ui.strong(tr!(app, "animation.camera.edit"));
        let mut changed = None;
        let inspection = crate::viewport::inspection_camera(app);
        let at = (cursor / f64::from(study.steps.max(1))).clamp(0.0, 1.0);
        ui.horizontal_wrapped(|ui| {
            let capture = ui_kit::text_button(ui, tr!(app, "animation.camera.capture"), enabled);
            crate::scenario::publish_target("animation:camera:capture", capture.rect);
            if capture.clicked() {
                let old = study.camera_keys.iter().find(|k| k.at == at);
                let mut key =
                    old.cloned().unwrap_or_else(|| StudyCameraKey { at, camera: inspection, easing: StudyEasing::Linear, name: String::new() });
                key.camera = inspection;
                changed = self.replace(study, old.map(|k| k.at), key);
            }
            if ui_kit::text_button(ui, tr!(app, "animation.camera.cut"), enabled).clicked() {
                // Inserting a cut means the *preceding* segment holds its pose.
                let mut keys = study.camera_keys.clone();
                let i = keys.partition_point(|k| k.at < at);
                if i > 0 {
                    keys[i - 1].easing = StudyEasing::Step;
                }
                let mut key = keys.get(i).filter(|k| k.at == at).cloned().unwrap_or_else(|| StudyCameraKey {
                    at,
                    camera: inspection,
                    easing: StudyEasing::Linear,
                    name: String::new(),
                });
                key.camera = inspection;
                if keys.get(i).is_some_and(|k| k.at == at) {
                    keys[i] = key.clone();
                } else {
                    keys.insert(i, key.clone());
                }
                match validate(&keys) {
                    Ok(()) => {
                        self.select(&key);
                        changed = Some(keys);
                    }
                    Err(e) => self.error = Some(e.into()),
                }
            }
        });
        if changed.is_some() {
            return changed;
        }
        for (i, key) in study.camera_keys.iter().enumerate() {
            let label = if key.name.is_empty() {
                format!("{:02} · {:.3} s", i + 1, key.at * f64::from(study.steps) / 24.0)
            } else {
                format!("{} · {:.3} s", key.name, key.at * f64::from(study.steps) / 24.0)
            };
            let row = ui_kit::list_picker(ui, &format!("animation:camera:key:{i}"), &label, self.selected == Some(key.at));
            if row.clicked() {
                self.select(key);
            }
        }
        if let Some(draft) = &mut self.draft {
            let steps = f64::from(study.steps.max(1));
            let original = self.selected;
            let mut save = false;
            let mut remove = false;
            ui.add_enabled_ui(enabled, |ui| {
                ui_kit::text_field(ui, &mut draft.name, tr!(app, "animation.camera.name"));
                let mut frame = draft.at * steps;
                ui.label(tr!(app, "animation.camera.frame"));
                if ui_kit::number_field(ui, &mut frame, 0.0..=steps, 1.0, " f").changed() {
                    draft.at = frame / steps;
                }
                ui.label("Yaw / Pitch / Roll");
                for (value, bounds) in [
                    (&mut draft.camera.yaw, -36000.0..=36000.0),
                    (&mut draft.camera.pitch, -90.0..=90.0),
                    (&mut draft.camera.roll, -36000.0..=36000.0),
                ] {
                    let mut degrees = value.to_degrees();
                    if ui_kit::number_field(ui, &mut degrees, bounds, 1.0, "°").changed() {
                        *value = degrees.to_radians();
                    }
                }
                ui.label(tr!(app, "animation.camera.distance"));
                ui_kit::number_field(ui, &mut draft.camera.distance, 0.001..=1e15, 1.0, " mm");
                ui.label("FOV");
                let mut fov = draft.camera.fov.to_degrees();
                if ui_kit::number_field(ui, &mut fov, 0.0..=170.0, 1.0, "°").changed() {
                    draft.camera.fov = fov.to_radians();
                }
                ui.label(tr!(app, "animation.camera.target"));
                for value in [&mut draft.camera.target.x, &mut draft.camera.target.y, &mut draft.camera.target.z] {
                    ui_kit::number_field(ui, value, -1e12..=1e12, 1.0, " mm");
                }
                let choices = [
                    (StudyEasing::Linear, tr!(app, "animation.easing.linear")),
                    (StudyEasing::EaseIn, tr!(app, "animation.easing.in")),
                    (StudyEasing::EaseOut, tr!(app, "animation.easing.out")),
                    (StudyEasing::EaseInOut, tr!(app, "animation.easing.in_out")),
                    (StudyEasing::Step, tr!(app, "animation.easing.step")),
                ];
                let label = choices.iter().find(|(e, _)| *e == draft.easing).map_or(choices[0].1, |(_, l)| *l);
                ui_kit::compact_dropdown_menu(ui, "animation:camera:easing", label, |ui| {
                    for (e, label) in choices {
                        if ui_kit::list_picker(ui, &format!("animation:camera:easing:{e:?}"), label, draft.easing == e).clicked() {
                            draft.easing = e;
                            ui.close();
                        }
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    if ui_kit::text_button(ui, tr!(app, "animation.camera.reframe"), true)
                        .backing_on_hover_text(tr!(app, "animation.camera.capture"))
                        .clicked()
                    {
                        draft.camera = inspection;
                    }
                    let apply = ui_kit::text_button(ui, tr!(app, "ui.apply"), true);
                    crate::scenario::publish_target("animation:camera:apply", apply.rect);
                    save = apply.clicked();
                    let delete = ui_kit::text_button(ui, tr!(app, "ui.delete"), original.is_some());
                    crate::scenario::publish_target("animation:camera:delete", delete.rect);
                    remove = delete.clicked();
                });
            });
            if save {
                let key = draft.clone();
                changed = self.replace(study, original, key);
            } else if remove {
                let mut keys = study.camera_keys.clone();
                keys.retain(|k| Some(k.at) != original);
                match validate(&keys) {
                    Ok(()) => {
                        self.selected = None;
                        self.draft = None;
                        self.error = None;
                        changed = Some(keys);
                    }
                    Err(e) => self.error = Some(e.into()),
                }
            }
        }
        if let Some(error) = &self.error {
            ui.label(error);
        }
        changed
    }
}
