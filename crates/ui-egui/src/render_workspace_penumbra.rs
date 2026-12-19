//! Native opt-in Penumbra Studio entry, reusing the normal job and result owner.
use super::{ImageMethod, PathHost, RenderSetup, materials, prepare, ribbon, studio};
use crate::SolveApp;
use serde_json::{Value, json};
use solidcraft_engine::render_preparation::Kind;

fn opt_in(flag: &str) -> bool {
    std::env::var_os(flag).as_deref() == Some(std::ffi::OsStr::new("1"))
}

pub(super) fn enabled() -> bool {
    opt_in("SOLIDCRAFT_EXPERIMENTAL_PENUMBRA")
}

pub(super) fn make_host() -> Result<solidcraft_engine::render::job::ImageHost, String> {
    let host = if opt_in("SOLIDCRAFT_EXPERIMENTAL_PENUMBRA_TILED_FINAL") {
        solidcraft_gpu::wavefront::tiled_final_host()
    } else {
        solidcraft_gpu::wavefront::automatic_host()
    };
    host.map_err(|e| e.to_string())
}

fn ready(app: &SolveApp) -> bool {
    prepare::enabled(app)
        && !ribbon::busy(app)
        && !app.file_load_holds()
        && app.file_picker.is_none()
        && !super::inspector::confirmation_open(app)
        && !app.session.model.is_stale()
        && app.render_workspace.view.method == ImageMethod::GpuRaytrace
        && matches!(&app.render_workspace.penumbra_host, PathHost::Ready(host) if host.is_available())
}

fn request(app: &SolveApp, manual: bool) -> Result<Value, String> {
    let v = &app.render_workspace.view;
    // With no manual overrides, a clean saved GPU shot is authoritative for
    // camera, lighting, bindings and job options. Other launches retain the
    // existing transient draft path rather than silently discarding edits.
    use solidcraft_engine::doc::render_settings::RenderJob;
    if std::env::var_os("SOLIDCRAFT_EXPERIMENTAL_PENUMBRA_SAVED_SHOT").as_deref() == Some(std::ffi::OsStr::new("1"))
        && !manual
        && !v.dirty
        && v.clean_persisted
        && app.session.doc.render.setups.get(&v.name).is_some_and(|s| matches!(s.job, Some(RenderJob::GpuPath { .. })))
    {
        return Ok(json!({"setup":v.name,"experimental_executor":"wavefront_v2"}));
    }
    // Keep saved/open shape, camera, bindings and feature intent; make only
    // this launch explicit. The host is the authority on unsupported effects.
    let mut setup = RenderSetup { camera: app.cam, job: None, ..v.draft.clone() };
    materials::overlay_coats(app, &mut setup)?;
    let mut request = json!({
        "settings":setup, "transparent_background":v.transparent, "progressive":true,
        "experimental_executor":"wavefront_v2","samples":if manual {v.samples} else {144},
        "max_depth":if manual {v.max_depth} else {8}, "seed":v.seed
    });
    studio::params(app, &mut request)?;
    materials::params(app, &mut request)?;
    // Always retain a scene-linear master in this opt-in path only.
    request["linear_exr"] = json!(true);
    Ok(request)
}

pub(super) fn controls(app: &mut SolveApp, ui: &mut egui::Ui) {
    if !enabled() || !prepare::enabled(app) {
        return;
    }
    use crate::ui_kit;
    let label = tr!(app, "render.penumbra.title");
    ui_kit::section(ui, "penumbra_experimental", label, false, |ui| {
        ui.small(tr!(app, "render.penumbra.help"));
        if app.render_workspace.view.method != ImageMethod::GpuRaytrace {
            ui.small(tr!(app, "render.penumbra.method"));
            return;
        }
        match &app.render_workspace.penumbra_host {
            PathHost::NotStarted => {
                if ui_kit::button(ui, tr!(app, "render.penumbra.start_device"), ui_kit::Button::Normal).clicked() {
                    app.render_workspace.penumbra_host.start(make_host);
                    ui.ctx().request_repaint();
                }
                return;
            }
            PathHost::Preparing(..) => {
                ui.small(tr!(app, "render.gpu_path_preparing"));
                return;
            }
            PathHost::Failed(error) => {
                ui.small(error.as_str());
                return;
            }
            PathHost::Ready(host) if !host.is_available() => {
                ui.small(tr!(app, "render.gpu_unavailable"));
                return;
            }
            PathHost::Ready(_) => {}
        }
        let manual = app.render_workspace.penumbra_manual;
        let mut next = manual;
        let manual_label = tr!(app, "render.penumbra.manual");
        ui_kit::checkbox(ui, manual_label, &mut next);
        app.render_workspace.penumbra_manual = next;
        let enabled = ready(app);
        let check = ui_kit::button(ui, tr!(app, "cmd.render_preflight"), ui_kit::Button::Enabled(enabled)).clicked();
        let start = ui_kit::button(ui, tr!(app, "render.penumbra.render"), ui_kit::Button::Enabled(enabled)).clicked();
        let result = if check {
            request(app, next).and_then(|params| prepare::begin_ui(app, Kind::Check, params))
        } else if start {
            request(app, next).and_then(|params| ribbon::submit_explicit_final(app, params))
        } else {
            Ok(())
        };
        if let Err(error) = result {
            app.set_status(error, true);
        }
    });
}

pub(super) fn sync(app: &mut SolveApp) {
    let host = &mut app.render_workspace.penumbra_host;
    let _ = host.poll();
    if let PathHost::Ready(ready) = host {
        use solidcraft_engine::render::job::NativeMemoryPolicy;
        let policy =
            if app.preferences.render_legacy_memory_admission { NativeMemoryPolicy::SoftwarePoolOnly } else { NativeMemoryPolicy::AvailableRam };
        ready.set_native_memory_policy(policy);
        if let Err(error) = app.session.register_render_job_host(ready.clone()) {
            let error = error.to_string();
            *host = PathHost::failed(error.clone());
            app.set_status(error, true);
        }
    }
}

fn request_video_with(
    app: &mut SolveApp,
    enabled: bool,
    create: impl FnOnce() -> Result<super::ImageHost, String> + Send + 'static,
) -> Result<super::ImageHost, &'static str> {
    if !enabled {
        return Err("render.gpu_unavailable");
    }
    if app.render_workspace.setup_crashed() {
        return Err("render.gpu_path_crashed");
    }
    let host = &mut app.render_workspace.penumbra_host;
    // Use the workspace's existing, polled host even when Export is the
    // first feature to need it. start() cannot open a second device.
    host.start(create);
    match host {
        PathHost::Ready(host) if host.is_available() => Ok(host.clone()),
        PathHost::Preparing(..) => Err("render.gpu_path_preparing"),
        _ => Err("render.gpu_unavailable"),
    }
}

pub(super) fn request_video(app: &mut SolveApp) -> Result<super::ImageHost, &'static str> {
    request_video_with(app, enabled(), make_host)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenario::Harness;
    use solidcraft_engine::render::{ExecutorDescriptor, ExecutorId, ProductScene, RenderFeature, job};
    use std::{sync::Arc, time::Duration};

    struct TestHost(bool);
    impl job::ImageExecutor for TestHost {
        fn descriptor(&self) -> job::Result<ExecutorDescriptor> {
            let mut result = job::CpuHost::cooperative().descriptor()?;
            result.id = ExecutorId::new("test-penumbra-default").unwrap();
            for profile in &mut result.profiles {
                profile.features.retain(|f| f != &RenderFeature::Progressive);
                if self.0 {
                    profile.features.push(RenderFeature::Progressive);
                }
            }
            Ok(result)
        }

        fn admit(&self, _: &ProductScene, _: &job::ImageRequest, _: job::JobOptions) -> job::Result<job::Admission> {
            panic!("default policy tests must not open a device")
        }

        fn begin(&self, _: ProductScene, _: job::ImageRequest, _: job::JobOptions, _: job::CancelToken) -> job::Result<Box<dyn job::ImageWork>> {
            panic!("default policy tests must not submit jobs")
        }
    }

    #[test]
    fn first_video_request_starts_the_shared_host_and_reuses_it_after_warmup() {
        let mut h = Harness::new();
        assert!(!super::super::active(&h.app));
        let never = || panic!("disabled or already-started host cannot open a device");
        assert_eq!(request_video_with(&mut h.app, false, never).err(), Some("render.gpu_unavailable"));
        let (release, blocked) = std::sync::mpsc::channel();
        let host = job::ImageHost::with_executor(Arc::new(TestHost(true))).unwrap();
        let expected = host.clone();
        let first = request_video_with(&mut h.app, true, move || {
            blocked.recv().unwrap();
            Ok(host)
        });
        assert_eq!(first.err(), Some("render.gpu_path_preparing"));
        assert_eq!(request_video_with(&mut h.app, true, never).err(), Some("render.gpu_path_preparing"));
        release.send(()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while matches!(h.app.render_workspace.penumbra_host, PathHost::Preparing(..)) {
            assert!(std::time::Instant::now() < deadline, "test worker did not finish");
            super::sync(&mut h.app);
            std::thread::yield_now();
        }
        let ready = request_video_with(&mut h.app, true, never).unwrap();
        assert!(ready.same_host(&expected));
    }
}
