//! Output choices are local to the Animation workspace. The CAD timeline never
//! reads them, and selecting a render preset does not edit the document.
use crate::render_quick_catalog::{QUALITY_IDS, QUICK_ENVIRONMENTS, QUICK_QUALITIES, SIZE_PRESETS};
use crate::{
    SolveApp,
    ui_kit::{self, BackingTooltipExt as _},
};
use serde_json::{Value, json};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Backend {
    Cad,
    Penumbra,
}

pub(crate) struct ExportSettings {
    backend: Backend,
    pub(crate) size: (u32, u32),
    custom: bool,
    quality: usize,
    environment: Option<String>,
    shot: Option<String>,
    studio_query: String,
    studios: Option<Vec<StudioChoice>>,
}

impl Default for ExportSettings {
    fn default() -> Self {
        Self::with_legacy_initial_resolution(true)
    }
}

pub(crate) enum Action {
    Cad,
    Video(crate::animation_video::Options),
}

impl ExportSettings {
    /// Apply the preference only when constructing a fresh set of workspace controls.
    pub(crate) fn with_legacy_initial_resolution(legacy: bool) -> Self {
        let size = if legacy { (800, 500) } else { (1920, 1080) };
        Self { backend: Backend::Cad, size, custom: legacy, quality: 1, environment: None, shot: None, studio_query: String::new(), studios: None }
    }

    #[cfg(test)]
    pub(crate) fn selected_studio(&self) -> Option<&str> {
        self.environment.as_deref()
    }

    pub(super) fn penumbra(&self) -> bool {
        self.backend == Backend::Penumbra
    }

    /// The fixed camera used outside authored clip coverage.
    pub(super) fn output_base_camera(&self, app: &SolveApp) -> solidcraft_viewport::Camera {
        if self.penumbra()
            && let Some(setup) = self.shot.as_ref().and_then(|name| app.session.doc.render.setups.get(name))
        {
            return setup.camera;
        }
        crate::viewport::inspection_camera(app)
    }

    fn select_backend(&mut self, backend: Backend) {
        self.backend = backend;
    }

    fn video_options(&self) -> crate::animation_video::Options {
        crate::animation_video::Options {
            size: self.size,
            quality: QUALITY_IDS[self.quality],
            environment: self.environment.clone(),
            shot: self.shot.clone(),
        }
    }

    fn max_side(&self) -> u32 {
        if self.backend == Backend::Cad { solidcraft_engine::schema::motion_animation::MAX_SIDE } else { 8192 }
    }

    fn accepts_cad_size(&self) -> bool {
        self.backend == Backend::Cad && (16..=self.max_side()).contains(&self.size.0) && (16..=self.max_side()).contains(&self.size.1)
    }

    fn accepts_video_size(&self) -> bool {
        let (w, h) = self.size;
        (16..=8192).contains(&w) && (16..=8192).contains(&h) && w % 2 == 0 && h % 2 == 0
    }

    // IDs, rather than presentation names or a copy of the numeric sampling budget.
    // The following Penumbra export slice consumes this plan with render.quality.prepare.
    #[cfg(test)]
    fn penumbra_options(&self) -> Value {
        json!({
            "width": self.size.0, "height": self.size.1,
            "quality": QUALITY_IDS[self.quality],
            "environment": self.environment.as_deref(),
        })
    }
}

fn pick(ui: &mut egui::Ui, target: &str, label: &str, selected: bool) -> bool {
    let r = ui_kit::list_picker(ui, target, label, selected);
    crate::scenario::publish_target(target, r.rect);
    r.clicked()
}

pub(crate) fn show(app: &SolveApp, ui: &mut egui::Ui, id: egui::Id, state: &mut ExportSettings, unavailable: Option<&str>) -> Option<Action> {
    ui.vertical(|ui| {
        let picker_width = ((ui.available_width() - 112.0) / 4.0).clamp(76.0, 174.0);
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            let backend = if state.backend == Backend::Cad { tr!(app, "animation.workspace.export_cad") } else { "Penumbra" };
            let response = ui_kit::bounded_dropdown_menu(ui, id.with("export_backend"), backend, picker_width, |ui| {
                for (value, label, target) in [
                    (Backend::Cad, tr!(app, "animation.workspace.export_cad"), "animation:export:cad"),
                    (Backend::Penumbra, "Penumbra", "animation:export:penumbra"),
                ] {
                    if pick(ui, target, label, state.backend == value) {
                        state.select_backend(value);
                    }
                }
            });
            crate::scenario::publish_target("animation:export:backend", response.rect);

            let matched = SIZE_PRESETS.iter().find(|(_, _, size)| !state.custom && *size == Some(state.size));
            let (w, h) = state.size;
            let response = ui_kit::bounded_dropdown_menu(ui, id.with("export_size"), &format!("{w} × {h}"), picker_width, |ui| {
                for (key, label, size) in SIZE_PRESETS {
                    let title = size.map_or_else(|| app.tr_by_id(label).to_owned(), |(w, h)| format!("{} · {w} × {h}", app.tr_by_id(label)));
                    let max = state.max_side();
                    let allowed = size.is_none_or(|(w, h)| w <= max && h <= max);
                    if ui
                        .add_enabled_ui(allowed, |ui| {
                            pick(ui, &format!("animation:export:size:{key}"), &title, matched.is_some_and(|(selected, _, _)| *selected == key))
                        })
                        .inner
                    {
                        state.custom = size.is_none();
                        if let Some(size) = size {
                            state.size = size;
                        }
                    }
                }
            });
            crate::scenario::publish_target("animation:export:size", response.rect);

            if state.backend == Backend::Penumbra {
                let quality = app.tr_by_id(QUICK_QUALITIES[state.quality].1);
                let response = ui_kit::bounded_dropdown_menu(ui, id.with("export_quality"), quality, picker_width, |ui| {
                    for (i, (key, label)) in QUICK_QUALITIES.into_iter().enumerate() {
                        if pick(ui, &format!("animation:export:quality:{key}"), app.tr_by_id(label), state.quality == i) {
                            state.quality = i;
                        }
                    }
                });
                crate::scenario::publish_target("animation:export:quality", response.rect);
                let reason = unavailable
                    .or_else(|| (!crate::render_workspace::animation_video_available(app)).then(|| tr!(app, "render.gpu_unavailable")))
                    .or_else(|| (!state.accepts_video_size()).then(|| tr!(app, "animation.export.even_dimensions")));
                let button = ui_kit::compact_icon_label_button(ui, tr!(app, "animation.workspace.export_mp4"), "export", reason.is_none());
                let button = if let Some(reason) = reason { button.backing_on_disabled_hover_text(reason) } else { button };
                crate::scenario::publish_target("animation:export:video", button.rect);
                if button.clicked() {
                    action = Some(Action::Video(state.video_options()));
                }
            } else {
                let reason = unavailable.or_else(|| (!state.accepts_cad_size()).then(|| tr!(app, "animation.export.cad_dimensions")));
                let button = ui_kit::compact_icon_label_button(ui, tr!(app, "animation.workspace.export_viewport"), "export", reason.is_none());
                let button = if let Some(reason) = reason { button.backing_on_disabled_hover_text(reason) } else { button };
                crate::scenario::publish_target("animation:export:viewport", button.rect);
                if button.clicked() {
                    action = Some(Action::Cad);
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            if state.backend == Backend::Penumbra {
                show_studios(app, ui, id, state);
                let shot = state.shot.clone().unwrap_or_else(|| tr!(app, "animation.workspace.export_current_view").to_owned());
                let response = ui_kit::bounded_dropdown_menu(ui, id.with("animation_export_shot"), &shot, picker_width, |ui| {
                    if pick(ui, "animation:export:shot:current", tr!(app, "animation.workspace.export_current_view"), state.shot.is_none()) {
                        state.shot = None;
                    }
                    for (name, setup) in &app.session.doc.render.setups {
                        if !matches!(setup.job, Some(solidcraft_engine::doc::render_settings::RenderJob::GpuPath { .. })) {
                            continue;
                        }
                        if pick(ui, &format!("animation:export:shot:{name}"), name, state.shot.as_ref() == Some(name)) {
                            state.shot = Some(name.to_owned());
                        }
                    }
                });
                crate::scenario::publish_target("animation:export:shot", response.rect);
            }
            if state.custom {
                let max = state.max_side();
                ui_kit::number_field_preserving(ui, &mut state.size.0, 16..=max, 1.0, " px");
                ui.label("×");
                ui_kit::number_field_preserving(ui, &mut state.size.1, 16..=max, 1.0, " px");
            }
        });
        action
    })
    .inner
}

const STUDIO_LIMIT: usize = 128;

#[derive(Debug, PartialEq, Eq)]
struct StudioChoice {
    id: String,
    name: String,
}

fn studio_choices(reply: &Value) -> Option<Vec<StudioChoice>> {
    let rows = reply.get("items")?.as_array()?;
    if reply.get("kind")?.as_str()? != "native_scenes"
        || reply.get("offset")?.as_u64()? != 0
        || !reply.get("next_offset")?.is_null()
        || reply.get("total")?.as_u64()? != rows.len() as u64
        || rows.len() > STUDIO_LIMIT
    {
        return None;
    }
    let mut ids = std::collections::BTreeSet::new();
    rows.iter()
        .map(|row| {
            let id = row.get("id")?.as_str()?;
            let name = row.get("name")?.as_str()?;
            if !id.starts_with("NATIVE-STUDIO-")
                || id.len() > 128
                || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                || name.trim().is_empty()
                || row["projection"]["status"].as_str()? != "native_composition"
                || !ids.insert(id)
            {
                return None;
            }
            Some(StudioChoice { id: id.to_owned(), name: name.to_owned() })
        })
        .collect()
}

fn list_studios(session: &solidcraft_engine::Session) -> Option<Vec<StudioChoice>> {
    let reply = session
        .scratch()
        .execute("render.library.list", &json!({"kind":"native_scenes","availability":"usable","offset":0,"limit":STUDIO_LIMIT}))
        .ok()?;
    studio_choices(&reply)
}

fn studio_label<'a>(app: &'a SolveApp, studio: &'a StudioChoice) -> &'a str {
    QUICK_ENVIRONMENTS.iter().find(|row| row.2 == studio.id).map_or(studio.name.as_str(), |row| app.tr_by_id(row.1))
}

fn studio_matches(studio: &StudioChoice, local_label: &str, folded_query: &str) -> bool {
    folded_query.is_empty()
        || local_label.to_lowercase().contains(folded_query)
        || studio.name.to_lowercase().contains(folded_query)
        || studio.id.to_ascii_lowercase().contains(folded_query)
}

fn show_studios(app: &SolveApp, ui: &mut egui::Ui, id: egui::Id, state: &mut ExportSettings) {
    let title = tr!(app, "render.stage_panels.studios");
    let selection = state.environment.as_deref().map_or_else(
        || tr!(app, "animation.workspace.export_scene"),
        |key| state.studios.as_deref().unwrap_or_default().iter().find(|studio| studio.id == key).map_or(key, |studio| studio.name.as_str()),
    );
    let caption = ui_kit::ellipsize_middle(ui, &format!("{title} · {selection}"), egui::FontId::default(), 145.0);
    let response = ui_kit::compact_icon_label_button(ui, &caption, "render_lighting_presets", true)
        .backing_on_hover_text(format!("{}\n{selection}", tr!(app, "render.stage_panels.subtitle_studio")));
    let opened = response.clicked();
    crate::scenario::publish_target("animation:export:environment", response.rect);
    if response.clicked() && state.studios.as_ref().is_some_and(Vec::is_empty) {
        state.studios = None;
    }
    ui_kit::Container::new(ui.ctx(), ui_kit::Surface::Popup).menu(&response).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(
        |ui| {
            ui.set_min_width(210.0);
            if state.studios.is_none() {
                state.studios = Some(list_studios(&app.session).unwrap_or_default());
            }
            if pick(ui, "animation:export:environment:scene", tr!(app, "animation.workspace.export_scene"), state.environment.is_none()) {
                state.environment = None;
                ui.close();
                return;
            }
            let search_hint = tr!(app, "render.stage_panels.search_studios");
            let search =
                ui_kit::search_field(ui, id.with("animation_studio_search"), &mut state.studio_query, search_hint).backing_on_hover_text(search_hint);
            crate::scenario::publish_target("animation:export:studio-search", search.rect);
            if opened {
                search.request_focus();
            }
            let extent = state.studio_query.char_indices().nth(128).map_or(state.studio_query.len(), |(offset, _)| offset);
            state.studio_query.truncate(extent);
            let query = state.studio_query.trim().to_lowercase();
            // Match the native catalog name, local aliases and stable IDs.
            // A unique filtered result can also be chosen with Enter from search.
            let matches: Vec<_> = state
                .studios
                .as_deref()
                .unwrap_or_default()
                .iter()
                .filter(|studio| studio_matches(studio, studio_label(app, studio), &query))
                .collect();
            if !query.is_empty()
                && matches.len() == 1
                && (search.has_focus() || search.lost_focus())
                && ui.input(|input| input.key_pressed(egui::Key::Enter))
            {
                state.environment = Some(matches[0].id.clone());
                ui.close();
                return;
            }
            let mut shown = false;
            egui::ScrollArea::vertical().id_salt(id.with("studio_catalog")).max_height(148.0).show(ui, |ui| {
                for studio in matches {
                    let label = studio.name.as_str();
                    shown = true;
                    let key = QUICK_ENVIRONMENTS.iter().find(|row| row.2 == studio.id).map_or(studio.id.as_str(), |row| row.0);
                    if pick(ui, &format!("animation:export:environment:{key}"), label, state.environment.as_deref() == Some(studio.id.as_str())) {
                        state.environment = Some(studio.id.clone());
                        ui.close();
                    }
                }
            });
            if !shown {
                ui.small(tr!(app, "render.library_empty"));
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_studio_catalog_shares_render_names_and_stable_ids() {
        let studios = list_studios(&solidcraft_engine::Session::default()).expect("complete native Render catalog");
        assert!(studios.len() > QUICK_ENVIRONMENTS.len());
        assert!(studios.iter().any(|studio| studio.id == "NATIVE-STUDIO-025"));
        let studio = &studios[0];
        assert!(studio_matches(studio, "Saló", "saló"));
        assert!(studio_matches(studio, "Saló", &studio.name.to_lowercase()));
        assert!(studio_matches(studio, "Saló", &studio.id.to_ascii_lowercase()));
        assert!(!studio_matches(studio, "Saló", "no-studio-with-this-name"));
    }

    #[test]
    fn initial_resolution_can_opt_out_without_resetting_size_on_engine_switch() {
        for (legacy, initial) in [(false, (1920, 1080)), (true, (800, 500))] {
            let mut s = ExportSettings::with_legacy_initial_resolution(legacy);
            assert!(s.backend == Backend::Cad);
            assert_eq!(s.size, initial);
            assert_eq!(s.custom, legacy);
            s.select_backend(Backend::Penumbra);
            assert_eq!(s.size, initial);

            s.size = (1366, 768);
            s.custom = true;
            s.select_backend(Backend::Cad);
            assert_eq!(s.size, (1366, 768));
            s.select_backend(Backend::Penumbra);
            assert_eq!(s.size, (1366, 768));
            assert!(s.custom);
        }
    }

    #[test]
    fn quality_and_environment_do_not_change_resolution() {
        let mut s = ExportSettings::default();
        assert_eq!(s.penumbra_options(), json!({"width":800,"height":500,"quality":"Q-002","environment":null}));
        s.quality = 2;
        s.environment = Some("NATIVE-STUDIO-025".into());
        assert_eq!(s.penumbra_options(), json!({"width":800,"height":500,"quality":"Q-003","environment":"NATIVE-STUDIO-025"}));
        s.size = (7680, 4320);
        assert!(!s.accepts_cad_size());
    }
}
