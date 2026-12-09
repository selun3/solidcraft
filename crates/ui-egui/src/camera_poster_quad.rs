//! Camera-poster layout as four ordinary CAD canvases, not four images of one view.
use crate::{SolveApp, documents};
use solidcraft_viewport::{StandardView, ViewSpec};
use solidcraft_views::{CameraLinkMode, MAX_VIEWS, Preset, ViewKind};

const ANGLES: [(StandardView, &str); 4] =
    [(StandardView::Front, "Front"), (StandardView::Right, "Right"), (StandardView::Top, "Top"), (StandardView::Iso, "Iso")];

/// A one-shot action on an ordinary Model view. In particular do not replace a user's existing
/// tiled layout or silently disable linked camera orientations.
pub(crate) fn available(app: &SolveApp) -> bool {
    let views = &app.docs.views;
    views.active().kind == ViewKind::Model
        && views.tiles().is_none()
        && views.layout_view_count() == 1
        && views.len() <= MAX_VIEWS - ANGLES.len()
        && matches!(views.camera_link(), CameraLinkMode::Off | CameraLinkMode::Zoom)
        && crate::sketch_view::active_sketch(app).is_none()
}

/// Use the native 2×2 layout, with native per-view paint slots, picking and navigation. The
/// original view is kept intact as another tab, so selecting it leaves the poster grid.
pub(crate) fn open(app: &mut SolveApp) -> bool {
    if !available(app) {
        return false;
    }

    documents::keep_look(app);
    let mut views = app.docs.views.clone();
    let original = views.active().id;
    let Some(index) = views.views().iter().position(|v| v.id == original) else { return false };
    let mut ids = Vec::with_capacity(ANGLES.len());
    for (offset, (angle, name)) in ANGLES.into_iter().enumerate() {
        let before = views.active().id;
        let id = views.open(ViewKind::Model, None, false);
        if id == before || !views.rename(id, name) {
            return false;
        }
        let mut camera = app.cam;
        camera.set_view(angle);
        camera.fov = 0.0;
        views.set_spec(id, ViewSpec::new(camera));
        views.move_view(views.len() - 1, index + offset);
        ids.push(id);
    }
    if views.set_layout(Preset::Grid) != ANGLES.len() {
        return false;
    }

    documents::change_views(app, |target| *target = views);
    for id in ids {
        documents::with_view_look(app, id, |app| {
            app.ui.perspective = false;
            app.ui.auto_ortho_faces = false;
        });
    }
    documents::keep_look(app);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poster_quad_uses_four_live_native_model_views_and_keeps_the_original_camera() {
        let mut h = crate::scenario::Harness::new();
        let original = h.app.docs.views.active().id;
        h.app.cam.set_view(StandardView::Left);
        h.app.ui.perspective = true;
        h.app.ui.auto_ortho_faces = true;
        assert!(available(&h.app));
        assert!(open(&mut h.app));
        let ids = documents::visible_view_ids(&h.app);
        assert!(crate::view_tiles::shown(&h.app));
        assert_eq!(ids.len(), ANGLES.len());
        assert!(!ids.contains(&original));

        for (id, (angle, name)) in ids.into_iter().zip(ANGLES) {
            let view = h.app.docs.views.get(id).unwrap();
            assert_eq!(view.kind, ViewKind::Model);
            assert_eq!(view.name, name);
            let mut expected = h.app.cam;
            expected.set_view(angle);
            documents::with_view_look(&mut h.app, id, |app| {
                assert_eq!((app.cam.yaw, app.cam.pitch), (expected.yaw, expected.pitch));
                assert_eq!(app.view_fov(), 0.0);
            });
        }
        let before = h.app.docs.views.clone();
        assert!(!open(&mut h.app));
        assert_eq!(h.app.docs.views, before);
        assert!(documents::activate_local_view(&mut h.app, original));
        assert_eq!(h.app.cam.aligned_standard_view(1e-5), Some(StandardView::Left));
    }

    #[test]
    fn poster_quad_does_not_replace_linked_orientation_or_existing_model_views() {
        let mut h = crate::scenario::Harness::new();
        h.app.docs.views.set_camera_link(CameraLinkMode::Orientation);
        assert!(!open(&mut h.app));
        h.app.docs.views.set_camera_link(CameraLinkMode::Off);
        let id = h.app.docs.views.active().id;
        assert!(documents::view_duplicate(&mut h.app, id).is_some());
        assert!(!open(&mut h.app));
    }
}
