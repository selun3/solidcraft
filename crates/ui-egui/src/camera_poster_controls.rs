//! Optional in-viewport camera commands. Opening this panel never changes the
//! active camera, input bindings, or document. All edits use the native view paths.
use crate::SolveApp;
use crate::ui_kit::{self, BackingTooltipExt as _};
use egui::Ui;
use serde_json::json;
use solidcraft_viewport::{Camera, StandardView, ViewAngles};

const PRESETS: [(&str, &str, StandardView); 7] = [
    ("front", "cmd.view_front", StandardView::Front),
    ("right", "cmd.view_right", StandardView::Right),
    ("top", "cmd.view_top", StandardView::Top),
    ("iso", "cmd.view_isometric", StandardView::Iso),
    ("back", "cmd.view_back", StandardView::Back),
    ("left", "cmd.view_left", StandardView::Left),
    ("bottom", "cmd.view_bottom", StandardView::Bottom),
];

fn button(ui: &mut Ui, id: &str, label: &str, style: ui_kit::Button) -> egui::Response {
    let hit = ui_kit::button(ui, label, style);
    crate::scenario::publish_target(&format!("camera_poster:{id}"), hit.rect);
    hit
}

fn pending_camera(app: &SolveApp) -> Camera {
    app.cam_anim.map_or(app.cam, |anim| anim.to)
}

/// Use the arrow-tap route, not a bespoke orbit model: camera frame, angle
/// locks, rolled views, and cumulative clicks match the existing controls.
fn turn(app: &mut SolveApp, action: &str, degrees: Option<f64>) {
    let mut params = json!({"camera": pending_camera(app), "action": action});
    if let Some(degrees) = degrees {
        params["degrees"] = json!(degrees);
    }
    let _ = app.run("view.navigate", params);
}

/// Match the navigation bar's explicit projection override, without touching
/// the mouse/orbit settings. A sketch is always orthographic.
fn projection(app: &mut SolveApp, perspective: bool) {
    if crate::sketch_view::active_sketch(app).is_none() {
        app.ui.auto_ortho_faces = false;
        app.ui.perspective = perspective;
        crate::render_workspace::apply_camera_projection(app);
    }
}

fn orientations(app: &mut SolveApp, ui: &mut Ui) {
    ui.horizontal_wrapped(|ui| {
        let camera = pending_camera(app);
        let (iso_yaw, iso_pitch) = StandardView::Iso.angles();
        let delta = camera.yaw - iso_yaw;
        let iso = delta.sin().atan2(delta.cos()).abs() < 1e-4 && (camera.pitch - iso_pitch).abs() < 1e-4;
        for (id, label, preset) in PRESETS {
            let selected = if preset == StandardView::Iso { iso } else { camera.aligned_standard_view(1e-4) == Some(preset) };
            let style = if selected { ui_kit::Button::SmallSelected } else { ui_kit::Button::Small };
            if button(ui, id, app.tr_by_id(label), style).clicked() {
                app.animate_view(id);
            }
        }
        if button(ui, "opposite", tr!(app, "ui.navigator_turn_around"), ui_kit::Button::Small).clicked() {
            turn(app, "turn_around", None);
        }
        if button(ui, "fit", tr!(app, "cmd.view_fit"), ui_kit::Button::Small).clicked() {
            app.animate_view("fit");
        }
    });
    ui.horizontal_wrapped(|ui| {
        let enabled = crate::sketch_view::active_sketch(app).is_none();
        for (perspective, id, label) in [(false, "orthographic", "navbar.orthographic"), (true, "perspective", "navbar.perspective")] {
            let selected = !app.ui.auto_ortho_faces && app.ui.perspective == perspective;
            let style = if selected { ui_kit::Button::SmallSelected } else { ui_kit::Button::Small };
            let hit = ui.add_enabled_ui(enabled, |ui| button(ui, id, app.tr_by_id(label), style)).inner;
            if hit.clicked() {
                projection(app, perspective);
            }
        }
    });
}

fn turns(app: &mut SolveApp, ui: &mut Ui) {
    ui.horizontal_wrapped(|ui| {
        ui.label(tr!(app, "cmd.view_navigate"));
        for (action, glyph, key) in [
            ("left", "←", "cmd.view_left"),
            ("right", "→", "cmd.view_right"),
            ("up", "↑", "cmd.view_top"),
            ("down", "↓", "cmd.view_bottom"),
            ("counterclockwise", "↶", "ui.view_angles_roll"),
            ("clockwise", "↷", "ui.view_angles_roll"),
        ] {
            let degrees = if matches!(action, "clockwise" | "counterclockwise") { 90.0 } else { 15.0 };
            let caption = format!("{glyph} {degrees}°");
            let id = format!("turn:{action}");
            let hit = button(ui, &id, &caption, ui_kit::Button::Small).backing_on_hover_text(format!("{} · {caption}", app.tr_by_id(key)));
            if hit.clicked() {
                turn(app, action, Some(degrees));
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        if button(ui, "normal", tr!(app, "cmd.view_normal_to"), ui_kit::Button::Small).clicked() {
            crate::viewport::look_at_selection(app);
        }
        if button(ui, "palette", tr!(app, "cmd.ui.palette"), ui_kit::Button::Small).clicked() {
            crate::shortcut_box::open(app, None);
        }
    });
}

fn exact_angles(app: &mut SolveApp, ui: &mut Ui) {
    let id = ui.scope_id().with(("poster_angles", app.session.uid, app.docs.views.active().id));
    let frame = ui.ctx().cumulative_frame_nr();
    let (mut angles, editing) = ui
        .ctx()
        .data(|data| data.get_temp::<(u64, ViewAngles, bool)>(id))
        .filter(|(last, _, editing)| *editing && frame.saturating_sub(*last) <= 1)
        .map_or_else(|| (pending_camera(app).view_angles(), false), |(_, angles, editing)| (angles, editing));
    let wanted = ui.collapsing(tr!(app, "ui.view_angles"), |ui| {
        let mut changed = false;
        let mut focused = false;
        for (axis, key, value) in [
            ("yaw", "ui.view_angles_yaw", &mut angles.yaw),
            ("pitch", "ui.view_angles_pitch", &mut angles.pitch),
            ("roll", "ui.view_angles_roll", &mut angles.roll),
        ] {
            let locked = crate::view_angles::locked_angle(app, axis);
            let result = ui_kit::row(ui, app.tr_by_id(key), |ui| ui.add_enabled_ui(!locked, |ui| ui_kit::angle_field(ui, value)).inner);
            crate::scenario::publish_target(&format!("camera_poster:angle:{axis}"), result.rect);
            changed |= result.changed();
            focused |= result.has_focus();
        }
        let apply = button(ui, "angle:apply", tr!(app, "ui.apply"), ui_kit::Button::Enabled(changed || editing)).clicked();
        if apply {
            crate::view_angles::apply(app, angles);
        }
        !apply && (editing || changed || focused)
    });
    crate::scenario::publish_target("camera_poster:angles", wanted.header_response.rect);
    ui.ctx().data_mut(|data| data.insert_temp(id, (frame, angles, wanted.body_returned == Some(true))));
}

fn named_views(app: &mut SolveApp, ui: &mut Ui) {
    let id = ui.scope_id().with(("poster_named_view", app.session.uid));
    let draft_id = id.with("new_name");
    let mut draft = ui.ctx().data(|data| data.get_temp::<String>(draft_id)).unwrap_or_default();
    let mut saved = ui.ctx().data(|data| data.get_temp::<String>(id));
    if saved.as_ref().is_some_and(|name| !app.session.doc.named_views.iter().any(|view| view.name == *name)) {
        saved = None;
    }
    let group = ui.collapsing(tr!(app, "ui.named_views"), |ui| {
        let width = ui.available_width();
        let current = saved.as_deref().unwrap_or_else(|| tr!(app, "ui.named_views"));
        let mut next = None;
        let names = &app.session.doc.named_views;
        let menu = ui_kit::bounded_dropdown_menu(ui, id.with("views"), current, width, |ui| {
            for (index, view) in names.iter().enumerate() {
                let hit = ui.selectable_label(saved.as_deref() == Some(view.name.as_str()), &view.name);
                crate::scenario::publish_target(&format!("camera_poster:named:pick:{index}"), hit.rect);
                if hit.clicked() {
                    next = Some(view.name.clone());
                    ui.close();
                }
            }
        });
        crate::scenario::publish_target("camera_poster:named:menu", menu.rect);
        if next.is_some() {
            saved = next;
        }
        let name_field = ui.scope(|ui| ui_kit::text_field(ui, &mut draft, solidcraft_ui_text::tr_label("Name")));
        crate::scenario::publish_target("camera_poster:named:name", name_field.response.rect);
        ui.horizontal_wrapped(|ui| {
            let name = draft.trim();
            let duplicate = app.session.doc.named_views.iter().any(|view| view.name == name);
            let valid = !duplicate && name.chars().count() <= 128 && !name.chars().any(char::is_control);
            let save = button(ui, "named:save", tr!(app, "cmd.view_save"), ui_kit::Button::Enabled(valid));
            let save = if duplicate { save.on_disabled_hover_text(tr!(app, "ui.panel_layout.validation.duplicate")) } else { save };
            if valid
                && (save.clicked() || name_field.inner.0)
                && let Some(name) = crate::browser::save_view(app, (!name.is_empty()).then_some(name))
            {
                saved = Some(name);
                draft.clear();
            }
            if button(ui, "named:restore", tr!(app, "ui.restore"), ui_kit::Button::Enabled(saved.is_some())).clicked()
                && let Some(name) = &saved
            {
                crate::browser::restore_saved_view(app, name);
            }
            let rename = button(ui, "named:rename", tr!(app, "cmd.view_rename"), ui_kit::Button::Enabled(saved.is_some()));
            if rename.clicked()
                && let Some(name) = &saved
            {
                crate::context_menu::start_rename(app, crate::context_menu::RenameWhat::View(name.clone()), rename.rect.left_bottom());
            }
        });
    });
    crate::scenario::publish_target("camera_poster:named", group.header_response.rect);
    ui.ctx().data_mut(|data| {
        if let Some(name) = saved {
            data.insert_temp(id, name);
        } else {
            data.remove::<String>(id);
        }
        if draft.is_empty() {
            data.remove::<String>(draft_id);
        } else {
            data.insert_temp(draft_id, draft);
        }
    });
}

pub(crate) fn show(app: &mut SolveApp, ui: &mut Ui) {
    orientations(app, ui);
    turns(app, ui);
    exact_angles(app, ui);
    named_views(app, ui);
}
