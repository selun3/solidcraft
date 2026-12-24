//! Discrete presentation keys, scoped to one occurrence path.
use crate::{SolveApp, ui_kit};
use solidcraft_engine::doc::motion::{MotionStudy, VisibilityKey};

#[derive(Default)]
pub(super) struct State {
    path: Vec<u64>,
    draft: Option<(f64, bool)>,
}

impl State {
    pub(super) fn select(&mut self, study: &MotionStudy, step: f64) {
        if let Some(key) = study.visibility_keys.iter().find(|k| k.step == step) {
            self.path.clone_from(&key.path);
        }
        self.draft = None;
    }

    pub(super) fn controls(
        &mut self,
        app: &SolveApp,
        ui: &mut egui::Ui,
        study: &MotionStudy,
        cursor: f64,
        editable: bool,
    ) -> Option<Vec<VisibilityKey>> {
        ui.strong(tr!(app, "cmd.browser_visibility"));
        if self.path.is_empty() {
            self.select(study, cursor);
            if self.path.is_empty() {
                self.path = app.session.occurrence_children(&[]).ok()?.into_iter().next()?.path;
            }
        }
        let name = app.session.occurrence_placement(&self.path).map(|p| p.name).unwrap_or_default();
        let label = format!("{name} {:?}", self.path);
        let mut next = None;
        ui_kit::compact_dropdown_menu(ui, "animation:visibility:menu", &label, |ui| {
            egui::ScrollArea::vertical().max_height(220.).show(ui, |ui| {
                let parent = &self.path[..self.path.len() - 1];
                if !parent.is_empty() && ui_kit::list_picker(ui, "animation:visibility:up", "↑", false).clicked() {
                    next = Some(parent.to_vec());
                    ui.close();
                }
                for prefix in [parent, self.path.as_slice()] {
                    for p in app.session.occurrence_children(prefix).unwrap_or_default() {
                        let indent = if prefix == parent { "" } else { "↳ " };
                        let keyed = study.visibility_keys.iter().any(|k| k.path == p.path && k.step == cursor);
                        let mark = if keyed { " ◆" } else { "" };
                        let name = format!("{indent}{} #{}{mark}", p.name, p.occurrence);
                        if ui_kit::list_picker(ui, &format!("animation:visibility:{:?}", p.path), &name, p.path == self.path).clicked() {
                            next = Some(p.path);
                            ui.close();
                        }
                    }
                }
            });
        });
        if let Some(path) = next {
            self.path = path;
            self.draft = None;
        }
        let last = study.visibility_keys.iter().rev().find(|k| k.path == self.path && k.step <= cursor);
        if self.draft.is_none_or(|(step, _)| step != cursor) {
            self.draft = Some((cursor, last.is_none_or(|k| k.hidden)));
        }
        let (_, hidden) = self.draft.as_mut()?;
        let mut save = false;
        let mut remove = false;
        ui.add_enabled_ui(editable, |ui| {
            let toggle = ui_kit::checkbox(ui, tr!(app, "prefs.origin_display_hidden"), hidden);
            crate::scenario::publish_target("animation:visibility:hidden", toggle.rect);
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("{} {cursor:.2}", tr!(app, "animation.camera.frame")));
                let apply = ui_kit::text_button(ui, tr!(app, "ui.apply"), app.session.occurrence_placement(&self.path).is_ok());
                crate::scenario::publish_target("animation:visibility:apply", apply.rect);
                save = apply.clicked();
                let delete = ui_kit::text_button(ui, tr!(app, "ui.delete"), last.is_some_and(|k| k.step == cursor));
                crate::scenario::publish_target("animation:visibility:delete", delete.rect);
                remove = delete.clicked();
            });
        });
        if !save && !remove {
            return None;
        }
        let mut keys = study.visibility_keys.clone();
        keys.retain(|k| k.step != cursor || k.path != self.path);
        if save {
            let index = keys.partition_point(|k| k.step < cursor || k.step == cursor && k.path < self.path);
            keys.insert(index, VisibilityKey { step: cursor, hidden: *hidden, path: self.path.clone() });
        }
        self.draft = None;
        Some(keys)
    }
}
