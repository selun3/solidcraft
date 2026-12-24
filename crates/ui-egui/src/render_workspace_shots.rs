//! Shot strip adapters. Commands own saved intent; the kit owns every control and layout.
use crate::ui_kit::BackingTooltipExt as _;
use crate::{SolveApp, ui_kit};
use serde_json::json;
use solidcraft_engine::{
    doc::render_settings::RenderSettings,
    panels::{Direction, Flow},
    render::job::{JobId, Phase},
};
use solidcraft_theme::Tokens;

pub(super) const SIZE_PRESETS: [(&str, u32, u32); 3] = [("HD", 1280, 720), ("Full HD", 1920, 1080), ("4K UHD", 3840, 2160)];

pub(super) fn camera_modified(app: &SolveApp, name: &str) -> bool {
    app.session.doc.render.setups.get(name).is_some_and(|setup| setup.camera != app.cam)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ImageSource {
    Completed(JobId),
    Provisional,
}

pub(super) fn completed_shot_job(app: &SolveApp, shot: &str) -> Option<JobId> {
    completed_at_camera(app, shot, app.session.doc.render.setups.get(shot)?.camera)
}

fn completed_at_camera(app: &SolveApp, shot: &str, camera: super::Camera) -> Option<JobId> {
    // Retention is oldest first. Never substitute either the global selection or
    // an unrelated job after eviction; only consider explicit shot associations.
    app.render_workspace
        .view
        .retained
        .iter()
        .rev()
        .find(|image| {
            image.shot.as_deref() == Some(shot)
                && app.render_workspace.thumbnails.completed_after_delete(app.session.uid, shot, image.frame.job.serial)
                && app.session.render_job_handle(image.frame.job).ok().is_some_and(|handle| handle.captured_camera() == camera)
        })
        .map(|image| image.frame.job)
}

pub(super) fn selected_shot_job(app: &SolveApp) -> Option<JobId> {
    // A new document can render before its first shot is saved. Only the strip
    // status may match that draft against the product camera. Thumbnail and
    // export actions still require a saved shot and its exact saved camera.
    let shot = &app.render_workspace.view.name;
    let camera = app.session.doc.render.setups.get(shot).map_or(app.cam, |setup| setup.camera);
    completed_at_camera(app, shot, camera)
}

fn image_source(app: &SolveApp, shot: &str) -> Option<ImageSource> {
    completed_shot_job(app, shot).map(ImageSource::Completed).or_else(|| {
        let camera = app.session.doc.render.setups.get(shot)?.camera;
        app.render_workspace.thumbnails.has_provisional(app.session.uid, shot, camera).then_some(ImageSource::Provisional)
    })
}

pub(super) fn shot_menu(app: &SolveApp, shot: &str, source: Option<ImageSource>) -> [ui_kit::Item; 2] {
    let mut delete = ui_kit::Item::action("render.shot.remove", tr!(app, "ui.delete"), "delete");
    delete.danger = true;
    delete.aliases.push(format!("render:shots:delete:{shot}"));
    let mut export = ui_kit::Item::action("render.export", tr!(app, "render.export_image_label"), "export");
    export.enabled = source.is_some();
    export.aliases.push(format!("render:shots:export:{shot}"));
    if source == Some(ImageSource::Provisional) {
        export.tip = Some(tr!(app, "render.shots_export_provisional").to_string());
    }
    [delete, export]
}

pub(crate) fn shared_shots(app: &mut SolveApp, ui: &mut egui::Ui, flow: Flow, inline: bool) {
    super::thumbnails::refresh(app, ui.ctx());
    let status = app.render_workspace.view.job.and_then(|job| app.session.render_job_handle(job).ok()).and_then(|handle| handle.status().ok());
    let progress = status
        .as_ref()
        .filter(|s| matches!(s.progress.phase, Phase::Queued | Phase::Preparing | Phase::Running | Phase::Encoding | Phase::Cancelling))
        .map(|s| (s.progress.done as f64 / s.progress.total.max(1) as f64).clamp(0.0, 1.0) as f32);
    if progress.is_some() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
    }
    let ready = super::job_ready(app, "render.start");
    let draft = &app.render_workspace.view.draft;
    let size_label = format!("{} × {}", draft.width, draft.height);
    let completed = selected_shot_job(app)
        .and_then(|job| app.session.render_job_handle(job).ok())
        .and_then(|handle| handle.frame().ok().flatten())
        .map(|frame| frame.info.clone());
    let result_label = completed
        .as_ref()
        .map(|frame| {
            let label = tr!(
                "render.shots_result",
                number = &frame.job.serial.to_string(),
                width = &frame.width.to_string(),
                height = &frame.height.to_string()
            );
            if app.render_workspace.view.retained.iter().any(|r| r.frame.job == frame.job && r.stale) {
                tr!("render.results_stale_label", result = &label)
            } else {
                label
            }
        })
        .unwrap_or_else(|| tr!(app, "render.shots_no_result").to_string());
    let queue = app.session.render_queue_state();
    let queue_label = tr!("render.batch_status", running = &queue.running.to_string(), waiting = &queue.waiting.to_string());
    let (mut hide, mut start, mut save, mut chosen, mut size) = (false, false, false, None, None);
    let mut pause = None;
    let mut render_all = false;
    let mut visible = Vec::new();
    let mut delete = None;
    let mut export = None;
    let controls = |ui: &mut egui::Ui| {
        let t = Tokens::get();
        let render_label = tr!(app, "render.children.render_shot");
        // Preserve room for at least one choice. The queue/result metadata
        // remains accessible in More Actions when the strip is compact.
        let essential = ui_kit::icon_label_width(ui, render_label, Some("play"), true)
            + ui_kit::ContentWidth::dropdown(ui, &[&size_label])
            + ui_kit::ContentWidth::dropdown(ui, &["⋯"])
            + t.control_height * 3.0
            + t.space_8 * 8.0
            + t.form_label_width;
        let metadata = ui_kit::ContentWidth::label(ui, &queue_label) + ui_kit::ContentWidth::label(ui, &result_label) + t.space_24;
        let compact = inline && ui.available_width() < essential + metadata;
        if inline {
            let response = ui_kit::strip_toggle(ui, true, solidcraft_ui_text::tr_label("Hide Shots strip"));
            crate::scenario::publish_target("render:shots:hide", response.rect);
            hide = response.clicked();
        }
        if !compact {
            let response = ui_kit::completion_text(ui, &queue_label, false);
            crate::scenario::publish_rect("render:shots:queue", response.rect);
        }
        let response = ui_kit::icon_label_action(ui, render_label, Some("play"), ready.is_ok(), true);
        let response = if let Err(reason) = &ready { response.backing_on_disabled_hover_text(reason) } else { response };
        crate::panel_runtime::register_content_focus(ui.ctx(), &response);
        #[cfg(not(target_arch = "wasm32"))]
        let response = response.backing_on_hover_ui(|ui| {
            let summary = super::inspector::final_request_summary(app, &super::single_image_params(app));
            ui.label(summary);
        });
        crate::scenario::publish_target("render:shots:render", response.rect);
        start = response.clicked();
        pause = super::ribbon::pause_control(app, ui, compact);
        let batch = ui_kit::compact_dropdown_menu(ui, "render_shots_actions", "⋯", |ui| {
            if compact {
                let response = ui_kit::completion_text(ui, &queue_label, false);
                crate::scenario::publish_rect("render:shots:queue", response.rect);
                let response = ui_kit::completion_text(ui, &result_label, completed.is_some());
                crate::scenario::publish_rect("render:shots:status", response.rect);
                ui.separator();
            }
            let ready = super::job_ready(app, "render.batch");
            let action = ui_kit::button(ui, tr!(app, "render.shots_render_all"), ui_kit::Button::Enabled(ready.is_ok()));
            crate::scenario::publish_target("render:shots:render-all", action.rect);
            render_all = action.clicked();
            if let Err(reason) = ready {
                action.backing_on_disabled_hover_text(format!("{reason}\n\n{}", tr!(app, "render.batch_current_settings_help")));
            } else {
                action.backing_on_hover_text(tr!(app, "render.batch_current_settings_help"));
            }
        });
        let actions = tr!(app, "render.shots_actions");
        batch.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, ui.is_enabled(), actions));
        let batch = if compact {
            batch.backing_on_hover_text(format!("{actions}\n{queue_label}\n{result_label}"))
        } else {
            batch.backing_on_hover_text(actions)
        };
        crate::panel_runtime::register_content_focus(ui.ctx(), &batch);
        crate::scenario::publish_target("render:shots:actions", batch.rect);
        let response = ui_kit::compact_dropdown_menu(ui, "render_shots_size", &size_label, |ui| {
            for (label, width, height) in SIZE_PRESETS {
                let text = format!("{label} · {width} × {height}");
                let mark = super::inspector::size_mark(app, &text, Some((u64::from(width), u64::from(height))));
                let available = super::inspector::size_available(app, width, height);
                let selected = !app.render_workspace.view.inspector.resolution.custom && draft.width == width && draft.height == height;
                let response = ui.add_enabled_ui(available, |ui| ui_kit::list_picker(ui, label, mark.as_deref().unwrap_or(&text), selected)).inner;
                let response = if !available {
                    response.backing_on_disabled_hover_text(super::inspector::size_selection_limit_reason(app, width, height))
                } else if mark.is_some() {
                    response.backing_on_hover_text(super::inspector::size_limit_reason(app, width, height))
                } else {
                    response
                };
                if response.clicked() {
                    if !selected {
                        size = Some((width, height));
                    }
                    ui.close();
                }
            }
        });
        let response = response.backing_on_hover_text(tr!(app, "render.shots_size_draft_help"));
        crate::panel_runtime::register_content_focus(ui.ctx(), &response);
        crate::scenario::publish_target("render:shots:size", response.rect);
        if !compact {
            let response = ui_kit::completion_text(ui, &result_label, completed.is_some());
            crate::scenario::publish_rect("render:shots:status", response.rect);
        }
    };
    let choices = |ui: &mut egui::Ui| {
        let label = tr!(app, "render.shots_new");
        let enabled = super::setups::snapshot(app).is_ok();
        let width = ui.available_width().min(ui.clip_rect().right() - ui.cursor().left());
        let response = if ui_kit::icon_label_width(ui, label, Some("plus"), false) > width {
            ui.add_enabled_ui(enabled, |ui| ui_kit::add_choice(ui, label)).inner
        } else {
            ui_kit::icon_label_action(ui, label, Some("plus"), enabled, false)
        };
        crate::panel_runtime::register_content_focus(ui.ctx(), &response);
        crate::scenario::publish_target("render:shots:save", response.rect);
        save = response.clicked();
        for name in app.session.doc.render.setups.keys() {
            let active = name == &app.render_workspace.view.name;
            let source = image_source(app, name);
            let provisional_label = (source == Some(ImageSource::Provisional)).then(|| format!("{name} · {}", tr!(app, "render.result_provisional")));
            let response = ui_kit::thumbnail_choice(
                ui,
                &format!("shot:{name}"),
                provisional_label.as_deref().unwrap_or(name),
                ui_kit::ThumbnailChoice {
                    texture: app.render_workspace.thumbnails.texture(name),
                    selected: active,
                    modified: active && camera_modified(app, name),
                    progress: if app.render_workspace.view.job_shot.as_ref() == Some(name) { progress } else { None },
                },
            );
            crate::panel_runtime::register_content_focus(ui.ctx(), &response);
            crate::scenario::publish_target(&format!("render:shots:setup:{name}"), response.rect);
            if visible.len() < super::thumbnails::LIMIT && response.rect.intersects(ui.clip_rect()) {
                visible.push(name.clone());
            }
            if response.clicked() {
                chosen = Some(name.clone());
            }
            let response = if let Some(label) = provisional_label { response.backing_on_hover_text(label) } else { response };
            if let Some(picked) = ui_kit::Menu::context_items(&response, &shot_menu(app, name, source)) {
                match picked.id.as_str() {
                    "render.shot.remove" => delete = Some(name.clone()),
                    "render.export" => export = source.map(|source| (name.clone(), source)),
                    _ => {}
                }
            }
        }
    };
    if !inline {
        let top = ui.cursor().top();
        let rtl = crate::i18n::panel_direction(&app.preferences.language) == Direction::Rtl;
        let horizontal = if rtl { egui::Layout::right_to_left(egui::Align::Center) } else { egui::Layout::left_to_right(egui::Align::Center) };
        let horizontal = horizontal.with_main_wrap(true);
        let choices_layout =
            if flow == Flow::Wide { horizontal } else { egui::Layout::top_down(if rtl { egui::Align::Max } else { egui::Align::Min }) };
        let tokens = Tokens::get();
        let output =
            egui::ScrollArea::vertical().id_salt("render_shots_contents").min_scrolled_height(0.0).auto_shrink([false, true]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = tokens.space_8;
                let row = egui::vec2(ui.available_width(), tokens.control_height);
                ui.allocate_ui_with_layout(row, horizontal, controls);
                ui.allocate_ui_with_layout(row, choices_layout, choices);
            });
        crate::panel_runtime::report_content_extent(ui, top, output.content_size.y, false);
    } else {
        ui_kit::Panel::strip_contents(ui, controls, choices);
    }
    app.render_workspace.thumbnails.show(visible, ui.ctx());
    if hide {
        let _ = app.run("view.shots_strip", json!({"visible":false}));
    }
    if start {
        app.start("render.start");
    }
    if let Some(paused) = pause
        && let Err(error) = super::ribbon::perform_pause(app, paused)
    {
        app.set_status(error, true);
    }
    if render_all {
        app.start("render.batch");
    }
    if save {
        app.start("render.settings.set");
    }
    if let Some(name) = chosen {
        super::switch_shot(app, name);
    }
    if let Some(name) = delete {
        super::inspector::shot_row_action(app, name, "render.shot.remove");
    }
    if let Some((name, source)) = export {
        match source {
            ImageSource::Completed(job) => super::export_image(app, job, false),
            ImageSource::Provisional => super::thumbnails::export_provisional(app, &name),
        }
    }
    // The strip edits the current render draft, not the saved shot. Use the
    // validated editor command rather than bypassing its limits/custom state.
    if let Some((width, height)) = size
        && let Err(error) = app.run("render.output.size", json!({"width":width,"height":height,"custom":false}))
    {
        app.set_status(error, true);
    }
}

pub(super) fn confirmation(app: &mut SolveApp, ctx: &egui::Context) {
    let Some(mut name) = app.render_workspace.view.save_shot_name.take() else { return };
    let valid = RenderSettings::validate_name(name.trim()).is_ok() && !app.session.doc.render.setups.contains_key(name.trim());
    let title = tr!(app, "render.shots_save").to_string();
    let cancel = tr!(app, "ui.cancel").to_string();
    let (closed, answer) =
        ui_kit::Confirm::new(egui::Id::unique("render_save_shot"), "save", &title).actions(&title, &cancel, None).show(ctx, valid, |ui| {
            ui_kit::text(ui, tr!(app, "render.shots_name_help"), ui_kit::Text::Note("render.shots_name_help"));
            ui_kit::row(ui, tr!(app, "render.shot_new_name"), |ui| {
                ui_kit::focused_text_field(ui, &mut name, "");
            });
        });
    if closed || answer == ui_kit::Action::Cancel {
        return;
    }
    if answer == ui_kit::Action::Ok {
        let previous = app.render_workspace.view.name.clone();
        app.render_workspace.view.name = name.trim().to_owned();
        if let Err(error) = super::setups::save(app) {
            app.render_workspace.view.name = previous;
            app.set_status(error, true);
        } else {
            return;
        }
    }
    app.render_workspace.view.save_shot_name = Some(name);
}
