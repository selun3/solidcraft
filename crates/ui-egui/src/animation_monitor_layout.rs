//! Pure, bounded presentation geometry. No camera, solver or export state.
pub(super) fn monitor_width(width: f32, gap: f32, fraction: f32, maximized: bool) -> f32 {
    if !width.is_finite() || width <= 0.0 {
        return 0.0;
    }
    let gap = gap.max(0.0);
    // One pane on narrow screens: do not leave an unusable sliver of inspector.
    if maximized || width < 360.0 + gap {
        return width;
    }
    let preferred = if fraction.is_finite() { fraction } else { 0.62 };
    (width * preferred).clamp(200.0, width - gap - 160.0)
}

pub(super) fn aspect_size(width: f32, height: f32, out_w: u32, out_h: u32) -> (f32, f32) {
    if !(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0) || out_w == 0 || out_h == 0 {
        return (0.0, 0.0);
    }
    let ratio = out_w as f64 / out_h as f64;
    let w = f64::from(width).min(f64::from(height) * ratio);
    (w as f32, (w / ratio) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn small_monitor_reflows_and_restore_preserves_split() {
        assert_eq!(monitor_width(320., 8., 0.62, false), 320.);
        for w in [400., 620., 950.] {
            let docked = monitor_width(w, 8., 0.62, false);
            assert!(docked >= 200. && w - docked - 8. >= 160.);
            assert_eq!(monitor_width(w, 8., 0.62, true), w);
            assert_eq!(monitor_width(w, 8., 0.62, false), docked);
        }
    }
    #[test]
    fn preview_preserves_aspect_without_overflow() {
        for (w, h) in [(640., 120.), (320., 240.), (900., 560.)] {
            for (ow, oh) in [(1920, 1080), (1080, 1920), (800, 500), (1, 1)] {
                let (x, y) = aspect_size(w, h, ow, oh);
                assert!(x <= w + 0.001 && y <= h + 0.001);
                assert!((x / y - ow as f32 / oh as f32).abs() < 0.0001);
            }
        }
        assert_eq!(aspect_size(100., 100., 0, 1), (0., 0.));
    }
}
