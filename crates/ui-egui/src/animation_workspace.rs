//! Experimental animation workspace entry for native motion tools.
//! The existing Motion Study dialog owns transport, editing, pose preview, and
//! timeline semantics. This module owns only selection and workspace navigation.

use crate::SolveApp;
use crate::animation_export_settings::{self, ExportSettings};
use crate::ui_kit::{self, BackingTooltipExt as _, HistoryTransport};
use serde_json::{Value, json};
use solidcraft_engine::panels::Direction;
use solidcraft_theme::Tokens;
use solidcraft_views::ViewKind;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};

#[path = "animation_movement_tools.rs"]
mod movement_tools;
use std::time::Duration;

pub(crate) fn enabled() -> bool {
    std::env::var_os("SOLIDCRAFT_EXPERIMENTAL_ANIMATION").as_deref() == Some(std::ffi::OsStr::new("1"))
}

pub(crate) fn available(app: &SolveApp) -> bool {
    enabled() && app.preferences.workspace_follows_view
}

pub(crate) fn active(app: &SolveApp) -> bool {
    available(app) && app.docs.views.active().kind == ViewKind::Animation
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Clip {
    Study(u64),
    Exploded(u64),
}

impl Clip {
    fn selector(self, back: bool) -> Value {
        match self {
            Self::Study(id) => json!({"study":id}),
            Self::Exploded(id) => json!({"view":id,"back":back}),
        }
    }
}

fn choose(clips: &[(Clip, String)], prior: Option<Clip>) -> Option<Clip> {
    prior.filter(|id| clips.iter().any(|(clip, _)| clip == id)).or_else(|| clips.first().map(|(clip, _)| *clip))
}

fn open_timeline(app: &mut SolveApp, selected: Option<Clip>, at: f64) {
    app.start("motion.study");
    if let Some(Clip::Study(id)) = selected
        && let Some(crate::dialogs::Kind::Motion(dialog)) = app.dialog.as_mut().map(|d| &mut d.kind)
    {
        match crate::dialogs_motion::preset(&app.session, dialog, &json!({"study":id})) {
            Ok(()) => {
                if let crate::dialogs_motion::Mo::MotionStudy { step, .. } = dialog {
                    *step = at;
                }
            }
            Err(error) => app.set_status(error, true),
        }
    }
}

const FPS: f64 = 24.0;
// Limit solver replay for interactive previews. The time ruler retains the
// native study duration; export is still the native command, not this cache.
const INTERACTIVE_LAST: usize = 120;

#[derive(Clone, Copy, PartialEq, Eq)]
struct PoseKey {
    owner: (u64, u64),
    revision: u64,
    clip: Clip,
    back: bool,
    index: usize,
    last: usize,
}

pub(crate) struct Pose {
    pub(crate) doc: Arc<solidcraft_engine::doc::Document>,
    pub(crate) world: Arc<solidcraft_engine::doc::ModelState>,
}

#[derive(Default)]
pub(crate) struct State {
    owner: Option<(u64, u64)>,
    selected: Option<Clip>,
    export: ExportSettings,
    ribbon_export: Option<(u64, Clip, animation_export_settings::Action)>,
    pub(crate) video: Option<crate::animation_video::Task>,
    back: bool,
    cursor: f64,
    playing: bool,
    looping: bool,
    timeline_panel: TimelinePanel,
    export_marks: Option<std::ops::Range<usize>>,
    pending_track_delete: Option<movement_tools::PendingDelete>,
    pending: Option<PendingPose>,
    shown: Option<(PoseKey, Pose)>,
    failed: Option<PoseKey>,
}

impl State {
    fn enter_owner(&mut self, owner: (u64, u64), legacy_size: bool) {
        if self.owner != Some(owner) {
            self.cancel_preview();
            // The old reply must still drain before starting a new solve.
            *self = Self {
                owner: Some(owner),
                pending: self.pending.take(),
                video: self.video.take(),
                timeline_panel: self.timeline_panel,
                export: ExportSettings::with_legacy_initial_resolution(legacy_size),
                ..Self::default()
            };
        }
    }

    pub(crate) fn cancel_unfocused(&mut self, owner: Option<(u64, u64)>) {
        if owner.is_none() || self.owner != owner {
            self.cancel_preview();
        }
    }

    pub(crate) fn cancel_preview(&mut self) {
        self.playing = false;
        if let Some(pending) = &self.pending {
            pending.cancel();
        }
    }
}

enum PoseError {
    Engine(String),
    NoPose,
}

enum PoseReply {
    Waiting,
    Current(Result<Pose, PoseError>),
    Stale,
}

struct PendingPose {
    key: PoseKey,
    cancelled: Arc<AtomicBool>,
    receiver: mpsc::Receiver<Result<Pose, PoseError>>,
}

impl PendingPose {
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    fn poll(&self, desired: Option<PoseKey>) -> PoseReply {
        if desired != Some(self.key) {
            self.cancel();
        }
        let current = !self.cancelled.load(Ordering::Relaxed);
        match self.receiver.try_recv() {
            Err(mpsc::TryRecvError::Empty) => PoseReply::Waiting,
            Ok(reply) if current => PoseReply::Current(reply),
            Err(mpsc::TryRecvError::Disconnected) if current => PoseReply::Current(Err(PoseError::NoPose)),
            _ => PoseReply::Stale,
        }
    }
}

impl Drop for PendingPose {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[derive(Clone, Copy, Default)]
struct TimelinePanel {
    minimized: bool,
    height: Option<f32>,
    floating_origin: Option<egui::Pos2>,
}

impl TimelinePanel {
    fn rect(self, bounds: egui::Rect, t: &Tokens) -> egui::Rect {
        if !bounds.is_positive() {
            return egui::Rect::from_min_size(bounds.min, egui::Vec2::ZERO);
        }
        let header = t.control_height + t.space_4 * 3.0 + t.space_6;
        let max_height = (bounds.height() * 0.62).max(header).min(bounds.height());
        let min_height = (header + t.control_height * 3.0 + t.space_16).min(max_height);
        let height =
            if self.minimized { header.min(max_height) } else { self.height.unwrap_or(t.control_height * 8.0).clamp(min_height, max_height) };
        let width = if self.floating_origin.is_some() { bounds.width().min(t.form_label_width * 7.5) } else { bounds.width() };
        let origin = self.floating_origin.unwrap_or(egui::pos2(bounds.left(), bounds.bottom() - height));
        let extent = bounds.max - egui::vec2(width, height);
        // Rectangular bounds can be thinner than the header on very small windows.
        let origin = egui::pos2(origin.x.clamp(bounds.left(), extent.x.max(bounds.left())), origin.y.clamp(bounds.top(), extent.y.max(bounds.top())));
        egui::Rect::from_min_size(origin, egui::vec2(width, height))
    }
}

/// Keep the drag anchored to its initial size/origin, even when a window edge
/// clamps it or the pointer leaves the grip.
fn panel_drag(ui: &egui::Ui, response: &egui::Response, initial: egui::Vec2, direction: egui::Vec2) -> Option<egui::Vec2> {
    let drag = response.id.with("animation_panel_drag");
    if response.drag_started() {
        ui.ctx().data_mut(|data| data.insert_temp(drag, initial));
    }
    if response.dragged() {
        let initial = ui.ctx().data(|data| data.get_temp::<egui::Vec2>(drag))?;
        let delta = response.interact_pointer_pos()? - ui.input(|input| input.pointer.press_origin())?;
        return Some(initial + delta * direction);
    }
    ui.ctx().data_mut(|data| data.remove::<egui::Vec2>(drag));
    None
}

fn frame_at(cursor: f64, duration_steps: u32) -> (usize, usize) {
    let source_last = duration_steps.max(1) as usize;
    let last = source_last.min(INTERACTIVE_LAST);
    let at = (cursor / source_last as f64).clamp(0.0, 1.0);
    ((last as f64 * at).round() as usize, last)
}

fn queue_pose(app: &SolveApp, key: PoseKey, window: egui::Context) -> PendingPose {
    let (send, receiver) = mpsc::sync_channel(1);
    let cancelled = Arc::new(AtomicBool::new(false));
    let stop = Arc::clone(&cancelled);
    let session = app.session.scratch();
    std::thread::spawn(move || {
        let cancelled = || stop.load(Ordering::Relaxed);
        let mut frame = None;
        let result = if cancelled() {
            Err(PoseError::NoPose)
        } else {
            session
                .visit_animation_poses(&key.clip.selector(key.back), key.last + 1, key.index..key.index + 1, cancelled, |_, pose| {
                    frame = Some(Pose { doc: pose.doc.clone(), world: pose.world_state()? });
                    Ok(())
                })
                .map_err(|error| PoseError::Engine(error.to_string()))
                .and_then(|_| frame.ok_or(PoseError::NoPose))
        };
        let _ = send.send(result);
        window.request_repaint();
    });
    PendingPose { key, cancelled, receiver }
}

type KeyTrack<'a> = &'a [(f64, f64)];

const EXPLODED_KEYS: &[(f64, f64)] = &[(0.0, 0.0), (40.0, 1.0), (80.0, 0.0)];

// Native motion tracks are ordered by time. Search them in place: the
// workspace never copies a dense study or writes keys from the ruler.
fn adjacent_key(tracks: &[KeyTrack<'_>], cursor: f64, last: f64, forward: bool) -> Option<f64> {
    tracks
        .iter()
        .filter_map(|track| {
            let at = track.partition_point(|(step, _)| if forward { *step <= cursor } else { *step < cursor });
            let index = if forward { at } else { at.checked_sub(1)? };
            track.get(index).map(|point| point.0).filter(|v| (0.0..=last).contains(v))
        })
        .reduce(|a, b| if forward { a.min(b) } else { a.max(b) })
}

fn nearby_key(tracks: &[KeyTrack<'_>], at: f64, last: f64, radius: f64) -> Option<f64> {
    tracks
        .iter()
        .flat_map(|track| {
            let at = track.partition_point(|(step, _)| *step < at);
            [at.checked_sub(1).and_then(|i| track.get(i)), track.get(at)]
        })
        .flatten()
        .map(|point| point.0)
        .filter(|key| (0.0..=last).contains(key) && (*key - at).abs() <= radius)
        .min_by(|a, b| (*a - at).abs().total_cmp(&(*b - at).abs()))
}

fn ruler_spacing(last: f64, width: f32) -> f64 {
    // At very short durations label frames; otherwise prefer clean fractions
    // of seconds and standard whole-second intervals.
    let target = last / f64::from((width / 90.0).floor().max(1.0));
    const INTERVALS: &[f64] = &[1.0, 2.0, 4.0, 6.0, 12.0, 24.0, 48.0, 120.0, 240.0, 480.0, 720.0, 1440.0, 2880.0, 7200.0];
    INTERVALS.iter().copied().find(|step| *step >= target).unwrap_or_else(|| (target / 14_400.0).ceil() * 14_400.0)
}

fn time_text(step: f64) -> String {
    format!("{:.2}", step / FPS).trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn key_bins(tracks: &[KeyTrack<'_>], last: f64, count: usize) -> Vec<Option<f64>> {
    let mut bins = vec![None; count + 1];
    let span = last / count as f64;
    for track in tracks {
        let start = track.partition_point(|(step, _)| *step < 0.0);
        let end = track.partition_point(|(step, _)| *step < last);
        if track.get(end).is_some_and(|point| point.0 == last) {
            bins[count] = Some(last);
        }
        let mut tail = &track[start..end.max(start)];
        while let Some(&(step, _)) = tail.first() {
            if !step.is_finite() {
                break;
            }
            let bin = ((step / span).floor() as usize).min(count - 1);
            let slot = &mut bins[bin];
            // Use one actual key as the representative, not the bin centre.
            if slot.is_none_or(|old| step < old) {
                *slot = Some(step);
            }
            let upper = (bin + 1) as f64 * span;
            let skip = tail.partition_point(|(s, _)| *s < upper).max(1);
            tail = &tail[skip..];
        }
    }
    bins
}

fn key_lane_height(t: &Tokens, track: bool) -> f32 {
    t.control_height + if track { t.space_4 } else { t.space_16 }
}

fn key_lane_left_inset(width: f32, t: &Tokens) -> f32 {
    // Share the same time origin between the ruler and every track.
    (width * 0.22).min(t.form_label_width) + t.space_12
}

#[derive(Clone, Copy)]
enum Lane<'a> {
    Ruler(Option<&'a std::ops::Range<usize>>),
    Joint(u64, usize),
}

fn key_lane(ui: &mut egui::Ui, width: f32, last: f64, cursor: f64, tracks: &[KeyTrack<'_>], label: &str, lane: Lane<'_>) -> Option<f64> {
    let t = Tokens::get();
    let inset = key_lane_left_inset(width, &t);
    if width <= inset + t.space_12 {
        return None;
    }
    let track = matches!(lane, Lane::Joint(..));
    let (r, hit) = ui.allocate_exact_size(egui::vec2(width, key_lane_height(&t, track)), egui::Sense::click_and_drag());
    let left = r.left() + inset;
    let right = r.right() - t.space_12;
    let y = if track { r.center().y } else { r.bottom() - t.space_10 };
    if let Lane::Joint(joint, dof) = lane {
        crate::scenario::publish_target(&format!("animation:tracks:joint:{joint}:{dof}"), r);
    } else {
        crate::scenario::publish_handle("animation:lane:start", egui::pos2(left, y));
        crate::scenario::publish_handle("animation:lane:end", egui::pos2(right, y));
    }
    // Time increases left to right, including with RTL chrome.
    let x_at = |step: f64| egui::lerp(left..=right, (step / last).clamp(0.0, 1.0) as f32);
    let step_at = |x: f32| f64::from(((x - left) / (right - left)).clamp(0.0, 1.0)) * last;
    let hover_radius = last * f64::from(t.space_8 / (right - left));
    let hovered_key = hit.hover_pos().filter(|p| (p.y - y).abs() <= t.space_8).and_then(|p| nearby_key(tracks, step_at(p.x), last, hover_radius));
    let painter = ui.painter_at(r);
    let accent = if ui.is_enabled() { t.accent } else { t.text_dim };
    let ruler_y = r.top() + t.space_8;
    let font = egui::FontId::monospace(t.font_small);
    painter.rect_filled(r, t.radius_sm, t.panel);
    painter.line_segment([egui::pos2(left, y), egui::pos2(right, y)], egui::Stroke::new(1.0, t.text_dim));
    if track {
        let title = ui_kit::ellipsize_middle(ui, label, egui::FontId::proportional(t.font_caption), (inset - 2.0 * t.space_12).max(0.0));
        ui_kit::paint_anchored(
            &painter,
            egui::pos2(r.left() + t.space_12, y),
            egui::Align2::LEFT_CENTER,
            title,
            egui::FontId::proportional(t.font_caption),
            t.text,
        );
    } else {
        let spacing = ruler_spacing(last, right - left);
        let mut tick = spacing;
        while tick < last && x_at(tick) < right - t.space_24 * 2.0 {
            let x = x_at(tick);
            painter.line_segment([egui::pos2(x, ruler_y + t.space_8), egui::pos2(x, y - t.space_6)], egui::Stroke::new(1.0, t.border));
            ui_kit::paint_anchored(&painter, egui::pos2(x, ruler_y), egui::Align2::CENTER_CENTER, time_text(tick), font.clone(), t.text_dim);
            tick += spacing;
        }
        if right - left >= 60.0 {
            ui_kit::paint_anchored(&painter, egui::pos2(left, ruler_y), egui::Align2::LEFT_CENTER, "0", font.clone(), t.text);
            ui_kit::paint_anchored(&painter, egui::pos2(right, ruler_y), egui::Align2::RIGHT_CENTER, format!("{} s", time_text(last)), font, t.text);
        }
    }

    if let Lane::Ruler(Some(marks)) = lane {
        for mark in [marks.start, marks.end] {
            let x = x_at(mark as f64);
            painter.line_segment([egui::pos2(x, ruler_y + t.space_8), egui::pos2(x, r.bottom())], egui::Stroke::new(t.space_2, t.text_dim));
        }
    }
    let x = x_at(cursor);
    let tip = if track { r.top() } else { ruler_y + t.space_6 };
    painter.line_segment([egui::pos2(x, tip), egui::pos2(x, r.bottom() - t.space_2)], egui::Stroke::new(1.5, accent));
    if !track {
        painter.add(egui::Shape::convex_polygon(
            vec![egui::pos2(x - 4.0, tip), egui::pos2(x + 4.0, tip), egui::pos2(x, tip + 5.0)],
            accent,
            egui::Stroke::NONE,
        ));
    }
    let count = (((right - left) / t.space_8) as usize).clamp(1, 512);
    for step in key_bins(tracks, last, count).into_iter().flatten() {
        let x = x_at(step);
        let highlighted = hovered_key == Some(step) || (step - cursor).abs() < 1e-6;
        let size = if highlighted { t.space_6 } else { t.space_4 + 1.0 };
        let ink = if highlighted { accent } else { t.text };
        painter.add(egui::Shape::convex_polygon(
            vec![egui::pos2(x, y - size), egui::pos2(x + size, y), egui::pos2(x, y + size), egui::pos2(x - size, y)],
            ink,
            egui::Stroke::new(1.0, t.panel),
        ));
    }
    let tip = if let Some(step) = hovered_key { format!("{:.3} s", step / FPS) } else { label.to_owned() };
    let hit = hit.backing_on_hover_text(tip);
    hit.widget_info(|| egui::WidgetInfo::slider(ui.is_enabled(), cursor, label));
    if (hit.clicked() || hit.dragged() || hit.drag_started())
        && let Some(p) = hit.interact_pointer_pos()
        && (!track || p.x >= left - t.space_6)
    {
        if hit.clicked()
            && let Some(key) = hovered_key
        {
            return Some(key);
        }
        return Some(step_at(p.x).round());
    }
    if hit.has_focus() && ui.is_enabled() {
        let (movement, key_jump) = ui.input(|input| {
            let direction = i32::from(input.key_pressed(egui::Key::ArrowRight)) - i32::from(input.key_pressed(egui::Key::ArrowLeft));
            (direction, input.modifiers.shift)
        });
        if movement != 0 {
            return if key_jump {
                adjacent_key(tracks, cursor, last, movement > 0)
            } else {
                Some((cursor.round() + f64::from(movement)).clamp(0.0, last))
            };
        }
    }
    None
}

fn clip_action(ui: &mut egui::Ui, label: &str, icon: &str, enabled: bool, row_width: f32) -> egui::Response {
    if ui_kit::icon_label_width(ui, label, Some(icon), false) > row_width {
        ui_kit::icon_action(ui, label, icon, enabled, false)
    } else {
        ui_kit::compact_icon_label_button(ui, label, icon, enabled)
    }
}

pub(crate) fn actions_enabled(app: &SolveApp) -> bool {
    crate::workspace::switcher_available(app) && app.dialog.is_none() && app.tool.is_none()
}

/// The ribbon can paint before this view's timeline. Resolve the study
/// against the current owner/document, never a previous view's selection.
pub(crate) fn edit_keys_from_ribbon(app: &mut SolveApp) {
    let owner = (app.session.uid, app.docs.views.active().id);
    let state = &app.animation_workspace_state;
    let sources = &app.session.doc.assembly;
    let prior = (state.owner == Some(owner)).then_some(state.selected).flatten();
    let selected = prior
        .filter(|clip| match clip {
            Clip::Study(id) => sources.studies.iter().any(|study| study.id == *id),
            Clip::Exploded(id) => sources.exploded.iter().any(|view| view.id == *id),
        })
        .or_else(|| {
            sources.studies.first().map(|study| Clip::Study(study.id)).or_else(|| sources.exploded.first().map(|view| Clip::Exploded(view.id)))
        });
    let cursor = if selected == prior && prior.is_some() { state.cursor } else { 0.0 };
    open_timeline(app, selected, cursor);
}

/// Reserve only the missing outer card margin: the shared host may already
/// have inset these edges to clear another panel or the status bar.
fn timeline_card_bounds(bounds: egui::Rect, outer: egui::Rect, gap: f32) -> egui::Rect {
    let left = bounds.left().max(outer.left() + gap).min(bounds.right());
    let right = bounds.right().min(outer.right() - gap).max(left);
    let bottom = bounds.bottom().min(outer.bottom() - gap).max(bounds.top());
    egui::Rect::from_min_max(egui::pos2(left, bounds.top()), egui::pos2(right, bottom))
}

/// Keep the timeline in the top band, next to the shared Browser instead of
/// drawing underneath it. This does not re-dock or resize a saved panel.
fn timeline_bounds(mut bounds: egui::Rect, left_panels: &[egui::Rect], gap: f32) -> egui::Rect {
    bounds.min.x = left_panels
        .iter()
        .filter(|panel| panel.is_finite() && panel.intersect(bounds).is_positive())
        .map(|panel| panel.right() + gap)
        .fold(bounds.left(), f32::max)
        .min(bounds.right());
    bounds
}

pub(crate) const EXPORT_TAB: &str = "ANIMATION EXPORT";

pub(crate) fn ribbon_tab(tab: &str) -> bool {
    matches!(tab, "ANIMATION" | EXPORT_TAB)
}

/// Render the controls in the shared Export tab, not in a second viewport
/// overlay. The animation workspace consumes the click after revalidating its
/// pose, revision, owner, and playback state.
pub(crate) fn export_ribbon(app: &mut SolveApp, ui: &mut egui::Ui, rect: egui::Rect) {
    if !rect.is_positive() {
        return;
    }
    let owner = (app.session.uid, app.docs.views.active().id);
    let mut state = std::mem::take(&mut app.animation_workspace_state);
    state.enter_owner(owner, app.preferences.animation_legacy_export_resolution);
    let sources = &app.session.doc.assembly;
    let clip = state
        .selected
        .filter(|clip| match clip {
            Clip::Study(id) => sources.studies.iter().any(|entry| entry.id == *id),
            Clip::Exploded(id) => sources.exploded.iter().any(|entry| entry.id == *id),
        })
        .or_else(|| {
            sources.studies.first().map(|study| Clip::Study(study.id)).or_else(|| sources.exploded.first().map(|view| Clip::Exploded(view.id)))
        });
    let enabled = actions_enabled(app) && !state.playing && clip.is_some() && state.video.is_none();
    let scope = ui.scope_id().with(("animation:export:ribbon", owner));
    let t = Tokens::get();
    let rect = rect.shrink2(egui::vec2(t.space_8, t.space_2));
    let mut body = ui.new_child(egui::UiBuilder::new().id_salt(scope).max_rect(rect));
    if let Some(task) = &state.video {
        // While exporting, the destination and settings are frozen; reserve the
        // ribbon for progress, preparation, pause and cancel instead of clipping
        // them beneath another row of settings at small window sizes.
        show_video_progress(app, &mut body, task);
    } else {
        let action = animation_export_settings::show(app, &mut body, scope, &mut state.export, enabled);
        if let Some((clip, action)) = clip.zip(action) {
            state.ribbon_export = Some((app.session.revision, clip, action));
        }
    }
    app.animation_workspace_state = state;
    crate::scenario::publish_rect("animation:export:ribbon", body.min_rect());
}

fn show_video_progress(app: &SolveApp, ui: &mut egui::Ui, task: &crate::animation_video::Task) {
    let progress = task.progress();
    ui.horizontal_wrapped(|ui| {
        ui.label(format!("Penumbra MP4 · {} / {}", progress.done, progress.total));
        let state = if progress.cancelling {
            tr!(app, "animation.workspace.video_cancelling")
        } else if task.preparing() {
            tr!(app, "render.gpu_path_preparing")
        } else if progress.encoding {
            tr!(app, "animation.workspace.video_encoding")
        } else if progress.pausing && progress.paused {
            tr!(app, "animation.workspace.video_paused")
        } else if progress.pausing {
            tr!(app, "animation.workspace.video_pausing")
        } else {
            ""
        };
        if !state.is_empty() {
            ui.label(state);
        }
        if let Some(eta) = progress.remaining {
            let s = eta.as_secs_f64().ceil() as u64;
            let time = if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) };
            ui.label(format!("{} ≈ {time}", tr!(app, "animation.workspace.video_remaining")));
        }
        let (label, icon) =
            if progress.pausing { (tr!(app, "animation.workspace.video_resume"), "play") } else { (tr!(app, "ui.point_cloud_pause"), "pause") };
        let pause = ui_kit::compact_icon_label_button(ui, label, icon, !task.preparing() && !progress.encoding && !progress.cancelling);
        crate::scenario::publish_target("animation:video:pause", pause.rect);
        if pause.clicked() {
            task.set_paused(!progress.pausing);
        }
        let cancel = ui_kit::compact_icon_label_button(ui, tr!(app, "ui.cancel"), "cancel", !progress.cancelling);
        crate::scenario::publish_target("animation:video:cancel", cancel.rect);
        if cancel.clicked() {
            task.cancel();
        }
    });
    ui_kit::progress(ui, "animation:video:progress", progress.fraction);
    ui.ctx().request_repaint_after(Duration::from_millis(100));
}
/// Join the timeline to the bottom of the measured command ribbon. Only
/// intersecting ribbon cards at the top of this view can shift its second band.
fn timeline_ribbon_bottom(domain: egui::Rect, cards: &[egui::Rect]) -> f32 {
    cards
        .iter()
        .filter(|card| {
            card.left() < domain.right() && card.right() > domain.left() && card.top() <= domain.top() + 16.0 && card.bottom() > domain.top()
        })
        .map(|card| card.bottom())
        .fold(domain.top(), f32::max)
        .min(domain.top() + domain.height() / 2.0)
}

pub(crate) const TIMELINE_PANEL: &str = "animation:timeline";
const FLOATING_TIMELINE: &str = "animation:timeline:floating";

pub(crate) fn show(app: &mut SolveApp, ui: &mut egui::Ui) {
    let domain = ui.available_rect_before_wrap();
    let top = timeline_ribbon_bottom(domain, &app.shell.cards);
    if top > domain.top() {
        ui.add_space(top - domain.top());
    }
    let source_doc = Arc::clone(&app.session.doc);
    let sources = &source_doc.assembly;
    let clips: Vec<_> = sources
        .studies
        .iter()
        .map(|s| (Clip::Study(s.id), s.name.clone()))
        .chain(sources.exploded.iter().map(|v| (Clip::Exploded(v.id), v.name.clone())))
        .collect();
    let owner = (app.session.uid, app.docs.views.active().id);
    let id = ui.scope_id().with(("native_animation", owner));
    let mut state = std::mem::take(&mut app.animation_workspace_state);
    state.enter_owner(owner, app.preferences.animation_legacy_export_resolution);
    let prior = state.selected;
    let was_back = state.back;
    state.selected = choose(&clips, prior);
    let idle = actions_enabled(app);
    let t = Tokens::get();
    let rtl = crate::i18n::panel_direction(&app.preferences.language) == Direction::Rtl;
    let row = if rtl { egui::Layout::right_to_left(egui::Align::Center) } else { egui::Layout::left_to_right(egui::Align::Center) };
    let row = row.with_main_wrap(true);
    // Docking controls placement; the timeline remains a separate workspace card.
    let chrome = ui_kit::Container::for_layout(ui_kit::LayoutMode::Floating, ui_kit::Surface::Chrome);
    let rect = ui.available_rect_before_wrap();
    crate::shell::register_panel(app, TIMELINE_PANEL, None);
    crate::shell::register_panel(app, FLOATING_TIMELINE, None);
    let bounds = crate::shell::bottom_readout_rect(app, crate::shell::workspace_content(app, rect));
    let bounds = timeline_card_bounds(bounds, rect, chrome.gap());
    let bounds = timeline_bounds(bounds, &crate::shell::left_panels(app), chrome.gap());
    let timeline_label = tr!(app, "animation.workspace.timeline");
    let panel = state.timeline_panel;
    let floating = panel.floating_origin.is_some();
    let band = panel.rect(bounds, &t);
    let mut study_action = None;
    let mut new_study = false;
    let frame = chrome.frame(ui.ctx(), t.toolbar, crate::frame::Side::Left).inner_margin(egui::Margin::symmetric(t.space_12 as i8, t.space_4 as i8));
    let shown = chrome
        .area(id.with("animation_timeline_bottom"))
        .order(if floating { egui::Order::Foreground } else { egui::Order::Middle })
        .fixed_pos(band.min)
        .default_size(band.size())
        .constrain(false)
        .movable(false)
        .fade_in(false)
        .show(ui.ctx(), |ui| {
            ui.set_clip_rect(ui.clip_rect().intersect(band));
            // Paint against the assigned geometry, not the content minimum: a
            // wrapped transport or scroll lane can exceed that minimum and
            // otherwise push the outline past the clip at narrow window sizes.
            let backing = ui.painter().add(egui::Shape::Noop);
            ui_kit::Container::set_backing(ui.painter(), backing, frame, band - frame.total_margin());
            let layout = egui::Frame::NONE.inner_margin(frame.inner_margin).stroke(egui::Stroke::new(frame.stroke.width, egui::Color32::TRANSPARENT));
            layout
                .show(ui, |ui| {
                    ui.set_clip_rect(ui.clip_rect().intersect(band.shrink(frame.stroke.width)));
                    let inset = 2.0 * (frame.inner_margin.leftf() + frame.stroke.width);
                    ui.set_width((band.width() - inset).max(0.0));
                    ui.set_min_height((band.height() - 2.0 * (frame.inner_margin.topf() + frame.stroke.width)).max(0.0));
                    ui.spacing_mut().item_spacing = egui::vec2(t.space_8, t.space_4);
                    if !panel.minimized {
                        let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), t.space_6), egui::Sense::click_and_drag());
                        let response =
                            response.on_hover_cursor(egui::CursorIcon::ResizeVertical).backing_on_hover_text(tr!(app, "ui.panel_host.resize"));
                        crate::scenario::publish_target("animation:timeline:resize", rect);
                        let centre = rect.center();
                        ui.painter().line_segment(
                            [centre - egui::vec2(t.space_12, 0.0), centre + egui::vec2(t.space_12, 0.0)],
                            egui::Stroke::new(t.space_2, t.form_dim),
                        );
                        if response.double_clicked() {
                            state.timeline_panel.height = None;
                        } else if let Some(size) = panel_drag(ui, &response, egui::vec2(band.bottom(), band.height()), egui::vec2(0.0, -1.0)) {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
                            state.timeline_panel.height = Some(size.y);
                            let height = state.timeline_panel.rect(bounds, &t).height();
                            state.timeline_panel.height = Some(height);
                            if floating {
                                state.timeline_panel.floating_origin = Some(egui::pos2(band.left(), size.x - height));
                            }
                        }
                    }
                    let row_width = ui.available_width().max(0.0);
                    ui.allocate_ui_with_layout(egui::vec2(row_width, t.control_height), row, |ui| {
                        let (label, icon) =
                            if panel.minimized { (tr!(app, "ui.expand"), "panel_dock_bottom") } else { (tr!(app, "ui.collapse"), "chevron") };
                        let minimize = ui_kit::icon_action(ui, label, icon, true, false);
                        crate::scenario::publish_target(
                            if panel.minimized { "animation:timeline:restore" } else { "animation:timeline:minimize" },
                            minimize.rect,
                        );
                        if minimize.clicked() {
                            state.timeline_panel.minimized = !panel.minimized;
                        }
                        let (label, icon) = if floating {
                            (tr!(app, "ui.panel_host.move_tab_bottom"), "panel_dock_bottom")
                        } else {
                            (tr!(app, "ui.panel_host.move_tab_floating"), "panel_float")
                        };
                        let docking = ui_kit::icon_action(ui, label, icon, true, false);
                        crate::scenario::publish_target(if floating { "animation:timeline:dock" } else { "animation:timeline:undock" }, docking.rect);
                        if docking.clicked() {
                            state.timeline_panel.floating_origin = (!floating).then_some(band.min);
                        }
                        let heading = ui.add(
                            egui::Label::new(egui::RichText::new(timeline_label.to_uppercase()).strong().size(t.font_caption).color(t.form_dim))
                                .truncate()
                                .sense(if floating { egui::Sense::drag() } else { egui::Sense::hover() }),
                        );
                        crate::scenario::publish_rect(&format!("dialog:heading:{timeline_label}"), heading.rect);
                        if floating {
                            crate::scenario::publish_target("animation:timeline:move", heading.rect);
                            let heading = heading.on_hover_cursor(egui::CursorIcon::Grab);
                            if let Some(origin) = panel_drag(ui, &heading, band.min.to_vec2(), egui::Vec2::splat(1.0)) {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                                state.timeline_panel.floating_origin = Some(egui::pos2(origin.x, origin.y));
                            }
                        }
                        if panel.minimized {
                            return;
                        }
                        let selected_text = state
                            .selected
                            .and_then(|id| clips.iter().find(|(clip, _)| *clip == id))
                            .map_or_else(|| tr!(app, "animation.workspace.empty"), |(_, name)| name.as_str());
                        let caption = ui_kit::ellipsize_middle(
                            ui,
                            selected_text,
                            egui::FontId::proportional(t.font_label),
                            (row_width.min(t.form_label_width * 2.0) - t.space_24 - t.space_16).max(0.0),
                        );
                        ui.add_enabled_ui(idle && !clips.is_empty(), |ui| {
                            let menu = ui_kit::compact_dropdown_menu(ui, id, &caption, |ui| {
                                for (clip, name) in &clips {
                                    let (kind, numeric_id, group) = match clip {
                                        Clip::Study(id) => ("study", id, tr!(app, "cmd.motion_study")),
                                        Clip::Exploded(id) => ("exploded", id, tr!(app, "cmd.explode_create")),
                                    };
                                    let item = ui_kit::list_picker(
                                        ui,
                                        &format!("{kind}:{numeric_id}"),
                                        &format!("{group} · {name}"),
                                        state.selected == Some(*clip),
                                    );
                                    crate::scenario::publish_handle(&format!("animation:clip:{name}"), item.rect.center());
                                    if item.clicked() {
                                        state.selected = Some(*clip);
                                    }
                                }
                            })
                            .backing_on_hover_text(selected_text);
                            crate::scenario::publish_handle("animation:clips", menu.rect.center());
                        });
                        let new = ui_kit::text_button(ui, tr!(app, "animation.tracks.new_study"), idle && !state.playing);
                        crate::scenario::publish_target("animation:tracks:new-study", new.rect);
                        new_study = new.clicked();
                        if matches!(state.selected, Some(Clip::Exploded(_))) {
                            ui.add_enabled_ui(idle, |ui| ui_kit::checkbox(ui, tr!(app, "animation.workspace.reassemble"), &mut state.back));
                        }
                    });
                    if prior != state.selected || was_back != state.back {
                        state.cursor = 0.0;
                        state.playing = false;
                        state.shown = None;
                        state.failed = None;
                        state.export_marks = None;
                    }
                    let steps = match state.selected {
                        Some(Clip::Study(id)) => app.session.doc.assembly.studies.iter().find(|s| s.id == id).map_or(1, |s| s.steps).max(1),
                        Some(Clip::Exploded(_)) if state.back => 80,
                        Some(Clip::Exploded(_)) => 40,
                        None => 1,
                    };
                    let last = f64::from(steps);
                    if state.export_marks.as_ref().is_some_and(|span| span.is_empty() || span.end > steps as usize) {
                        state.export_marks = None;
                    }
                    state.cursor = state.cursor.min(last);
                    if panel.minimized {
                        return steps;
                    }
                    let mut model_keys = Vec::new();
                    let tracks: Vec<KeyTrack<'_>> = match state.selected {
                        Some(Clip::Study(id)) => {
                            let study = sources.studies.iter().find(|study| study.id == id);
                            if let Some(study) = study {
                                model_keys.extend(study.configs.iter().map(|key| (f64::from(key.step), 0.0)));
                                model_keys.extend(study.params.iter().map(|key| (f64::from(key.step), 0.0)));
                                model_keys.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
                                model_keys.dedup_by_key(|key| key.0 as u32);
                                let mut tracks: Vec<KeyTrack<'_>> = study.keys.iter().map(|track| track.points.as_slice()).collect();
                                tracks.push(&model_keys);
                                tracks
                            } else {
                                Vec::new()
                            }
                        }
                        Some(Clip::Exploded(_)) if state.back => vec![EXPLODED_KEYS],
                        Some(Clip::Exploded(_)) => vec![&EXPLODED_KEYS[..2]],
                        None => Vec::new(),
                    };
                    ui.allocate_ui_with_layout(egui::vec2(row_width, t.control_height), row, |ui| {
                        let interactive = idle && state.selected.is_some();
                        let labels = ui_kit::PlayLabels { play: tr!(app, "ui.point_cloud_play"), stop: tr!(app, "ui.point_cloud_pause") };
                        ui.add_enabled_ui(interactive, |ui| {
                            for control in HistoryTransport::WITH_PLAY {
                                let (rect, _) = ui.allocate_exact_size(egui::vec2(t.control_height, t.control_height), egui::Sense::hover());
                                if !control.show_as(ui, rect, state.playing, "animation:transport:", labels).clicked() {
                                    continue;
                                }
                                (state.cursor, state.playing) = match control {
                                    HistoryTransport::Play if !state.playing && state.cursor >= last => (0.0, true),
                                    HistoryTransport::Play => (state.cursor, !state.playing),
                                    HistoryTransport::First => (0.0, false),
                                    HistoryTransport::Back => ((state.cursor.round() - 1.0).max(0.0), false),
                                    HistoryTransport::Forward => ((state.cursor.round() + 1.0).min(last), false),
                                    HistoryTransport::Last => (last, false),
                                };
                            }
                            ui_kit::checkbox(ui, tr!(app, "animation.workspace.loop"), &mut state.looping);
                        });
                        ui.label(format!("{:.2} / {:.2} s", state.cursor / FPS, last / FPS));
                        for (forward, label, icon, handle) in [
                            (false, tr!(app, "animation.workspace.previous_key"), "animation_previous_key", "animation:key:previous"),
                            (true, tr!(app, "animation.workspace.next_key"), "animation_next_key", "animation:key:next"),
                        ] {
                            let key = adjacent_key(&tracks, state.cursor, last, forward);
                            let key_width = if row_width < t.control_height * 20.0 { t.control_height } else { row_width };
                            let response = clip_action(ui, label, icon, interactive && key.is_some(), key_width);
                            crate::scenario::publish_target(handle, response.rect);
                            if response.clicked()
                                && let Some(key) = key
                            {
                                state.cursor = key;
                                state.playing = false;
                            }
                        }
                    });
                    // The nested track scroller may reserve width (solid bars)
                    // or overlay the last key (floating bars). Keep both the
                    // ruler and every track on the same stable time axis.
                    let scroll = ui.spacing().scroll;
                    let reserve = scroll.allocated_width().max(scroll.bar_width + scroll.bar_outer_margin);
                    let lane_width = (ui.available_width() - 2.0 * reserve).max(0.0);
                    if state.selected.is_some() {
                        let scrub = ui
                            .add_enabled_ui(idle, |ui| {
                                key_lane(ui, lane_width, last, state.cursor, &tracks, timeline_label, Lane::Ruler(state.export_marks.as_ref()))
                            })
                            .inner;
                        if let Some(at) = scrub {
                            state.cursor = at;
                            state.playing = false;
                        }
                    }
                    let body_height = (band.bottom() - ui.cursor().top() - frame.inner_margin.bottomf() - frame.stroke.width).max(0.0);
                    egui::ScrollArea::vertical()
                        .id_salt(id.with("timeline_controls"))
                        .content_margin(egui::Margin::ZERO)
                        .max_height(body_height)
                        .min_scrolled_height(0.0)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            if state.selected.is_some() {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label("MP4");
                                    let full = steps as usize;
                                    let at = state.cursor.ceil().clamp(0.0, last) as usize;
                                    let current = state.export_marks.clone().unwrap_or(0..full);
                                    let in_label = format!("{} · {} s", tr!(app, "ui.frame_trim.start"), time_text(current.start as f64));
                                    let out_label = format!("{} · {} s", tr!(app, "ui.frame_trim.end"), time_text(current.end as f64));
                                    let start = ui_kit::text_button(ui, &in_label, idle && !state.playing && at < current.end)
                                        .backing_on_hover_text(tr!(app, "animation.help.mark"));
                                    crate::scenario::publish_target("animation:mark:in", start.rect);
                                    if start.clicked() {
                                        state.export_marks = Some(at..current.end);
                                    }
                                    let current = state.export_marks.clone().unwrap_or(0..full);
                                    let end = ui_kit::text_button(ui, &out_label, idle && !state.playing && at > current.start)
                                        .backing_on_hover_text(tr!(app, "animation.help.mark"));
                                    crate::scenario::publish_target("animation:mark:out", end.rect);
                                    if end.clicked() {
                                        state.export_marks = Some(current.start..at);
                                    }
                                    let clear = ui_kit::icon_action(ui, tr!(app, "ui.clear"), "cancel", idle && state.export_marks.is_some(), false)
                                        .backing_on_hover_text(tr!(app, "animation.help.clear"));
                                    crate::scenario::publish_target("animation:mark:clear", clear.rect);
                                    if clear.clicked() {
                                        state.export_marks = None;
                                    }
                                });
                            }
                            if let Some(Clip::Study(id)) = state.selected
                                && let Some(study) = sources.studies.iter().find(|study| study.id == id)
                            {
                                study_action =
                                    ui.add_enabled_ui(idle && !state.playing, |ui| movement_tools::show(app, ui, &source_doc, study)).inner;
                            }
                            if let Some(Clip::Study(id)) = state.selected
                                && let Some(study) = sources.studies.iter().find(|study| study.id == id)
                            {
                                let row_height = key_lane_height(&t, true);
                                egui::ScrollArea::vertical()
                                    .id_salt("native_joint_lanes")
                                    .content_margin(egui::Margin::ZERO)
                                    .max_height(row_height * 3.0 + ui.spacing().item_spacing.y * 2.0)
                                    .min_scrolled_height(0.0)
                                    .show_rows(ui, row_height, study.keys.len(), |ui, range| {
                                        for i in range {
                                            let Some(key) = study.keys.get(i) else { continue };
                                            let joint =
                                                source_doc.joint(key.joint).map_or_else(|| format!("#{}", key.joint), |joint| joint.name.clone());
                                            let label = format!("{joint} · {}", key.index + 1);
                                            let seek = ui
                                                .add_enabled_ui(idle, |ui| {
                                                    ui.push_id((key.joint, key.index), |ui| {
                                                        key_lane(
                                                            ui,
                                                            lane_width,
                                                            last,
                                                            state.cursor,
                                                            &[&key.points],
                                                            &label,
                                                            Lane::Joint(key.joint, key.index),
                                                        )
                                                    })
                                                    .inner
                                                })
                                                .inner;
                                            if let Some(at) = seek {
                                                state.cursor = at;
                                                state.playing = false;
                                            }
                                        }
                                    });
                            }
                        });
                    steps
                })
                .inner
        });
    let steps = shown.inner;
    crate::scenario::publish_rect("animation:timeline:band", band);
    crate::shell::register_panel(app, if floating { FLOATING_TIMELINE } else { TIMELINE_PANEL }, Some(band));
    if new_study {
        match app.run("motion.study", json!({})) {
            Ok(reply) => {
                if let Some(id) = reply.get("study").and_then(Value::as_u64) {
                    state.selected = Some(Clip::Study(id));
                    state.cursor = 0.0;
                    state.playing = false;
                    state.shown = None;
                    state.failed = None;
                    state.pending_track_delete = None;
                    state.export_marks = None;
                    ui.ctx().request_repaint();
                }
            }
            Err(error) => app.set_status(error, true),
        }
    }
    match study_action {
        Some(movement_tools::Action::Edit) => open_timeline(app, state.selected, state.cursor),
        Some(movement_tools::Action::Delete(delete)) => state.pending_track_delete = Some(delete),
        None => {}
    }
    let track_study = match state.selected {
        Some(Clip::Study(study)) => Some(study),
        _ => None,
    };
    movement_tools::confirm(app, ui.ctx(), track_study, &mut state.pending_track_delete);
    let target = state.selected.filter(|_| idle && app.dialog.is_none()).map(|clip| {
        let (index, last) = frame_at(state.cursor, steps);
        PoseKey { owner, revision: app.session.revision, clip, back: state.back, index, last }
    });
    if let Some(pending) = state.pending.take() {
        let key = pending.key;
        match pending.poll(target) {
            PoseReply::Waiting => state.pending = Some(pending),
            PoseReply::Current(Ok(pose)) => state.shown = Some((key, pose)),
            PoseReply::Current(Err(error)) => {
                state.failed = Some(key);
                state.playing = false;
                let message = match error {
                    PoseError::Engine(error) => error,
                    PoseError::NoPose => tr!(app, "animation.workspace.preview_stopped").to_owned(),
                };
                app.set_status(message, true);
            }
            PoseReply::Stale => {}
        }
    }
    if let Some(key) = target
        && state.pending.is_none()
        && state.shown.as_ref().map(|(shown, _)| *shown) != Some(key)
        && state.failed != Some(key)
    {
        state.pending = Some(queue_pose(app, key, ui.ctx().clone()));
    }
    if state.playing && state.pending.is_none() && target.is_some() {
        let elapsed = ui.input(|input| f64::from(input.stable_dt)).clamp(0.0, 0.1);
        (state.cursor, state.playing) = crate::dialogs_motion::advance(state.cursor, elapsed * FPS, steps, state.looping);
        ui.ctx().request_repaint_after(Duration::from_millis(16));
    }
    if state.pending.is_some() {
        ui.ctx().request_repaint_after(Duration::from_millis(32));
    }
    let rect = ui.available_rect_before_wrap();
    let selected = state.selected.and_then(|id| clips.iter().find(|(clip, _)| *clip == id));
    let export = state.ribbon_export.take().and_then(|(revision, clip, action)| {
        (app.ui.tab == EXPORT_TAB && idle && !state.playing && state.video.is_none() && revision == app.session.revision)
            .then(|| selected.filter(|(selected, _)| *selected == clip))
            .flatten()
            .map(|(_, name)| (action, clip.selector(state.back), name.clone(), state.export.size))
    });
    // A read-only scratch pose is visible only while drawing this animation canvas.
    // Leaving the view or entering a native tool exposes the real CAD session again.
    app.animation_preview = state.shown.as_ref().and_then(|(key, pose)| {
        let t = target?;
        (key.owner == t.owner && key.revision == t.revision && key.clip == t.clip && key.back == t.back && key.last == t.last)
            .then(|| Pose { doc: pose.doc.clone(), world: pose.world.clone() })
    });
    let mut viewport = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    crate::viewport::show(app, &mut viewport);
    app.animation_preview = None;
    let output_frames = state.export_marks.clone();
    app.animation_workspace_state = state;
    if let Some((action, selector, name, size)) = export {
        match action {
            animation_export_settings::Action::Cad => crate::dialogs_motion::export_saved_animation(app, selector, &name, size),
            animation_export_settings::Action::Video(options) => {
                crate::animation_video::open_picker_in_range(app, selector, &name, steps as usize, output_frames, options)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires SOLIDCRAFT_EXPERIMENTAL_ANIMATION=1 in an isolated UI test process"]
    fn export_studios_mouse_and_keyboard_at_both_window_sizes() {
        assert!(enabled());
        let mut h = crate::scenario::Harness::new();
        h.app.home.open = false;
        h.app.preferences.workspace_follows_view = true;
        h.app.preferences.ribbon_tabs_only = false;
        for (name, x) in [("A", 0), ("B", 20)] {
            h.app.run("component.activate", json!({"component":"root"})).unwrap();
            h.app.run("component.create", json!({"name":name})).unwrap();
            h.app.run("solid.box", json!({"length":10,"width":10,"height":10,"corner":[x,0,0],"body_name":name})).unwrap();
        }
        h.app.run("component.activate", json!({"component":"root"})).unwrap();
        h.app.run("occurrence.ground", json!({"occurrence":"A","grounded":true})).unwrap();
        h.app.run("joint.create", json!({"type":"slider","a":{"face":[10,5,5]},"b":{"face":[20,5,5]},"name":"Rail"})).unwrap();
        h.app.run("motion.study", json!({"name":"Studio test","steps":24,"keys":[{"joint":"Rail","points":[[0,10],[24,22]]}]})).unwrap();
        h.frames(4);
        fn click(h: &mut crate::scenario::Harness, handle: &str) {
            h.step(&json!({"click":{"handle":handle}})).unwrap();
        }
        click(&mut h, "ribbon:workspace");
        click(&mut h, "workspace:menu:animation");
        assert!(active(&h.app));
        for (width, height) in [(1280, 720), (900, 560)] {
            h.call("ui.resize", json!({"width":width,"height":height}));
            assert!(crate::scenario::rect_of("animation:export:environment").is_none());
            click(&mut h, "tab:ANIMATION EXPORT");
            click(&mut h, "animation:export:backend");
            click(&mut h, "animation:export:penumbra");
            let r = crate::scenario::rect_of("animation:export:environment").unwrap();
            let ribbon = crate::scenario::rect_of("toolbar").unwrap();
            assert!(ribbon.contains_rect(r), "Studio selector extends outside the ribbon at {width}: {r:?}");
            click(&mut h, "animation:export:environment");
            click(&mut h, "animation:export:environment:scene");
            click(&mut h, "animation:export:environment");
            click(&mut h, "animation:export:studio-search");
            h.step(&json!({"key":"A","ctrl":true})).unwrap();
            h.step(&json!({"text":"006"})).unwrap();
            assert!(crate::scenario::rect_of("animation:export:environment:workbench").is_some());
            h.step(&json!({"key":"Enter"})).unwrap();
            assert_eq!(h.app.animation_workspace_state.export.selected_studio(), Some("NATIVE-STUDIO-006"));
            click(&mut h, "animation:export:environment");
            click(&mut h, "animation:export:environment:scene");
            assert_eq!(h.app.animation_workspace_state.export.selected_studio(), None);
            click(&mut h, "animation:export:backend");
            click(&mut h, "animation:export:cad");
            assert!(crate::scenario::rect_of("animation:export:environment").is_none());
            assert!(crate::scenario::rect_of("animation:export:viewport").is_some());
            click(&mut h, "tab:ANIMATION");
        }
    }

    #[test]
    fn timeline_uses_workspace_card_gap_without_double_insetting_host_bounds() {
        let chrome = ui_kit::Container::for_layout(ui_kit::LayoutMode::Floating, ui_kit::Surface::Chrome);
        let gap = chrome.gap();
        for (width, height) in [(1280.0, 720.0), (900.0, 560.0)] {
            let outer = egui::Rect::from_min_max(egui::pos2(0.0, 100.0), egui::pos2(width, height));
            let bounds = timeline_card_bounds(outer, outer, gap);
            assert_eq!(bounds.left(), gap);
            assert_eq!(bounds.right(), width - gap);
            assert_eq!(bounds.bottom(), height - gap);
            assert_eq!(timeline_card_bounds(bounds, outer, gap), bounds);
            let hosted = bounds.shrink(2.0);
            assert_eq!(timeline_card_bounds(hosted, outer, gap), hosted);
        }
    }

    fn pending_pose(key: PoseKey) -> (PendingPose, mpsc::SyncSender<Result<Pose, PoseError>>) {
        let (send, receiver) = mpsc::sync_channel(1);
        (PendingPose { key, cancelled: Arc::new(AtomicBool::new(false)), receiver }, send)
    }

    fn pose_key() -> PoseKey {
        PoseKey { owner: (8, 11), revision: 3, clip: Clip::Study(4), back: false, index: 6, last: 72 }
    }

    #[test]
    fn animation_scrub_cancels_stale_pose_and_waits_for_acknowledgment() {
        let key = pose_key();
        let (pending, send) = pending_pose(key);
        assert!(matches!(pending.poll(Some(key)), PoseReply::Waiting));
        assert!(!pending.cancelled.load(Ordering::Relaxed));
        assert!(matches!(pending.poll(Some(PoseKey { index: 7, ..key })), PoseReply::Waiting));
        assert!(pending.cancelled.load(Ordering::Relaxed));
        // Returning to the original time may not revive a cancelled response.
        send.send(Err(PoseError::Engine("obsolete solver diagnostic".into()))).ok().unwrap();
        assert!(matches!(pending.poll(Some(key)), PoseReply::Stale));
    }

    #[test]
    fn animation_view_switch_keeps_cancelled_receiver_until_it_drains() {
        let key = pose_key();
        let (pending, send) = pending_pose(key);
        let mut state = State { owner: Some(key.owner), pending: Some(pending), playing: true, ..State::default() };
        state.cancel_unfocused(Some(key.owner));
        assert!(state.playing);
        let new_owner = (key.owner.0, key.owner.1 + 1);
        state.cancel_unfocused(Some(new_owner));
        assert!(!state.playing);
        state.enter_owner(new_owner, false);
        let pending = state.pending.take().unwrap();
        assert!(pending.cancelled.load(Ordering::Relaxed));
        assert!(matches!(pending.poll(None), PoseReply::Waiting));
        drop(send);
        assert!(matches!(pending.poll(None), PoseReply::Stale));
    }

    #[test]
    fn cancelled_preview_does_not_evaluate_its_requested_native_frame() {
        let mut session = solidcraft_engine::Session::default();
        let reply = session.execute("motion.study", &json!({})).unwrap();
        let key = PoseKey { index: 8, ..pose_key() };
        let (pending, send) = pending_pose(key);
        assert!(matches!(pending.poll(Some(PoseKey { index: 9, ..key })), PoseReply::Waiting));
        let mut visited = 0;
        let result = session.visit_animation_poses(
            &json!({"study":reply["study"]}),
            key.last + 1,
            key.index..key.index + 1,
            || pending.cancelled.load(Ordering::Relaxed),
            |_, _| {
                visited += 1;
                Ok(())
            },
        );
        assert!(matches!(result, Err(solidcraft_engine::EngineError::Cancelled(_))));
        assert_eq!(visited, 0);
        drop(send);
        assert!(matches!(pending.poll(None), PoseReply::Stale));
    }

    #[test]
    fn animation_current_disconnected_worker_reports_no_pose_and_drop_cancels() {
        let key = pose_key();
        let (pending, send) = pending_pose(key);
        let cancellation = Arc::clone(&pending.cancelled);
        drop(send);
        assert!(matches!(pending.poll(Some(key)), PoseReply::Current(Err(PoseError::NoPose))));
        drop(pending);
        assert!(cancellation.load(Ordering::Relaxed));
    }

    #[test]
    fn fresh_workspace_resolution_respects_preference_without_overwriting_active_export() {
        let mut state = State::default();
        assert_eq!(state.export.size, (800, 500));
        state.enter_owner((7, 12), false);
        assert_eq!(state.export.size, (1920, 1080));
        state.export.size = (1366, 768);
        state.timeline_panel.minimized = true;

        state.enter_owner((7, 12), true);
        assert_eq!(state.export.size, (1366, 768));
        state.enter_owner((7, 13), true);
        assert_eq!(state.export.size, (800, 500));
        assert!(state.timeline_panel.minimized);
        state.enter_owner((7, 14), false);
        assert_eq!(state.export.size, (1920, 1080));
    }

    #[test]
    fn animation_timeline_joins_the_measured_ribbon_without_a_gap() {
        let r = |x0, y0, x1, y1| egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1));
        for (width, height) in [(1280.0, 720.0), (900.0, 560.0)] {
            let domain = r(0.0, 40.0, width, height);
            let ribbon = r(96.0, 40.0, width - 8.0, 154.0);
            let browser = r(8.0, 166.0, 257.0, 408.0);
            assert_eq!(timeline_ribbon_bottom(domain, &[ribbon, browser]), ribbon.bottom());
            assert_eq!(timeline_ribbon_bottom(domain, &[browser]), domain.top());
            let tile = r(0.0, 200.0, width, height);
            assert_eq!(timeline_ribbon_bottom(tile, &[ribbon]), tile.top());
        }
    }

    #[test]
    fn public_animation_timeline_clears_the_browser_at_both_widths() {
        let r = |x0, y0, x1, y1| egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1));
        for (width, height) in [(1280.0, 720.0), (900.0, 560.0)] {
            let workspace = r(0.0, 120.0, width, height);
            let browser = r(8.0, 124.0, 258.0, 340.0);
            let timeline = timeline_bounds(workspace, &[browser], 8.0);
            assert_eq!(timeline, r(266.0, 120.0, width, height));
        }
    }

    #[test]
    fn selection_is_stable_across_reorder_and_revalidates_deleted_clip() {
        let study = Clip::Study(31);
        let exploded = Clip::Exploded(31);
        let clips = [(exploded, "same name".into()), (study, "same name".into())];
        assert_eq!(choose(&clips, Some(study)), Some(study));
        assert_eq!(choose(&clips[..1], Some(study)), Some(exploded));
        assert_eq!(choose(&[], Some(study)), None);
    }
    #[test]
    fn bounded_interactive_frames_preserve_time_endpoints() {
        assert_eq!(frame_at(0.0, 1440), (0, 120));
        assert_eq!(frame_at(720.0, 1440), (60, 120));
        assert_eq!(frame_at(1440.0, 1440), (120, 120));
        assert_eq!(frame_at(40.0, 80), (40, 80));
    }

    #[test]
    fn timeline_navigates_native_keys_without_rounding_or_inventing_keys() {
        let a = [(0.0, 0.0), (3.25, 0.4), (12.0, 1.0)];
        let b = [(-1.0, 0.0), (3.25, 0.2), (9.5, 0.4), (20.0, 1.0)];
        let tracks: &[KeyTrack<'_>] = &[&a, &b];
        assert_eq!(adjacent_key(tracks, 0.0, 12.0, false), None);
        assert_eq!(adjacent_key(tracks, 0.0, 12.0, true), Some(3.25));
        assert_eq!(adjacent_key(tracks, 12.0, 12.0, false), Some(9.5));
        assert_eq!(adjacent_key(tracks, 12.0, 12.0, true), None);
        assert_eq!(nearby_key(tracks, 3.2, 12.0, 0.1), Some(3.25));
        assert_eq!(nearby_key(tracks, 9.5, 12.0, 7.0), Some(9.5));
        assert_eq!(nearby_key(tracks, 0.25, 12.0, 0.25), Some(0.0));
        assert_eq!(nearby_key(tracks, 6.0, 12.0, 0.1), None);
        let bins = key_bins(tracks, 12.0, 12);
        assert_eq!(bins[0], Some(0.0));
        assert_eq!(bins[3], Some(3.25));
        assert_eq!(bins[12], Some(12.0));
    }

    #[test]
    fn compact_track_lanes_leave_room_for_the_time_axis() {
        let t = Tokens::get();
        assert!(key_lane_height(&t, true) < key_lane_height(&t, false));
        for width in [180.0, 360.0, 640.0, 1200.0] {
            let inset = key_lane_left_inset(width, &t);
            assert!(inset > t.space_12);
            assert!(inset + t.space_12 < width);
            assert!(inset <= t.form_label_width + t.space_12);
        }
    }

    #[test]
    fn ruler_stays_legible_when_widened_or_zoomed_out() {
        assert_eq!(ruler_spacing(72.0, 720.0), 12.0);
        assert_eq!(ruler_spacing(72.0, 240.0), 48.0);
        assert_eq!(ruler_spacing(100_000.0, 75.0), 100_800.0);
        assert_eq!(time_text(24.0), "1");
        assert_eq!(time_text(6.0), "0.25");
    }

    #[test]
    fn saved_motion_selectors_do_not_confuse_studies_with_explosion() {
        assert_eq!(Clip::Study(3).selector(true), json!({"study":3}));
        assert_eq!(Clip::Exploded(3).selector(true), json!({"view":3,"back":true}));
    }
    #[test]
    fn timeline_panel_recovers_saved_height_and_bounds_when_restored_or_docked() {
        let t = Tokens::get();
        for (height, max_y) in [(720.0, 632.0), (560.0, 490.0), (190.0, 102.0)] {
            let bounds = egui::Rect::from_min_max(egui::pos2(230.0, 88.0), egui::pos2(900.0, max_y));
            let original = TimelinePanel { height: Some(height / 3.0), ..Default::default() };
            let docked = original.rect(bounds, &t);
            let minimized = TimelinePanel { minimized: true, ..original }.rect(bounds, &t);
            assert_eq!(docked.bottom(), bounds.bottom());
            assert_eq!(minimized.bottom(), bounds.bottom());
            assert!(minimized.height() <= docked.height());
            let floating = TimelinePanel { floating_origin: Some(egui::pos2(4_000.0, -900.0)), ..original };
            assert!(bounds.contains_rect(floating.rect(bounds, &t)));
            assert_eq!(TimelinePanel { floating_origin: None, ..floating }.rect(bounds, &t), docked);
        }
    }
}
