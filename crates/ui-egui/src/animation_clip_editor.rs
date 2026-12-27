//! Native camera source placements: edit only the placement, not the sampled curve.
use super::{TimeAxis, TimelineRange, key_lane_height, key_lane_left_inset};
use crate::{
    SolveApp,
    ui_kit::{self, BackingTooltipExt as _},
};
use serde_json::{Value, json};
use solidcraft_engine::doc::{
    motion::{MotionStudy, StudyEasing},
    motion_camera_clip::{CameraClips, edit::Change},
    motion_preset_plan::{ClipPlacement, Interval, Owner},
    study_camera::StudyCameraKey,
};
use solidcraft_theme::Tokens;
#[derive(Default)]
pub(super) struct State {
    pub(super) open: bool,
    selected: Option<u64>,
    duration: Option<f64>,
    fade_duration: Option<(u64, u64, f64)>,
    // Revision, selected key, edited frame and amount.
    explode_key: Option<(u64, usize, f64, f64)>,
}
#[derive(Clone, Copy)]
enum Handle {
    Start,
    Move,
    End,
}
#[derive(Clone, Copy)]
struct Drag {
    owner: Owner,
    origin: f32,
    frames_per_pixel: f64,
    handle: Handle,
    placement: ClipPlacement,
}

// The toolbar handles shortcuts before the timeline draws. Keep Escape
// local to a live camera drag, including a release in this input frame.
pub(crate) fn clip_drag_active(ctx: &egui::Context) -> bool {
    [ctx.dragged_id(), ctx.drag_stopped_id()].into_iter().flatten().any(|id| ctx.data(|d| d.get_temp::<Drag>(id).is_some()))
}

pub(super) struct Track<'a> {
    pub study: &'a MotionStudy,
    pub editable: bool,
    pub snap: bool,
}

impl Drag {
    fn operation(self, film: &CameraClips, steps: u32, owner: Owner, x: f32, snap: bool) -> Option<Value> {
        if owner != self.owner {
            return None;
        }
        let delta = f64::from(x - self.origin) * self.frames_per_pixel;
        // Match key and caption drags: snap the displacement, never the existing
        // endpoints. At pointer precision a fractional shift can be added to both
        // ends in f64 without losing the source offsets required by move_clip.
        let delta = if snap { delta.round() } else { f64::from(delta as f32) };
        if !delta.is_finite() || delta == 0.0 {
            return None;
        }
        let clip = self.placement.id;
        let old = self.placement.visible;
        let change = match self.handle {
            Handle::Start => Change::Trim { start: old.start + delta, end: old.end },
            Handle::Move => Change::Move { start: old.start + delta },
            Handle::End => Change::Trim { start: old.start, end: old.end + delta },
        };
        // On release only, use the same bounds, collision and fade rules as motion.study.
        let edited = film.edit(steps, owner, clip, change).ok()?;
        let visible = edited.clips.iter().find(|c| c.id == clip)?.visible;
        if visible == old {
            return None;
        }
        Some(match self.handle {
            Handle::Move => json!({"op":"move","clip":clip,"start":visible.start}),
            _ => json!({"op":"trim","clip":clip,"start":visible.start,"end":visible.end}),
        })
    }
}

struct ClipGeometry {
    bounds: egui::Rect,
    middle: egui::Rect,
    fade: Option<[egui::Pos2; 2]>,
}

impl ClipGeometry {
    fn new(axis: TimeAxis, lane: egui::Rect, clip: Interval, fade_duration: Option<f64>, max_grip: f32) -> Option<Self> {
        let start = clip.start.max(axis.first());
        let end = clip.end.min(axis.end());
        if start >= end {
            return None;
        }
        let x = |step| axis.x(lane.left(), lane.right(), step);
        let bounds = egui::Rect::from_min_max(egui::pos2(x(start), lane.top()), egui::pos2(x(end), lane.bottom()));
        if !bounds.is_positive() {
            return None;
        }
        // Only a real cut can be trimmed. The viewport boundary belongs to
        // the movable body when the corresponding clip edge is offscreen.
        let grip = (bounds.width() / 4.0).min(max_grip);
        let mut middle = bounds;
        if start == clip.start {
            middle.min.x += grip;
        }
        if end == clip.end {
            middle.max.x -= grip;
        }
        // Interpolate on the original fade interval, then clip to the window.
        let fade = fade_duration.and_then(|duration| {
            let stop = end.min(clip.start + duration);
            if start >= stop || x(start) >= x(stop) {
                return None;
            }
            let point = |step: f64| {
                let progress = ((step - clip.start) / duration).clamp(0.0, 1.0) as f32;
                egui::pos2(x(step), egui::lerp(bounds.bottom()..=bounds.top(), progress))
            };
            Some([point(start), point(stop)])
        });
        Some(Self { bounds, middle, fade })
    }

    fn segments(&self) -> impl Iterator<Item = (Handle, &'static str, egui::Rect)> {
        [
            (Handle::Start, "start", egui::Rect::from_min_max(self.bounds.min, self.middle.left_bottom())),
            (Handle::Move, "move", self.middle),
            (Handle::End, "end", egui::Rect::from_min_max(self.middle.right_top(), self.bounds.max)),
        ]
        .into_iter()
        .filter(|(_, _, rect)| rect.is_positive())
    }
}

// Follow only an explicit Properties choice. Moving the playhead as well
// would lose the destination of Duplicate at cursor.
fn reveal_clip(range: &mut TimelineRange, steps: u32, clip: Interval) {
    let last = f64::from(steps.max(1));
    if clip.end <= range.start() * last || clip.start >= range.end() * last {
        let center = (clip.start + clip.end) / (2.0 * last);
        range.pan(center - (range.start() + range.end()) * 0.5);
    }
}

impl State {
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }
    pub(super) fn select_explode(&mut self, revision: u64, index: usize, point: (f64, f64)) {
        self.open = true;
        self.explode_key = Some((revision, index, point.0, point.1));
    }

    fn explode_controls(&mut self, app: &SolveApp, ui: &mut egui::Ui, study: &MotionStudy, enabled: bool) -> Option<Value> {
        let track = study.explode.as_ref()?;
        let revision = app.session.revision;
        let packet = |op: Value| json!({"study":study.id,"explode":{"revision":revision,"operation":op}});
        ui.strong(tr!(app, "animation.explode.edit"));
        for (i, &point) in track.keys.iter().enumerate() {
            let label = format!("{:.2} f · {:.1}%", point.0, point.1 * 100.0);
            let id = format!("animation:explode:select:{i}");
            let button = ui_kit::list_picker(ui, &id, &label, self.explode_key.is_some_and(|(r, j, _, _)| r == revision && j == i));
            crate::scenario::publish_target(&id, button.rect);
            if button.clicked() {
                self.select_explode(revision, i, point);
            }
        }
        let mut result = None;
        ui.add_enabled_ui(enabled, |ui| {
            if let Some((r, i, at, amount)) = &mut self.explode_key
                && *r == revision
                && *i < track.keys.len()
            {
                ui.label(tr!(app, "animation.explode.time"));
                ui_kit::number_field(ui, at, 0.0..=f64::from(study.steps), 1.0, " f");
                ui.label(tr!(app, "animation.explode.amount"));
                ui_kit::number_field(ui, amount, 0.0..=1.0, 0.01, "");
                let valid = (*i == 0 || track.keys[*i - 1].0 < *at) && track.keys.get(*i + 1).is_none_or(|k| k.0 > *at);
                let apply = ui_kit::text_button(ui, tr!(app, "ui.apply"), valid && track.keys[*i] != (*at, *amount));
                crate::scenario::publish_target("animation:explode:apply", apply.rect);
                if apply.clicked() {
                    let mut keys = track.keys.clone();
                    keys[*i] = (*at, *amount);
                    result = Some(packet(json!({"op":"edit","keys":keys})));
                }
            }
            let remove = ui_kit::text_button(ui, tr!(app, "animation.tracks.delete"), true);
            crate::scenario::publish_target("animation:explode:delete", remove.rect);
            if remove.clicked() {
                result = Some(packet(json!({"op":"delete"})));
            }
        });
        result
    }

    fn packet(app: &SolveApp, study: &MotionStudy, op: Value) -> Value {
        json!({"study":study.id,"camera_clip":{"revision":app.session.revision,"operation":op}})
    }
    pub(super) fn controls(
        &mut self,
        app: &SolveApp,
        ui: &mut egui::Ui,
        study: &MotionStudy,
        cursor: f64,
        range: &mut TimelineRange,
        enabled: bool,
    ) -> Option<Value> {
        ui.strong(tr!(app, "animation.quick.create"));
        let film = study.camera_clips.as_ref();
        let until =
            film.into_iter().flat_map(|f| &f.clips).map(|c| c.visible.start).filter(|&start| start > cursor).fold(f64::from(study.steps), f64::min);
        let duration = self.duration.get_or_insert((until - cursor).clamp(1.0, 24.0));
        *duration = duration.clamp(1.0, f64::from(study.steps.max(1)));
        ui.add_enabled_ui(enabled, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(tr!(app, "animation.clips.duration"));
                ui_kit::number_field(ui, duration, 1.0..=f64::from(study.steps.max(1)), 1.0, " f");
            });
        });
        let length = *duration;
        let fits = enabled && cursor >= 0.0 && length >= 2.0 && cursor + length <= f64::from(study.steps);
        let free_camera = study.camera_keys.is_empty()
            && film.is_none_or(|f| f.clips.iter().all(|c| c.visible.end <= cursor || c.visible.start >= cursor + length));
        if study.explode.is_some() {
            if let Some(packet) = self.explode_controls(app, ui, study, enabled) {
                return Some(packet);
            }
        } else if app.session.can_add_study_explosion(study) {
            for (op, label) in [
                ("sequence", tr!(app, "animation.quick_create.explode")),
                ("reassemble", tr!(app, "animation.quick_create.explode_return")),
                ("orbit", tr!(app, "animation.quick_create.explode_orbit")),
            ] {
                let b = ui_kit::text_button(ui, label, fits && (op != "orbit" || free_camera));
                crate::scenario::publish_target(&format!("animation:quick:explode:{op}"), b.rect);
                if b.clicked() {
                    let mut operation = json!({"op":op,"at":cursor,"duration":length});
                    if op == "orbit" {
                        operation["camera"] = json!(crate::viewport::inspection_camera(app));
                        operation["name"] = json!(label);
                    }
                    return Some(json!({"study":study.id,"explode":{"revision":app.session.revision,"operation":operation}}));
                }
            }
        }
        let mut demonstration = None;
        let axes = app
            .session
            .doc
            .assembly
            .joints
            .iter()
            .flat_map(|joint| (0..joint.kind.dofs().len()).map(move |index| (joint, index)))
            .filter(|(joint, index)| app.session.demonstration_range(study, joint.id, *index).is_some());
        if axes.clone().next().is_some() {
            ui.add_enabled_ui(fits,|ui|{
                let menu = ui_kit::compact_dropdown_menu(ui,("demonstration",study.id),tr!(app,"animation.quick.demonstrate"),|ui|{
                    egui::ScrollArea::vertical().max_height(Tokens::get().control_height * 8.0).show(ui,|ui|{
                        for (joint,index) in axes {
                            let handle = format!("animation:quick:joint:{}:{index}",joint.id);
                            let label = format!("{} · {}",joint.name,index+1);
                            for orbit in [false, true] {
                                if orbit && !free_camera {
                                    continue;
                                }
                                let (id, title) = if orbit {
                                    (format!("{handle}:orbit"), format!("{label} + {}", tr!(app, "animation.quick.orbit")))
                                } else {
                                    (handle.clone(), label.clone())
                                };
                                let b = ui_kit::list_picker(ui, &id, &title, false);
                                crate::scenario::publish_target(&id, b.rect);
                                if b.clicked() {
                                    let mut op = json!({"revision":app.session.revision,"joint":joint.id,"index":index,"at":cursor,"duration":length});
                                    if orbit {
                                        op["orbit"] = json!({"camera":crate::viewport::inspection_camera(app),"name":title});
                                    }
                                    demonstration = Some(json!({"study":study.id,"demonstrate_movement":op}));
                                    ui.close();
                                }
                            }
                        }
                    });
                });
                crate::scenario::publish_target("animation:quick:demonstrate",menu.rect);
            });
        }
        if demonstration.is_some() {
            return demonstration;
        }
        if !study.camera_keys.is_empty() {
            let b =
                ui_kit::text_button(ui, tr!(app, "animation.clips.convert"), enabled).backing_on_hover_text(tr!(app, "animation.clips.convert_help"));
            crate::scenario::publish_target("animation:clip:convert", b.rect);
            if b.clicked() {
                return Some(Self::packet(app, study, json!({"op":"convert_keys"})));
            }
            return None;
        }
        let can_add = enabled && cursor >= 0.0 && cursor + length <= f64::from(study.steps) && free_camera;
        let orbit = ui_kit::text_button(ui, tr!(app, "animation.quick.orbit"), can_add && length >= 2.0)
            .backing_on_hover_text(tr!(app, "animation.quick.orbit_help"))
            .backing_on_disabled_hover_text(tr!(app, "animation.quick.orbit_space"));
        crate::scenario::publish_target("animation:quick:orbit", orbit.rect);
        if orbit.clicked() {
            let camera = crate::viewport::inspection_camera(app);
            // Yaw stays unwrapped in StudyCameraKey so a full revolution does not
            // collapse to the shortest rotation between identical orientations.
            let keys = [0.0, 1.0].map(|at| {
                let mut pose = camera;
                pose.yaw += at * std::f64::consts::TAU;
                StudyCameraKey { at, camera: pose, easing: StudyEasing::Linear, name: String::new() }
            });
            return Some(Self::packet(
                app,
                study,
                json!({"op":"insert","at":cursor,"duration":length,"name":tr!(app,"animation.quick.orbit"),"keys":keys}),
            ));
        }
        let freeze = ui_kit::text_button(ui, tr!(app, "animation.clips.freeze"), can_add);
        crate::scenario::publish_target("animation:clip:freeze", freeze.rect);
        if freeze.clicked() {
            let camera = crate::viewport::inspection_camera(app);
            let keys = [0.0, 1.0].map(|at| StudyCameraKey { at, camera, easing: StudyEasing::Step, name: String::new() });
            return Some(Self::packet(
                app,
                study,
                json!({"op":"insert","at":cursor,"duration":length,"name":tr!(app,"animation.clips.freeze"),"keys":keys}),
            ));
        }
        let film = film?;
        ui.strong(tr!(app, "animation.clips.edit"));
        for clip in &film.clips {
            let name = film.sources.iter().find(|s| s.id == clip.source_id).map_or("Camera", |s| s.name.as_str());
            let label = format!("{name} · {:.2}–{:.2} s", clip.visible.start / 24.0, clip.visible.end / 24.0);
            if ui_kit::list_picker(ui, &format!("animation:clip:select:{}", clip.id), &label, self.selected == Some(clip.id)).clicked() {
                self.selected = Some(clip.id);
                reveal_clip(range, study.steps, clip.visible);
            }
        }
        let clip = film.clips.iter().find(|c| Some(c.id) == self.selected)?;
        let mut result = None;
        ui.horizontal_wrapped(|ui| {
            let cut = ui_kit::text_button(ui, tr!(app, "animation.clips.split"), enabled && clip.visible.start < cursor && cursor < clip.visible.end);
            crate::scenario::publish_target("animation:clip:cut", cut.rect);
            if cut.clicked() {
                result = Some(Self::packet(app, study, json!({"op":"cut","clip":clip.id,"at":cursor})));
            }
            let duplicate = ui_kit::text_button(
                ui,
                tr!(app, "animation.selection.duplicate_at_cursor"),
                enabled && film.duplicate_placement(study.steps, clip.id, cursor).is_ok(),
            );
            crate::scenario::publish_target("animation:clip:duplicate", duplicate.rect);
            if duplicate.clicked() {
                result = Some(Self::packet(app, study, json!({"op":"duplicate","clip":clip.id,"at":cursor})));
            }
            let delete = ui_kit::text_button(ui, tr!(app, "ui.delete"), enabled);
            crate::scenario::publish_target("animation:clip:delete", delete.rect);
            if delete.clicked() {
                result = Some(Self::packet(app, study, json!({"op":"delete","clip":clip.id})));
                self.selected = None;
            }
        });
        let span = clip.visible.end - clip.visible.start;
        if span >= 2.0
            && let Some(left) = film.clips.iter().find(|c| c.visible.end == clip.visible.start)
        {
            let active = film.crossfades.iter().find(|fade| fade.right == clip.id);
            let revision = app.session.revision;
            if self.fade_duration.is_none_or(|(id, rev, _)| id != clip.id || rev != revision) {
                self.fade_duration = Some((clip.id, revision, active.map_or(6.0_f64.min(span), |fade| fade.duration)));
            }
            let duration = &mut self.fade_duration.as_mut().unwrap().2;
            ui.label(format!("MP4 · {}", tr!(app, "animation.clips.crossfade")));
            ui.add_enabled_ui(enabled, |ui| {
                ui_kit::number_field(ui, duration, 2.0..=span, 1.0, " f");
            });
            let apply = ui_kit::text_button(ui, tr!(app, "animation.clips.crossfade"), enabled && active.is_none_or(|f| f.duration != *duration));
            crate::scenario::publish_target("animation:clip:crossfade", apply.rect);
            if apply.clicked() {
                result = Some(Self::packet(app, study, json!({"op":"crossfade","left":left.id,"right":clip.id,"duration":*duration})));
            }
            if active.is_some() {
                let remove = ui_kit::text_button(ui, tr!(app, "animation.clips.remove_crossfade"), enabled);
                crate::scenario::publish_target("animation:clip:remove_crossfade", remove.rect);
                if remove.clicked() {
                    result = Some(Self::packet(app, study, json!({"op":"remove_crossfade","left":left.id,"right":clip.id})));
                }
            }
        }
        result
    }
    pub(super) fn lane(&mut self, app: &SolveApp, ui: &mut egui::Ui, width: f32, axis: TimeAxis, track: Track<'_>) -> Option<Value> {
        let Track { study, editable, snap } = track;
        let owner = Owner { document: app.session.uid, study: study.id, revision: app.session.revision };
        let enabled = editable && ui.is_enabled();
        let film = study.camera_clips.as_ref()?;
        if film.clips.is_empty() {
            return None;
        }
        let t = Tokens::get();
        let mut result = None;
        // A cut keeps the same source. A new action owns a separate lane,
        // with all lanes still sharing the single validated camera output.
        for source in &film.sources {
            let (row, _) = ui.allocate_exact_size(egui::vec2(width, key_lane_height(&t, true)), egui::Sense::hover());
            crate::scenario::publish_target(&format!("animation:tracks:camera:{}", source.id), row);
            if !ui.is_rect_visible(row) {
                continue;
            }
            let left = row.left() + key_lane_left_inset(width, &t);
            let right = row.right() - t.space_12;
            if right <= left {
                return None;
            }
            let p = ui.painter_at(row);
            p.rect_filled(row, t.radius_sm, t.panel);
            ui_kit::paint_anchored(
                &p,
                egui::pos2(row.left() + t.space_12, row.center().y),
                egui::Align2::LEFT_CENTER,
                ui_kit::ellipsize_middle(
                    ui,
                    &source.name,
                    egui::FontId::proportional(t.font_caption),
                    (left - row.left() - 2.0 * t.space_12).max(0.0),
                ),
                egui::FontId::proportional(t.font_caption),
                t.text,
            );
            let gutter = egui::Rect::from_min_max(row.min, egui::pos2(left, row.bottom()));
            if ui.interact(gutter, ui.scope_id().with(("camera_clip_gutter", source.id)), egui::Sense::click()).clicked() {
                self.open = true;
            }
            let lane = egui::Rect::from_min_max(egui::pos2(left, row.top() + t.space_2), egui::pos2(right, row.bottom() - t.space_2));
            for clip in film.clips.iter().filter(|c| c.source_id == source.id) {
                let fade = film.crossfades.iter().find(|fade| fade.right == clip.id).map(|fade| fade.duration);
                let Some(geometry) = ClipGeometry::new(axis, lane, clip.visible, fade, t.space_8) else { continue };
                let ink = if self.selected == Some(clip.id) { t.accent } else { t.selected_bg };
                p.rect_filled(geometry.bounds, t.radius_sm, ink);
                if let Some(line) = geometry.fade {
                    p.with_clip_rect(geometry.bounds).line_segment(line, egui::Stroke::new(1.0, t.text));
                }
                let middle = geometry.middle;
                let name = &source.name;
                p.with_clip_rect(middle).text(middle.center(), egui::Align2::CENTER_CENTER, name, egui::FontId::proportional(t.font_caption), t.text);
                for (handle, name, rect) in geometry.segments() {
                    let id = ui.scope_id().with((study.id, clip.id, name));
                    let hit = ui.interact(rect, id, egui::Sense::click_and_drag());
                    crate::scenario::publish_target(&format!("animation:clip:{}:{name}", clip.id), rect);
                    if hit.clicked() || hit.drag_started() {
                        self.selected = Some(clip.id);
                        self.open = true;
                        hit.request_focus();
                    }
                    if enabled
                        && hit.drag_started()
                        && let Some(origin) = ui.input(|i| i.pointer.press_origin())
                    {
                        ui.ctx().data_mut(|d| {
                            d.insert_temp(
                                id,
                                Drag {
                                    owner,
                                    origin: origin.x,
                                    frames_per_pixel: (axis.end() - axis.first()) / f64::from(right - left),
                                    handle,
                                    placement: *clip,
                                },
                            )
                        });
                    }
                    let cancel = !enabled || ui.input(|i| !i.focused || i.key_pressed(egui::Key::Escape));
                    if cancel || hit.drag_stopped() {
                        let drag = ui.ctx().data_mut(|d| {
                            let v = d.get_temp::<Drag>(id);
                            d.remove::<Drag>(id);
                            v
                        });
                        if !cancel
                            && let Some(drag) = drag
                            && let Some(at) = hit.interact_pointer_pos().or_else(|| ui.input(|i| i.pointer.latest_pos()))
                            && let Some(op) = drag.operation(film, study.steps, owner, at.x, snap)
                        {
                            result = Some(Self::packet(app, study, op));
                        }
                    }
                }
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_clip_reveal_respects_partial_visibility_and_clamps_at_both_ends() {
        let mut range = TimelineRange::new(1.0 / 64.0);
        range.set_start(0.25);
        range.set_end(0.5);
        let before = range;
        for (start, end) in [(0.0, 16.25), (31.75, 35.0), (16.0, 32.0), (1.0, 60.0)] {
            reveal_clip(&mut range, 64, Interval { start, end });
            assert_eq!(range, before);
        }
        // Touching the window at a single endpoint paints no clip body.
        reveal_clip(&mut range, 64, Interval { start: 8.0, end: 16.0 });
        assert_eq!((range.start(), range.end()), (4.0 / 64.0, 20.0 / 64.0));
        reveal_clip(&mut range, 64, Interval { start: 20.0, end: 22.5 });
        assert_eq!((range.start(), range.end()), (13.25 / 64.0, 29.25 / 64.0));
        reveal_clip(&mut range, 64, Interval { start: 0.0, end: 1.0 });
        assert_eq!((range.start(), range.end()), (0.0, 0.25));
        reveal_clip(&mut range, 64, Interval { start: 63.0, end: 64.0 });
        assert_eq!((range.start(), range.end()), (0.75, 1.0));
    }

    fn snap_fixture() -> (CameraClips, Drag) {
        use solidcraft_engine::doc::motion_camera_clip::Source;

        let keys = [0.0, 1.0].map(|at| StudyCameraKey { at, camera: Default::default(), easing: StudyEasing::Step, name: String::new() }).to_vec();
        let source = Source { id: 0, name: "View".into(), duration: 12.0, keys };
        let film = CameraClips::empty(1).insert(48, 6.25, source.clone()).unwrap().insert(48, 30.25, source).unwrap();
        let drag = Drag {
            owner: Owner { document: 1, study: 1, revision: 3 },
            origin: 100.0,
            frames_per_pixel: 0.125,
            handle: Handle::Move,
            placement: film.clips[0],
        };
        (film, drag)
    }

    #[test]
    fn camera_clip_snap_rounds_displacement_from_press_for_body_and_both_edges() {
        let (film, drag) = snap_fixture();
        let edit = |handle, x, snap| Drag { handle, ..drag }.operation(&film, 48, drag.owner, x, snap).unwrap();
        assert_eq!(edit(Handle::Move, 113.0, true), json!({"op":"move","clip":2,"start":8.25}));
        assert_eq!(edit(Handle::Start, 113.0, true), json!({"op":"trim","clip":2,"start":8.25,"end":18.25}));
        assert_eq!(edit(Handle::End, 87.0, true), json!({"op":"trim","clip":2,"start":6.25,"end":16.25}));
        assert_eq!(edit(Handle::Move, 113.0, false)["start"], 7.875);
        assert_eq!(edit(Handle::Start, 103.0, false)["start"], 6.625);
        assert_eq!(edit(Handle::End, 87.0, false)["end"], 16.625);
        // Pixel scales need not be binary fractions. Both offsets must survive an exact move.
        let scaled = Drag { frames_per_pixel: 48.0 / 917.0, ..drag };
        let start = scaled.operation(&film, 48, drag.owner, 123.0, false).unwrap()["start"].as_f64().unwrap();
        assert!((start - (6.25 + 23.0 * 48.0 / 917.0)).abs() < 1e-6);
    }

    #[test]
    fn camera_clip_snap_rejects_empty_stale_overlapping_and_disconnected_edits() {
        let (film, drag) = snap_fixture();
        for x in [100.0, 103.0, 97.0, 40.0, 201.0, f32::NAN] {
            assert!(drag.operation(&film, 48, drag.owner, x, true).is_none());
        }
        assert!(drag.operation(&film, 48, Owner { revision: 4, ..drag.owner }, 116.0, true).is_none());
        assert!(drag.operation(&film, 48, Owner { document: 2, ..drag.owner }, 116.0, true).is_none());
        let end = Drag { handle: Handle::End, ..drag };
        assert!(end.operation(&film, 48, drag.owner, 4.0, true).is_none());
        let joined = film.edit(48, drag.owner, 4, Change::Move { start: 18.25 }).unwrap();
        let faded = joined.set_crossfade(48, 2, 4, Some(4.0)).unwrap();
        assert!(end.operation(&joined, 48, drag.owner, 92.0, true).is_some());
        assert!(end.operation(&faded, 48, drag.owner, 92.0, true).is_none());
    }

    fn geometry(start: f64, end: f64) -> Option<ClipGeometry> {
        let mut axis = TimeAxis { last: 48.0, range: Default::default() };
        axis.range.set_start(start / axis.last);
        axis.range.set_end(end / axis.last);
        let lane = egui::Rect::from_min_max(egui::pos2(100.0, 10.0), egui::pos2(340.0, 34.0));
        ClipGeometry::new(axis, lane, Interval { start: 6.0, end: 30.0 }, Some(12.0), 8.0)
    }

    #[test]
    fn camera_clip_window_exposes_only_real_edges_and_keeps_the_body_movable() {
        assert!(geometry(0.0, 6.0).is_none());
        assert!(geometry(30.0, 48.0).is_none());
        let parts = |a, b| {
            let placement = geometry(a, b).unwrap();
            let segments: Vec<_> = placement.segments().collect();
            assert_eq!(segments.first().unwrap().2.left(), placement.bounds.left());
            assert_eq!(segments.last().unwrap().2.right(), placement.bounds.right());
            assert!(segments.windows(2).all(|pair| pair[0].2.right() == pair[1].2.left()));
            segments.iter().map(|(_, name, _)| *name).collect::<Vec<_>>()
        };
        assert_eq!(parts(0.0, 48.0), ["start", "move", "end"]);
        assert_eq!(parts(6.0, 30.0), ["start", "move", "end"]);
        assert_eq!(parts(12.0, 30.0), ["move", "end"]);
        assert_eq!(parts(6.0, 24.0), ["start", "move"]);
        assert_eq!(parts(12.0, 24.0), ["move"]);
        assert_eq!(parts(6.25, 29.75), ["move"]);
    }

    #[test]
    fn camera_clip_window_keeps_absolute_crossfade_progress() {
        // A 12-frame fade starting at frame 6 is halfway up the row at frame 12.
        let line = |a, b| geometry(a, b).unwrap().fade.unwrap();
        assert_eq!(line(6.0, 18.0), [egui::pos2(100.0, 34.0), egui::pos2(340.0, 10.0)]);
        assert_eq!(line(12.0, 24.0), [egui::pos2(100.0, 22.0), egui::pos2(220.0, 10.0)]);
        assert_eq!(line(9.0, 15.0), [egui::pos2(100.0, 28.0), egui::pos2(340.0, 16.0)]);
        assert!(geometry(18.0, 24.0).unwrap().fade.is_none());
        assert!(geometry(24.0, 30.0).unwrap().fade.is_none());
    }
}
