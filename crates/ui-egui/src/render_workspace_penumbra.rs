//! Native opt-in Penumbra Studio entry, reusing the normal job and result owner.
use super::{ImageMethod, PathHost, RenderSetup, materials, prepare, studio};
use crate::SolveApp;
use serde_json::{Value, json};
use solidcraft_engine::doc::render_settings::RenderJob;

fn opt_in(flag: &str) -> bool {
    std::env::var_os(flag).as_deref() == Some(std::ffi::OsStr::new("1"))
}

pub(super) fn enabled() -> bool {
    opt_in("SOLIDCRAFT_EXPERIMENTAL_PENUMBRA")
}

pub(super) fn make_host() -> Result<solidcraft_engine::render::job::ImageHost, String> {
    let host = if opt_in("SOLIDCRAFT_EXPERIMENTAL_PENUMBRA_TILED_FINAL") {
        solidcraft_gpu::wavefront::desktop_tiled_final_host()
    } else {
        solidcraft_gpu::wavefront::automatic_host()
    };
    host.map_err(|e| e.to_string())
}

fn request(app: &SolveApp, manual: bool) -> Result<Value, String> {
    let v = &app.render_workspace.view;
    // With no manual overrides, a clean saved GPU shot is authoritative for
    // camera, lighting, bindings and job options. Other launches retain the
    // existing transient draft path rather than silently discarding edits.
    if !manual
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

// Keep the initial provenance across autosaves, never across documents or
// shot-name changes. Only known cross-executor data is allowed to differ.
pub(super) fn eligible_new_shot(app: &SolveApp) -> bool {
    let v = &app.render_workspace.view;
    if app.preferences.render_legacy_image_defaults || v.explicit_image_method || super::setups::has_runtime_inputs(app) {
        return false;
    }
    let Some((name, baseline)) = &v.automatic_shot else { return false };
    if name != &v.name {
        return false;
    }
    let Ok(mut draft) = super::setups::draft(app) else { return false };
    (draft.camera, draft.width, draft.height) = (baseline.camera, baseline.width, baseline.height);
    if let (Some(RenderJob::CpuRaytrace { options, .. }), Some(RenderJob::CpuRaytrace { options: initial, .. })) = (&mut draft.job, &baseline.job)
        && options.progressive.is_some()
        && initial.progressive.is_some()
    {
        // CPU memory tiers and progressive budgets are validated at authoring.
        // On Penumbra, the selected sample count and seed are used directly.
        (options.progressive, options.budget) = (initial.progressive, initial.budget);
    }
    &draft == baseline.as_ref()
}

pub(in crate::render_workspace) fn can_keep_native_environment(app: &SolveApp, id: &Value) -> bool {
    matches!(id.as_str(), Some("NATIVE-STUDIO-001" | "NATIVE-STUDIO-005" | "NATIVE-STUDIO-006" | "NATIVE-STUDIO-017")) && eligible_new_shot(app)
}

pub(in crate::render_workspace) fn remember_native_environment(app: &mut SolveApp) {
    // All four recipes have an embedded HDR and only a passive ground, with
    // no direct emitters. This path is called only after their typed reviewed
    // transaction succeeds; a generic settings write does not renew the proof.
    if let Ok(setup) = super::setups::draft(app)
        && let Some(RenderJob::CpuRaytrace { options, .. }) = &setup.job
        && options.hdr.is_some()
        && options.sun.is_none()
        && options.sky.is_none()
        && options.environment.is_none()
        && options.preset.is_none()
        && options.lights.as_ref().is_some_and(Vec::is_empty)
        && options.punctual_lights.as_ref().is_some_and(Vec::is_empty)
        && options.area_lights.as_ref().is_some_and(Vec::is_empty)
    {
        let v = &mut app.render_workspace.view;
        v.automatic_shot = Some((v.name.clone(), Box::new(setup)));
    }
}

fn request_for_automatic_shot(app: &SolveApp) -> Result<Value, String> {
    let mut params = request(app, true)?;
    if let Some(RenderJob::CpuRaytrace { options, .. }) = super::setups::draft(app)?.job {
        if let Some(progressive) = options.progressive {
            params["samples"] = json!(progressive.samples_per_pixel);
            params["seed"] = json!(progressive.seed);
        }
        if let Some(hdr) = options.hdr {
            if app.session.doc.render.resources.get(&hdr.resource).is_none() {
                return Err(tr!(app, "render.hdr_resource_missing").to_string());
            }
            params["environment"] = json!({
                "kind":"embedded_hdr", "resource":hdr.resource,
                "rotation_rad":hdr.rotation_rad, "intensity":hdr.intensity,
                "assume_linear_srgb":false,
            });
            // The CPU recipe explicitly disables built-in lights. Do not
            // replace its empty emitter list with Penumbra's default studio.
            params["lighting"] = json!(solidcraft_engine::render::job::StudioLighting { environment: [0.0; 3], ..Default::default() });
        }
    }
    Ok(params)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DefaultRoute {
    Preparing,
    Penumbra,
    Unavailable,
}

// A persisted GPU job already declares its renderer. Preserve the full image
// request (including the current camera and runtime bindings), and prepare
// the same native host that will actually execute it.
fn saved_gpu(app: &SolveApp) -> bool {
    let v = &app.render_workspace.view;
    !app.preferences.render_legacy_image_defaults
        && !v.explicit_image_method
        && !v.explicit_penumbra
        && v.clean_persisted
        && v.clean_name == v.name
        && v.method == ImageMethod::GpuRaytrace
        && app.session.doc.render.setups.get(&v.name).is_some_and(|s| matches!(s.job, Some(RenderJob::GpuPath { .. })))
}

fn default_route(app: &SolveApp) -> Option<DefaultRoute> {
    if !prepare::enabled(app) || !(saved_gpu(app) || eligible_new_shot(app)) {
        return None;
    }
    Some(match &app.render_workspace.penumbra_host {
        // Headless and software-window configurations do not provision a native
        // adapter. Honour the desktop's existing previous-driver-crash guard.
        PathHost::NotStarted
            if app.render_workspace.setup_key.is_none() || app.render_workspace.setup_crashed() || setup_crashed(&app.render_workspace) =>
        {
            DefaultRoute::Unavailable
        }
        PathHost::NotStarted | PathHost::Preparing(..) => DefaultRoute::Preparing,
        PathHost::Ready(host)
            if host.is_available()
                && host.descriptor().is_ok_and(|descriptor| {
                    descriptor.availability == solidcraft_engine::render::Availability::Available
                        && descriptor.profiles.iter().any(|profile| profile.features.contains(&solidcraft_engine::render::RenderFeature::Progressive))
                }) =>
        {
            DefaultRoute::Penumbra
        }
        PathHost::Ready(_) | PathHost::Failed(_) => DefaultRoute::Unavailable,
    })
}

pub(super) fn selected(app: &SolveApp) -> bool {
    app.render_workspace.view.explicit_penumbra || matches!(default_route(app), Some(DefaultRoute::Penumbra))
}

// Use the same capability test for the inspector and an explicit launch.
// The viewport adapter is independent of the final render device.
pub(super) fn inspector_route(app: &SolveApp) -> Option<DefaultRoute> {
    if !app.render_workspace.view.explicit_penumbra {
        return default_route(app);
    }
    Some(match &app.render_workspace.penumbra_host {
        PathHost::NotStarted if setup_crashed(&app.render_workspace) || app.render_workspace.setup_crashed() => DefaultRoute::Unavailable,
        PathHost::NotStarted | PathHost::Preparing(..) => DefaultRoute::Preparing,
        PathHost::Ready(host)
            if host.is_available() && host.descriptor().is_ok_and(|d| d.availability == solidcraft_engine::render::Availability::Available) =>
        {
            DefaultRoute::Penumbra
        }
        _ => DefaultRoute::Unavailable,
    })
}

pub(super) fn selected_request(app: &SolveApp) -> Option<Result<Value, String>> {
    let v = &app.render_workspace.view;
    if !v.explicit_penumbra {
        return None;
    }
    Some(match inspector_route(app)? {
        DefaultRoute::Preparing => Err(tr!(app, "render.gpu_path_preparing").to_string()),
        DefaultRoute::Penumbra => {
            if app.session.model.is_stale() {
                Err(tr!(app, "render.image_scene_stale").to_string())
            } else if eligible_new_shot(app) {
                request_for_automatic_shot(app)
            } else if v.method == ImageMethod::CpuRaytrace {
                // Refuse rather than dropping a CPU-only authored option.
                Err(tr!(app, "render.workflow_penumbra_cpu_shot").to_string())
            } else {
                request(app, true)
            }
        }
        DefaultRoute::Unavailable => Err(unavailable_reason(app)),
    })
}

pub(super) fn automatic_request(app: &SolveApp) -> Option<Result<Value, String>> {
    match default_route(app)? {
        DefaultRoute::Preparing => Some(Err(tr!(app, "render.gpu_path_preparing").to_string())),
        DefaultRoute::Penumbra => Some(if app.session.model.is_stale() {
            Err(tr!(app, "render.image_scene_stale").to_string())
        } else if saved_gpu(app) {
            super::execution_request(app)
        } else {
            // Method and saved settings are untouched. Only this bounded
            // request chooses Penumbra; preparation still owns scene admission.
            request_for_automatic_shot(app)
        }),
        // None delegates to the legacy shot builder. Once Penumbra owns
        // a request, every unavailable state must remain an explicit error.
        DefaultRoute::Unavailable => Some(Err(unavailable_reason(app))),
    }
}

pub(super) fn unavailable_reason(app: &SolveApp) -> String {
    if setup_crashed(&app.render_workspace) || app.render_workspace.setup_crashed() {
        return tr!(app, "render.gpu_path_crashed").to_string();
    }
    match &app.render_workspace.penumbra_host {
        PathHost::Failed(error) => format!("{}: {error}", tr!(app, "render.gpu_path_failed")),
        _ => tr!(app, "render.gpu_unavailable").to_string(),
    }
}

pub(super) fn automatic_label(app: &SolveApp) -> Option<String> {
    Some(match default_route(app)? {
        DefaultRoute::Preparing => tr!(app, "render.penumbra.auto_preparing").to_string(),
        DefaultRoute::Penumbra => tr!(app, "render.penumbra.auto_ready").to_string(),
        DefaultRoute::Unavailable => unavailable_reason(app),
    })
}

// Host initialization can terminate the process before Rust can return an error.
pub(super) fn setup_marker_path(path: &std::path::Path) -> Option<std::path::PathBuf> {
    let name = path.file_name()?.to_str()?;
    Some(path.with_file_name(format!("penumbra-{name}")))
}

fn marker(state: &super::State) -> Option<std::path::PathBuf> {
    state.setup_marker.as_deref().and_then(setup_marker_path)
}

fn setup_crashed(state: &super::State) -> bool {
    state.penumbra_crashed_setup.is_some() && state.penumbra_crashed_setup == state.setup_key
}

fn clear_setup(state: &super::State) {
    if let Some(path) = marker(state)
        && let Err(e) = std::fs::remove_file(&path)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!("could not remove {}: {e}", path.display());
    }
}

fn start_setup(state: &mut super::State, create: impl FnOnce() -> Result<solidcraft_engine::render::job::ImageHost, String> + Send + 'static) {
    if !matches!(state.penumbra_host, PathHost::NotStarted) {
        return;
    }
    if let (Some(path), Some(key)) = (marker(state), &state.setup_key) {
        super::write_marker(&path, key);
    }
    state.penumbra_crashed_setup = None;
    state.penumbra_host.start(create);
    if !matches!(state.penumbra_host, PathHost::Preparing(..)) {
        clear_setup(state);
    }
}

fn poll_setup(state: &mut super::State) {
    let preparing = matches!(state.penumbra_host, PathHost::Preparing(..));
    let _ = state.penumbra_host.poll();
    if preparing && !matches!(state.penumbra_host, PathHost::Preparing(..)) {
        clear_setup(state);
    }
}

pub(super) fn close_setup(state: &super::State) {
    if matches!(state.penumbra_host, PathHost::Preparing(..)) {
        clear_setup(state);
    }
}

fn passive_explicit_setup(state: &super::State) -> bool {
    state.view.explicit_penumbra
        && matches!(state.penumbra_host, PathHost::NotStarted)
        && state.setup_key.is_some()
        && !state.setup_crashed()
        && !setup_crashed(state)
}

pub(super) fn offer_setup_retry(app: &SolveApp) -> bool {
    super::active(app)
        && prepare::enabled(app)
        && app.render_workspace.view.explicit_penumbra
        && matches!(app.render_workspace.penumbra_host, PathHost::NotStarted)
        && setup_crashed(&app.render_workspace)
}

pub(super) fn retry_setup(app: &mut SolveApp) {
    if offer_setup_retry(app) {
        start_setup(&mut app.render_workspace, make_host);
    }
}

pub(super) fn sync(app: &mut SolveApp) {
    if super::active(app)
        && prepare::enabled(app)
        && (matches!(default_route(app), Some(DefaultRoute::Preparing)) || passive_explicit_setup(&app.render_workspace))
    {
        start_setup(&mut app.render_workspace, make_host);
    }
    poll_setup(&mut app.render_workspace);
    let host = &mut app.render_workspace.penumbra_host;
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
    if app.render_workspace.setup_crashed() || setup_crashed(&app.render_workspace) {
        return Err("render.gpu_path_crashed");
    }
    // Export and Render share one host and the same crash-recovery marker.
    start_setup(&mut app.render_workspace, create);
    match &app.render_workspace.penumbra_host {
        // A live worker can outlast its device. The descriptor checks both
        // and keeps a retired host out of the video session without a restart.
        PathHost::Ready(host)
            if host.descriptor().is_ok_and(|d| {
                d.id.as_str() == solidcraft_engine::render::EXPERIMENTAL_WAVEFRONT_V2_ID
                    && d.availability == solidcraft_engine::render::Availability::Available
            }) =>
        {
            Ok(host.clone())
        }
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

    fn fixture() -> Harness {
        let mut h = Harness::new();
        h.app.session.set_render_job_host(Some(job::CpuHost::for_platform().unwrap())).unwrap();
        h.app.run("solid.box", json!({"length":20,"width":15,"height":10,"body_name":"Subject"})).unwrap();
        super::super::enter(&mut h.app, true).unwrap();
        super::super::setups::load(&mut h.app);
        h.app.apply_off_thread = Some(Duration::ZERO);
        h
    }

    #[test]
    fn automatic_startup_guard_is_independent_and_survives_document_switches() {
        let mut h = fixture();
        let legacy = h.dir.join(super::super::SETUP_MARKER);
        let guard = setup_marker_path(&legacy).unwrap();
        super::super::write_marker(&guard, "Test GPU");
        h.app.render_workspace.setup_key = Some("Test GPU".into());
        h.app.render_workspace.watch_setup(Some(legacy.clone()));
        assert!(setup_crashed(&h.app.render_workspace));
        assert!(matches!(default_route(&h.app), Some(DefaultRoute::Unavailable)));
        assert_eq!(super::super::single_image_params(&h.app).unwrap_err(), h.app.tr_by_id("render.gpu_path_crashed"));
        super::super::reset_document(&mut h.app);
        assert!(setup_crashed(&h.app.render_workspace));
        super::super::write_marker(&legacy, "Other GPU");
        // A persisted method choice or repaint is not consent to retry.
        h.app.render_workspace.view.explicit_penumbra = true;
        assert!(!passive_explicit_setup(&h.app.render_workspace));
        assert!(!offer_setup_retry(&h.app), "a document reset returns to Design");
        h.app.ui.tab = "RENDER".into();
        assert!(offer_setup_retry(&h.app));
        assert_eq!(selected_request(&h.app).unwrap().unwrap_err(), h.app.tr_by_id("render.gpu_path_crashed"));
        // A deliberate retry may start Penumbra without clearing the legacy marker.
        start_setup(&mut h.app.render_workspace, || Err("test device refusal".into()));
        assert!(!setup_crashed(&h.app.render_workspace));
        assert_eq!(super::super::marker_adapter(&guard).as_deref(), Some("Test GPU"));
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while matches!(h.app.render_workspace.penumbra_host, PathHost::Preparing(..)) {
            assert!(std::time::Instant::now() < deadline, "test worker did not finish");
            std::thread::yield_now();
            poll_setup(&mut h.app.render_workspace);
        }
        assert!(matches!(h.app.render_workspace.penumbra_host, PathHost::Failed(_)));
        assert!(!guard.exists());
        assert_eq!(super::super::marker_adapter(&legacy).as_deref(), Some("Other GPU"));
    }

    #[test]
    fn scene_status_uses_the_render_device_and_keeps_real_failures() {
        fn contains(shape: &egui::Shape, text: &str) -> bool {
            match shape {
                egui::Shape::Text(s) => s.galley.text().contains(text),
                egui::Shape::Vec(shapes) => shapes.iter().any(|s| contains(s, text)),
                _ => false,
            }
        }
        let mut h = fixture();
        h.call("ui.resize", json!({"width":1400,"height":920}));
        h.app.run("view.render_select", json!({"kind":"nothing"})).unwrap();
        h.app.render_workspace.path_host = PathHost::Failed("viewport-only".into());
        for explicit in [false, true] {
            h.app.render_workspace.view.explicit_penumbra = explicit;
            h.app.render_workspace.penumbra_host = PathHost::Failed("final-only".into());
            h.frames(3);
            assert!(h.shapes.iter().any(|s| contains(&s.shape, "final-only")));
            assert!(!h.shapes.iter().any(|s| contains(&s.shape, "viewport-only")));
            h.app.render_workspace.penumbra_host = PathHost::Ready(job::ImageHost::with_executor(Arc::new(TestHost(true))).unwrap());
            h.frames(3);
            assert!(!h.shapes.iter().any(|s| contains(&s.shape, "viewport-only") || contains(&s.shape, "final-only")));
        }
        assert!(h.app.render_workspace.view.job.is_none());
    }

    #[test]
    fn final_request_summary_follows_automatic_host_and_not_cpu_editing_status() {
        let mut h = fixture();
        h.app.render_workspace.penumbra_host = PathHost::Failed("device unavailable".into());
        let summary = || super::super::inspector::final_request_summary(&h.app, &super::super::single_image_params(&h.app));
        assert!(summary().contains("device unavailable"));
        assert!(!summary().contains("spp"));
        h.app.render_workspace.penumbra_host = PathHost::Ready(job::ImageHost::with_executor(Arc::new(TestHost(true))).unwrap());
        h.app.cam.fov = 0.6;
        let params = super::super::single_image_params(&h.app).unwrap();
        let samples = params["samples"].as_u64().unwrap();
        let summary = super::super::inspector::final_request_summary(&h.app, &Ok(params));
        assert!(summary.contains("Penumbra") && summary.contains(&format!("{samples} spp")), "{summary}");
        assert!(summary.contains("34.4°"), "{summary}");
        assert!(h.app.render_workspace.view.job.is_none());
    }

    #[test]
    fn new_shot_auto_checks_capability_and_keeps_source_unchanged() {
        let mut h = fixture();
        let method = h.app.render_workspace.view.method;
        let before = h.app.session.doc.clone();
        let history = (h.app.session.revision, h.app.session.undo.len());
        assert!(super::super::single_image_params(&h.app).is_err(), "missing device must not launch the CPU renderer");
        h.app.render_workspace.setup_key = Some("Test GPU".into());
        assert!(super::super::single_image_params(&h.app).is_err(), "wait while host capability is unknown");
        h.app.render_workspace.penumbra_host = PathHost::Ready(job::ImageHost::with_executor(Arc::new(TestHost(false))).unwrap());
        // A CPU host can still edit the draft, but neither execution path may fall back to it.
        h.app.render_workspace.path_host = PathHost::NotStarted;
        assert!(super::super::image_host(&h.app, method).is_ok(), "the authored method has an available host");
        let draft = super::super::image_request(&h.app).unwrap();
        assert!(draft.get("experimental_executor").is_none());
        assert_eq!(super::super::image_params(&h.app).unwrap_err(), h.app.tr_by_id("render.gpu_path_not_started"));
        assert!(super::super::single_image_params(&h.app).is_err());
        h.app.render_workspace.penumbra_host = PathHost::Failed("device unavailable".into());
        assert!(super::super::single_image_params(&h.app).unwrap_err().contains("device unavailable"));

        h.app.render_workspace.penumbra_host = PathHost::Ready(job::ImageHost::with_executor(Arc::new(TestHost(true))).unwrap());
        h.app.cam.yaw += 0.25;
        let automatic = super::super::single_image_params(&h.app).unwrap();
        assert_eq!(automatic["experimental_executor"], "wavefront_v2");
        assert_eq!(automatic["settings"]["camera"], json!(h.app.cam));
        assert_eq!(automatic["settings"]["width"], h.app.render_workspace.view.draft.width);
        assert!(h.app.render_workspace.view.job.is_none());
        assert!(Arc::ptr_eq(&before, &h.app.session.doc));
        assert_eq!(history, (h.app.session.revision, h.app.session.undo.len()));
        assert_eq!(h.app.render_workspace.view.method, method);
    }

    #[test]
    fn ordinary_quality_resolution_and_studio_choices_keep_the_new_shot_on_penumbra() {
        let mut h = fixture();
        // An isolated UI crate build may omit the native CPU raytrace feature.
        // In that configuration the real initial route must stay Raster; the
        // CPU quality recipe is exercised by the desktop-feature test run.
        if super::super::image_host(&h.app, ImageMethod::CpuRaytrace).is_err() {
            assert_eq!(h.app.render_workspace.view.method, ImageMethod::Raster);
            return;
        }
        assert_eq!(h.app.render_workspace.view.method, ImageMethod::CpuRaytrace);
        h.app.render_workspace.penumbra_host = PathHost::Ready(job::ImageHost::with_executor(Arc::new(TestHost(true))).unwrap());
        for (id, spp) in [("Q-001", 16), ("Q-002", 32), ("Q-003", 64)] {
            let mut plan = h
                .app
                .run(
                    "render.quality.prepare",
                    json!({
                        "id": id, "variant": "cpu_progressive_png", "acknowledge_omissions": true,
                        "cpu":{"minimum_budget":h.app.render_workspace.view.raytrace.budget,"adaptive":h.app.render_workspace.view.studio.adaptive},
                    }),
                )
                .unwrap();
            plan["settings"]["width"] = json!(800);
            plan["settings"]["height"] = json!(480);
            super::super::inspector::apply_quality_transaction(&mut h.app, &plan).unwrap();
            let params = super::super::single_image_params(&h.app).unwrap();
            assert_eq!(params["experimental_executor"], "wavefront_v2");
            assert_eq!(params["settings"]["width"], 800);
            assert_eq!(params["settings"]["height"], 480);
            assert_eq!(params["samples"], spp);
            assert_eq!(params["seed"], 21026);
        }

        for id in ["NATIVE-STUDIO-001", "NATIVE-STUDIO-005", "NATIVE-STUDIO-006", "NATIVE-STUDIO-017"] {
            let set = super::super::setups::snapshot(&h.app).unwrap();
            let name = h.app.render_workspace.view.name.clone();
            assert!(can_keep_native_environment(&h.app, &json!(id)));
            h.app
                .run(
                    "render.preset.apply",
                    json!({
                        "id":id,"name":name,"set":set,"expected_revision":h.app.session.revision,
                        "replace_lighting_and_environment":true,"replace_stage":true
                    }),
                )
                .unwrap();
            super::super::setups::load(&mut h.app);
            remember_native_environment(&mut h.app);
            let params = super::super::single_image_params(&h.app).unwrap();
            let setup = super::super::setups::snapshot(&h.app).unwrap();
            let Some(RenderJob::CpuRaytrace { options, .. }) = &setup.job else { panic!("saved fallback must still be a CPU shot") };
            let hdr = options.hdr.unwrap();
            assert_eq!(params["experimental_executor"], "wavefront_v2");
            assert_eq!(params["environment"]["resource"], json!(hdr.resource));
            assert_eq!(params["environment"]["rotation_rad"], json!(hdr.rotation_rad));
            assert_eq!(params["environment"]["intensity"], json!(hdr.intensity));
            assert_eq!(params["settings"]["stage"], json!(setup.stage));
            assert_eq!(params["settings"]["exposure_ev"], json!(setup.exposure_ev));
            assert_eq!(params["samples"], 64);
            assert_eq!((setup.width, setup.height), (800, 480));
        }
    }

    #[test]
    fn shadow_catcher_survives_load_transient_capture_and_unchanged_save() {
        let mut h = fixture();
        let name = "Receiver";
        let camera = h.app.cam;
        let panel = json!({"center_mm":[0.0,0.0,-2.0],"half_extent_mm":[50.0,40.0],"opacity":0.375});
        h.app
            .run(
                "render.settings.set",
                json!({"name":name,"set":{"camera":camera,"width":640,"height":400,"mode":"final",
            "job":{"method":"gpu_path","transparent_background":true,"options":{"shadow_catcher":panel}}}}),
            )
            .unwrap();
        h.app.render_workspace.view.name = name.into();
        let saved = h.app.session.doc.render.setups[name].clone();
        super::super::setups::load(&mut h.app);
        assert_eq!(request(&h.app, true).unwrap()["shadow_catcher"], panel);
        assert_eq!(super::super::setups::snapshot(&h.app).unwrap(), saved);
        super::super::setups::save(&mut h.app).unwrap();
        assert_eq!(h.app.session.doc.render.setups[name], saved);
        super::super::setups::load(&mut h.app);
        assert_eq!(request(&h.app, true).unwrap()["shadow_catcher"], panel);
    }

    #[test]
    fn saved_gpu_routes_through_penumbra_without_rewriting_the_shot() {
        let mut h = fixture();
        let name = "Saved GPU";
        let camera = h.app.cam;
        h.app.run("render.settings.set", json!({"name":name,"set":{"camera":camera,"width":640,"height":400,
            "job":{"method":"gpu_path","options":{"samples":12,"seed":123,"max_depth":8,"linear_exr":false}}}})).unwrap();
        h.app.render_workspace.view.name = name.into();
        super::super::setups::load(&mut h.app);
        let doc = h.app.session.doc.clone();
        h.app.render_workspace.path_host = PathHost::Failed("wrong adapter".into());
        h.app.render_workspace.penumbra_host = PathHost::Ready(job::ImageHost::with_executor(Arc::new(TestHost(true))).unwrap());
        assert!(saved_gpu(&h.app));
        h.app.cam.yaw += 0.1;
        let params = super::super::single_image_params(&h.app).unwrap();
        assert_eq!(params["experimental_executor"], "wavefront_v2");
        assert_eq!(params["settings"]["camera"], json!(h.app.cam));
        assert_eq!(params["settings"]["job"]["options"]["samples"], 12);
        assert_ne!(params["settings"]["job"]["options"]["linear_exr"], true);
        h.app.render_workspace.penumbra_host = PathHost::Failed("device unavailable".into());
        assert!(automatic_request(&h.app).unwrap().unwrap_err().contains("device unavailable"));
        h.app.preferences.render_legacy_image_defaults = true;
        assert!(automatic_request(&h.app).is_none());
        assert!(Arc::ptr_eq(&doc, &h.app.session.doc));
    }

    #[test]
    fn saved_explicit_edited_and_compatibility_shots_do_not_auto_route() {
        for case in 0..4 {
            let mut h = fixture();
            assert!(eligible_new_shot(&h.app));
            match case {
                0 => {
                    super::super::setups::save(&mut h.app).unwrap();
                    // A fresh document view has no transient opening provenance.
                    h.app.render_workspace.view.automatic_shot = None;
                    super::super::setups::load(&mut h.app);
                }
                1 => {
                    let same_method = h.app.render_workspace.view.method;
                    super::super::select_image_method(&mut h.app, same_method);
                }
                2 => h.app.render_workspace.view.draft.exposure_ev += 0.25,
                _ => h.app.preferences.render_legacy_image_defaults = true,
            }
            assert!(!eligible_new_shot(&h.app), "case {case}");
            assert!(automatic_request(&h.app).is_none());
        }
    }

    #[test]
    fn cold_video_does_not_restart_a_crashed_penumbra_device() {
        let mut h = Harness::new();
        let legacy = h.dir.join(super::super::SETUP_MARKER);
        let guard = setup_marker_path(&legacy).unwrap();
        super::super::write_marker(&guard, "Test GPU");
        h.app.render_workspace.setup_key = Some("Test GPU".into());
        h.app.render_workspace.watch_setup(Some(legacy));
        assert_eq!(request_video_with(&mut h.app, true, || panic!("video must not restart a crashed host")).err(), Some("render.gpu_path_crashed"));
        assert!(matches!(h.app.render_workspace.penumbra_host, PathHost::NotStarted));
        assert_eq!(super::super::marker_adapter(&guard).as_deref(), Some("Test GPU"));
    }

    #[derive(Default)]
    struct VideoDevice(std::sync::atomic::AtomicBool);

    impl job::ImageExecutor for VideoDevice {
        fn descriptor(&self) -> job::Result<ExecutorDescriptor> {
            let mut descriptor = job::ImageExecutor::descriptor(&TestHost(true))?;
            descriptor.id = ExecutorId::new(solidcraft_engine::render::EXPERIMENTAL_WAVEFRONT_V2_ID).unwrap();
            if self.0.load(std::sync::atomic::Ordering::Acquire) {
                descriptor.availability = solidcraft_engine::render::Availability::Unavailable { reason: "device retired".into() };
            }
            Ok(descriptor)
        }

        fn admit(&self, _: &ProductScene, _: &job::ImageRequest, _: job::JobOptions) -> job::Result<job::Admission> {
            panic!("checking availability must not admit a job")
        }

        fn begin(&self, _: ProductScene, _: job::ImageRequest, _: job::JobOptions, _: job::CancelToken) -> job::Result<Box<dyn job::ImageWork>> {
            panic!("checking availability must not submit a job")
        }
    }

    #[test]
    fn video_rejects_a_retired_device_without_restarting_its_live_worker() {
        let mut h = Harness::new();
        let device = Arc::new(VideoDevice::default());
        let host = job::ImageHost::with_executor(device.clone()).unwrap();
        h.app.render_workspace.penumbra_host = PathHost::Ready(host.clone());
        let never = || panic!("a registered host must not be reopened");
        assert!(request_video_with(&mut h.app, true, never).unwrap().same_host(&host));
        device.0.store(true, std::sync::atomic::Ordering::Release);
        assert!(host.is_available());
        for _ in 0..2 {
            assert_eq!(request_video_with(&mut h.app, true, never).err(), Some("render.gpu_unavailable"));
        }
        assert!(matches!(&h.app.render_workspace.penumbra_host, PathHost::Ready(current) if current.same_host(&host)));
        assert_eq!(host.admitted_bytes(), 0);
    }

    #[test]
    fn video_rejects_an_unrelated_ready_executor() {
        let mut h = Harness::new();
        h.app.render_workspace.penumbra_host = PathHost::Ready(job::ImageHost::with_executor(Arc::new(TestHost(true))).unwrap());
        assert_eq!(request_video_with(&mut h.app, true, || panic!("unexpected setup")).err(), Some("render.gpu_unavailable"));
    }

    #[test]
    fn first_video_request_starts_the_shared_host_and_reuses_it_after_warmup() {
        let mut h = Harness::new();
        assert!(!super::super::active(&h.app));
        let never = || panic!("disabled or already-started host cannot open a device");
        assert_eq!(request_video_with(&mut h.app, false, never).err(), Some("render.gpu_unavailable"));
        let (release, blocked) = std::sync::mpsc::channel();
        let host = job::ImageHost::with_executor(Arc::new(VideoDevice::default())).unwrap();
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
