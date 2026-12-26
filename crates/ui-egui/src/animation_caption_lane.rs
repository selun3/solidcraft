//! Caption timing occupies the bottom of the marker row. The centre remains
//! available for bookmarks, including those inside a caption.
use super::{FPS, TimeAxis};
use crate::ui_kit::BackingTooltipExt as _;
use solidcraft_engine::doc::motion::{MotionStudy, StudyMarker, validate_markers};
use solidcraft_theme::Tokens;

#[derive(Clone, Copy)]
pub(super) struct Track<'a> {
    pub study: &'a MotionStudy,
    pub revision: u64,
    pub editable: bool,
    pub snap: bool,
}

#[derive(Clone, Copy)]
struct Drag {
    revision: u64,
    study: u64,
    index: usize,
    x: f32,
    scale: f64,
    cancelled: bool,
}

pub(super) enum Action {
    Pass,
    Hover,
    Hold,
    Select(f64),
    Resize(usize, f64),
}

fn duration(study: &MotionStudy, index: usize, delta: f64, snap: bool) -> Option<f64> {
    let marker = study.markers.get(index)?;
    let old = marker.caption_duration?;
    let limit = study.markers[index + 1..].iter().find(|m| m.caption_duration.is_some()).map_or(f64::from(study.steps), |m| m.step);
    let delta = if snap { delta.round() } else { delta };
    if !delta.is_finite() || limit - marker.step < 1.0 {
        return None;
    }
    Some((old + delta).clamp(1.0, limit - marker.step))
}

pub(super) fn resized(study: &MotionStudy, index: usize, length: f64) -> Option<Vec<StudyMarker>> {
    let mut markers = study.markers.clone();
    let value = markers.get_mut(index)?.caption_duration.as_mut()?;
    if *value == length {
        return None;
    }
    *value = length;
    validate_markers(study.steps, &markers).ok()?;
    Some(markers)
}

fn span(start: f64, end: f64, first: f64, last: f64) -> Option<(f64, f64, bool)> {
    let a = start.max(first);
    let b = end.min(last);
    (a < b).then_some((a, b, end <= last))
}

// A compact timeline can show only the middle 22 points of a 32-point
// marker row. Keep both the painted grip and its centre inside that viewport.
fn grip_area(row: egui::Rect, clip: egui::Rect, t: &Tokens) -> Option<egui::Rect> {
    let mut area = row.intersect(clip);
    area.min.y = area.top().max(row.center().y + t.space_6);
    area.max.y = area.bottom().min(row.bottom() - t.space_2 * 0.5);
    area.min.y = area.top().max(area.bottom() - t.space_8);
    (area.width() > 0.0 && area.height() >= t.space_4).then_some(area)
}

impl Track<'_> {
    pub(super) fn show(self, ui: &egui::Ui, hit: &egui::Response, axis: TimeAxis, left: f32, right: f32) -> Action {
        let t = Tokens::get();
        let r = hit.rect;
        let Some(grip) = grip_area(r, ui.clip_rect(), &t) else {
            return Action::Pass;
        };
        let y = grip.center().y;
        let lower = |p: egui::Pos2| grip.contains(p) && p.y > r.center().y + t.space_6;
        let x_at = |step| axis.x(left, right, step);
        let painter = ui.painter_at(r);
        let enabled = self.editable && ui.is_enabled();
        let id = hit.id.with("caption_end");
        let mut drag = ui.ctx().data(|d| d.get_temp::<Drag>(id));
        let press = ui.input(|i| i.pointer.press_origin());
        let hover = hit.hover_pos().filter(|p| lower(*p));
        let nearest = |p: egui::Pos2| {
            self.study
                .markers
                .iter()
                .enumerate()
                .filter_map(|(i, m)| {
                    let end = m.step + m.caption_duration?;
                    let distance = (x_at(end) - p.x).abs();
                    (end > axis.first() && end <= axis.end() && distance <= t.space_6).then_some((i, distance))
                })
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|pair| pair.0)
        };
        if hit.drag_started() {
            drag = press.filter(|p| lower(*p)).and_then(|p| {
                Some(Drag {
                    revision: self.revision,
                    study: self.study.id,
                    index: nearest(p)?,
                    x: p.x,
                    scale: (axis.end() - axis.first()) / f64::from(right - left),
                    cancelled: !enabled,
                })
            });
        }
        let mut preview = None;
        if let Some(mut d) = drag {
            d.cancelled |= !enabled || d.revision != self.revision || d.study != self.study.id || ui.input(|i| i.key_pressed(egui::Key::Escape));
            if !d.cancelled
                && (hit.dragged() || hit.drag_stopped())
                && let Some(p) = hit.interact_pointer_pos().or_else(|| ui.input(|i| i.pointer.latest_pos()))
            {
                preview = duration(self.study, d.index, f64::from(p.x - d.x) * d.scale, self.snap).map(|length| (d.index, length));
            }
            if hit.dragged() {
                ui.ctx().data_mut(|data| data.insert_temp(id, d));
            } else {
                ui.ctx().data_mut(|data| data.remove::<Drag>(id));
            }
        }
        let handle = hover.and_then(nearest);
        if enabled && (handle.is_some() || preview.is_some()) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        let mut action = Action::Pass;
        for (i, m) in self.study.markers.iter().enumerate() {
            let Some(original) = m.caption_duration else { continue };
            let active = preview.filter(|(index, _)| *index == i);
            let length = active.map_or(original, |(_, n)| n);
            let end = m.step + length;
            let Some((a, b, has_end)) = span(m.step, end, axis.first(), axis.end()) else { continue };
            let (x0, x1) = (x_at(a), x_at(b));
            let over = handle == Some(i) || (handle.is_none() && hover.is_some_and(|p| p.x >= x0 && p.x < x1));
            let color = if !ui.is_enabled() {
                t.text_dim
            } else if over || active.is_some() {
                t.accent
            } else {
                t.accent.gamma_multiply(0.7)
            };
            let band = egui::Rect::from_min_max(egui::pos2(x0, y - t.space_2), egui::pos2(x1, y + t.space_2));
            painter.rect_filled(band, t.radius_sm, color);
            if has_end {
                let at = egui::pos2(x1, y);
                painter.rect_filled(egui::Rect::from_center_size(at, egui::vec2(t.space_4, grip.height())), t.radius_sm, color);
                if ui.clip_rect().contains(at) {
                    crate::scenario::publish_handle(&format!("animation:marker:end:{i}"), at);
                }
            }
            if over && drag.is_none() && !hit.dragged() {
                hit.clone().backing_on_hover_text(format!("{} · {:.3}–{:.3} s · {length:.2} f", m.name, m.step / FPS, end / FPS));
                // Enter and Space also generate a synthetic click. Only a
                // pointer click selects the caption under the pointer.
                if hit.clicked_by(egui::PointerButton::Primary) {
                    hit.request_focus();
                    action = Action::Select(m.step);
                } else {
                    action = Action::Hover;
                }
            }
        }
        if hit.drag_stopped()
            && let Some((index, length)) = preview
        {
            return Action::Resize(index, length);
        }
        if drag.is_some() { Action::Hold } else { action }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn study() -> MotionStudy {
        serde_json::from_value(serde_json::json!({
            "id": 1, "name":"Caption", "steps":24, "keys":[],
            "markers":[
                {"step":2.5,"name":"First","caption_duration":4.5},
                {"step":4,"name":"Bookmark"},
                {"step":12,"name":"Next","caption_duration":3}
            ]
        }))
        .unwrap()
    }
    #[test]
    fn caption_lane_hover_preserves_keyboard_navigation_at_the_playhead() {
        use super::super::{Lane, LaneEvent, key_lane, key_lane_left_inset};
        use egui::{Event, Key, Modifiers, PointerButton, Rect};

        let ctx = crate::fonts::test_context();
        let study = study();
        let track = Track { study: &study, revision: 1, editable: true, snap: true };
        let axis = TimeAxis { last: 24., range: Default::default() };
        let keys = [(2.5, 0.), (4., 0.), (12., 0.)];
        let mut text = String::new();
        let mut frame = |cursor: f64, mut events: Vec<Event>, modifiers: Modifiers, edit: bool| {
            let mut action = None;
            let mut row = Rect::NOTHING;
            let screen = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000., 160.));
            events.insert(0, Event::ModifiersChanged(modifiers));
            let input = egui::RawInput { screen_rect: Some(screen), events, focused: true, ..Default::default() };
            let _ = ctx.run_ui(input, |ui| {
                ui.horizontal(|ui| {
                    action = key_lane(ui, 600., axis, cursor, &[&keys], "Markers", Lane::Marker(Some(2.5), track), Some(&mut row)).or(action);
                    let field = ui.text_edit_singleline(&mut text);
                    if edit {
                        field.request_focus();
                    }
                });
            });
            (action, row)
        };
        let none = Modifiers::NONE;
        let (_, row) = frame(0., vec![], none, false);
        let t = Tokens::get();
        let left = row.left() + key_lane_left_inset(row.width(), &t);
        let pos = egui::pos2(axis.x(left, row.right() - t.space_12, 5.), grip_area(row, row, &t).unwrap().center().y);
        let button = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: none };
        frame(0., vec![Event::PointerMoved(pos), button(true)], none, false);
        assert!(matches!(frame(0., vec![button(false)], none, false).0, Some(LaneEvent::Key(2.5))));
        // Leave the pointer over the first caption while the playhead moves.
        frame(2.5, vec![], none, false);
        let press = |key, modifiers| [true, false].map(|pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }).to_vec();
        assert!(matches!(frame(2.5, press(Key::ArrowRight, none), none, false).0, Some(LaneEvent::Seek(4.))));
        assert!(matches!(frame(4., press(Key::Enter, none), none, false).0, Some(LaneEvent::Key(4.))));
        let shift = Modifiers::SHIFT;
        let quick_jump = || {
            let mut events = press(Key::ArrowRight, shift);
            events.push(Event::ModifiersChanged(none));
            events
        };
        assert!(matches!(frame(4., quick_jump(), shift, false).0, Some(LaneEvent::Key(12.))));
        assert!(matches!(frame(4., press(Key::ArrowRight, shift), shift, false).0, Some(LaneEvent::Key(12.))));
        assert!(matches!(frame(12., press(Key::ArrowLeft, none), none, false).0, Some(LaneEvent::Seek(11.))));
        assert!(matches!(frame(11., press(Key::Space, none), none, false).0, Some(LaneEvent::Key(12.))));
        frame(11., vec![], none, true);
        // The text field requests focus after painting. Give it a focused
        // pass to register its arrow filter before sending the edit keys.
        let editor = ctx.memory(|m| m.focused()).unwrap();
        frame(11., vec![], none, false);
        assert!(frame(11., quick_jump(), shift, false).0.is_none());
        assert_eq!(ctx.memory(|m| m.focused()), Some(editor));
        assert!(frame(11., press(Key::ArrowLeft, none), none, false).0.is_none());
        assert_eq!(ctx.memory(|m| m.focused()), Some(editor));
        assert!(frame(11., press(Key::Enter, none), none, false).0.is_none());
    }

    #[test]
    fn caption_lane_grip_stays_inside_compact_scroll_clip_below_diamonds() {
        let t = Tokens::get();
        let rect = |height| egui::Rect::from_center_size(egui::pos2(450., 505.), egui::vec2(850., height));
        for (row, clip) in [(rect(32.), rect(22.)), (rect(22.), rect(22.)), (rect(32.), rect(32.))] {
            let grip = grip_area(row, clip, &t).unwrap();
            assert!(clip.contains_rect(grip) && row.contains_rect(grip));
            assert!(grip.center().y.round() > row.center().y + t.space_6);
            assert!(grip.contains(egui::pos2(300., grip.center().y.round())));
        }
        assert!(grip_area(rect(32.), rect(16.), &t).is_none());
    }
    #[test]
    fn caption_lane_limits_end_to_next_caption_not_bookmarks() {
        let study = study();
        assert_eq!(duration(&study, 0, -100., true), Some(1.));
        assert_eq!(duration(&study, 0, 100., true), Some(9.5));
        assert_eq!(duration(&study, 0, 1.75, false), Some(6.25));
        assert_eq!(duration(&study, 0, 1.75, true), Some(6.5));
        assert_eq!(duration(&study, 1, 1., true), None);
        assert_eq!(duration(&study, 2, 100., true), Some(12.));
        assert_eq!(duration(&study, 2, f64::NAN, false), None);
        let mut edited = study.clone();
        edited.markers = resized(&study, 0, 9.5).unwrap();
        assert_eq!(edited.markers[1..], study.markers[1..]);
        assert_eq!(edited.caption_at(11.9 / 24.).unwrap().name, "First");
        assert_eq!(edited.caption_at(0.5).unwrap().name, "Next");
        assert!(resized(&study, 0, 4.5).is_none());
        assert!(resized(&study, 0, 9.6).is_none());
        assert!(resized(&study, 1, 4.).is_none());
        assert!(resized(&study, 2, 13.).is_none());
    }
    #[test]
    fn caption_lane_never_fakes_an_end_at_the_zoom_edge() {
        assert_eq!(span(2., 8., 4., 6.), Some((4., 6., false)));
        assert_eq!(span(2., 8., 4., 8.), Some((4., 8., true)));
        assert_eq!(span(2., 8., 8., 12.), None);
        assert_eq!(span(12., 16., 8., 12.), None);
    }
}
