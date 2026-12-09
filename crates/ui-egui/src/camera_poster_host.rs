//! Opt-in camera controls in a flat row, separate from a paint-only orientation indicator.
use egui::{Align, Layout, Rect, Ui, UiBuilder, pos2, vec2};
use solidcraft_ui_text::tr_label;

use crate::{SolveApp, camera_poster_indicators::Indicator, ui_kit};

const CHOICES: [(&str, &str, Indicator); 6] = [
    ("none", "None", Indicator::None),
    ("axes", "Axes", Indicator::Axes),
    ("gyroscope", "Gyroscope", Indicator::Gyroscope),
    ("horizon", "Artificial horizon", Indicator::Horizon),
    ("mecha", "Mecha: middle finger", Indicator::Mecha),
    ("right_hand", "Mecha: three axes", Indicator::RightHand),
];

fn choice(key: &str) -> (&'static str, Indicator) {
    CHOICES.iter().find(|c| c.0 == key).map_or(("None", Indicator::None), |c| (c.1, c.2))
}

pub(crate) fn preferences(app: &mut SolveApp, ui: &mut Ui) {
    let prefs = &mut app.preferences;
    let enabled = ui_kit::checkbox(ui, &tr_label("Experimental camera controls"), &mut prefs.camera_poster_enabled);
    crate::scenario::publish_target("prefs:camera_poster_enabled", enabled.rect);
    if prefs.camera_poster_enabled {
        ui_kit::settings_form(ui, 145.0, |ui| {
            ui_kit::row(ui, &tr_label("Orientation indicator"), |ui| {
                let current = choice(&prefs.camera_poster_indicator).0;
                let combo = egui::ComboBox::from_id_salt("camera_poster_indicator").selected_text(tr_label(current)).show_ui(ui, |ui| {
                    for (key, label, _) in CHOICES {
                        let selected = prefs.camera_poster_indicator == key;
                        let response = ui.selectable_label(selected, tr_label(label));
                        crate::scenario::publish_target(&format!("prefs:camera_poster:{key}"), response.rect);
                        if response.clicked() {
                            prefs.camera_poster_indicator = key.into();
                        }
                    }
                });
                crate::scenario::publish_target("prefs:camera_poster_indicator", combo.response.rect);
            });
        });
    }
}

pub(crate) fn paint(app: &SolveApp, ui: &Ui, rect: Rect) {
    if rect.is_positive() && rect.is_finite() {
        let indicator = choice(&app.preferences.camera_poster_indicator).1;
        if indicator != Indicator::None {
            crate::camera_poster_indicators::render(ui, rect, &app.cam, indicator);
        }
    }
}

/// Same footprint for paint and input. It never includes the orientation indicator.
pub(crate) fn controls_rect(app: &SolveApp, rect: Rect) -> Rect {
    if !app.preferences.camera_poster_enabled || !rect.is_finite() || rect.width() < 150.0 || rect.height() < 70.0 {
        return Rect::NOTHING;
    }
    let indicator = crate::viewport::axis_rect(app, rect);
    let shown = choice(&app.preferences.camera_poster_indicator).1 != Indicator::None && indicator.is_positive();
    let right = if shown { indicator.left() - 6.0 } else { rect.right() - 12.0 };
    let top = if shown { indicator.top() + 8.0 } else { rect.top() + 8.0 };
    let available = right - rect.left() - 10.0;
    if available < 90.0 {
        return Rect::NOTHING;
    }
    let width = if available >= 292.0 { 286.0 } else { 86.0 };
    let controls = Rect::from_min_size(pos2(right - width, top), vec2(width, 31.0));
    (rect.contains_rect(controls) && !crate::shell::covered(app, controls.center())).then_some(controls).unwrap_or(Rect::NOTHING)
}

pub(crate) fn show(app: &mut SolveApp, ui: &mut Ui, rect: Rect) {
    let controls = controls_rect(app, rect);
    if !controls.is_positive() {
        return;
    }
    let mut row = ui.new_child(UiBuilder::new().id_salt("camera_poster_controls").max_rect(controls).layout(Layout::left_to_right(Align::Center)));
    row.shrink_clip_rect(controls);
    if controls.width() >= 280.0 {
        for (key, label) in [("front", "Front"), ("right", "Right"), ("top", "Top"), ("iso", "ISO")] {
            let response = ui_kit::button(&mut row, tr_label(label), ui_kit::Button::Small);
            crate::scenario::publish_target(&format!("camera_poster:quick:{key}"), response.rect);
            if response.clicked() {
                app.animate_view(key);
            }
        }
    }
    let menu = row.menu_button(tr_label("Views"), |ui| {
        crate::camera_poster_controls::show(app, ui);
        let split = ui_kit::button(ui, tr_label("Four views"), ui_kit::Button::Enabled(crate::camera_poster_quad::available(app)));
        crate::scenario::publish_target("camera_poster:quad", split.rect);
        if split.clicked() && crate::camera_poster_quad::open(app) {
            ui.close();
        }
    });
    crate::scenario::publish_target("camera_poster:menu", menu.response.rect);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenario::Harness;

    #[test]
    fn camera_poster_is_opt_in_and_unknown_choice_is_passive() {
        let mut h = Harness::new();
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 560.0));
        assert_eq!(choice("unknown").1, Indicator::None);
        assert!(!controls_rect(&h.app, rect).is_positive());
        h.app.preferences.camera_poster_enabled = true;
        let bar = controls_rect(&h.app, rect);
        assert!(bar.is_positive());
        assert!(!bar.intersects(crate::viewport::axis_rect(&h.app, rect)));
        h.app.viewport.rect = Some(rect);
        assert!(!crate::viewport::view_gizmo_at(&h.app, crate::viewport::axis_rect(&h.app, rect).center()));
    }
}
