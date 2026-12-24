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
        if self.path.is_empty()
            && let Some(key) = study.visibility_keys.iter().find(|k| k.step == step)
        {
            self.path.clone_from(&key.path);
        }
        self.draft = None;
    }

    pub(super) fn focused_keys(&self, study: &MotionStudy) -> Option<Vec<(f64, f64)>> {
        (!self.path.is_empty())
            .then(|| study.visibility_keys.iter().filter(|k| k.path == self.path).map(|k| (k.step, f64::from(u8::from(k.hidden)))).collect())
    }

    pub(super) fn label(&self, app: &SolveApp) -> String {
        let name = app.session.occurrence_placement(&self.path).map(|p| p.name).unwrap_or_default();
        let route = self.path.iter().map(|id| format!("#{id}")).collect::<Vec<_>>().join(" › ");
        if name.is_empty() { route } else { format!("{name} {route}") }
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
        let label = self.label(app);
        let mut next = None;
        let width = ui.available_width();
        let menu = ui_kit::bounded_dropdown_menu(ui, "animation:visibility:menu", &label, width, |ui| {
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
        crate::scenario::publish_target("animation:visibility:menu", menu.rect);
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

/// Local hide overrides are held until the next key, even when the start is offscreen.
pub(super) fn hidden_spans(keys: &[(f64, f64)], first: f64, end: f64) -> impl Iterator<Item = (f64, f64)> + '_ {
    keys.iter().enumerate().filter_map(move |(i, &(step, hidden))| {
        let a = step.max(first);
        let b = keys.get(i + 1).map_or(end, |k| k.0.min(end));
        (hidden != 0.0 && b > a).then_some((a, b))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visibility_lane_keeps_nested_occurrence_when_seeking_a_sibling_key() {
        let study: MotionStudy = serde_json::from_value(serde_json::json!({
            "id":1, "name":"Test", "steps":24, "keys":[],
            "visibility_keys":[
                {"step":0,"path":[1,2],"hidden":true},
                {"step":0,"path":[1,3],"hidden":true},
                {"step":6,"path":[1,2],"hidden":false},
                {"step":12.5,"path":[1,3],"hidden":false},
                {"step":20,"path":[1,3],"hidden":true}
            ]
        }))
        .unwrap();
        let mut editor = State::default();
        assert!(editor.focused_keys(&study).is_none());
        editor.select(&study, 12.5);
        for step in [0., 6., 8.] {
            editor.select(&study, step);
            assert_eq!(editor.path, [1, 3]);
        }
        let keys = editor.focused_keys(&study).unwrap();
        assert_eq!(keys, [(0., 1.), (12.5, 0.), (20., 1.)]);
        assert_eq!(hidden_spans(&keys, 4., 22.).collect::<Vec<_>>(), [(4., 12.5), (20., 22.)]);
        assert_eq!(hidden_spans(&keys, 12.5, 20.).count(), 0);
        editor.path = vec![1];
        assert_eq!(editor.focused_keys(&study), Some(vec![]));
    }
}
