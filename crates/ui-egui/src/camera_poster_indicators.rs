//! Passive orientation art for the Camera poster. The panel owns its layout;
//! these drawings never take pointer input or issue camera commands.
use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, Ui, pos2, vec2};
use solidcraft_theme::Tokens;
use solidcraft_viewport::Camera;

use crate::ui_kit::view_compass::ViewAxes;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Indicator {
    #[default]
    None,
    Axes,
    Gyroscope,
    Horizon,
    Mecha,
    RightHand,
}

/// Paint one passive scene orientation indicator inside the caller's reserved area.
pub(crate) fn render(ui: &Ui, rect: Rect, camera: &Camera, choice: Indicator) {
    if choice == Indicator::None || !rect.is_finite() || rect.width().min(rect.height()) < 36.0 || !camera.is_valid() {
        return;
    }
    let (right, up, back) = camera.basis();
    let axes = ViewAxes { right: right.into(), up: up.into(), back: back.into() };
    let painter = ui.painter_at(rect);
    let t = Tokens::get();
    let centre = rect.center();
    let radius = (rect.width().min(rect.height()) * 0.39).min(42.0);
    match choice {
        Indicator::None => {}
        Indicator::Axes => draw_axes(&painter, centre, radius, &axes, &t),
        Indicator::Gyroscope => draw_gyroscope(&painter, centre, radius, &axes, &t),
        Indicator::Horizon => draw_horizon(&painter, centre, radius, &axes, camera.up_dir().into(), &t),
        Indicator::Mecha => draw_mecha(&painter, centre, radius, &axes, &t),
        Indicator::RightHand => draw_right_hand(&painter, centre, radius, &axes, &t),
    }
}

fn point(axes: &ViewAxes, centre: Pos2, radius: f32, direction: [f64; 3]) -> (Pos2, f64) {
    let ([x, y], depth) = axes.pose(direction);
    (centre + vec2(x as f32, y as f32) * radius, depth)
}

fn caption(painter: &Painter, position: Pos2, radius: f32, text: &str, color: Color32) {
    painter.text(position, Align2::CENTER_CENTER, text, FontId::proportional((radius * 0.38).clamp(8.0, 13.0)), color);
}

fn world_colors(t: &Tokens) -> [Color32; 3] {
    [t.axis_x, t.axis_y, t.axis_z]
}

fn draw_axes(painter: &Painter, centre: Pos2, radius: f32, axes: &ViewAxes, t: &Tokens) {
    let colors = world_colors(t);
    let mut tips = crate::ui_kit::view_compass::AXES.map(|(name, direction)| {
        let (position, depth) = point(axes, centre, radius, direction);
        let i = if direction[0] != 0.0 {
            0
        } else if direction[1] != 0.0 {
            1
        } else {
            2
        };
        (name, position, depth, colors[i])
    });
    tips.sort_by(|a, b| a.2.total_cmp(&b.2));
    for (name, position, depth, color) in tips {
        let color = if depth < -0.02 { color.gamma_multiply(0.60) } else { color };
        painter.line_segment([centre, position], Stroke::new(1.3, color));
        painter.circle_filled(position, (radius * 0.23).clamp(5.0, 9.0), t.viewport_top);
        caption(painter, position, radius * 0.83, name, color);
    }
}

fn draw_gyroscope(painter: &Painter, centre: Pos2, radius: f32, axes: &ViewAxes, t: &Tokens) {
    painter.circle_filled(centre, radius, t.viewport_top.gamma_multiply(0.75));
    painter.circle_stroke(centre, radius, Stroke::new(1.0, t.navigator_border));
    // Three 3D great circles: tint the near hemisphere more strongly than the far one.
    for front in [false, true] {
        for (i, color) in world_colors(t).into_iter().enumerate() {
            let at = |step: u32| {
                let (s, c) = (f64::from(step) / 48.0 * std::f64::consts::TAU).sin_cos();
                let mut d = [0.0; 3];
                d[(i + 1) % 3] = c;
                d[(i + 2) % 3] = s;
                point(axes, centre, radius, d)
            };
            for step in 0..48 {
                let ((from, a), (to, b)) = (at(step), at(step + 1));
                if (a + b >= 0.0) == front {
                    painter
                        .line_segment([from, to], Stroke::new(if front { 1.6 } else { 0.9 }, color.gamma_multiply(if front { 1.0 } else { 0.40 })));
                }
            }
        }
    }
}

/// Horizon line, in normalized screen coordinates within the round indicator. At a pole the
/// world-up vector points into the screen, so no finite horizon chord exists.
fn horizon_chord(axes: &ViewAxes, world_up: [f64; 3]) -> Option<([f32; 2], [f32; 2])> {
    let ([x, y], depth) = axes.pose(world_up);
    let magnitude = x.hypot(y);
    // The camera looks along -back: looking down puts level above the sightline.
    let offset = depth * 0.72;
    if magnitude <= 1e-8 {
        return None;
    }
    let (x, y) = (x / magnitude, y / magnitude);
    let reach = (1.0 - offset * offset).max(0.0).sqrt();
    Some(([(x * offset - y * reach) as f32, (y * offset + x * reach) as f32], [(x * offset + y * reach) as f32, (y * offset - x * reach) as f32]))
}

fn draw_horizon(painter: &Painter, centre: Pos2, radius: f32, axes: &ViewAxes, world_up: [f64; 3], t: &Tokens) {
    painter.circle_filled(centre, radius, t.viewport_top.gamma_multiply(0.75));
    if let Some(([ax, ay], [bx, by])) = horizon_chord(axes, world_up) {
        painter.line_segment([centre + vec2(ax, ay) * radius, centre + vec2(bx, by) * radius], Stroke::new(2.0, t.axis_y));
    }
    // A fixed aircraft-instrument style datum distinguishes the camera frame from world level.
    let stroke = Stroke::new(1.4, t.navigator_text);
    for side in [-1.0, 1.0] {
        painter.line_segment([centre + vec2(side * 0.19, 0.0) * radius, centre + vec2(side * 0.55, 0.0) * radius], stroke);
    }
    painter.circle_stroke(centre, radius, Stroke::new(1.0, t.navigator_border));
    painter.circle_filled(centre, 2.0, t.navigator_text);
}

type Limb = ([f64; 3], [f64; 3], f32, Color32);

/// Flat metal limbs with rounded joints; depth sorting keeps fingers in the correct order as
/// the camera orbits. This is original icon geometry, not the interactive Mecha navigator mesh.
fn limbs(painter: &Painter, centre: Pos2, radius: f32, axes: &ViewAxes, t: &Tokens, segments: &[Limb]) {
    let mut posed = segments
        .iter()
        .map(|&(start, end, width, tint)| {
            let ((from, a), (to, b)) = (point(axes, centre, radius, start), point(axes, centre, radius, end));
            (from, to, a + b, width, tint)
        })
        .collect::<Vec<_>>();
    posed.sort_by(|a, b| a.2.total_cmp(&b.2));
    for (from, to, _, width, tint) in posed {
        let px = (radius * width).max(1.75);
        painter.line_segment([from, to], Stroke::new(px + 1.6, t.navigator_border));
        painter.circle_filled(from, px * 0.5 + 0.8, t.navigator_border);
        painter.circle_filled(to, px * 0.5 + 0.8, t.navigator_border);
        painter.line_segment([from, to], Stroke::new(px, tint));
        painter.circle_filled(from, px * 0.5, tint);
        painter.circle_filled(to, px * 0.5, tint);
    }
}

fn draw_mecha(painter: &Painter, centre: Pos2, radius: f32, axes: &ViewAxes, t: &Tokens) {
    let steel = t.navigator_face;
    let palm = t.navigator_face.lerp_to_gamma(t.viewport_top, 0.35);
    let insert = t.accent.lerp_to_gamma(steel, 0.28);
    // Palm in X/Z, the other fingers tuck towards +Y, and the centre finger points +Z.
    let segments = [
        ([0.0, 0.03, -0.83], [0.0, 0.03, -0.48], 0.45, palm),
        ([0.0, 0.03, -0.51], [0.0, 0.03, -0.11], 0.76, palm),
        ([-0.26, 0.0, -0.22], [-0.46, 0.15, 0.03], 0.21, steel),
        ([-0.46, 0.15, 0.03], [-0.28, 0.37, 0.08], 0.18, steel),
        ([-0.22, 0.0, -0.09], [-0.23, 0.22, 0.22], 0.18, steel),
        ([-0.23, 0.22, 0.22], [-0.20, 0.44, 0.02], 0.16, steel),
        ([0.21, 0.0, -0.10], [0.24, 0.24, 0.15], 0.18, steel),
        ([0.24, 0.24, 0.15], [0.22, 0.44, -0.01], 0.16, steel),
        ([0.36, 0.02, -0.17], [0.39, 0.19, 0.01], 0.17, steel),
        ([0.39, 0.19, 0.01], [0.36, 0.38, -0.12], 0.15, steel),
        ([0.0, 0.0, -0.07], [0.0, 0.0, 0.28], 0.20, steel),
        ([0.0, 0.0, 0.34], [0.0, 0.0, 0.54], 0.18, steel),
        ([0.0, 0.0, 0.59], [0.0, -0.02, 0.80], 0.17, steel),
        ([0.0, -0.09, 0.67], [0.0, -0.09, 0.78], 0.08, insert),
    ];
    limbs(painter, centre, radius, axes, t, &segments);
}

// The mnemonic follows the right-handed cross product: +X index × +Y middle = +Z thumb.
const FINGERS: [(&str, [f64; 3]); 3] = [("X", [1.0, 0.0, 0.0]), ("Y", [0.0, 1.0, 0.0]), ("Z", [0.0, 0.0, 1.0])];

fn draw_right_hand(painter: &Painter, centre: Pos2, radius: f32, axes: &ViewAxes, t: &Tokens) {
    let palm = t.navigator_face.lerp_to_gamma(t.viewport_top, 0.40);
    let mut segments: Vec<Limb> = vec![
        ([-0.35, -0.28, -0.24], [-0.12, -0.08, -0.11], 0.50, palm),
        ([-0.12, -0.08, -0.11], [0.0, 0.0, 0.0], 0.53, palm),
        ([-0.09, -0.20, -0.03], [0.19, -0.22, -0.05], 0.17, palm),
        ([0.19, -0.22, -0.05], [0.17, -0.10, -0.16], 0.15, palm),
        ([-0.14, -0.25, -0.13], [0.09, -0.34, -0.16], 0.15, palm),
        ([0.09, -0.34, -0.16], [0.12, -0.21, -0.24], 0.13, palm),
    ];
    let colors = world_colors(t);
    let tips = FINGERS.map(|(_, [x, y, z])| [x * 0.72, y * 0.72, z * 0.72]);
    for (i, [x, y, z]) in tips.into_iter().enumerate() {
        segments.push(([0.0, 0.0, 0.0], [x * 0.55, y * 0.55, z * 0.55], 0.22, colors[i]));
        segments.push(([x * 0.59, y * 0.59, z * 0.59], [x, y, z], 0.18, colors[i]));
    }
    limbs(painter, centre, radius, axes, t, &segments);
    let mut labels = FINGERS.map(|(label, [x, y, z])| {
        let (p, depth) = point(axes, centre, radius, [x * 0.97, y * 0.97, z * 0.97]);
        (label, p, depth)
    });
    labels.sort_by(|a, b| a.2.total_cmp(&b.2));
    for (label, position, _) in labels {
        painter.add(Shape::circle_filled(position, (radius * 0.18).max(4.0), t.viewport_top));
        caption(painter, position, radius, label, colors[(label.as_bytes()[0] - b'X') as usize]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn horizon_is_horizontal_at_level_vertical_with_roll_and_absent_at_pole() {
        let front = ViewAxes { right: [1.0, 0.0, 0.0], up: [0.0, 0.0, 1.0], back: [0.0, -1.0, 0.0] };
        let pole = ViewAxes { right: [1.0, 0.0, 0.0], up: [0.0, 1.0, 0.0], back: [0.0, 0.0, 1.0] };
        let rolled = ViewAxes { right: [0.0, 0.0, 1.0], up: [-1.0, 0.0, 0.0], back: front.back };
        let z = [0.0, 0.0, 1.0];
        let (a, b) = horizon_chord(&front, z).unwrap();
        assert_eq!((a[1], b[1]), (0.0, 0.0));
        assert_eq!((a[0].abs(), b[0].abs()), (1.0, 1.0));
        let (a, b) = horizon_chord(&rolled, z).unwrap();
        assert_eq!((a[0], b[0]), (0.0, 0.0));
        assert_eq!((a[1].abs(), b[1].abs()), (1.0, 1.0));
        assert!(horizon_chord(&pole, z).is_none());
    }

    #[test]
    fn horizon_moves_up_when_looking_down_and_respects_the_world_up_axis() {
        let c = std::f64::consts::FRAC_1_SQRT_2;
        let z_up = ViewAxes { right: [1.0, 0.0, 0.0], up: [0.0, c, c], back: [0.0, -c, c] };
        let y_up = ViewAxes { right: [1.0, 0.0, 0.0], up: [0.0, c, -c], back: [0.0, c, c] };
        let (a, b) = horizon_chord(&z_up, [0.0, 0.0, 1.0]).unwrap();
        assert_eq!(a[1], b[1]);
        assert!(a[1] < 0.0, "looking down puts the horizon above the view centre");
        assert_eq!(horizon_chord(&y_up, [0.0, 1.0, 0.0]).unwrap(), (a, b));
    }

    #[test]
    fn disabled_indicator_paints_nothing_and_enabled_art_stays_in_its_slot() {
        let ctx = egui::Context::default();
        let slot = Rect::from_min_size(pos2(20.0, 40.0), vec2(92.0, 96.0));
        let input = || egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(320.0, 220.0))), ..Default::default() };
        let draw = |choice| ctx.run_ui(input(), |ui| render(ui, slot, &Camera::default(), choice));
        let baseline = draw(Indicator::None).shapes;
        for choice in [Indicator::Axes, Indicator::Gyroscope, Indicator::Horizon, Indicator::Mecha, Indicator::RightHand] {
            let frame = draw(choice);
            let art = &frame.shapes[baseline.len()..];
            assert!(!art.is_empty(), "{choice:?} produces visible art");
            assert!(art.iter().all(|shape| slot.contains_rect(shape.clip_rect)), "{choice:?} art is clipped to the reserved slot");
        }
    }

    #[test]
    fn right_hand_preserves_the_world_axis_mnemonic() {
        let [("X", x), ("Y", y), ("Z", z)] = FINGERS else { panic!("fingers must be labelled X, Y, Z") };
        assert_eq!([x[1] * y[2] - x[2] * y[1], x[2] * y[0] - x[0] * y[2], x[0] * y[1] - x[1] * y[0]], z);
    }
}
