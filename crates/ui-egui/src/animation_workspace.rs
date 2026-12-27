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

#[path = "animation_camera_editor.rs"]
mod camera_editor;
#[path = "animation_caption_lane.rs"]
mod caption_lane;
#[path = "animation_clip_editor.rs"]
mod clip_editor;
pub(crate) use clip_editor::clip_drag_active;
#[path = "animation_selection.rs"]
mod key_selection;
#[path = "animation_marker_editor.rs"]
mod marker_editor;
#[path = "animation_light_editor.rs"]
mod light_editor;
#[path = "animation_visibility_editor.rs"]
mod visibility_editor;
#[path = "animation_mixed_selection.rs"]
mod mixed_selection;
#[path = "animation_monitor_layout.rs"]
mod monitor_layout;
use key_selection::{MovementKey, Selection};
#[path = "animation_movement_tools.rs"]
mod movement_tools;
#[path = "animation_timeline_range.rs"]
mod timeline_range;
use std::time::Duration;
use timeline_range::TimelineRange;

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
    hidden_occurrences: Vec<Vec<u64>>,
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
    time_range: TimelineRange,
    monitor_maximized: bool,
    monitor_fraction: Option<f32>,
    properties_tab: bool,
    camera_editor: camera_editor::State,
    clip_editor: clip_editor::State,
    marker_editor: marker_editor::State,
    reveal_metadata: bool,
    visibility_editor: Option<visibility_editor::State>,
    light_editor: Option<light_editor::State>,
    metadata_request: Option<(u64, u64, Value)>,
    camera_request: Option<(u64, u64, Vec<solidcraft_engine::doc::study_camera::StudyCameraKey>)>,
    selected_keys: Selection,
    copied_keys: Option<MovementClipboard>,
    marquee: Option<Marquee>,
    selection_revision: Option<u64>,
    active_track: Option<(u64, usize)>,
    locked_tracks: std::collections::BTreeSet<(u64, usize)>,
    movement_folded: bool,
    snap_disabled: bool,
    retime_offset: f64,
    retime_scale: Option<f64>,
    retime_request: Option<RetimeRequest>,
    easing_request: Option<(u64, u64, Value)>,
    pending_track_delete: Option<movement_tools::PendingDelete>,
    ribbon_track: Option<(u64, u64, movement_tools::Action)>,
    pending: Option<PendingPose>,
    shown: Option<(PoseKey, Pose)>,
    failed: Option<PoseKey>,
}

#[derive(Clone, Copy)]
struct Marquee {
    track: (u64, usize),
    step: f64,
    y_from_center: f32,
    additive: bool,
}

// Exact key addresses are stable only within this document/view, study and
// revision. This clipboard never serializes user expressions into the OS.
struct MovementClipboard {
    study: u64,
    revision: u64,
    keys: Vec<MovementKey>,
    first: f64,
}

#[derive(Clone)]
struct RetimeRequest {
    study: u64,
    revision: u64,
    keys: Vec<MovementKey>,
    offset: f64,
    scale: f64,
    duplicate: bool,
}

impl State {
    fn request_retime(&mut self, revision: u64, offset: f64, scale: f64, duplicate: bool) {
        let Some(Clip::Study(study)) = self.selected else {
            return;
        };
        let keys = self.selected_keys.keys();
        if self.selection_revision != Some(revision)
            || keys.is_empty()
            || keys.iter().any(|key| self.locked_tracks.contains(&key.track()))
            || self.playing
            || self.video.is_some()
            || self.retime_request.is_some()
            || !offset.is_finite()
            || !scale.is_finite()
            || scale <= 0.0
        {
            return;
        }
        self.retime_request = Some(RetimeRequest { study, revision, keys: keys.to_vec(), offset, scale, duplicate });
    }

    fn copy_keys(&mut self, revision: u64) {
        let Some(Clip::Study(study)) = self.selected else { return };
        if !can_retime(self) || self.selection_revision != Some(revision) {
            return;
        }
        let keys = self.selected_keys.keys();
        if let Some(first) = keys.iter().map(|k| k.step).min_by(f64::total_cmp) {
            self.copied_keys = Some(MovementClipboard { study, revision, keys: keys.to_vec(), first });
        }
    }

    fn paste_offset(&self, revision: u64, steps: u32) -> Option<f64> {
        let copy = self.copied_keys.as_ref()?;
        let offset = self.cursor - copy.first;
        (copy.revision == revision
            && self.selection_revision == Some(revision)
            && self.selected == Some(Clip::Study(copy.study))
            && !self.playing
            && self.video.is_none()
            && self.retime_request.is_none()
            && offset != 0.0
            && copy.keys.iter().all(|k| !self.locked_tracks.contains(&k.track()) && (0.0..=f64::from(steps)).contains(&(k.step + offset))))
        .then_some(offset)
    }

    fn clear_selection(&mut self) {
        self.copied_keys = None;
        self.selected_keys.clear();
        self.marquee = None;
        self.active_track = None;
        self.retime_offset = 0.0;
        self.retime_scale = None;
        self.retime_request = None;
        self.easing_request = None;
        self.camera_request = None;
        self.camera_editor.reset_selection();
        self.clip_editor.reset();
        self.light_editor = None;
        self.visibility_editor = None;
        self.marker_editor.reset();
        self.reveal_metadata = false;
        self.metadata_request = None;
        self.ribbon_track = None;
    }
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
        let max_height = (bounds.height() * 0.70).max(header).min(bounds.height());
        let min_height = (header + t.control_height * 4.0 + t.space_16 + t.space_12).min(max_height);
        let height = if self.minimized {
            header.min(max_height)
        } else {
            self.height.unwrap_or((bounds.height() * 0.43).min(t.control_height * 8.0)).clamp(min_height, max_height)
        };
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

fn frame_at(cursor: f64, duration_steps: u32, playing: bool) -> (usize, usize) {
    let source_last = duration_steps.max(1) as usize;
    let last = if !playing && source_last <= 3600 { source_last } else { source_last.min(INTERACTIVE_LAST) };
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
                    frame = Some(Pose { hidden_occurrences: pose.visibility.hidden_occurrences.clone(), doc: pose.doc.clone(), world: pose.world_state()? });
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

#[cfg(test)]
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

fn key_bins(tracks: &[KeyTrack<'_>], first: f64, last: f64, count: usize) -> Vec<Option<f64>> {
    let mut bins = vec![None; count + 1];
    let span = (last - first) / count as f64;
    for track in tracks {
        let start = track.partition_point(|(step, _)| *step < first);
        let end = track.partition_point(|(step, _)| *step < last);
        if track.get(end).is_some_and(|point| point.0 == last) {
            bins[count] = Some(last);
        }
        let mut tail = &track[start..end.max(start)];
        while let Some(&(step, _)) = tail.first() {
            if !step.is_finite() {
                break;
            }
            let bin = (((step - first) / span).floor() as usize).min(count - 1);
            let slot = &mut bins[bin];
            // Use one actual key as the representative, not the bin centre.
            if slot.is_none_or(|old| step < old) {
                *slot = Some(step);
            }
            let upper = first + (bin + 1) as f64 * span;
            let skip = tail.partition_point(|(s, _)| *s < upper).max(1);
            tail = &tail[skip..];
        }
    }
    bins
}

/// Match pointer selection to the painted time representative, rather than a
/// different exact key that happens to be near the mouse.
fn pick_representative(representatives: &[Option<f64>], step: f64, radius: f64) -> Option<f64> {
    representatives
        .iter()
        .flatten()
        .copied()
        .filter(|key| (*key - step).abs() <= radius)
        .min_by(|a, b| (*a - step).abs().total_cmp(&(*b - step).abs()))
}

fn bin_for(step: f64, first: f64, end: f64, count: usize) -> usize {
    if step == end { count } else { (((step - first) / ((end - first) / count as f64)).floor() as usize).min(count - 1) }
}

/// A dense cluster advertises its size without walking every authored key.
fn bin_population(tracks: &[KeyTrack<'_>], step: f64, first: f64, end: f64, count: usize) -> usize {
    let bin = bin_for(step, first, end, count);
    let span = (end - first) / count as f64;
    let lo = first + bin as f64 * span;
    let hi = first + (bin + 1) as f64 * span;
    tracks
        .iter()
        .map(|track| {
            if bin == count {
                let a = track.partition_point(|(s, _)| *s < end);
                let b = track.partition_point(|(s, _)| *s <= end);
                b.saturating_sub(a)
            } else {
                let a = track.partition_point(|(s, _)| *s < lo);
                let b = track.partition_point(|(s, _)| *s < hi.min(end));
                b.saturating_sub(a)
            }
        })
        .sum()
}

fn pose_is_exact(cursor: f64, steps: u32, index: usize, last: usize) -> bool {
    last == steps as usize && (cursor - index as f64).abs() <= 1e-9
}

// A sampled pose may be ahead of the playhead. A slash would make
// the second time look like the duration displayed in the transport.
fn monitor_time(status: &str, timeline: &str, shown: Option<f64>, cursor: f64) -> String {
    match shown {
        Some(time) if (time - cursor).abs() <= 1e-9 => format!("{status} · {time:.2} s"),
        Some(time) => format!("{status} {time:.2} s · {timeline} {cursor:.2} s"),
        None => format!("{status} · {timeline} {cursor:.2} s"),
    }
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
    Camera(Option<f64>),
    Marker(Option<f64>, caption_lane::Track<'a>),
    Light(Option<f64>),
    Visibility(Option<f64>),
    Explode,
    Joint { joint: u64, dof: usize, active: bool, selected: &'a [MovementKey], locked: bool, snap: bool, marquee: bool },
}

#[derive(Clone, Copy)]
enum LaneEvent {
    Seek(f64),
    Track,
    Key(f64),
    DragStart(f64),
    DragEnd(f64, f64),
    CaptionResize(usize, f64),
    MarqueeStart { step: f64, y_from_center: f32, additive: bool },
}

#[derive(Clone, Copy)]
struct KeyDrag {
    step: f64,
    x: f32,
    frames_per_pixel: f64,
}

#[derive(Clone, Copy)]
struct TimeAxis {
    last: f64,
    range: TimelineRange,
}

impl TimeAxis {
    fn first(self) -> f64 {
        self.last * self.range.start()
    }
    fn end(self) -> f64 {
        self.last * self.range.end()
    }
    fn x(self, left: f32, right: f32, step: f64) -> f32 {
        egui::lerp(left..=right, self.range.fraction_of((step / self.last).clamp(self.range.start(), self.range.end())).unwrap_or(0.0) as f32)
    }
}

// A modifier may be released before egui paints this frame. Read it at
// key-down, keeping one step per frame and opposing arrows neutral.
fn timeline_arrow(events: &[egui::Event]) -> (i32, egui::Modifiers) {
    let mut left = None;
    let mut right = None;
    for event in events {
        if let egui::Event::Key { key, pressed: true, modifiers, .. } = event {
            match key {
                egui::Key::ArrowLeft => left = Some(*modifiers),
                egui::Key::ArrowRight => right = Some(*modifiers),
                _ => {}
            }
        }
    }
    match (left, right) {
        (Some(mods), None) => (-1, mods),
        (None, Some(mods)) => (1, mods),
        _ => (0, egui::Modifiers::NONE),
    }
}

fn key_lane(
    ui: &mut egui::Ui,
    width: f32,
    axis: TimeAxis,
    cursor: f64,
    tracks: &[KeyTrack<'_>],
    label: &str,
    lane: Lane<'_>,
    bounds: Option<&mut egui::Rect>,
) -> Option<LaneEvent> {
    let t = Tokens::get();
    let inset = key_lane_left_inset(width, &t);
    if width <= inset + t.space_12 {
        return None;
    }
    let last = axis.last;
    let first = axis.first();
    let end = axis.end();
    let track = !matches!(lane, Lane::Ruler(_));
    let (r, hit) = ui.allocate_exact_size(egui::vec2(width, key_lane_height(&t, track)), egui::Sense::click_and_drag());
    if let Some(bounds) = bounds {
        *bounds = r;
    }
    if !ui.is_rect_visible(r) {
        return None;
    }
    let left = r.left() + inset;
    let right = r.right() - t.space_12;
    let y = if track { r.center().y } else { r.bottom() - t.space_10 };
    if let Lane::Joint { joint, dof, .. } = lane {
        crate::scenario::publish_target(&format!("animation:tracks:joint:{joint}:{dof}"), r);
    } else if matches!(lane, Lane::Camera(_)) {
        crate::scenario::publish_target("animation:tracks:camera", r);
    } else if matches!(lane, Lane::Explode) {
        crate::scenario::publish_target("animation:tracks:explode", r);
    } else if matches!(lane, Lane::Light(_)) {
        crate::scenario::publish_target("animation:tracks:light", r);
    } else if matches!(lane, Lane::Visibility(_)) {
        crate::scenario::publish_target("animation:tracks:visibility", r);
    } else if matches!(lane, Lane::Marker(..)) {
        crate::scenario::publish_target("animation:tracks:markers", r);
    } else {
        crate::scenario::publish_handle("animation:lane:start", egui::pos2(left, y));
        crate::scenario::publish_handle("animation:lane:end", egui::pos2(right, y));
    }
    // Time increases left to right, including with RTL chrome.
    let x_at = |step: f64| axis.x(left, right, step);
    let step_at = |x: f32| axis.range.domain_at(f64::from((x - left) / (right - left))).unwrap_or(axis.range.start()) * last;
    let hover_radius = (end - first) * f64::from(t.space_8 / (right - left));
    let count = (((right - left) / t.space_8) as usize).clamp(1, 512);
    let representatives = key_bins(tracks, first, end, count);
    // A selected key hidden in a dense bin replaces that bin's representative.
    // The paint, hover and drag all consume the same bounded list.
    let mut representatives = representatives;
    if let Lane::Joint { joint, dof, selected, .. } = lane {
        for key in selected.iter().filter(|k| k.track() == (joint, dof) && (first..=end).contains(&k.step)) {
            let bin = bin_for(key.step, first, end, count);
            representatives[bin] = Some(key.step);
        }
    }
    if let Lane::Camera(Some(step)) | Lane::Light(Some(step)) | Lane::Visibility(Some(step)) | Lane::Marker(Some(step), _) = lane
        && (first..=end).contains(&step)
        // The visibility editor follows the cursor even between keys.
        && (!matches!(lane, Lane::Visibility(_)) || tracks.iter().any(|keys| keys.iter().any(|k| k.0 == step)))
    {
        representatives[bin_for(step, first, end, count)] = Some(step);
    }
    let pick = |step: f64| pick_representative(&representatives, step, hover_radius);
    let hovered_key = hit.hover_pos().filter(|p| (p.y - y).abs() <= t.space_8 && p.x >= left && p.x <= right).and_then(|p| pick(step_at(p.x)));
    let painter = ui.painter_at(r);
    let accent = if ui.is_enabled() { t.accent } else { t.text_dim };
    let ruler_y = r.top() + t.space_8;
    let font = egui::FontId::monospace(t.font_small);
    let selected_track = matches!(
        lane,
        Lane::Joint { active: true, .. } | Lane::Camera(Some(_)) | Lane::Light(Some(_)) | Lane::Visibility(Some(_)) | Lane::Marker(Some(_), _)
    );
    painter.rect_filled(r, t.radius_sm, if selected_track { t.selected_bg } else { t.panel });
    painter.line_segment([egui::pos2(left, y), egui::pos2(right, y)], egui::Stroke::new(1.0, t.text_dim));
    let mut hidden_tip = None;
    if let Lane::Visibility(Some(_)) = lane && let Some(keys) = tracks.first() {
        for (start, stop) in visibility_editor::hidden_spans(keys, first, end) {
            let (a, b) = (x_at(start), x_at(stop));
            painter.line_segment([egui::pos2(a, y), egui::pos2(b, y)], egui::Stroke::new(t.space_4, accent.gamma_multiply(0.65)));
            if hit.hover_pos().is_some_and(|p| (p.y - y).abs() <= t.space_8 && p.x >= a && p.x < b) {
                hidden_tip = Some(format!("{label} · {}", tr!("prefs.origin_display_hidden")));
            }
        }
    }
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
        let spacing = ruler_spacing(end - first, right - left);
        let mut tick = (first / spacing).floor() * spacing + spacing;
        while tick < end && x_at(tick) < right - t.space_24 * 2.0 {
            if x_at(tick) < left + t.space_24 {
                tick += spacing;
                continue;
            }
            let x = x_at(tick);
            painter.line_segment([egui::pos2(x, ruler_y + t.space_8), egui::pos2(x, y - t.space_6)], egui::Stroke::new(1.0, t.border));
            ui_kit::paint_anchored(&painter, egui::pos2(x, ruler_y), egui::Align2::CENTER_CENTER, time_text(tick), font.clone(), t.text_dim);
            tick += spacing;
        }
        if right - left >= 60.0 {
            ui_kit::paint_anchored(&painter, egui::pos2(left, ruler_y), egui::Align2::LEFT_CENTER, time_text(first), font.clone(), t.text);
            ui_kit::paint_anchored(&painter, egui::pos2(right, ruler_y), egui::Align2::RIGHT_CENTER, format!("{} s", time_text(end)), font, t.text);
        }
    }

    if let Lane::Ruler(Some(marks)) = lane {
        let a = (marks.start as f64).max(first);
        let b = (marks.end as f64).min(end);
        if a < b {
            let span = egui::Rect::from_min_max(egui::pos2(x_at(a), ruler_y + t.space_8), egui::pos2(x_at(b), r.bottom()));
            painter.rect_filled(span, 0.0, t.accent.gamma_multiply(0.16));
        }
        for mark in [marks.start, marks.end] {
            if !(first..=end).contains(&(mark as f64)) {
                continue;
            }
            let x = x_at(mark as f64);
            painter.line_segment([egui::pos2(x, ruler_y + t.space_8), egui::pos2(x, r.bottom())], egui::Stroke::new(t.space_2, t.text_dim));
        }
    }
    if (first..=end).contains(&cursor) {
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
    }
    for step in representatives.iter().flatten().copied() {
        let x = x_at(step);
        let selected = match lane {
            Lane::Joint { joint, dof, selected, .. } => selected.contains(&MovementKey { joint, dof, step }),
            Lane::Camera(at) | Lane::Light(at) | Lane::Visibility(at) | Lane::Marker(at, _) => at == Some(step),
            _ => false,
        };
        let highlighted = selected || hovered_key == Some(step) || (step - cursor).abs() < 1e-6;
        let population = bin_population(tracks, step, first, end, count);
        if population > 1 {
            let r = t.space_6 + 1.0;
            painter.add(egui::Shape::closed_line(
                vec![egui::pos2(x, y - r), egui::pos2(x + r, y), egui::pos2(x, y + r), egui::pos2(x - r, y)],
                egui::Stroke::new(1.0, t.text_dim),
            ));
        }

        let size = if highlighted { t.space_6 } else { t.space_4 + 1.0 };
        let ink = if highlighted { accent } else { t.text };
        painter.add(egui::Shape::convex_polygon(
            vec![egui::pos2(x, y - size), egui::pos2(x + size, y), egui::pos2(x, y + size), egui::pos2(x - size, y)],
            ink,
            egui::Stroke::new(1.0, t.panel),
        ));
    }
    let mut caption_hovered = false;
    if let Lane::Marker(_, captions) = lane {
        if hit.has_focus() && ui.is_enabled() {
            ui.memory_mut(|m| m.set_focus_lock_filter(hit.id, egui::EventFilter { horizontal_arrows: true, ..Default::default() }));
        }
        match captions.show(ui, &hit, axis, left, right) {
            caption_lane::Action::Pass => {}
            caption_lane::Action::Hover => caption_hovered = true,
            caption_lane::Action::Hold => return None,
            caption_lane::Action::Select(step) => return Some(LaneEvent::Key(step)),
            caption_lane::Action::Resize(index, length) => return Some(LaneEvent::CaptionResize(index, length)),
        }
    }
    let tip = if let Some(step) = hovered_key {
        let population = bin_population(tracks, step, first, end, count);
        if population > 1 {
            format!("{:.3} s · {population} · {}", step / FPS, tr!("animation.selection.cluster"))
        } else {
            format!("{:.3} s", step / FPS)
        }
    } else {
        hidden_tip.unwrap_or_else(|| label.to_owned())
    };
    let tip =
        if matches!(lane, Lane::Joint { .. }) && hovered_key.is_none() { format!("{tip}\n{}", tr!("animation.selection.marquee_hint")) } else { tip };
    let hit = if caption_hovered { hit } else { hit.backing_on_hover_text(tip) };
    hit.widget_info(|| egui::WidgetInfo::slider(ui.is_enabled(), cursor, label));
    if hit.has_focus() && ui.is_enabled() {
        painter.rect_stroke(r, t.radius_sm, egui::Stroke::new(1.0, accent), egui::StrokeKind::Inside);
        if track && ui.input(|i| i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Space)) {
            if let Some(step) =
                tracks.iter().flat_map(|points| points.iter()).map(|p| p.0).min_by(|a, b| (*a - cursor).abs().total_cmp(&(*b - cursor).abs()))
            {
                return Some(LaneEvent::Key(step));
            }
        }
    }
    if hit.clicked() || hit.drag_started() {
        hit.request_focus();
    }
    let drag_id = hit.id.with("movement_key_drag");
    if let Lane::Joint { locked, snap, marquee, .. } = lane {
        if marquee {
            return None;
        }
        if hit.drag_started()
            && ui.is_enabled()
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
            && origin.x >= left
            && origin.x <= right
            && ui.input(|i| i.modifiers.shift)
        {
            return Some(LaneEvent::MarqueeStart {
                step: step_at(origin.x),
                y_from_center: origin.y - y,
                additive: ui.input(|i| i.modifiers.command || i.modifiers.ctrl),
            });
        }
        if hit.drag_started()
            && !locked
            && ui.is_enabled()
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
            && (origin.y - y).abs() <= t.space_8
            && origin.x >= left
            && origin.x <= right
            && let Some(step) = pick(step_at(origin.x))
        {
            ui.ctx().data_mut(|d| d.insert_temp(drag_id, KeyDrag { step, x: origin.x, frames_per_pixel: (end - first) / f64::from(right - left) }));
            return Some(LaneEvent::DragStart(step));
        }
        let drag = ui.ctx().data(|d| d.get_temp::<KeyDrag>(drag_id));
        if let Some(drag) = drag {
            let at = hit.interact_pointer_pos().or_else(|| ui.input(|i| i.pointer.latest_pos()));
            let delta = at.map_or(0.0, |p| f64::from(p.x - drag.x) * drag.frames_per_pixel);
            let delta = if snap { delta.round() } else { delta };
            let cancel = locked || !ui.is_enabled() || ui.input(|i| i.key_pressed(egui::Key::Escape));
            if cancel || hit.drag_stopped() {
                ui.ctx().data_mut(|d| d.remove::<KeyDrag>(drag_id));
                if !cancel && delta != 0.0 {
                    return Some(LaneEvent::DragEnd(drag.step, delta));
                }
                return None;
            }
            if hit.dragged() {
                let x = x_at(drag.step + delta);
                painter.line_segment([egui::pos2(x, r.top()), egui::pos2(x, r.bottom())], egui::Stroke::new(t.space_2, accent));
                return None;
            }
            ui.ctx().data_mut(|d| d.remove::<KeyDrag>(drag_id));
        }
        if hit.clicked() {
            if let Some(p) = hit.interact_pointer_pos()
                && p.x < left
            {
                return Some(LaneEvent::Track);
            }
            if let Some(step) = hovered_key {
                return Some(LaneEvent::Key(step));
            }
        }
    }
    if matches!(lane, Lane::Camera(_) | Lane::Light(_) | Lane::Visibility(_) | Lane::Marker(..) | Lane::Explode) && hit.clicked() {
        if let Some(step) = hovered_key {
            return Some(LaneEvent::Key(step));
        }
        if hit.interact_pointer_pos().is_some_and(|p| p.x < left) {
            return Some(LaneEvent::Track);
        }
    }
    if (hit.clicked() || hit.dragged() || hit.drag_started())
        && let Some(p) = hit.interact_pointer_pos()
        && (!track || p.x >= left - t.space_6)
    {
        if hit.clicked()
            && let Some(key) = hovered_key
        {
            return Some(LaneEvent::Seek(key));
        }
        return Some(LaneEvent::Seek(step_at(p.x).round().clamp(0.0, last)));
    }
    if hit.has_focus() && ui.is_enabled() {
        let (movement, mods) = ui.input(|input| timeline_arrow(&input.events));
        if movement != 0 {
            return if mods.shift {
                adjacent_key(tracks, cursor, last, movement > 0).map(if track { LaneEvent::Key } else { LaneEvent::Seek })
            } else {
                Some(LaneEvent::Seek((cursor.round() + f64::from(movement)).clamp(0.0, last)))
            };
        }
    }
    None
}

/// Keep the timeline transform exact even when a frame is less than one pixel.
/// Only the painted grips and their hit areas extend into the navigator padding.
struct NavigatorGripLayout {
    left: f32,
    right: f32,
    center: f32,
    radius: f32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum NavigatorDrag {
    Start,
    Pan,
    End,
}

impl NavigatorGripLayout {
    fn new(start: f32, end: f32, row: egui::Rect, t: &Tokens) -> Self {
        let center = (start + end) * 0.5;
        let left = start.min(center - t.space_12).max(row.left() + t.space_4);
        let right = end.max(center + t.space_12).min(row.right() - t.space_4);
        Self { left, right, center, radius: t.space_8 }
    }

    fn drag(&self, x: f32) -> NavigatorDrag {
        // The middle always belongs to pan, including at the first and last frame.
        if (x - self.left).abs() <= self.radius && x < (self.left + self.center) * 0.5 {
            NavigatorDrag::Start
        } else if (x - self.right).abs() <= self.radius && x > (self.right + self.center) * 0.5 {
            NavigatorDrag::End
        } else {
            NavigatorDrag::Pan
        }
    }
}

impl NavigatorDrag {
    fn apply(self, mut initial: TimelineRange, delta: f64) -> TimelineRange {
        match self {
            Self::Start => initial.set_start(initial.start() + delta),
            Self::End => initial.set_end(initial.end() + delta),
            Self::Pan => initial.pan(delta),
        }
        initial
    }
}

/// Presentation-only navigator. Its initial range is frozen for the whole drag,
/// so moving a grip never accumulates a delta or changes the actual clip.
fn time_navigator(app: &SolveApp, ui: &mut egui::Ui, width: f32, range: &mut TimelineRange) {
    let t = Tokens::get();
    let inset = key_lane_left_inset(width, &t);
    let (r, hit) = ui.allocate_exact_size(egui::vec2(width, t.control_height), egui::Sense::click_and_drag());
    let left = r.left() + inset;
    let right = r.right() - t.space_12;
    if right - left < 2.0 * t.space_2 {
        return;
    }
    let track = egui::Rect::from_min_max(egui::pos2(left, r.top() + t.space_6), egui::pos2(right, r.bottom() - t.space_6));
    let x = |v: f64| egui::lerp(left..=right, v as f32);
    let fraction = |p: f32| f64::from((p - left) / (right - left));
    let grips = |range: TimelineRange| NavigatorGripLayout::new(x(range.start()), x(range.end()), r, &t);
    let drag_id = hit.id.with("time_navigator_origin");
    if hit.drag_started() {
        ui.ctx().data_mut(|d| d.insert_temp(drag_id, *range));
    }
    if hit.dragged() {
        if let (Some(initial), Some(origin), Some(current)) =
            (ui.ctx().data(|d| d.get_temp::<TimelineRange>(drag_id)), ui.input(|i| i.pointer.press_origin()), hit.interact_pointer_pos())
        {
            let delta = fraction(current.x - origin.x + left);
            *range = grips(initial).drag(origin.x).apply(initial, delta);
            ui.ctx().request_repaint();
        }
    } else {
        ui.ctx().data_mut(|d| d.remove::<TimelineRange>(drag_id));
    }
    if hit.double_clicked() {
        range.fit();
    } else if hit.clicked() {
        hit.request_focus();
        if let Some(p) = hit.interact_pointer_pos() {
            let at = fraction(p.x);
            let layout = grips(*range);
            if !(layout.left..=layout.right).contains(&p.x) {
                range.pan(at - (range.start() + range.end()) * 0.5);
            }
        }
    }
    if hit.has_focus() && ui.is_enabled() {
        ui.memory_mut(|m| m.set_focus_lock_filter(hit.id, egui::EventFilter { horizontal_arrows: true, ..Default::default() }));
        let ((direction, mods), fit) = ui.input(|i| (timeline_arrow(&i.events), i.key_pressed(egui::Key::Home)));
        let delta = f64::from(direction) * range.span() * 0.1;
        if fit {
            range.fit();
        } else if direction != 0 {
            if mods.shift {
                range.set_start(range.start() + delta);
            } else if mods.alt {
                range.zoom_at((range.start() + range.end()) * 0.5, if direction > 0 { 1.1 } else { 1.0 / 1.1 });
            } else if mods.ctrl || mods.command {
                range.set_end(range.end() + delta);
            } else {
                range.pan(delta);
            }
        }
    }
    let thumb = egui::Rect::from_min_max(egui::pos2(x(range.start()), track.top()), egui::pos2(x(range.end()), track.bottom()));
    let p = ui.painter_at(r);
    p.rect_filled(track, t.control_radius, t.panel);
    let layout = grips(*range);
    if layout.left < thumb.left() || layout.right > thumb.right() {
        let grab = egui::Rect::from_x_y_ranges(layout.left..=layout.right, thumb.y_range());
        p.rect_filled(grab, t.control_radius, t.accent.gamma_multiply(0.25));
    }
    p.rect_filled(thumb, t.control_radius, t.accent.gamma_multiply(0.65));
    if hit.has_focus() {
        p.rect_stroke(track, t.control_radius, egui::Stroke::new(1.0, t.accent), egui::StrokeKind::Inside);
    }
    for edge in [layout.left, layout.right] {
        p.line_segment(
            [egui::pos2(edge, track.top() + t.space_2), egui::pos2(edge, track.bottom() - t.space_2)],
            egui::Stroke::new(t.space_2, t.text),
        );
    }
    if hit.hovered() {
        if let Some(p) = hit.hover_pos() {
            let edge = layout.drag(p.x) != NavigatorDrag::Pan;
            ui.ctx().set_cursor_icon(if edge { egui::CursorIcon::ResizeHorizontal } else { egui::CursorIcon::Grab });
        }
    }
    let label = tr!(app, "animation.navigator.help");
    hit.widget_info(|| egui::WidgetInfo::slider(ui.is_enabled(), range.span(), label));
    let hit = hit.backing_on_hover_text(label);
    crate::scenario::publish_target("animation:timeline:navigator", hit.rect);
    crate::scenario::publish_handle("animation:timeline:navigator:start", thumb.left_center());
    crate::scenario::publish_handle("animation:timeline:navigator:end", thumb.right_center());
    crate::scenario::publish_handle("animation:timeline:navigator:left", egui::pos2(layout.left, thumb.center().y));
    crate::scenario::publish_handle("animation:timeline:navigator:right", egui::pos2(layout.right, thumb.center().y));
    crate::scenario::publish_handle("animation:timeline:navigator:body", thumb.center());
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
/// The Animation editor owns the upper Browser and lower timeline only while
/// the read-only editor layout is active. Native authoring restores the host.
pub(crate) fn owns_editor_layout(app: &SolveApp) -> bool {
    active(app) && actions_enabled(app)
}

/// Avoid the full CAD orientation gizmo covering a small preview picture.
pub(crate) fn compact_monitor(app: &SolveApp, rect: egui::Rect) -> bool {
    owns_editor_layout(app) && (rect.width() < 340.0 || rect.height() < 190.0)
}

pub(crate) fn quick_create_ready(app: &SolveApp) -> bool {
    let state = &app.animation_workspace_state;
    state.owner == Some((app.session.uid, app.docs.views.active().id))
        && state.selection_revision == Some(app.session.revision)
        && matches!(state.selected, Some(Clip::Study(id)) if app.session.doc.assembly.studies.iter().any(|study| study.id == id))
        && !state.playing
        && state.video.is_none()
        && actions_enabled(app)
}

pub(crate) fn open_quick_create(app: &mut SolveApp) {
    let state = &mut app.animation_workspace_state;
    state.clear_selection();
    state.properties_tab = true;
    state.monitor_maximized = false;
    state.clip_editor.open = true;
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

pub(crate) const EDIT_TAB: &str = "ANIMATION EDIT";
pub(crate) const EXPORT_TAB: &str = "ANIMATION EXPORT";

pub(crate) fn ribbon_tab(tab: &str) -> bool {
    matches!(tab, "ANIMATION" | EDIT_TAB | EXPORT_TAB)
}

/// Edit uses the same native key selection and guarded transaction as Properties.
pub(crate) fn edit_ribbon(app: &mut SolveApp, ui: &mut egui::Ui, rect: egui::Rect) {
    if !rect.is_positive() {
        return;
    }
    let owner = (app.session.uid, app.docs.views.active().id);
    let mut state = std::mem::take(&mut app.animation_workspace_state);
    state.enter_owner(owner, app.preferences.animation_legacy_export_resolution);
    let t = Tokens::get();
    let mut body =
        ui.new_child(egui::UiBuilder::new().id_salt(("animation:edit:ribbon", owner)).max_rect(rect.shrink2(egui::vec2(t.space_8, t.space_2))));
    body.set_clip_rect(body.clip_rect().intersect(rect));
    if actions_enabled(app) {
        body.horizontal_wrapped(|ui| {
            let can = matches!(state.selected, Some(Clip::Study(_))) && !state.playing && state.video.is_none();
            ui.add_enabled_ui(can, |ui| {
                ui.strong(tr!(app, "ui.edit"));
                let labels = [tr!(app, "animation.camera.edit"), tr!(app, "animation.clips.edit"), tr!(app, "animation.markers.edit"), tr!(app, "render.tree_lights"), tr!(app, "cmd.browser_visibility")];
                let active = if state.clip_editor.open {
                    Some(1)
                } else if state.marker_editor.open {
                    Some(2)
                } else if state.light_editor.is_some() {
                    Some(3)
                } else if state.visibility_editor.is_some() {
                    Some(4)
                } else {
                    state.camera_editor.open.then_some(0)
                };
                let menu = ui_kit::compact_dropdown_menu(ui, "animation:metadata:menu", labels[active.unwrap_or(0)], |ui| {
                    for (i, label) in labels.into_iter().enumerate() {
                        let btn = ui_kit::list_picker(ui, &format!("animation:metadata:{i}"), label, active == Some(i));
                        crate::scenario::publish_target(&format!("animation:metadata:select:{i}"), btn.rect);
                        if btn.clicked() {
                            state.camera_editor.reset_selection();
                            state.clip_editor.reset();
                            state.light_editor = None;
                            state.visibility_editor = None;
                            state.marker_editor.reset();
                            match i {
                                0 => state.camera_editor.open = true,
                                1 => state.clip_editor.open = true,
                                2 => state.marker_editor.begin(state.cursor),
                                3 => state.light_editor = Some(Default::default()),
                                _ => state.visibility_editor = Some(Default::default()),
                            }
                            state.reveal_metadata = true;
                            state.timeline_panel.minimized = false;
                            state.properties_tab = true;
                            state.monitor_maximized = false;
                            state.selected_keys.clear();
                            state.active_track = None;
                            ui.close();
                        }
                    }
                });
                crate::scenario::publish_target("animation:metadata:menu", menu.rect);
            });
            if show_ribbon_retime(&state, app.session.revision) {
                ui.separator();
                let handle = "animation:edit:retime:apply";
                ui.add_enabled_ui(can_retime(&state), |ui| {
                    duplicate_at_playhead(app, ui, &mut state, handle);
                    retime_fields(app, ui, &mut state, handle);
                });
            }
        });
        if let Some(Clip::Study(id)) = state.selected
            && let Some(study) = app.session.doc.assembly.studies.iter().find(|s| s.id == id)
            && !state.playing
            && let Some(action) = movement_tools::show(app, &mut body, &app.session.doc, study)
        {
            state.ribbon_track = Some((app.session.revision, id, action));
        }
    } else {
        body.label(tr!(app, "animation.workspace.empty"));
    }
    app.animation_workspace_state = state;
    crate::scenario::publish_rect("animation:edit:ribbon", body.min_rect());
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
    let unavailable = if !actions_enabled(app) {
        Some(tr!(app, "animation.export.finish_tool"))
    } else if state.playing {
        Some(tr!(app, "animation.export.stop_playback"))
    } else if clip.is_none() {
        Some(tr!(app, "animation.workspace.empty"))
    } else if state.video.is_some() {
        Some(tr!(app, "animation.export.job_active"))
    } else {
        None
    };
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
        let action = animation_export_settings::show(app, &mut body, scope, &mut state.export, unavailable);
        if let Some(clip) = clip {
            let frames = match clip {
                Clip::Study(id) => sources.studies.iter().find(|s| s.id == id).map_or(1, |s| s.steps) as usize,
                Clip::Exploded(_) => {
                    if state.back {
                        80
                    } else {
                        40
                    }
                }
            };
            let count = state.export_marks.as_ref().map_or(frames, |span| span.len());
            let note = if state.export.penumbra() {
                format!("MP4 · {count} · {:.2} s", count as f64 / FPS)
            } else {
                format!("GIF/APNG · {}", tr!(app, "animation.export.full_clip"))
            };
            if state.export.penumbra() {
                let range = ui_kit::compact_dropdown_menu(&mut body, scope.with("range"), &note, |ui| {
                    ui.label("MP4");
                    let full = frames;
                    let at = state.cursor.ceil().clamp(0.0, full as f64) as usize;
                    let current = state.export_marks.clone().unwrap_or(0..full);
                    let in_label = format!("{} · {} s", tr!(app, "ui.frame_trim.start"), time_text(current.start as f64));
                    let out_label = format!("{} · {} s", tr!(app, "ui.frame_trim.end"), time_text(current.end as f64));
                    let start = ui_kit::text_button(ui, &in_label, unavailable.is_none() && at < current.end)
                        .backing_on_hover_text(tr!(app, "animation.help.mark"));
                    crate::scenario::publish_target("animation:mark:in", start.rect);
                    if start.clicked() {
                        state.export_marks = Some(at..current.end);
                    }
                    let current = state.export_marks.clone().unwrap_or(0..full);
                    let end = ui_kit::text_button(ui, &out_label, unavailable.is_none() && at > current.start)
                        .backing_on_hover_text(tr!(app, "animation.help.mark"));
                    crate::scenario::publish_target("animation:mark:out", end.rect);
                    if end.clicked() {
                        state.export_marks = Some(current.start..at);
                    }
                    ui.label(format!(
                        "{} · {:.2} s",
                        state.export_marks.as_ref().map_or(full, |s| s.len()),
                        state.export_marks.as_ref().map_or(full, |s| s.len()) as f64 / FPS
                    ));
                    let clear = ui_kit::icon_action(ui, tr!(app, "ui.clear"), "cancel", unavailable.is_none() && state.export_marks.is_some(), false)
                        .backing_on_hover_text(tr!(app, "animation.help.clear"));
                    crate::scenario::publish_target("animation:mark:clear", clear.rect);
                    if clear.clicked() {
                        state.export_marks = None;
                    }
                });
                crate::scenario::publish_target("animation:mark:range", range.rect);
            } else {
                body.label(note);
            }
        }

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
// Keep locked selections visible with disabled fields, but never offer
// movement commands for unrelated metadata or a previous document revision.
fn show_ribbon_retime(state: &State, revision: u64) -> bool {
    matches!(state.selected, Some(Clip::Study(_))) && state.selection_revision == Some(revision) && !state.selected_keys.keys().is_empty()
}

fn can_retime(state: &State) -> bool {
    let keys = state.selected_keys.keys();
    !keys.is_empty() && !state.playing && state.video.is_none() && keys.iter().all(|key| !state.locked_tracks.contains(&key.track()))
}

fn retime_fields(app: &SolveApp, ui: &mut egui::Ui, state: &mut State, handle: &str) {
    ui.label(tr!(app, "ui.offset"));
    ui_kit::number_field(ui, &mut state.retime_offset, -100_000.0..=100_000.0, 1.0, " f");
    ui.label(tr!(app, "ui.scale"));
    ui_kit::number_field(ui, state.retime_scale.get_or_insert(1.0), 0.001..=1000.0, 0.01, "×");
    let apply = ui_kit::text_button(ui, tr!(app, "ui.apply"), true);
    crate::scenario::publish_target(handle, apply.rect);
    if apply.clicked() {
        state.request_retime(app.session.revision, state.retime_offset, state.retime_scale.unwrap_or(1.0), false);
    }
}

fn duplicate_at_playhead(app: &SolveApp, ui: &mut egui::Ui, state: &mut State, handle: &str) {
    let offset = state.selected_keys.keys().iter().map(|key| key.step).min_by(f64::total_cmp).map(|first| state.cursor - first);
    let button = ui_kit::text_button(ui, tr!(app, "animation.selection.duplicate_at_cursor"), offset.is_some_and(|offset| offset != 0.0));
    crate::scenario::publish_target(&format!("{handle}:duplicate"), button.rect);
    if button.clicked()
        && let Some(offset) = offset
    {
        state.request_retime(app.session.revision, offset, 1.0, true);
    }
}

fn movement_clipboard(app: &SolveApp, ui: &mut egui::Ui, state: &mut State, steps: u32, enabled: bool, area: &str) {
    let revision = app.session.revision;
    let copy = ui_kit::icon_action(ui, tr!(app, "ui.copy"), "copy", enabled && can_retime(state), false);
    crate::scenario::publish_target(&format!("animation:{area}:copy"), copy.rect);
    if copy.clicked() {
        state.copy_keys(revision);
    }
    let count = state.copied_keys.as_ref().map_or(0, |copy| copy.keys.len());
    let offset = state.paste_offset(revision, steps);
    let label = format!("{} · {count}", tr!(app, "ui.paste"));
    let paste = ui_kit::icon_action(ui, &label, "paste", enabled && offset.is_some(), false);
    crate::scenario::publish_target(&format!("animation:{area}:paste"), paste.rect);
    if paste.clicked()
        && let (Some(copy), Some(offset)) = (&state.copied_keys, offset)
    {
        state.retime_request = Some(RetimeRequest { study: copy.study, revision, keys: copy.keys.clone(), offset, scale: 1.0, duplicate: true });
    }
    if count > 0 {
        ui.label(format!("×{count}"));
    }
}

fn retime_controls(app: &SolveApp, ui: &mut egui::Ui, state: &mut State, handle: &str) {
    let count = state.selected_keys.keys().len();
    ui.label(format!("{} · {count}", tr!(app, "ui.selection")));
    ui.add_enabled_ui(can_retime(state), |ui| {
        ui.horizontal_wrapped(|ui| {
            retime_fields(app, ui, state, handle);
            duplicate_at_playhead(app, ui, state, handle);
        });
    });
}

fn properties_contents(app: &SolveApp, ui: &mut egui::Ui, id: egui::Id, state: &mut State, steps: u32, clip_name: Option<&str>) {
    egui::ScrollArea::vertical().id_salt(id.with("properties_scroll")).max_height(ui.available_height()).show(ui, |ui| {
        ui.label(clip_name.unwrap_or(tr!(app, "animation.workspace.empty")));
        ui.label(format!("{:.2} / {:.2} s", state.cursor / FPS, f64::from(steps) / FPS));
        if let Some(Clip::Study(study)) = state.selected {
            if let Some(study) = app.session.doc.assembly.studies.iter().find(|s| s.id == study) {
                ui.separator();
                let editable=!state.playing && state.video.is_none();
                if state.clip_editor.open {
                    if let Some(packet)=state.clip_editor.controls(app,ui,study,state.cursor,&mut state.time_range,editable){
                        state.metadata_request=Some((app.session.revision,study.id,packet));
                    }
                    if ui_kit::text_button(ui,tr!(app,"Motion"),true).clicked(){state.clip_editor.reset();}
                    return;
                }
                if let Some(editor) = &mut state.visibility_editor {
                    if let Some(keys) = editor.controls(app,ui,study,state.cursor,editable) {
                        state.metadata_request = Some((app.session.revision,study.id,json!({"study":study.id,"visibility_keys":keys})));
                    }
                    if ui_kit::text_button(ui,tr!(app,"Motion"),true).clicked() { state.visibility_editor=None; }
                    return;
                }
                if let Some(editor) = &mut state.light_editor {
                    if let Some(keys) = editor.controls(app,ui,study,state.cursor,editable) {
                        state.metadata_request = Some((app.session.revision,study.id,json!({"study":study.id,"light_keys":keys})));
                    }
                    if !study.light_keys.is_empty() {
                        let mut muted = study.light_muted;
                        let toggle = ui.add_enabled_ui(editable, |ui| ui_kit::checkbox(ui, tr!(app,"render.lighting_mute"), &mut muted)).inner;
                        crate::scenario::publish_target("animation:light:mute", toggle.rect);
                        if muted != study.light_muted {
                            state.metadata_request = Some((app.session.revision,study.id,json!({"study":study.id,"light_muted":muted})));
                        }
                    }
                    if ui_kit::text_button(ui,tr!(app,"Motion"),true).clicked() { state.light_editor=None; }
                    return;
                }
                if state.marker_editor.open {
                    if let Some(markers)=state.marker_editor.controls(app,ui,study,&mut state.cursor,&mut state.time_range,editable){
                        state.metadata_request=Some((app.session.revision,study.id,json!({"study":study.id,"markers":markers})));
                    }
                    if ui_kit::text_button(ui,tr!(app,"Motion"),true).clicked(){state.marker_editor.reset();}
                    return;
                }
                if state.camera_editor.open {
                    if let Some(keys)=state.camera_editor.show(app,ui,study,state.cursor,editable && study.camera_clips.as_ref().is_none_or(|film|film.clips.is_empty())){
                        state.camera_request=Some((app.session.revision,study.id,keys));
                    }
                    if ui_kit::text_button(ui,tr!(app,"Motion"),true).clicked(){state.camera_editor.reset_selection();}
                    return;
                }
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("{} · {}", tr!(app, "Motion"), study.keys.len()));
                    if !study.keys.is_empty() {
                        movement_clipboard(app, ui, state, study.steps, editable, "properties");
                    }
                });
                mixed_selection::show(app, ui, &study.keys, state.selected_keys.keys());
                for track in &study.keys {
                    let name = app.session.doc.joint(track.joint).map_or_else(|| format!("#{}", track.joint), |j| j.name.clone());
                    let mut label = format!("{name} · {}", track.index + 1);
                    if track.animation_muted {
                        label.push_str(&format!(" · {}", tr!(app, "animation.movement.muted")));
                    }
                    let address = (track.joint, track.index);
                    if ui_kit::list_picker(
                        ui,
                        &format!("animation:properties:track:{}:{}", track.joint, track.index),
                        &label,
                        state.active_track == Some(address),
                    )
                    .clicked()
                    {
                        state.active_track = Some(address);
                        state.selected_keys.clear();
                    }
                }
                if let Some(address) = state.active_track {
                    if let Some(track) = study.keys.iter().find(|k| (k.joint, k.index) == address) {
                        let mut muted = track.animation_muted;
                        let toggle = ui.add_enabled_ui(editable, |ui| ui_kit::checkbox(ui, tr!(app, "animation.movement.mute"), &mut muted)).inner;
                        crate::scenario::publish_target("animation:movement:mute", toggle.rect);
                        if muted != track.animation_muted {
                            let revision = app.session.revision;
                            let packet = json!({"study":study.id,"mute_movement":{
                                "revision":revision,"joint":track.joint,"index":track.index,"muted":muted
                            }});
                            state.metadata_request = Some((revision, study.id, packet));
                        }
                    }
                    let mut locked = state.locked_tracks.contains(&address);
                    ui_kit::checkbox(ui, tr!(app, "ui.lock"), &mut locked);
                    if locked {
                        state.locked_tracks.insert(address);
                    } else {
                        state.locked_tracks.remove(&address);
                    }
                }
                if let [address] = state.selected_keys.keys()
                    && let Some(track) = study.keys.iter().find(|k| (k.joint, k.index) == address.track())
                    && let Some((i, (_, value))) = track.points.iter().enumerate().find(|(_, p)| p.0 == address.step)
                {
                    let angle = app.session.doc.joint(track.joint).is_some_and(|j| j.kind.is_angle(track.index));
                    ui.label(format!(
                        "{:.3} s · {:.3} {}",
                        address.step / FPS,
                        if angle { value.to_degrees() } else { *value },
                        if angle { "°" } else { "mm" }
                    ));
                    if let Some(expr) = track.exprs.get(i).and_then(Option::as_deref) {
                        ui.label(expr);
                    }

                    if let Some(next)=track.points.get(i+1) {
                        let easing=track.easing(i);
                        let editable=!state.playing && !state.locked_tracks.contains(&address.track()) && track.curve(i).is_none();
                        use solidcraft_engine::doc::motion::StudyEasing;
                        let options=[(StudyEasing::Linear,tr!(app,"animation.easing.linear")),(StudyEasing::EaseIn,tr!(app,"animation.easing.in")),(StudyEasing::EaseOut,tr!(app,"animation.easing.out")),(StudyEasing::EaseInOut,tr!(app,"animation.easing.in_out")),(StudyEasing::Step,tr!(app,"animation.easing.step"))];
                        let title=options.iter().find(|(kind,_)|*kind==easing).map_or(tr!(app,"animation.easing.linear"),|(_,label)|*label);
                        ui.label(tr!(app,"animation.easing.outgoing"));
                        if let Some(formula)=track.curve(i){ui.label(formula);}
                        else{
                            ui.add_enabled_ui(editable,|ui|{
                                let menu=ui_kit::compact_dropdown_menu(ui,id.with("segment_easing"),title,|ui|{
                                    for (kind,label) in options{
                                        if ui_kit::list_picker(ui,&format!("animation:easing:{kind:?}"),label,kind==easing).clicked(){
                                            if kind!=easing{
                                                state.easing_request=Some((app.session.revision,study.id,json!({"joint":address.joint,"index":address.dof,"start":address.step,"end":next.0,"easing":kind})));
                                            }
                                            ui.close();
                                        }
                                    }
                                });
                                crate::scenario::publish_target("animation:easing:menu",menu.rect);
                            });
                            let t=Tokens::get();
                            let size=egui::vec2(ui.available_width().min(250.0),t.control_height*3.0);
                            if size.x>t.space_24{
                                let (r,_)=ui.allocate_exact_size(size,egui::Sense::hover());
                                let plot=r.shrink(t.space_8);
                                let painter=ui.painter_at(r);
                                painter.rect_filled(r,t.radius_sm,t.panel);
                                let points=(0..=48).map(|i|{
                                    let x=f64::from(i)/48.0;
                                    egui::pos2(egui::lerp(plot.left()..=plot.right(),x as f32),egui::lerp(plot.bottom()..=plot.top(),easing.apply(x) as f32))
                                }).collect::<Vec<_>>();
                                painter.add(egui::Shape::line(points,egui::Stroke::new(t.space_2,t.accent)));
                            }
                        }
                    }
                }
                retime_controls(app, ui, state, "animation:retime:apply");
            }
        }
    });
}

fn animation_browser_contents(app: &mut SolveApp, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.strong(tr!(app, "ui.browser_title"));
        let search = ui_kit::icon_action(ui, tr!(app, "ui.browser_search_hint"), "zoom", true, false);
        if search.clicked() {
            if crate::browser_search::bar_shown(app) {
                app.tree.search.clear();
            } else {
                app.tree.search.show();
            }
        }
    });
    crate::browser::panel_contents(app, ui);
}

/// Draw one existing native viewport inside the measured monitor. Only the
/// header and inspector are registered as occluders; the picture owns input.
#[allow(clippy::too_many_arguments)]
fn draw_monitor(
    app: &mut SolveApp,
    ui: &mut egui::Ui,
    id: egui::Id,
    area: egui::Rect,
    state: &mut State,
    steps: u32,
    clip_name: Option<&str>,
    target: Option<PoseKey>,
) {
    if !area.is_positive() {
        app.viewport.rect = None;
        return;
    }
    let t = Tokens::get();
    let chrome = ui_kit::Container::for_layout(ui_kit::LayoutMode::Floating, ui_kit::Surface::Chrome);
    let frame = chrome.frame(ui.ctx(), t.toolbar, crate::frame::Side::Left).inner_margin(egui::Margin::same(t.space_6 as i8));
    let split = monitor_layout::monitor_width(area.width(), chrome.gap(), state.monitor_fraction.unwrap_or(0.55), state.monitor_maximized);
    let monitor = egui::Rect::from_min_max(egui::pos2(area.right() - split, area.top()), area.max);
    if monitor.left() > area.left() + chrome.gap() {
        let inspector = egui::Rect::from_min_max(area.min, egui::pos2(monitor.left() - chrome.gap(), area.bottom()));
        ui_kit::Container::paint_frame(ui.painter(), frame, inspector - frame.total_margin());
        crate::shell::register_panel(app, "animation:properties", Some(inspector));
        crate::scenario::publish_rect("animation:properties", inspector);
        let mut body = ui.new_child(egui::UiBuilder::new().id_salt(id.with("properties")).max_rect(inspector - frame.total_margin()));
        body.set_clip_rect(body.clip_rect().intersect(inspector));
        let inner = inspector - frame.total_margin();
        let browser_visible = app.ui.show_browser;
        if browser_visible && inner.width() >= 385.0 {
            let browser_width = (inner.width() * 0.43).max(155.0).min(inner.width() - 190.0);
            let browser = egui::Rect::from_min_max(inner.min, egui::pos2(inner.left() + browser_width, inner.bottom()));
            let props = egui::Rect::from_min_max(egui::pos2(browser.right() + chrome.gap(), inner.top()), inner.max);
            let mut left = ui.new_child(egui::UiBuilder::new().id_salt(id.with("browser")).max_rect(browser));
            left.set_clip_rect(left.clip_rect().intersect(browser));
            animation_browser_contents(app, &mut left);
            crate::scenario::publish_rect("animation:browser", browser);
            let mut right = ui.new_child(egui::UiBuilder::new().id_salt(id.with("properties_wide")).max_rect(props));
            right.set_clip_rect(right.clip_rect().intersect(props));
            right.strong(tr!(app, "ui.properties"));
            properties_contents(app, &mut right, id, state, steps, clip_name);
        } else {
            if browser_visible {
                let labels = [tr!(app, "ui.browser_title"), tr!(app, "ui.properties")];
                let targets = ["animation:browser:tab", "animation:properties:tab"];
                let mut selected = usize::from(state.properties_tab);
                if ui_kit::segmented(
                    &mut body,
                    &mut selected,
                    &labels,
                    ui_kit::Segments { compact: true, workspace_accent: true, targets: &targets, ..Default::default() },
                ) {
                    state.properties_tab = selected == 1;
                }
            }
            if browser_visible && !state.properties_tab {
                animation_browser_contents(app, &mut body);
                crate::scenario::publish_rect("animation:browser", inspector);
            } else {
                properties_contents(app, &mut body, id, state, steps, clip_name);
            }
        }
        let grip = egui::Rect::from_min_max(egui::pos2(inspector.right(), area.top()), egui::pos2(monitor.left(), area.bottom()));
        let response = ui
            .interact(grip, id.with("monitor_split"), egui::Sense::click_and_drag())
            .on_hover_cursor(egui::CursorIcon::ResizeHorizontal)
            .backing_on_hover_text(tr!(app, "ui.panel_host.resize"));
        if response.double_clicked() {
            state.monitor_fraction = None;
            ui.ctx().request_repaint();
        } else if let Some(v) = panel_drag(ui, &response, egui::vec2(split, 0.0), egui::vec2(-1.0, 0.0)) {
            state.monitor_fraction = Some((v.x / area.width()).clamp(0.35, 0.85));
            ui.ctx().request_repaint();
        }
        crate::scenario::publish_target("animation:monitor:split", grip);
    }
    ui_kit::Container::paint_frame(ui.painter(), frame, monitor - frame.total_margin());
    crate::scenario::publish_rect("animation:monitor", monitor);
    let inner = monitor - frame.total_margin();
    if !inner.is_positive() {
        app.viewport.rect = None;
        return;
    }
    let header = egui::Rect::from_min_max(inner.min, egui::pos2(inner.right(), (inner.top() + t.control_height).min(inner.bottom())));
    let mut head = ui.new_child(
        egui::UiBuilder::new().id_salt(id.with("monitor_header")).max_rect(header).layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    head.set_clip_rect(head.clip_rect().intersect(header));
    let (label, icon) = if state.monitor_maximized { (tr!(app, "ui.restore"), "restore") } else { (tr!(app, "ui.expand"), "fit") };
    let toggle = ui_kit::icon_action(&mut head, label, icon, true, false);
    crate::scenario::publish_target(if state.monitor_maximized { "animation:monitor:restore" } else { "animation:monitor:maximize" }, toggle.rect);
    if toggle.clicked() {
        state.monitor_maximized = !state.monitor_maximized;
        ui.ctx().request_repaint();
    }
    if let Some(task) = &state.video {
        let p = task.progress();
        let label = format!("MP4 · {}/{}", p.done, p.total);
        let button =
            ui_kit::compact_icon_label_button(&mut head, &label, "export", true).backing_on_hover_text(tr!(app, "animation.export.job_active"));
        if button.clicked() {
            app.ui.tab = EXPORT_TAB.into();
            ui.ctx().request_repaint();
        }
        crate::scenario::publish_target("animation:monitor:export_job", button.rect);
    }
    let authored = match state.selected {
        Some(Clip::Study(id)) => app.session.doc.assembly.studies.iter().find(|s| s.id == id && s.has_camera_track()),
        _ => None,
    };
    if authored.is_some() {
        let label =
            if state.camera_editor.review || state.playing { tr!(app, "animation.camera.output") } else { tr!(app, "animation.camera.inspection") };
        let toggle = ui_kit::text_button(&mut head, label, !state.playing);
        crate::scenario::publish_target("animation:camera:review", toggle.rect);
        if toggle.clicked() {
            state.camera_editor.review = !state.camera_editor.review;
            ui.ctx().request_repaint();
        }
    }
    let review_camera = (state.camera_editor.review || state.playing)
        .then(|| {
            let study = authored?;
            let key = state.shown.as_ref()?.0;
            let target = target?;
            if key.owner != target.owner
                || key.revision != target.revision
                || key.clip != target.clip
                || key.last != target.last
                || key.back != target.back
            {
                return None;
            }
            Some(study.camera_at(key.index as f64 / key.last.max(1) as f64).unwrap_or_else(|| state.export.output_base_camera(app)))
        })
        .flatten();
    let fade = review_camera.and_then(|_| {
        let study = authored?;
        let key = state.shown.as_ref()?.0;
        study.camera_clips.as_ref()?.crossfade_at(key.index as f64 / key.last.max(1) as f64 * f64::from(study.steps))
    });
    let preview = match fade {
        Some((_, mix)) => format!("MP4 · {} {:.0}%", tr!(app, "animation.clips.crossfade"), mix * 100.0),
        None => tr!(app, "Preview").to_string(),
    };
    head.add(egui::Label::new(preview).truncate());
    crate::shell::register_panel(app, "animation:monitor:header", Some(header));
    let mut footer_caption = None;
    let footer_h = t.control_height.min((inner.bottom() - header.bottom()).max(0.0));
    let picture = egui::Rect::from_min_max(egui::pos2(inner.left(), header.bottom()), egui::pos2(inner.right(), inner.bottom() - footer_h));
    if picture.is_positive() {
        ui.painter().rect_filled(picture, t.radius_sm, t.panel);
        let (w, h) = state.export.size;
        let (width, height) = monitor_layout::aspect_size(picture.width(), picture.height(), w, h);
        let canvas = egui::Rect::from_center_size(picture.center(), egui::vec2(width, height));
        if canvas.is_positive() {
            let mut viewport = ui.new_child(egui::UiBuilder::new().id_salt(id.with("monitor_canvas")).max_rect(canvas));
            viewport.set_clip_rect(viewport.clip_rect().intersect(canvas));
            crate::scenario::publish_rect("animation:monitor:canvas", canvas);
            app.animation_preview = state.shown.as_ref().and_then(|(key, pose)| {
                let target = target?;
                (target.revision == app.session.revision
                    && key.owner == target.owner
                    && key.revision == target.revision
                    && key.clip == target.clip
                    && key.back == target.back
                    && key.last == target.last)
                    .then(|| Pose { hidden_occurrences: pose.hidden_occurrences.clone(), doc: pose.doc.clone(), world: pose.world.clone() })
            });
            app.animation_output_camera = review_camera;
            let stored_camera = app.cam;
            if let Some(camera) = review_camera {
                app.cam = camera;
            }
            // The animated mask belongs only to the review viewport.
            let original = app.animation_preview.as_ref().map(|pose|
                std::mem::replace(&mut app.session.visibility.hidden_occurrences, pose.hidden_occurrences.clone()));
            crate::viewport::show(app, &mut viewport);
            if let Some(hidden) = original {
                app.session.visibility.hidden_occurrences = hidden;
            }
            if app.animation_preview.is_some()
                && let Some((key, _)) = &state.shown
                && let Clip::Study(study_id) = key.clip
                && let Some(study) = app.session.doc.assembly.studies.iter().find(|study| study.id == study_id)
                && !study.light_muted
                && let Some(light) = solidcraft_engine::doc::study_light::sample(&study.light_keys,
                    key.index as f64 / key.last.max(1) as f64 * f64::from(study.steps))
            {
                let text = format!("{} · {:.2} · {:.0}° / {:.0}°", tr!(app,"render.tree_lights"), light.intensity, light.azimuth, light.elevation);
                let painter = viewport.painter_at(canvas);
                let galley = painter.layout_no_wrap(text, egui::FontId::proportional(t.font_body), t.text);
                let origin = canvas.left_top() + egui::vec2(t.space_8, t.space_8);
                let bounds = egui::Rect::from_min_size(origin, galley.size()).expand(t.space_4);
                painter.rect_filled(bounds, t.radius_sm, t.panel);
                painter.galley(origin, galley, t.text);
                crate::scenario::publish_rect("animation:monitor:light", bounds.intersect(canvas));
            }
            if app.animation_preview.is_some()
                && let Some((key, _)) = &state.shown
                && let Clip::Study(study_id) = key.clip
                && let Some(study) = app.session.doc.assembly.studies.iter().find(|study| study.id == study_id)
                && let Some(caption) = study.caption_at(key.index as f64 / key.last.max(1) as f64)
            {
                let painter = viewport.painter_at(canvas);
                let width = (canvas.width() - 4.0 * t.space_8).max(1.0);
                let galley = painter.layout(caption.name.clone(), egui::FontId::proportional(t.font_body), t.text, width);
                // Keep a compact model unobstructed. On larger monitors,
                // position captions above the actual navigation controls.
                let bar = crate::canvas::nav_bar_in(ui.ctx(), canvas);
                let bottom = bar.filter(|r| r.bottom() > canvas.center().y).map_or(canvas.bottom(), |r| r.top());
                let origin = egui::pos2(canvas.center().x - galley.size().x * 0.5, bottom - galley.size().y - t.space_12);
                let bounds = egui::Rect::from_min_size(origin, galley.size()).expand(t.space_4);
                if compact_monitor(app, canvas) || bounds.top() < canvas.center().y || bar.is_some_and(|r| r.intersects(bounds)) {
                    footer_caption = Some(caption.name.clone());
                } else {
                    painter.rect_filled(bounds, t.radius_sm, t.panel);
                    painter.galley(origin, galley, t.text);
                    crate::scenario::publish_rect("animation:monitor:caption", bounds.intersect(canvas));
                }
            }
            if review_camera.is_some() {
                app.cam = stored_camera;
            }
            app.animation_preview = None;
        } else {
            app.viewport.rect = None;
        }
    } else {
        app.viewport.rect = None;
    }
    if footer_h > 0.0 {
        let footer = egui::Rect::from_min_max(egui::pos2(inner.left(), inner.bottom() - footer_h), inner.max);
        let mut row = ui.new_child(
            egui::UiBuilder::new().id_salt(id.with("monitor_status")).max_rect(footer).layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        row.set_clip_rect(row.clip_rect().intersect(footer));
        let current = target.and_then(|k| state.shown.as_ref().map(|(shown, _)| *shown == k));
        let status = if state.selected.is_none() {
            tr!(app, "animation.workspace.empty")
        } else if target.is_some() && state.failed == target {
            tr!(app, "animation.workspace.preview_stopped")
        } else if current != Some(true) {
            tr!(app, "animation.monitor.resolving")
        } else if target.is_some_and(|k| !pose_is_exact(state.cursor, steps, k.index, k.last)) {
            tr!(app, "animation.monitor.sampled")
        } else {
            tr!(app, "animation.monitor.exact")
        };
        let shown_time = state
            .shown
            .as_ref()
            .filter(|(k, _)| {
                target.is_some_and(|t| k.owner == t.owner && k.revision == t.revision && k.clip == t.clip && k.back == t.back && k.last == t.last)
            })
            .map(|(k, _)| f64::from(steps) * k.index as f64 / k.last.max(1) as f64 / FPS);
        let text = monitor_time(status, tr!(app, "animation.workspace.timeline"), shown_time, state.cursor / FPS);
        if let Some(caption) = footer_caption {
            let width = row.available_width() * 0.5;
            row.add_sized([width, footer_h], egui::Label::new(text).truncate());
            let response = row.add(egui::Label::new(egui::RichText::new(&caption).strong()).truncate()).on_hover_text(caption);
            crate::scenario::publish_rect("animation:monitor:caption", response.rect.intersect(footer));
        } else {
            row.add(egui::Label::new(text).truncate());
        }
        crate::scenario::publish_rect("animation:monitor:status", footer);
    }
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
    app.animation_output_camera = None;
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
    if state.selection_revision != Some(app.session.revision) {
        state.clear_selection();
        state.selection_revision = Some(app.session.revision);
    }
    if state.copied_keys.as_ref().is_some_and(|copy| copy.revision != app.session.revision) {
        state.copied_keys = None;
    }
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
    crate::shell::register_panel(app, "animation:monitor:header", None);
    crate::shell::register_panel(app, "animation:properties", None);
    let bounds = crate::shell::bottom_readout_rect(app, crate::shell::workspace_content(app, rect));
    let bounds = timeline_card_bounds(bounds, rect, chrome.gap());
    let bounds = timeline_bounds(bounds, &crate::shell::left_panels(app), chrome.gap());
    let timeline_label = tr!(app, "animation.workspace.timeline");
    let panel = state.timeline_panel;
    let floating = panel.floating_origin.is_some();
    let band = panel.rect(bounds, &t);
    let study_action = state.ribbon_track.take().and_then(|(revision, study, action)| {
        (idle && !state.playing && revision == app.session.revision && state.selected == Some(Clip::Study(study))).then_some(action)
    });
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
                        if matches!(state.selected, Some(Clip::Study(_))) {
                            let group = ui_kit::icon_action(
                                ui,
                                tr!(app, "Motion"),
                                if state.movement_folded { "panel_dock_bottom" } else { "chevron" },
                                true,
                                false,
                            );
                            crate::scenario::publish_target("animation:tracks:movement:group", group.rect);
                            if group.clicked() {
                                state.movement_folded = !state.movement_folded;
                            }
                            if prior == state.selected
                                && ui.available_width() >= 5.0 * t.control_height
                                && let Some(Clip::Study(study_id)) = state.selected
                                && let Some(study) = sources.studies.iter().find(|s| s.id == study_id && !s.keys.is_empty())
                            {
                                movement_clipboard(app, ui, &mut state, study.steps, idle, "timeline");
                            }
                        }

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
                        state.time_range.fit();
                        state.clear_selection();
                        state.locked_tracks.clear();
                    }
                    let steps = match state.selected {
                        Some(Clip::Study(id)) => app.session.doc.assembly.studies.iter().find(|s| s.id == id).map_or(1, |s| s.steps).max(1),
                        Some(Clip::Exploded(_)) if state.back => 80,
                        Some(Clip::Exploded(_)) => 40,
                        None => 1,
                    };
                    let last = f64::from(steps);
                    state.time_range.set_duration(steps);
                    if state.export_marks.as_ref().is_some_and(|span| span.is_empty() || span.end > steps as usize) {
                        state.export_marks = None;
                    }
                    state.cursor = state.cursor.min(last);
                    if panel.minimized {
                        state.marquee = None;
                        return steps;
                    }
                    let mut model_keys = Vec::new();
                    let mut camera_keys = Vec::new();
                    let mut marker_keys = Vec::new();
                    let mut light_keys = Vec::new();
                    let mut visibility_keys = Vec::new();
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
                                if let Some(track) = &study.explode {
                                    tracks.push(&track.keys);
                                }
                                camera_keys.extend(study.camera_keys.iter().map(|k| (k.at * last, 0.0)));
                                tracks.push(&camera_keys);
                                marker_keys.extend(study.markers.iter().map(|m| (m.step, 0.0)));
                                tracks.push(&marker_keys);
                                light_keys.extend(study.light_keys.iter().map(|k| (k.step, k.intensity)));
                                tracks.push(&light_keys);
                                visibility_keys.extend(study.visibility_keys.iter().map(|k| (k.step, f64::from(u8::from(k.hidden)))));
                                visibility_keys.dedup_by(|a,b| a.0 == b.0);
                                tracks.push(&visibility_keys);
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
                            let mut snap = !state.snap_disabled;
                            let response = ui_kit::checkbox(ui, tr!(app, "animation.selection.snap"), &mut snap);
                            crate::scenario::publish_target("animation:timeline:snap", response.rect);
                            state.snap_disabled = !snap;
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
                    // The single track scroller may reserve width (solid bars)
                    // or overlay the last key (floating bars). Keep both the
                    // ruler and every track on the same stable time axis.
                    let scroll = ui.spacing().scroll;
                    let reserve = scroll.allocated_width().max(scroll.bar_width + scroll.bar_outer_margin);
                    let lane_width = (ui.available_width() - reserve).max(0.0);
                    let axis = TimeAxis { last, range: state.time_range };
                    if state.selected.is_some() {
                        let scrub = ui
                            .add_enabled_ui(idle, |ui| {
                                key_lane(ui, lane_width, axis, state.cursor, &tracks, timeline_label, Lane::Ruler(state.export_marks.as_ref()), None)
                            })
                            .inner;
                        if let Some(LaneEvent::Seek(at)) = scrub {
                            state.cursor = at;
                            state.playing = false;
                        }
                    }
                    let body_height = (band.bottom()
                        - ui.cursor().top()
                        - frame.inner_margin.bottomf()
                        - frame.stroke.width
                        - t.control_height
                        - ui.spacing().item_spacing.y)
                        .max(0.0);
                    egui::ScrollArea::vertical()
                        .id_salt(id.with("timeline_controls"))
                        .content_margin(egui::Margin::ZERO)
                        .max_height(body_height)
                        .min_scrolled_height(0.0)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            if let Some(Clip::Study(id)) = state.selected
                                && let Some(study) = sources.studies.iter().find(|study| study.id == id)
                            {
                                if !state.movement_folded {
                                    let mut movement_rows = Vec::new();
                                    for key in &study.keys {
                                        let mut bounds = egui::Rect::NOTHING;
                                        let joint = source_doc.joint(key.joint).map_or_else(|| format!("#{}", key.joint), |joint| joint.name.clone());
                                        let label = if key.animation_muted {
                                            format!("{} · {joint} · {}", tr!(app, "animation.movement.muted"), key.index + 1)
                                        } else {
                                            format!("{joint} · {}", key.index + 1)
                                        };
                                        let seek = ui
                                            .add_enabled_ui(idle, |ui| {
                                                ui.push_id((key.joint, key.index), |ui| {
                                                    key_lane(
                                                        ui,
                                                        lane_width,
                                                        axis,
                                                        state.cursor,
                                                        &[&key.points],
                                                        &label,
                                                        Lane::Joint {
                                                            joint: key.joint,
                                                            dof: key.index,
                                                            active: state.active_track == Some((key.joint, key.index)),
                                                            selected: state.selected_keys.keys(),
                                                            locked: state.locked_tracks.contains(&(key.joint, key.index)),
                                                            snap: !state.snap_disabled,
                                                            marquee: state.marquee.is_some(),
                                                        },
                                                        Some(&mut bounds),
                                                    )
                                                })
                                                .inner
                                            })
                                            .inner;
                                        if bounds.is_positive() {
                                            movement_rows.push((bounds, key));
                                        }
                                        if let Some(event) = seek {
                                            let track = (key.joint, key.index);
                                            match event {
                                                LaneEvent::Seek(at) => {
                                                    state.cursor = at;
                                                    state.playing = false;
                                                }
                                                LaneEvent::Track => {
                                                    state.camera_editor.reset_selection();
                                                    state.clip_editor.reset();
                                                    state.light_editor = None;
                                                    state.visibility_editor = None;
                                                    state.marker_editor.reset();
                                                    state.properties_tab = true;
                                                    state.active_track = Some(track);
                                                    state.selected_keys.clear();
                                                }
                                                LaneEvent::Key(step) | LaneEvent::DragStart(step) => {
                                                    let address = MovementKey { joint: key.joint, dof: key.index, step };
                                                    let dragging = matches!(event, LaneEvent::DragStart(_));
                                                    let mods = ui.input(|i| i.modifiers);
                                                    state.camera_editor.reset_selection();
                                                    state.clip_editor.reset();
                                                    state.light_editor = None;
                                                    state.visibility_editor = None;
                                                    state.marker_editor.reset();
                                                    state.properties_tab = true;
                                                    state.active_track = Some(track);
                                                    if dragging {
                                                        if !state.selected_keys.keys().contains(&address) {
                                                            state.selected_keys.replace(address);
                                                        }
                                                    } else if mods.shift {
                                                        state.selected_keys.extend_range(address, &key.points);
                                                    } else if mods.command || mods.ctrl {
                                                        state.selected_keys.toggle(address);
                                                    } else {
                                                        state.selected_keys.replace(address);
                                                    }
                                                    state.cursor = step;
                                                    state.playing = false;
                                                }
                                                LaneEvent::MarqueeStart { step, y_from_center, additive } => {
                                                    if !state.playing && state.video.is_none() {
                                                        state.marquee = Some(Marquee { track, step, y_from_center, additive });
                                                    }
                                                }
                                                LaneEvent::CaptionResize(..) => {}
                                                LaneEvent::DragEnd(step, offset) => {
                                                    let address = MovementKey { joint: key.joint, dof: key.index, step };
                                                    if state.selected_keys.keys().contains(&address) {
                                                        state.request_retime(app.session.revision, offset, 1.0, false);
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    if let Some(drag) = state.marquee {
                                        let pointer = ui.input(|i| i.pointer.latest_pos());
                                        let cancel =
                                            !idle || state.playing || state.video.is_some() || ui.input(|i| i.key_pressed(egui::Key::Escape));
                                        let released = ui.input(|i| !i.pointer.primary_down());
                                        let origin = movement_rows.iter().find(|(_, key)| (key.joint, key.index) == drag.track);
                                        if !cancel
                                            && let Some(pointer) = pointer
                                            && let Some((origin, _)) = origin
                                            && let Some((first_row, _)) = movement_rows.first()
                                            && let Some((last_row, _)) = movement_rows.last()
                                        {
                                            let left = origin.left() + key_lane_left_inset(lane_width, &t);
                                            let right = origin.right() - t.space_12;
                                            if right > left {
                                                let start = egui::pos2(axis.x(left, right, drag.step), origin.center().y + drag.y_from_center);
                                                let end =
                                                    egui::pos2(pointer.x.clamp(left, right), pointer.y.clamp(first_row.top(), last_row.bottom()));
                                                let rect = egui::Rect::from_two_pos(start, end);
                                                let ink = ui.painter().with_clip_rect(ui.clip_rect().intersect(egui::Rect::from_min_max(
                                                    egui::pos2(left, first_row.top()),
                                                    egui::pos2(right, last_row.bottom()),
                                                )));
                                                ink.rect_filled(rect, 0.0, t.accent.gamma_multiply(0.15));
                                                ink.rect_stroke(rect, 0.0, egui::Stroke::new(1.0, t.accent), egui::StrokeKind::Inside);
                                                if released {
                                                    let end_step = axis
                                                        .range
                                                        .domain_at(f64::from((end.x - left) / (right - left)))
                                                        .unwrap_or(axis.range.start())
                                                        * last;
                                                    let chosen = movement_rows
                                                        .iter()
                                                        .filter(|(row, key)| {
                                                            row.bottom() >= rect.top()
                                                                && row.top() <= rect.bottom()
                                                                && !state.locked_tracks.contains(&(key.joint, key.index))
                                                        })
                                                        .map(|(_, key)| (key.joint, key.index, key.points.as_slice()));
                                                    if state.selected_keys.marquee(
                                                        chosen,
                                                        drag.step.min(end_step),
                                                        drag.step.max(end_step),
                                                        drag.additive,
                                                    ) {
                                                        state.active_track = state
                                                            .selected_keys
                                                            .keys()
                                                            .first()
                                                            .map(|key| key.track())
                                                            .filter(|track| state.selected_keys.keys().iter().all(|key| key.track() == *track));
                                                        state.camera_editor.reset_selection();
                                                        state.clip_editor.reset();
                                                        state.light_editor = None;
                                                        state.visibility_editor = None;
                                                        state.marker_editor.reset();
                                                        ui.ctx().request_repaint();
                                                    }
                                                }
                                            }
                                        }
                                        if cancel || released || origin.is_none() {
                                            state.marquee = None;
                                        }
                                    }
                                } else {
                                    state.marquee = None;
                                }
                                if let Some(track) = &study.explode {
                                    let event = ui
                                        .add_enabled_ui(idle, |ui| {
                                            ui.push_id("explode_lane", |ui| {
                                                key_lane(
                                                    ui,
                                                    lane_width,
                                                    axis,
                                                    state.cursor,
                                                    &[&track.keys],
                                                    tr!(app, "animation.explode.title"),
                                                    Lane::Explode,
                                                    None,
                                                )
                                            })
                                            .inner
                                        })
                                        .inner;
                                    match event {
                                        Some(LaneEvent::Key(step)) => {
                                            if let Some(i) = track.keys.iter().position(|k| k.0 == step) {
                                                state.clip_editor.select_explode(app.session.revision, i, track.keys[i]);
                                                state.cursor = step;
                                                state.playing = false;
                                            }
                                        }
                                        Some(LaneEvent::Track) => state.clip_editor.open = true,
                                        Some(LaneEvent::Seek(step)) => {
                                            state.cursor = step;
                                            state.playing = false;
                                        }
                                        _ => {}
                                    }
                                }
                                // Scroll only on an explicit ribbon request. Do not pin
                                // the selected track while the user scrolls other lanes.
                                let reveal = std::mem::take(&mut state.reveal_metadata);
                                let reveal_row = |ui: &egui::Ui| {
                                    let rect = egui::Rect::from_min_size(ui.next_widget_position(), egui::vec2(1.0, key_lane_height(&t, true)));
                                    ui.scroll_to_rect(rect, Some(egui::Align::Center));
                                };
                                if reveal && (state.camera_editor.open || state.clip_editor.open) {
                                    reveal_row(ui);
                                }
                                let clips = clip_editor::Track {
                                    study,
                                    editable: idle && !state.playing && state.video.is_none(),
                                    snap: !state.snap_disabled,
                                };
                                if let Some(packet) = state.clip_editor.lane(app, ui, lane_width, axis, clips) {
                                    state.metadata_request = Some((app.session.revision, study.id, packet));
                                }
                                if state.clip_editor.open {
                                    state.properties_tab = true;
                                    state.camera_editor.reset_selection();
                                    state.light_editor = None;
                                    state.visibility_editor = None;
                                    state.marker_editor.reset();
                                }
                                if study.camera_clips.as_ref().is_none_or(|film| film.clips.is_empty()) {
                                    let selected = state.camera_editor.selected_step(last);
                                    let event = ui
                                        .add_enabled_ui(idle, |ui| {
                                            ui.push_id("camera_lane", |ui| {
                                                key_lane(
                                                    ui,
                                                    lane_width,
                                                    axis,
                                                    state.cursor,
                                                    &[&camera_keys],
                                                    tr!(app, "render.fixed_camera"),
                                                    Lane::Camera(selected),
                                                    None,
                                                )
                                            })
                                            .inner
                                        })
                                        .inner;
                                    match event {
                                        Some(LaneEvent::Key(step)) => {
                                            if let Some(key) = study.camera_keys.iter().find(|k| k.at * last == step) {
                                                state.clip_editor.reset();
                                                state.light_editor = None;
                                                state.visibility_editor = None;
                                                state.marker_editor.reset();
                                                state.camera_editor.select(key);
                                                state.cursor = step;
                                                state.playing = false;
                                                state.active_track = None;
                                                state.selected_keys.clear();
                                                state.properties_tab = true;
                                            }
                                        }
                                        Some(LaneEvent::Track) => {
                                            state.clip_editor.reset();
                                            state.light_editor = None;
                                            state.visibility_editor = None;
                                            state.marker_editor.reset();
                                            state.camera_editor.reset_selection();
                                            state.camera_editor.open = true;
                                            state.properties_tab = true;
                                        }
                                        Some(LaneEvent::Seek(step)) => {
                                            state.cursor = step;
                                            state.playing = false;
                                        }
                                        _ => {}
                                    }
                                }
                                if !light_keys.is_empty() || state.light_editor.is_some() {
                                    if reveal && state.light_editor.is_some() {
                                        reveal_row(ui);
                                    }
                                    let selected = state.light_editor.as_ref().map(|_| state.cursor);
                                    let event = ui.add_enabled_ui(idle, |ui| {
                                        ui.push_id("light_lane", |ui| {
                                            key_lane(ui, lane_width, axis, state.cursor, &[&light_keys],
                                                tr!(app,"render.tree_lights"), Lane::Light(selected), None)
                                        }).inner
                                    }).inner;
                                    if let Some(action @ (LaneEvent::Track | LaneEvent::Key(_) | LaneEvent::Seek(_))) = event {
                                        if let LaneEvent::Key(step) | LaneEvent::Seek(step) = action {
                                            state.cursor = step;
                                        }
                                        state.playing = false;
                                        state.clear_selection();
                                        state.light_editor.get_or_insert_with(Default::default).select(study, state.cursor);
                                        state.properties_tab = true;
                                    }
                                }
                                if !visibility_keys.is_empty() || state.visibility_editor.is_some() {
                                    if reveal && state.visibility_editor.is_some() {
                                        reveal_row(ui);
                                    }
                                    let focused = state.visibility_editor.as_ref().and_then(|editor| {
                                        editor.focused_keys(study).map(|keys| (format!("{} · {}", editor.label(app), tr!(app,"cmd.browser_visibility")), keys))
                                    });
                                    let selected = focused.as_ref().map(|_| state.cursor);
                                    let (label, keys) = match &focused {
                                        Some((label, keys)) => (label.as_str(), keys),
                                        None => (tr!(app,"cmd.browser_visibility"), &visibility_keys),
                                    };
                                    let event = ui.add_enabled_ui(idle, |ui| {
                                        ui.push_id("visibility_lane", |ui| {
                                            key_lane(ui, lane_width, axis, state.cursor, &[keys],
                                                label, Lane::Visibility(selected), None)
                                        }).inner
                                    }).inner;
                                    if let Some(action @ (LaneEvent::Track | LaneEvent::Key(_) | LaneEvent::Seek(_))) = event {
                                        if let LaneEvent::Key(step) | LaneEvent::Seek(step) = action {
                                            state.cursor = step;
                                        }
                                        state.playing = false;
                                        let mut editor = state.visibility_editor.take().unwrap_or_default();
                                        state.clear_selection();
                                        editor.select(study, state.cursor);
                                        state.visibility_editor = Some(editor);
                                        state.properties_tab = true;
                                    }
                                }
                                if reveal && state.marker_editor.open {
                                    reveal_row(ui);
                                }
                                let marker = ui
                                    .add_enabled_ui(idle, |ui| {
                                        ui.push_id("marker_lane", |ui| {
                                            key_lane(
                                                ui,
                                                lane_width,
                                                axis,
                                                state.cursor,
                                                &[&marker_keys],
                                                tr!(app, "animation.markers.edit"),
                                                Lane::Marker(
                                                    state.marker_editor.selected(),
                                                    caption_lane::Track {
                                                        study,
                                                        revision: app.session.revision,
                                                        editable: !state.playing && state.video.is_none(),
                                                        snap: !state.snap_disabled,
                                                    },
                                                ),
                                                None,
                                            )
                                        })
                                        .inner
                                    })
                                    .inner;
                                match marker {
                                    Some(LaneEvent::CaptionResize(index, length)) => {
                                        if let Some(markers) = caption_lane::resized(study, index, length) {
                                            state.metadata_request =
                                                Some((app.session.revision, study.id, json!({"study":study.id,"markers":markers})));
                                        }
                                    }
                                    Some(LaneEvent::Key(step)) => {
                                        if let Some(mark) = study.markers.iter().find(|m| m.step == step) {
                                            state.camera_editor.reset_selection();
                                            state.clip_editor.reset();
                                            state.light_editor = None;
                                            state.visibility_editor = None;
                                            state.marker_editor.select(mark, &mut state.cursor, &mut state.time_range, study.steps);
                                            state.playing = false;
                                            state.properties_tab = true;
                                            state.selected_keys.clear();
                                            state.active_track = None;
                                        }
                                    }
                                    Some(LaneEvent::Track) => {
                                        state.camera_editor.reset_selection();
                                        state.clip_editor.reset();
                                        state.light_editor = None;
                                        state.visibility_editor = None;
                                        state.marker_editor.begin(state.cursor);
                                        state.properties_tab = true;
                                    }
                                    Some(LaneEvent::Seek(step)) => {
                                        state.cursor = step;
                                        state.playing = false;
                                    }
                                    _ => {}
                                }
                            }
                        });
                    if state.selected.is_some() {
                        time_navigator(app, ui, lane_width, &mut state.time_range);
                    }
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
                    state.time_range.fit();
                    state.clear_selection();
                    state.locked_tracks.clear();
                    ui.ctx().request_repaint();
                }
            }
            Err(error) => app.set_status(error, true),
        }
    }
    match study_action.filter(|_| state.selected == prior && Arc::ptr_eq(&source_doc, &app.session.doc)) {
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
        let (index, last) = frame_at(state.cursor, steps, state.playing);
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
    if idle {
        let mut upper = bounds;
        if !floating {
            upper.max.y = (band.top() - chrome.gap()).clamp(upper.top(), upper.bottom());
        }
        draw_monitor(app, ui, id, upper, &mut state, steps, selected.map(|(_, name)| name.as_str()), target);
    } else {
        // Native tools retain their existing live CAD canvas; never route an
        // editing dialog through the read-only output monitor.
        let mut viewport = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        crate::viewport::show(app, &mut viewport);
    }
    app.animation_preview = None;
    let output_frames = state.export_marks.clone();
    let retime = state.retime_request.take();
    let easing = state.easing_request.take();
    let camera = state.camera_request.take();
    let metadata = state.metadata_request.take();
    let export = if retime.is_some() || easing.is_some() || camera.is_some() || metadata.is_some() || !Arc::ptr_eq(&source_doc, &app.session.doc) {
        None
    } else {
        export
    };
    app.animation_workspace_state = state;
    if let Some(edit) = retime
        && edit.revision == app.session.revision
        && Arc::ptr_eq(&source_doc, &app.session.doc)
        && idle
        && !app.animation_workspace_state.playing
        && app.animation_workspace_state.video.is_none()
        && app.animation_workspace_state.selected == Some(Clip::Study(edit.study))
        && edit.keys.iter().all(|key| !app.animation_workspace_state.locked_tracks.contains(&key.track()))
    {
        let keys: Vec<_> = edit.keys.iter().map(|k| json!({"joint":k.joint,"index":k.dof,"step":k.step})).collect();
        let packet = if edit.duplicate {
            json!({"study":edit.study,"duplicate_movement":{"keys":keys,"offset":edit.offset}})
        } else {
            json!({"study":edit.study,"retime_movement":{"keys":keys,"offset":edit.offset,"scale":edit.scale}})
        };
        match app.run("motion.study", packet) {
            Ok(_) => {
                let state = &mut app.animation_workspace_state;
                // Paste may follow an entirely different selection. Only a
                // successful insertion can advance the clipboard revision.
                if edit.duplicate {
                    if let Some(copy) = &mut state.copied_keys
                        && copy.study == edit.study
                        && copy.revision == edit.revision
                        && copy.keys == edit.keys
                    {
                        copy.revision = app.session.revision;
                    }
                    state.active_track = edit.keys.first().map(|k| k.track());
                    state.selected_keys = Selection::from_keys(edit.keys);
                }
                state.selected_keys.after_retime(edit.offset, edit.scale);
                if let [key] = state.selected_keys.keys() {
                    state.cursor = key.step;
                }
                state.selection_revision = Some(app.session.revision);
                state.retime_offset = 0.0;
                state.retime_scale = None;
                state.cancel_preview();
                state.shown = None;
                state.failed = None;
                ui.ctx().request_repaint();
            }
            Err(error) => app.set_status(error, true),
        }
    }
    if let Some((revision, study, segment)) = easing
        && revision == app.session.revision
        && Arc::ptr_eq(&source_doc, &app.session.doc)
        && idle
        && !app.animation_workspace_state.playing
        && app.animation_workspace_state.selected == Some(Clip::Study(study))
    {
        match app.run("motion.study", json!({"study":study,"segment_easing":segment})) {
            Ok(_) => {
                let state = &mut app.animation_workspace_state;
                state.selection_revision = Some(app.session.revision);
                state.cancel_preview();
                state.shown = None;
                state.failed = None;
                ui.ctx().request_repaint();
            }
            Err(error) => app.set_status(error, true),
        }
    }
    if let Some((revision, study, keys)) = camera
        && revision == app.session.revision
        && Arc::ptr_eq(&source_doc, &app.session.doc)
        && idle
        && !app.animation_workspace_state.playing
        && app.animation_workspace_state.selected == Some(Clip::Study(study))
    {
        match app.run("motion.study", json!({"study":study,"camera_keys":keys})) {
            Ok(_) => {
                let state = &mut app.animation_workspace_state;
                state.selection_revision = Some(app.session.revision);
                state.cancel_preview();
                state.shown = None;
                state.failed = None;
                ui.ctx().request_repaint();
            }
            Err(error) => app.set_status(error, true),
        }
    }
    if let Some((revision, study, packet)) = metadata
        && revision == app.session.revision
        && Arc::ptr_eq(&source_doc, &app.session.doc)
        && idle
        && !app.animation_workspace_state.playing
        && app.animation_workspace_state.video.is_none()
        && app.animation_workspace_state.selected == Some(Clip::Study(study))
    {
        let edited_markers = packet.get("markers").is_some();
        match app.run("motion.study", packet) {
            Ok(_) => {
                let state = &mut app.animation_workspace_state;
                if edited_markers
                    && let Some(before) = source_doc.assembly.studies.iter().find(|s| s.id == study)
                    && let Some(after) = app.session.doc.assembly.studies.iter().find(|s| s.id == study)
                {
                    state.marker_editor.sync_duration(&before.markers, &after.markers);
                }
                state.selection_revision = Some(app.session.revision);
                state.cancel_preview();
                state.shown = None;
                state.failed = None;
                ui.ctx().request_repaint();
            }
            Err(error) => app.set_status(error, true),
        }
    }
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
    fn navigator_one_frame_keeps_both_grips_and_pan_at_clip_boundaries() {
        let t = Tokens::get();
        for width in [720.0, 1100.0] {
            let row = egui::Rect::from_min_size(egui::pos2(8.0, 8.0), egui::vec2(width, t.control_height));
            let bounds = row.left() + key_lane_left_inset(width, &t)..=row.right() - t.space_12;
            let x = |v: f64| egui::lerp(bounds.clone(), v as f32);
            let mut range = TimelineRange::new(1.0 / 1440.0);
            range.set_end(0.0);
            for shift in [0.0, 0.5, 1.0] {
                range.pan(shift);
                let layout = NavigatorGripLayout::new(x(range.start()), x(range.end()), row, &t);
                assert!(layout.left > row.left() && layout.right < row.right());
                for jitter in [-2.0, 0.0, 2.0] {
                    assert_eq!(layout.drag(layout.left.round() + jitter), NavigatorDrag::Start);
                    assert_eq!(layout.drag(layout.right.round() + jitter), NavigatorDrag::End);
                    assert_eq!(layout.drag(layout.center.round() + jitter), NavigatorDrag::Pan);
                }
                let delta = if shift == 1.0 { -0.25 } else { 0.25 };
                let moved = layout.drag(layout.center).apply(range, delta);
                assert!((moved.span() - 1.0 / 1440.0).abs() < 1e-12);
                assert!((moved.start() - range.start() - delta).abs() < 1e-12);
                let earlier = layout.drag(layout.left).apply(range, -0.25);
                let later = layout.drag(layout.right).apply(range, 0.25);
                assert_eq!(earlier.end(), range.end());
                assert_eq!(later.start(), range.start());
                assert_eq!(earlier.start(), (range.start() - 0.25).max(0.0));
                assert_eq!(later.end(), (range.end() + 0.25).min(1.0));
            }
        }
    }

    #[test]
    fn navigator_wide_span_keeps_original_grips_and_zoom_limits() {
        let t = Tokens::get();
        let row = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(720.0, t.control_height));
        let layout = NavigatorGripLayout::new(200.0, 600.0, row, &t);
        assert_eq!((layout.left, layout.right), (200.0, 600.0));
        assert_eq!(layout.drag(200.0 + t.space_8), NavigatorDrag::Start);
        assert_eq!(layout.drag(600.0 - t.space_8), NavigatorDrag::End);
        assert_eq!(layout.drag(400.0), NavigatorDrag::Pan);
        let full = TimelineRange::new(0.125);
        assert_eq!(layout.drag(layout.left).apply(full, 2.0).start(), 0.875);
        assert_eq!(layout.drag(layout.right).apply(full, -2.0).end(), 0.125);
    }

    fn capture_workspace(h: &mut crate::scenario::Harness, variable: &str, stem: &str, width: u32, height: u32) {
        if let Ok(dir) = std::env::var(variable) {
            std::fs::create_dir_all(&dir).unwrap();
            let ctx = crate::fonts::test_context();
            let bounds = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width as f32, height as f32));
            let mut textures = std::collections::HashMap::new();
            for frame in 0..6 {
                crate::scenario::clear_handles();
                let output = ctx.run_ui(egui::RawInput { screen_rect: Some(bounds), ..Default::default() }, |ui| {
                    h.app.logic(ui.ctx());
                    h.app.ui(ui);
                });
                crate::ui_kit::test_textures_update(&mut textures, &output.textures_delta);
                if frame == 5 {
                    let image = crate::ui_kit::test_raster(&ctx, output.shapes, output.pixels_per_point, bounds, &textures);
                    image.save(std::path::Path::new(&dir).join(format!("{stem}-{width}x{height}.png"))).unwrap();
                }
            }
        }
    }

    #[test]
    #[ignore = "requires the isolated native animation workspace"]
    fn marker_picker_reveals_lane_and_seeks_without_editing() {
        for (width, height) in [(900, 560), (1280, 720)] {
            let mut h = joint_harness();
            h.app.run("motion.study", json!({
                "steps":24,"keys":[{"joint":"Rail","index":0,"points":[[0,0],[24,40]]}],
                "markers":[{"name":"Inspect","step":6,"caption_duration":4}],
                "light_keys":[{"step":0,"intensity":1,"azimuth":30,"elevation":45}]
            })).unwrap();
            h.call("ui.resize", json!({"width":width,"height":height}));
            h.frames(5);
            let doc = h.app.session.doc.clone();
            for handle in ["ribbon:workspace", "workspace:menu:animation", "tab:ANIMATION EDIT",
                           "animation:timeline:minimize", "animation:metadata:menu", "animation:metadata:select:2",
                           "animation:marker:select:0"] {
                h.step(&json!({"click":{"handle":handle}})).unwrap();
                h.frames(15);
            }
            assert_eq!(h.app.animation_workspace_state.cursor, 6.0);
            assert!(!h.app.animation_workspace_state.timeline_panel.minimized);
            let marker = crate::scenario::rect_of("animation:tracks:markers").unwrap();
            let end = crate::scenario::handle_at("animation:marker:end:0").unwrap();
            assert!(marker.contains(end) && end.y > marker.center().y);
            assert!(crate::scenario::rect_of("animation:timeline:band").unwrap().contains(end));
            assert!(Arc::ptr_eq(&h.app.session.doc, &doc));
        }
    }

    #[test]
    #[ignore = "requires the isolated native animation workspace"]
    fn movement_mute_toggle_preserves_keys_and_is_undoable() {
        let mut h = joint_harness();
        h.app.run("motion.study", json!({
            "steps":24,"keys":[{"joint":"Rail","index":1,"points":[[0,0],[24,5]]}]
        })).unwrap();
        h.call("ui.resize", json!({"width":1280,"height":720}));
        h.frames(5);
        let before = h.app.session.doc.clone();
        let joint = before.assembly.studies[0].keys[0].joint;
        let picker = format!("dialog:list:animation:properties:track:{joint}:1");
        for handle in ["ribbon:workspace", "workspace:menu:animation", picker.as_str(), "animation:movement:mute"] {
            h.step(&json!({"click":{"handle":handle}})).unwrap();
            h.frames(10);
        }
        let mut expected = before.assembly.studies[0].keys.clone();
        expected[0].animation_muted = true;
        assert_eq!(h.app.session.doc.assembly.studies[0].keys, expected);
        h.app.run("edit.undo", json!({})).unwrap();
        assert_eq!(h.app.session.doc, before);
        h.app.run("edit.redo", json!({})).unwrap();
        assert_eq!(h.app.session.doc.assembly.studies[0].keys, expected);
    }

    #[test]
    fn edit_ribbon_retime_tracks_current_movement_selection() {
        let mut state = State { selected: Some(Clip::Study(1)), selection_revision: Some(3), ..Default::default() };
        assert!(!show_ribbon_retime(&state, 3));
        let key = MovementKey { joint: 7, dof: 1, step: 5.25 };
        state.selected_keys.replace(key);
        assert!(show_ribbon_retime(&state, 3) && can_retime(&state));
        assert!(!show_ribbon_retime(&state, 4));
        state.locked_tracks.insert(key.track());
        assert!(show_ribbon_retime(&state, 3) && !can_retime(&state));
        state.clear_selection();
        assert!(!show_ribbon_retime(&state, 3));
    }

    #[test]
    #[ignore = "requires the isolated native animation workspace"]
    fn compact_inspector_switches_pages_without_changing_the_study() {
        let mut h = joint_harness();
        h.app.run("motion.study", json!({
            "steps":24,"keys":[{"joint":"Rail","index":0,"points":[[0,0],[24,40]]}]
        })).unwrap();
        h.call("ui.resize", json!({"width":900,"height":560}));
        h.frames(5);
        for handle in ["ribbon:workspace", "workspace:menu:animation", "tab:ANIMATION EDIT"] {
            h.step(&json!({"click":{"handle":handle}})).unwrap();
            h.frames(15);
        }
        let doc = h.app.session.doc.clone();
        let initial = h.app.animation_workspace_state.selected;
        for (handle, properties) in [("animation:properties:tab", true), ("animation:browser:tab", false)] {
            h.step(&json!({"click":{"handle":handle}})).unwrap();
            h.frames(5);
            assert_eq!(h.app.animation_workspace_state.properties_tab, properties);
            assert_eq!(h.app.animation_workspace_state.selected, initial);
            assert!(Arc::ptr_eq(&h.app.session.doc, &doc));
        }
    }

    #[test]
    fn timeline_clipboard_respects_study_revision_locks_and_extent() {
        let mut state = State { selected: Some(Clip::Study(1)), selection_revision: Some(3), cursor: 9.0, ..Default::default() };
        let key = MovementKey { joint: 7, dof: 1, step: 5.25 };
        state.selected_keys.replace(key);
        state.selected_keys.toggle(MovementKey { step: 1.25, ..key });
        state.copy_keys(3);
        state.selected_keys.clear();
        assert_eq!(state.paste_offset(3, 13), Some(7.75));
        assert_eq!(state.paste_offset(3, 12), None);
        assert_eq!(state.paste_offset(4, 13), None);
        state.locked_tracks.insert(key.track());
        assert_eq!(state.paste_offset(3, 13), None);
        state.locked_tracks.clear();
        state.playing = true;
        assert_eq!(state.paste_offset(3, 13), None);
        state.playing = false;
        state.selected = Some(Clip::Study(2));
        assert_eq!(state.paste_offset(3, 13), None);
        state.enter_owner((7, 8), false);
        assert!(state.copied_keys.is_none());
    }

    #[test]
    #[ignore = "requires SOLIDCRAFT_EXPERIMENTAL_ANIMATION=1 in an isolated UI test process"]
    fn timeline_clipboard_pastes_original_range_after_reselection_and_repeats() {
        use egui::{Event, Modifiers, PointerButton};
        assert!(enabled());
        for (width, height) in [(900, 560), (1280, 720)] {
            let mut h = joint_harness();
            h.app
                .run(
                    "motion.study",
                    json!({"steps":24,"keys":[
                        {"joint":"Rail","index":0,"points":[[0,0],[4.25,10],[8.25,11],[24,40]],"easings":["linear","ease_in_out","linear"]}
                    ]}),
                )
                .unwrap();
            h.call("ui.resize", json!({"width":width,"height":height}));
            h.frames(4);
            let click = |h: &mut crate::scenario::Harness, handle: &str| {
                h.step(&json!({"click":{"handle":handle}})).unwrap();
                h.frames(2);
            };
            click(&mut h, "ribbon:workspace");
            click(&mut h, "workspace:menu:animation");
            h.frames(5);
            let doc = h.app.session.doc.clone();
            let undo = h.app.session.undo.len();
            let joint = doc.assembly.studies[0].keys[0].joint;
            let key = |step| MovementKey { joint, dof: 0, step };
            let select = |h: &mut crate::scenario::Harness, step: f32, shift| {
                let row = crate::scenario::rect_of(&format!("animation:tracks:joint:{joint}:0")).unwrap();
                let t = Tokens::get();
                let left = row.left() + key_lane_left_inset(row.width(), &t);
                let right = row.right() - t.space_12;
                let pos = egui::pos2(left + (right - left) * step / 24.0, row.center().y);
                let modifiers = Modifiers { shift, ..Default::default() };
                let button = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers };
                h.frame_with_modifiers(vec![Event::PointerMoved(pos), button(true)], modifiers);
                h.frame_with_modifiers(vec![button(false)], modifiers);
                h.frame_with_modifiers(vec![], Modifiers::default());
            };
            select(&mut h, 4.25, false);
            select(&mut h, 8.25, true);
            assert_eq!(h.app.animation_workspace_state.selected_keys.keys(), [key(4.25), key(8.25)]);
            let band = crate::scenario::rect_of("animation:timeline:band").unwrap();
            for handle in ["animation:timeline:copy", "animation:timeline:paste"] {
                assert!(band.contains_rect(crate::scenario::rect_of(handle).unwrap()));
            }
            click(&mut h, "animation:timeline:copy");
            select(&mut h, 24.0, false);
            assert_eq!(h.app.animation_workspace_state.selected_keys.keys(), [key(24.0)]);
            assert_eq!(h.app.session.undo.len(), undo);
            for (i, start) in [12.0, 17.0].into_iter().enumerate() {
                select(&mut h, start as f32, false);
                click(&mut h, "animation:timeline:paste");
                assert_eq!(h.app.session.undo.len(), undo + i + 1);
                assert_eq!(h.app.animation_workspace_state.selected_keys.keys(), [key(start), key(start + 4.0)]);
                let track = &h.app.session.doc.assembly.studies[0].keys[0];
                assert_eq!(track.easing(3 + 2 * i), track.easing(1));
                assert_eq!(track.points[3 + 2 * i].1, track.points[1].1);
            }
            // A collision must leave the entire operation uncommitted.
            click(&mut h, "animation:timeline:paste");
            assert_eq!(h.app.session.undo.len(), undo + 2);
            capture_workspace(&mut h, "SOLIDCRAFT_TIMELINE_EVIDENCE", "movement-paste", width, height);
            h.app.run("edit.undo", json!({})).unwrap();
            h.frames(2);
            assert!(h.app.animation_workspace_state.copied_keys.is_none());
            h.app.run("edit.undo", json!({})).unwrap();
            assert_eq!(h.app.session.doc, doc);
        }
    }

    #[test]
    fn dense_cluster_pick_matches_paint_and_reports_count() {
        let points = [(3.0, 0.0), (3.1, 0.0), (3.2, 0.0), (3.3, 0.0), (10.0, 0.0), (24.0, 0.0)];
        let tracks: &[KeyTrack<'_>] = &[&points];
        let mut bins = key_bins(tracks, 0.0, 24.0, 12);
        assert_eq!(pick_representative(&bins, 3.2, 0.3), Some(3.0));
        assert_eq!(bin_population(tracks, 3.0, 0.0, 24.0, 12), 4);
        assert_eq!(bin_population(tracks, 24.0, 0.0, 24.0, 12), 1);
        bins[bin_for(3.2, 0.0, 24.0, 12)] = Some(3.2);
        assert_eq!(pick_representative(&bins, 3.2, 0.3), Some(3.2));
    }

    #[test]
    fn monitor_time_distinguishes_the_visible_pose_from_the_playhead() {
        let cursor = 6.5 / FPS;
        assert_eq!(monitor_time("Sampled preview", "Timeline", Some(7.0 / FPS), cursor), "Sampled preview 0.29 s · Timeline 0.27 s");
        assert_eq!(monitor_time("Resolving", "Timeline", Some(0.25), cursor), "Resolving 0.25 s · Timeline 0.27 s");
        assert_eq!(monitor_time("Calculando", "Línea de tiempo", None, cursor), "Calculando · Línea de tiempo 0.27 s");
        assert_eq!(monitor_time("Exact frame", "Timeline", Some(0.25), 0.25), "Exact frame · 0.25 s");
    }

    #[test]
    fn fractional_cursor_is_never_labelled_exact() {
        assert!(pose_is_exact(3.0, 24, 3, 24));
        assert!(!pose_is_exact(3.25, 24, 3, 24));
        assert!(!pose_is_exact(3.75, 24, 4, 24));
        assert!(!pose_is_exact(240.0, 528, 55, 120));
    }

    fn assembly_harness() -> crate::scenario::Harness {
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
        h
    }

    #[test]
    #[ignore = "requires SOLIDCRAFT_EXPERIMENTAL_ANIMATION=1 in an isolated UI test process"]
    fn quick_create_explosions_round_trip_and_sample_at_playhead_without_moving_the_design() {
        use solidcraft_engine::doc::Document;
        assert!(enabled());
        for op in ["sequence", "reassemble", "orbit"] {
            let mut h = assembly_harness();
            let id = h.app.run("motion.study", json!({"steps":48})).unwrap()["study"].as_u64().unwrap();
            let before = h.app.session.doc.clone();
            assert!(!before.to_json_checked().unwrap().contains("\"explode\":"));
            h.call("ui.resize", json!({"width":1280,"height":800}));
            h.frames(4);
            for handle in ["ribbon:workspace", "workspace:menu:animation"] {
                h.step(&json!({"click":{"handle":handle}})).unwrap();
            }
            h.frames(4);
            h.app.animation_workspace_state.cursor = 6.5;
            h.step(&json!({"click":{"handle":"toolbar:animation.quick.create"}})).unwrap();
            h.frames(3);
            let undo = h.app.session.undo.len();
            let handle = format!("animation:quick:explode:{op}");
            assert!(crate::scenario::rect_of("animation:properties").unwrap().contains_rect(crate::scenario::rect_of(&handle).unwrap()));
            h.step(&json!({"click":{"handle":handle}})).unwrap();
            h.frames(3);
            let doc = &h.app.session.doc;
            let study = &doc.assembly.studies[0];
            assert_eq!(doc.assembly.studies.len(), 1);
            assert_eq!(study.id, id);
            assert_eq!(h.app.session.undo.len(), undo + 1);
            assert_eq!(h.app.animation_workspace_state.cursor, 6.5);
            assert!(crate::scenario::rect_of("animation:tracks:explode").is_some());
            let track = study.explode.as_ref().unwrap();
            assert_eq!(track.keys[0], (6.5, 0.0));
            assert_eq!(track.keys.last().unwrap().0, 30.5);
            assert_eq!(track.moves.len(), 2);
            assert_eq!(doc.occurrences, before.occurrences);
            assert_eq!(study.camera_clips.is_some(), op == "orbit");
            if op == "orbit" {
                let a = study.camera_at(12.5 / 48.0).unwrap();
                let b = study.camera_at(21.5 / 48.0).unwrap();
                assert!((b.yaw - a.yaw - std::f64::consts::PI).abs() < 1e-10);
            }
            let reopened = Document::from_json(&doc.to_json_checked().unwrap()).unwrap();
            assert_eq!(reopened.assembly.studies[0].explode, study.explode);
            let mut pruned = reopened.clone();
            pruned.remove_occurrences(&track.moves.iter().map(|(id, _)| *id).collect());
            assert!(pruned.assembly.studies[0].explode.is_none());
            assert_eq!(reopened.assembly.studies[0].camera_clips, study.camera_clips);
            let mut counts = Vec::new();
            h.app
                .session
                .visit_animation_poses(
                    &json!({"study":id}),
                    97,
                    0..62,
                    || false,
                    |i, pose| {
                        if [0, 13, 37, 61].contains(&i) {
                            let moved =
                                before.occurrences.iter().filter(|o| pose.pending_moves.get(&o.id).is_some_and(|m| *m != o.transform)).count();
                            counts.push(moved);
                            pose.world_state()?;
                        }
                        Ok(())
                    },
                )
                .unwrap();
            assert_eq!(
                counts,
                match op {
                    "sequence" => [0, 0, 1, 2],
                    "reassemble" => [0, 0, 2, 0],
                    _ => [0, 0, 2, 2],
                }
            );
            assert!(h.app.session.pending_moves.is_empty());
            let edit = |revision, keys: Value| json!({"study":id,"explode":{"revision":revision,"operation":{"op":"edit","keys":keys}}});
            let revision = h.app.session.revision;
            assert!(h.app.run("motion.study", edit(revision, json!([[6.5, 0], [6.5, 1]]))).is_err());
            assert!(h.app.run("motion.study", edit(revision - 1, json!([[6.5, 0], [24, 1]]))).is_err());
            h.app.run("motion.study", edit(revision, json!([[6.5, 0], [24, 0.75]]))).unwrap();
            assert_eq!(h.app.session.doc.assembly.studies[0].explode.as_ref().unwrap().amount_at(24.0), 0.75);
            for _ in 0..2 {
                h.app.run("edit.undo", json!({})).unwrap();
            }
            assert_eq!(h.app.session.doc, before);
        }
    }

    fn joint_harness() -> crate::scenario::Harness {
        let mut h = assembly_harness();
        h.app.run("occurrence.ground", json!({"occurrence":"A","grounded":true})).unwrap();
        h.app.run("joint.create", json!({"type":"cylindrical","a":{"face":[10,5,5]},"b":{"face":[20,5,5]},"name":"Rail"})).unwrap();
        h
    }

    #[test]
    #[ignore = "requires SOLIDCRAFT_EXPERIMENTAL_ANIMATION=1 in an isolated UI test process"]
    fn quick_create_combines_only_independent_explosion_and_joint_poses() {
        assert!(enabled());
        let mut h = joint_harness();
        for (name, x) in [("Loose1", 60), ("Loose2", 100)] {
            h.app.run("component.create", json!({"name":name,"grounded":false})).unwrap();
            h.app.run("solid.box", json!({"length":10,"width":10,"height":10,"corner":[x,0,0],"body_name":name})).unwrap();
            h.app.run("component.activate", json!({"component":"root"})).unwrap();
        }
        let id =
            h.app.run("motion.study", json!({"steps":48,"keys":[{"joint":"Rail","index":1,"points":[[6.5,0],[18.5,5],[30.5,0]]}]})).unwrap()["study"]
                .as_u64()
                .unwrap();
        let selector = json!({"study":id});
        let before = h.app.session.doc.clone();
        let loose: Vec<_> = before.occurrences.iter().skip(2).map(|o| o.id).collect();
        assert_eq!(loose.len(), 2);
        let mut baseline = Vec::new();
        h.app
            .session
            .visit_animation_poses(
                &selector,
                97,
                0..62,
                || false,
                |_, pose| {
                    baseline.push(pose.doc.occurrences.iter().map(|o| o.transform).collect::<Vec<_>>());
                    Ok(())
                },
            )
            .unwrap();
        assert_ne!(baseline[13], baseline[37]);
        h.call("ui.resize", json!({"width":1280,"height":800}));
        h.frames(4);
        for handle in ["ribbon:workspace", "workspace:menu:animation"] {
            h.step(&json!({"click":{"handle":handle}})).unwrap();
        }
        h.frames(4);
        h.app.animation_workspace_state.cursor = 6.5;
        let undo = h.app.session.undo.len();
        for handle in ["toolbar:animation.quick.create", "animation:quick:explode:reassemble"] {
            h.step(&json!({"click":{"handle":handle}})).unwrap();
            h.frames(3);
        }
        assert_eq!(h.app.session.undo.len(), undo + 1);
        let mixed = &h.app.session.doc.assembly.studies[0];
        assert_eq!(mixed.keys, before.assembly.studies[0].keys);
        assert_eq!(mixed.explode.as_ref().unwrap().moves.iter().map(|m| m.0).collect::<Vec<_>>(), loose);
        let reopened = solidcraft_engine::doc::Document::from_json(&h.app.session.doc.to_json_checked().unwrap()).unwrap();
        assert_eq!(reopened.assembly.studies[0].keys, mixed.keys);
        let mut moved = Vec::new();
        h.app
            .session
            .visit_animation_poses(
                &selector,
                97,
                0..62,
                || false,
                |i, pose| {
                    assert_eq!(pose.doc.occurrences.iter().map(|o| o.transform).collect::<Vec<_>>(), baseline[i]);
                    assert!(pose.pending_moves.keys().all(|id| loose.contains(id)));
                    if [13, 37, 61].contains(&i) {
                        moved.push(pose.doc.occurrences.iter().filter(|o| pose.pending_moves.get(&o.id).is_some_and(|m| *m != o.transform)).count());
                        pose.world_state()?;
                    }
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(moved, [0, 2, 0]);
        // Muting one half of the composite must not stop the independent explosion.
        let joint = mixed.keys[0].joint;
        let revision = h.app.session.revision;
        h.app.run("motion.study", json!({"study":id,"mute_movement":{"joint":joint,"index":1,"muted":true,"revision":revision}})).unwrap();
        h.app.session.visit_animation_poses(&selector, 97, 37..38, || false, |_, pose| {
            assert_eq!(pose.doc.occurrences.iter().map(|o| o.transform).collect::<Vec<_>>(), baseline[13]);
            assert_eq!(pose.pending_moves.len(), 2);
            Ok(())
        }).unwrap();
        h.app.run("edit.undo", json!({})).unwrap();
        assert!(!h.app.session.doc.assembly.studies[0].keys[0].animation_muted);
        assert!(h.app.session.pending_moves.is_empty());
        h.app.run("edit.undo", json!({})).unwrap();
        assert_eq!(h.app.session.doc, before);
    }

    #[test]
    #[ignore = "requires SOLIDCRAFT_EXPERIMENTAL_ANIMATION=1 in an isolated UI test process"]
    fn quick_create_rejects_shared_motion_targets_in_both_edit_orders() {
        assert!(enabled());
        for explode_first in [false, true] {
            let mut h = joint_harness();
            let id = h.app.run("motion.study", json!({"steps":48})).unwrap()["study"].as_u64().unwrap();
            let movement = json!({"study":id,"keys":[{"joint":"Rail","index":1,"points":[[0,0],[12,5]]}]});
            let explosion = |revision| json!({"study":id,"explode":{"revision":revision,"operation":{"op":"sequence","at":6.5,"duration":24}}});
            let first = if explode_first { explosion(h.app.session.revision) } else { movement.clone() };
            h.app.run("motion.study", first).unwrap();
            let before = h.app.session.doc.clone();
            let undo = h.app.session.undo.len();
            let second = if explode_first { movement } else { explosion(h.app.session.revision) };
            assert!(h.app.run("motion.study", second).is_err());
            assert_eq!(h.app.session.doc, before);
            assert_eq!(h.app.session.undo.len(), undo);
        }
    }

    #[test]
    #[ignore = "requires SOLIDCRAFT_EXPERIMENTAL_ANIMATION=1 in an isolated UI test process"]
    fn quick_create_demonstrates_only_a_free_joint_axis_from_the_cursor() {
        assert!(enabled());
        let mut h = joint_harness();
        h.app.run("motion.study", json!({"steps":48,"keys":[{"joint":"Rail","index":0,"points":[[0,0],[12,20]]}]})).unwrap();
        h.call("ui.resize", json!({"width":1280,"height":720}));
        h.frames(4);
        for id in ["ribbon:workspace", "workspace:menu:animation"] {
            h.step(&json!({"click":{"handle":id}})).unwrap();
        }
        h.frames(4);
        h.app.animation_workspace_state.cursor = 6.5;
        h.step(&json!({"click":{"handle":"toolbar:animation.quick.create"}})).unwrap();
        h.frames(3);
        let before = h.app.session.doc.clone();
        let original = &before.assembly.studies[0];
        let joint = original.keys[0].joint;
        let undo = h.app.session.undo.len();
        let handle = format!("animation:quick:joint:{joint}:1");
        assert!(
            crate::scenario::rect_of("animation:properties").unwrap().contains_rect(crate::scenario::rect_of("animation:quick:demonstrate").unwrap())
        );
        h.step(&json!({"click":{"handle":"animation:quick:demonstrate"}})).unwrap();
        h.frames(3);
        assert!(crate::scenario::rect_of(&format!("animation:quick:joint:{joint}:0")).is_none());
        h.step(&json!({"click":{"handle":handle}})).unwrap();
        h.frames(3);
        let study = &h.app.session.doc.assembly.studies[0];
        assert_eq!(study.keys.len(), 2);
        assert_eq!(study.keys[0], original.keys[0]);
        let track = &study.keys[1];
        assert_eq!((track.joint, track.index), (joint, 1));
        assert_eq!(track.points, [(6.5, 0.0), (18.5, 5.0), (30.5, 0.0)]);
        assert_eq!(track.value_at(18.5), Some(5.0));
        assert!(crate::scenario::rect_of(&format!("animation:tracks:joint:{joint}:1")).is_some());
        assert_eq!(h.app.animation_workspace_state.cursor, 6.5);
        assert_eq!(h.app.session.undo.len(), undo + 1);
        let request =
            json!({"study":original.id,"demonstrate_movement":{"revision":h.app.session.revision,"joint":joint,"index":1,"at":6.5,"duration":24}});
        assert!(h.app.run("motion.study", request).is_err());
        h.app.run("edit.undo", json!({})).unwrap();
        assert_eq!(h.app.session.doc, before);

        // Place the same movement and an orbit together on a narrow monitor.
        h.call("ui.resize", json!({"width":900,"height":560}));
        h.frames(4);
        h.app.animation_workspace_state.cursor = 6.5;
        let camera = crate::viewport::inspection_camera(&h.app);
        for id in ["toolbar:animation.quick.create", "animation:quick:demonstrate"] {
            h.step(&json!({"click":{"handle":id}})).unwrap();
            h.frames(3);
        }
        let combined = format!("animation:quick:joint:{joint}:1:orbit");
        h.step(&json!({"click":{"handle":combined}})).unwrap();
        h.frames(3);
        let study = &h.app.session.doc.assembly.studies[0];
        assert_eq!(study.keys.len(), 2);
        assert_eq!(study.keys[0], original.keys[0]);
        assert_eq!(study.keys[1].value_at(18.5), Some(5.0));
        let film = study.camera_clips.as_ref().unwrap();
        assert_eq!(film.camera_at(6.5), Some(camera));
        assert!((film.camera_at(18.5).unwrap().yaw - camera.yaw - std::f64::consts::PI).abs() < 1e-10);
        assert_eq!(film.camera_at(30.5), None);
        assert_eq!(h.app.session.undo.len(), undo + 1);
        h.app.run("edit.undo", json!({})).unwrap();
        assert_eq!(h.app.session.doc, before);

        // A camera conflict must not partially commit the new movement.
        h.app.run("motion.study", json!({"study":original.id,"camera_clip":{"revision":h.app.session.revision,
            "operation":{"op":"insert","at":12,"duration":12,"name":"Occupied",
            "keys":[{"at":0,"camera":camera},{"at":1,"camera":camera}]}}})).unwrap();
        let occupied = h.app.session.doc.clone();
        let op = json!({"study":original.id,"demonstrate_movement":{"revision":h.app.session.revision,
            "joint":joint,"index":1,"at":6.5,"duration":24,"orbit":{"camera":camera,"name":"Orbit"}}});
        assert!(h.app.run("motion.study", op).is_err());
        assert_eq!(h.app.session.doc, occupied);
    }

    #[test]
    #[ignore = "requires SOLIDCRAFT_EXPERIMENTAL_ANIMATION=1 in an isolated UI test process"]
    fn marquee_shift_drag_selects_real_keys_across_lanes_without_editing_the_study() {
        use egui::{Event, Modifiers, PointerButton};
        assert!(enabled());
        let mut h = joint_harness();
        h.app
            .run(
                "motion.study",
                json!({"steps":24,"keys":[
                    {"joint":"Rail","index":0,"points":[[0,0],[8.25,10],[8.2501,11],[24,40]]},
                    {"joint":"Rail","index":1,"points":[[0,10],[9,12],[18,15],[24,22]]}
                ]}),
            )
            .unwrap();
        h.call("ui.resize", json!({"width":1280,"height":720}));
        h.frames(4);
        h.step(&json!({"click":{"handle":"ribbon:workspace"}})).unwrap();
        h.step(&json!({"click":{"handle":"workspace:menu:animation"}})).unwrap();
        h.frames(5);
        let doc = h.app.session.doc.clone();
        let history = (h.app.session.revision, h.app.session.undo.len());
        let joint = doc.assembly.studies[0].keys[0].joint;
        let key = |dof, step| MovementKey { joint, dof, step };
        let row = |dof| crate::scenario::rect_of(&format!("animation:tracks:joint:{joint}:{dof}")).unwrap();
        let a = row(0);
        let b = row(1);
        let t = Tokens::get();
        let left = a.left() + key_lane_left_inset(a.width(), &t);
        let right = a.right() - t.space_12;
        let at = |r: egui::Rect, step: f32| egui::pos2(left + (right - left) * (step / 24.0), r.center().y);
        let mut drag = |from, to, additive| {
            let mods = Modifiers { ctrl: additive, shift: true, ..Default::default() };
            let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: mods };
            h.frame_with_modifiers(vec![Event::PointerMoved(from), button(from, true)], mods);
            h.frame_with_modifiers(vec![Event::PointerMoved(to)], mods);
            assert!(h.app.animation_workspace_state.marquee.is_some());
            h.frame_with_modifiers(vec![button(to, false)], mods);
            assert!(h.app.animation_workspace_state.marquee.is_none());
            h.app.animation_workspace_state.selected_keys.keys().to_vec()
        };
        assert_eq!(drag(at(a, 6.0), at(b, 12.0), false), [key(0, 8.25), key(0, 8.2501), key(1, 9.0)]);
        assert_eq!(drag(at(b, 20.0), at(b, 15.0), true), [key(0, 8.25), key(0, 8.2501), key(1, 9.0), key(1, 18.0)]);
        assert_eq!(h.app.session.doc, doc);
        assert_eq!((h.app.session.revision, h.app.session.undo.len()), history);
    }

    #[test]
    #[ignore = "requires SOLIDCRAFT_EXPERIMENTAL_ANIMATION=1 in an isolated UI test process"]
    fn caption_lane_drag_only_commits_on_release_and_undo_restores_bookmark() {
        use egui::{Event, PointerButton};
        assert!(enabled());
        let mut h = joint_harness();
        h.app
            .run(
                "motion.study",
                json!({"steps":24,"markers":[
                    {"step":2,"name":"Caption","caption_duration":4},
                    {"step":4,"name":"Bookmark"},
                    {"step":12,"name":"Next","caption_duration":4}
                ]}),
            )
            .unwrap();
        h.call("ui.resize", json!({"width":1280,"height":720}));
        h.frames(5);
        for id in ["ribbon:workspace", "workspace:menu:animation", "tab:ANIMATION EDIT", "animation:metadata:menu", "animation:metadata:select:2"] {
            h.step(&json!({"click":{"handle":id}})).unwrap();
            h.frames(15);
        }
        h.frames(20);
        let row = crate::scenario::rect_of("animation:tracks:markers").unwrap();
        let from = crate::scenario::handle_at("animation:marker:end:0").unwrap();
        assert!(row.contains(from) && from.y > row.center().y);
        assert!(crate::scenario::handle_at("animation:marker:end:1").is_none());
        let to = crate::scenario::handle_at("animation:marker:end:2").unwrap();
        let doc = h.app.session.doc.clone();
        let undo = h.app.session.undo.len();
        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() };
        h.frame_with(vec![Event::PointerMoved(from), button(from, true)]);
        h.frame_with(vec![Event::PointerMoved(to)]);
        assert!(Arc::ptr_eq(&doc, &h.app.session.doc));
        h.frame_with(vec![button(to, false)]);
        h.frames(3);
        assert_eq!(h.app.session.undo.len(), undo + 1);
        let markers = &h.app.session.doc.assembly.studies[0].markers;
        assert_eq!(markers[0].caption_duration, Some(10.0));
        assert_eq!(markers[1..], doc.assembly.studies[0].markers[1..]);
        h.app.run("edit.undo", json!({})).unwrap();
        assert_eq!(h.app.session.doc.assembly.studies, doc.assembly.studies);
    }

    #[test]
    #[ignore = "requires SOLIDCRAFT_EXPERIMENTAL_ANIMATION=1 in an isolated UI test process"]
    fn caption_draft_survives_dragging_another_caption_until_apply() {
        use egui::{Event, PointerButton};
        assert!(enabled());
        let mut h = joint_harness();
        h.app
            .run(
                "motion.study",
                json!({"steps":24,"markers":[
                    {"step":2,"name":"First","caption_duration":4},
                    {"step":12,"name":"Second","caption_duration":4}
                ]}),
            )
            .unwrap();
        h.call("ui.resize", json!({"width":1440,"height":1100}));
        h.frames(5);
        let doc = h.app.session.doc.clone();
        let undo = h.app.session.undo.len();
        for id in [
            "ribbon:workspace",
            "workspace:menu:animation",
            "tab:ANIMATION EDIT",
            "animation:metadata:menu",
            "animation:metadata:select:2",
            "animation:marker:select:0",
            "animation:marker:duration",
        ] {
            h.step(&json!({"click":{"handle":id}})).unwrap();
            h.frames(15);
        }
        h.step(&json!({"key":"A","cmd":true,"ctrl":true})).unwrap();
        h.step(&json!({"text":"7"})).unwrap();
        h.step(&json!({"key":"Enter"})).unwrap();
        h.frames(3);
        assert!(Arc::ptr_eq(&doc, &h.app.session.doc));
        let from = crate::scenario::handle_at("animation:marker:end:1").unwrap();
        let span = crate::scenario::handle_at("animation:lane:end").unwrap().x - crate::scenario::handle_at("animation:lane:start").unwrap().x;
        let to = from + egui::vec2(span * 2.0 / 24.0, 0.0);
        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() };
        h.frame_with(vec![Event::PointerMoved(from), button(from, true)]);
        h.frame_with(vec![Event::PointerMoved(to)]);
        assert!(Arc::ptr_eq(&doc, &h.app.session.doc));
        h.frame_with(vec![button(to, false)]);
        h.frames(3);
        let resized = h.app.session.doc.clone();
        let markers = &resized.assembly.studies[0].markers;
        assert_eq!(markers[0].caption_duration, Some(4.0));
        assert_eq!(markers[1].caption_duration, Some(6.0));
        assert_eq!(h.app.animation_workspace_state.marker_editor.selected(), Some(2.0));
        h.step(&json!({"click":{"handle":"animation:marker:apply"}})).unwrap();
        h.frames(3);
        let saved = &h.app.session.doc.assembly.studies[0].markers;
        assert_eq!(saved[0].caption_duration, Some(7.0));
        assert_eq!(saved[1], markers[1]);
        assert_eq!(h.app.session.undo.len(), undo + 2);
        h.app.run("edit.undo", json!({})).unwrap();
        assert_eq!(h.app.session.doc.assembly.studies, resized.assembly.studies);
        h.app.run("edit.undo", json!({})).unwrap();
        assert_eq!(h.app.session.doc.assembly.studies, doc.assembly.studies);
    }

    #[test]
    #[ignore = "requires SOLIDCRAFT_EXPERIMENTAL_ANIMATION=1 in an isolated UI test process"]
    fn camera_clip_reveal_from_properties_keeps_cursor_zoom_marks_and_manual_pan() {
        assert!(enabled());
        let mut h = crate::scenario::Harness::new();
        h.app.home.open = false;
        h.app.preferences.workspace_follows_view = true;
        h.app.preferences.ribbon_tabs_only = false;
        h.app.run("solid.box", json!({"length":10,"width":20,"height":5})).unwrap();
        h.app.run("motion.study", json!({"steps":48})).unwrap();
        h.call("ui.resize", json!({"width":1440,"height":1100}));
        h.frames(4);
        for id in ["ribbon:workspace", "workspace:menu:animation", "toolbar:animation.quick.create", "animation:quick:orbit"] {
            h.step(&json!({"click":{"handle":id}})).unwrap();
            h.frames(4);
        }
        let doc = h.app.session.doc.clone();
        let undo = h.app.session.undo.len();
        let clip = doc.assembly.studies[0].camera_clips.as_ref().unwrap().clips[0];
        let body = format!("animation:clip:{}:move", clip.id);
        let state = &mut h.app.animation_workspace_state;
        state.cursor = 34.5;
        state.export_marks = Some(3..42);
        state.time_range.set_start(0.75);
        h.frames(4);
        assert!(crate::scenario::rect_of(&body).is_none());
        let picker = format!("dialog:list:animation:clip:select:{}", clip.id);
        h.step(&json!({"click":{"handle":picker}})).unwrap();
        h.frames(4);
        assert!(crate::scenario::rect_of(&body).is_some());
        let state = &mut h.app.animation_workspace_state;
        assert_eq!(state.cursor, 34.5);
        assert_eq!(state.export_marks, Some(3..42));
        assert_eq!((state.time_range.start(), state.time_range.end()), (0.125, 0.375));
        state.time_range.pan(1.0);
        h.frames(4);
        assert!(crate::scenario::rect_of(&body).is_none());
        assert_eq!(h.app.animation_workspace_state.time_range.start(), 0.75);
        assert!(Arc::ptr_eq(&doc, &h.app.session.doc));
        assert_eq!(h.app.session.undo.len(), undo);
    }

    #[test]
    #[ignore = "requires SOLIDCRAFT_EXPERIMENTAL_ANIMATION=1 in an isolated UI test process"]
    fn quick_create_orbit_from_animate_keeps_the_playhead_and_edits_one_camera_clip() {
        assert!(enabled());
        for (width, height) in [(900, 560), (1280, 720)] {
            let mut h = crate::scenario::Harness::new();
            h.app.home.open = false;
            h.app.preferences.workspace_follows_view = true;
            h.app.preferences.ribbon_tabs_only = false;
            h.app.run("solid.box", json!({"length":10,"width":20,"height":5})).unwrap();
            let id = h.app.run("motion.study", json!({"steps":48})).unwrap()["study"].as_u64().unwrap();
            h.call("ui.resize", json!({"width":width,"height":height}));
            h.frames(4);
            fn click(h: &mut crate::scenario::Harness, handle: &str) {
                h.step(&json!({"click":{"handle":handle}})).unwrap();
            }
            click(&mut h, "ribbon:workspace");
            click(&mut h, "workspace:menu:animation");
            h.frames(4);
            assert!(active(&h.app));
            let start = 6.5;
            h.app.animation_workspace_state.cursor = start;
            h.frames(2);
            let before = h.app.session.doc.clone();
            let undo = h.app.session.undo.len();
            let inspection = crate::viewport::inspection_camera(&h.app);
            let ribbon = crate::scenario::rect_of("toolbar").unwrap();
            let quick = crate::scenario::rect_of("button:animation.quick.create").unwrap();
            let edit = crate::scenario::rect_of("button:motion.study").unwrap();
            assert!(ribbon.contains_rect(quick) && !quick.intersects(edit), "{width} × {height}: {quick:?}, {edit:?} in {ribbon:?}");
            click(&mut h, "toolbar:animation.quick.create");
            h.frames(3);
            let bounds = crate::scenario::rect_of("animation:properties").unwrap();
            let button = crate::scenario::rect_of("animation:quick:orbit").unwrap();
            assert!(bounds.contains_rect(button), "{width} × {height}: {button:?} in {bounds:?}");
            click(&mut h, "animation:quick:orbit");
            h.frames(3);
            let study = &h.app.session.doc.assembly.studies[0];
            assert_eq!(study.id, id);
            assert_eq!(study.steps, 48);
            assert_eq!(h.app.animation_workspace_state.cursor, start);
            assert_eq!(h.app.session.undo.len(), undo + 1);
            let film = study.camera_clips.as_ref().unwrap();
            assert_eq!((film.clips.len(), film.sources.len()), (1, 1));
            let clip = film.clips[0];
            let band = crate::scenario::rect_of("animation:timeline:band").unwrap();
            let placement = crate::scenario::rect_of(&format!("animation:clip:{}:move", clip.id)).unwrap();
            assert!(placement.is_positive() && band.contains_rect(placement), "{width} × {height}: {placement:?} in {band:?}");
            assert_eq!((clip.visible.start, clip.visible.end), (start, start + 24.0));
            assert_eq!(film.camera_at(start - 0.1), None);
            assert_eq!(film.camera_at(start), Some(inspection));
            let side = film.camera_at(start + 6.0).unwrap();
            assert!((side.yaw - inspection.yaw - std::f64::consts::FRAC_PI_2).abs() < 1e-10);
            assert_eq!(side.target, inspection.target);
            assert_eq!(film.camera_at(start + 24.0), None);
            assert_eq!(crate::viewport::inspection_camera(&h.app), inspection);
            // The same occupied camera interval must not accept a second orbit.
            click(&mut h, "animation:quick:orbit");
            assert_eq!(h.app.session.undo.len(), undo + 1);
            // On reopening, a previous longer duration must not strand the
            // command near the end. Use the remaining fractional interval.
            h.app.animation_workspace_state.cursor = 44.5;
            h.frames(2);
            click(&mut h, "toolbar:animation.quick.create");
            h.frames(2);
            click(&mut h, "animation:quick:orbit");
            h.frames(2);
            let film = h.app.session.doc.assembly.studies[0].camera_clips.as_ref().unwrap();
            assert_eq!(film.clips.len(), 2);
            let lane = |id| crate::scenario::rect_of(&format!("animation:tracks:camera:{id}")).unwrap();
            assert!(lane(clip.source_id).bottom() <= lane(film.clips[1].source_id).top());
            assert_eq!((film.clips[1].visible.start, film.clips[1].visible.end), (44.5, 48.0));
            assert_eq!(film.clips[0], clip);
            h.app.run("edit.undo", json!({})).unwrap();
            h.app.animation_workspace_state.cursor = start;
            h.frames(3);
            click(&mut h, "toolbar:animation.quick.create");
            h.frames(2);
            capture_workspace(&mut h, "SOLIDCRAFT_QUICK_CREATE_EVIDENCE", "quick-orbit", width, height);

            // Escape belongs to the drag. A global selection clear would
            // invalidate revision-bound clip operations even without a move.
            let doc = h.app.session.doc.clone();
            let revision = h.app.session.revision;
            let undo = h.app.session.undo.len();
            let button = |pos, pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            let escape = |pressed| egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Default::default(),
            };
            for handle in ["move", "start", "end"] {
                let from = crate::scenario::handle_at(&format!("animation:clip:{}:{handle}", clip.id)).unwrap();
                let to = from + egui::vec2(if handle == "end" { -48.0 } else { 48.0 }, 0.0);
                h.frame_with(vec![egui::Event::PointerMoved(from), button(from, true)]);
                h.frame_with(vec![egui::Event::PointerMoved(to)]);
                h.frame();
                assert!(clip_drag_active(&h.ctx), "{handle}");
                h.frame_with(vec![escape(true), escape(false)]);
                assert_eq!(h.app.session.revision, revision, "{handle}");
                h.frame_with(vec![button(to, false)]);
                h.frames(2);
                assert!(!clip_drag_active(&h.ctx));
                assert_eq!(h.app.session.revision, revision);
                assert_eq!(h.app.session.undo.len(), undo);
                assert!(Arc::ptr_eq(&doc, &h.app.session.doc));
            }
            let revision = h.app.session.revision;
            h.app
                .run("motion.study", json!({"study":id,"camera_clip":{"revision":revision,"operation":{"op":"cut","clip":clip.id,"at":start+6.0}}}))
                .unwrap();
            let split = h.app.session.doc.assembly.studies[0].camera_clips.as_ref().unwrap();
            assert_eq!((split.clips.len(), split.sources.len()), (2, 1));
            assert_eq!(split.camera_at(start + 6.0), Some(side));
            let original = split.clone();
            let revision = h.app.session.revision;
            h.app
                .run("motion.study", json!({"study":id,"camera_clip":{"revision":revision,"operation":{"op":"duplicate","clip":clip.id,"at":42.0}}}))
                .unwrap();
            let copied = h.app.session.doc.assembly.studies[0].camera_clips.as_ref().unwrap();
            assert_eq!((copied.clips.len(), copied.sources.len()), (3, 1));
            assert_eq!(copied.camera_at(45.0), original.camera_at(start + 3.0));
            h.app.run("edit.undo", json!({})).unwrap();
            assert_eq!(h.app.session.doc.assembly.studies[0].camera_clips.as_ref(), Some(&original));
            h.app.run("edit.undo", json!({})).unwrap();
            h.app.run("edit.undo", json!({})).unwrap();
            assert_eq!(h.app.session.doc, before);
        }
    }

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
        assert_eq!(frame_at(0.0, 1440, true), (0, 120));
        assert_eq!(frame_at(720.0, 1440, true), (60, 120));
        assert_eq!(frame_at(1440.0, 1440, true), (120, 120));
        assert_eq!(frame_at(40.0, 80, true), (40, 80));
        assert_eq!(frame_at(240.0, 528, false), (240, 528));
        assert_eq!(frame_at(241.0, 528, false), (241, 528));
        assert_eq!(frame_at(3599.0, 3600, false), (3599, 3600));
        assert_eq!(frame_at(100_000.0, 100_000, false), (120, 120));
    }

    #[test]
    fn navigator_uses_arrow_press_modifiers_only_while_focused() {
        use egui::{Event, Key, Modifiers, PointerButton};
        let h = crate::scenario::Harness::new();
        let ctx = crate::fonts::test_context();
        let mut range = TimelineRange::default();
        let mut frame = |events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900., 160.))),
                focused: true,
                events,
                ..Default::default()
            };
            let _ = ctx.run_ui(input, |ui| {
                time_navigator(&h.app, ui, 600., &mut range);
            });
            range
        };
        let arrow = |key, modifiers| {
            vec![
                Event::ModifiersChanged(modifiers),
                Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers },
                Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers },
                Event::ModifiersChanged(Modifiers::NONE),
            ]
        };
        let before = frame(vec![]);
        assert_eq!(frame(arrow(Key::ArrowRight, Modifiers::SHIFT)), before);
        let pos = egui::pos2(300., Tokens::get().control_height * 0.5);
        let button = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        frame(vec![Event::PointerMoved(pos), button(true)]);
        frame(vec![button(false)]);
        frame(vec![]);
        let start = frame(arrow(Key::ArrowRight, Modifiers::SHIFT));
        assert!((start.start() - 0.1).abs() < 1e-9 && start.end() == 1.);
        let end = frame(arrow(Key::ArrowLeft, Modifiers::CTRL));
        assert_eq!(end.start(), start.start());
        assert!((end.end() - 0.91).abs() < 1e-9);
        let pan = frame(arrow(Key::ArrowLeft, Modifiers::NONE));
        assert!((pan.start() - 0.019).abs() < 1e-9 && (pan.span() - end.span()).abs() < 1e-9);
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
        let bins = key_bins(tracks, 0.0, 12.0, 12);
        assert_eq!(bins[0], Some(0.0));
        assert_eq!(bins[3], Some(3.25));
        assert_eq!(bins[12], Some(12.0));
        let zoomed = key_bins(tracks, 3.0, 10.0, 7);
        assert_eq!(zoomed.into_iter().flatten().collect::<Vec<_>>(), vec![3.25, 9.5]);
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
