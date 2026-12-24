//! Complete headless image-job workflow through the same engine commands as the UI/MCP.
use serde_json::{Value, json};
use solidcraft_engine::{
    Session,
    doc::render_settings::{RenderJob, RenderSetup},
    render::job::{JobId, NativeMemoryPolicy, Phase, ToneMap},
};

/// Only explicit runtime CLI flags are stored here. A typed setup owns these
/// values even when a supplied flag happens to match the saved value.
#[derive(Default)]
struct RuntimeOptions {
    progressive: bool,
    transparent: bool,
    samples: Option<u32>,
    max_depth: Option<u32>,
    seed: Option<u32>,
    lighting: Option<String>,
    tone_map: Option<ToneMap>,
    environment: Option<String>,
}

impl RuntimeOptions {
    fn explicit_flag(&self) -> Option<&'static str> {
        [
            (self.progressive, "--progressive"),
            (self.transparent, "--transparent"),
            (self.samples.is_some(), "--samples"),
            (self.max_depth.is_some(), "--max-depth"),
            (self.seed.is_some(), "--seed"),
            (self.lighting.is_some(), "--lighting"),
            (self.tone_map.is_some(), "--tone-map"),
            (self.environment.is_some(), "--environment"),
        ]
        .into_iter()
        .find_map(|(present, flag)| present.then_some(flag))
    }

    fn request(&self, session: &Session, settings: RenderSetup) -> Result<Value, String> {
        if let Some(job) = &settings.job {
            if let Some(flag) = self.explicit_flag() {
                return Err(format!("{flag} cannot accompany a typed saved render setup; change the saved job options instead"));
            }
            settings.validate().map_err(|e| e.to_string())?;
            session.doc.render.validate_resources(&settings).map_err(|e| e.to_string())?;
            if !matches!(job, RenderJob::GpuPath { .. }) {
                solidcraft_engine::note!(
                    "Requesting Penumbra GPU for a legacy preset. Physical shading and shadows may differ. CPU scheduling is ignored."
                );
            }
            let settings = solidcraft_engine::render_lights::penumbra_setup(settings)?;
            session.doc.render.validate_resources(&settings).map_err(|e| e.to_string())?;
            return Ok(json!({"settings":settings}));
        }
        // A missing method selects Penumbra. Keep --progressive as a compatible
        // spelling, and never write an executor selection back to a document.
        settings.validate().map_err(|e| e.to_string())?;
        let mut params = json!({"settings":settings,"transparent_background":self.transparent,
            "progressive":true,"samples":self.samples,"max_depth":self.max_depth,"seed":self.seed});
        if let Some(path) = &self.lighting {
            let text = solidcraft_engine::io::vfs::read_to_string(path, 65536).map_err(|e| format!("could not read lighting: {e}"))?;
            let lighting: solidcraft_engine::render::job::StudioLighting = serde_json::from_str(&text).map_err(|e| e.to_string())?;
            params["lighting"] = json!(lighting);
        }
        if let Some(tone_map) = self.tone_map {
            params["tone_map"] = json!(tone_map);
        }
        if let Some(path) = &self.environment {
            let text = solidcraft_engine::io::vfs::read_to_string(path, 65536).map_err(|e| format!("could not read environment: {e}"))?;
            params["environment"] = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        }
        Ok(params)
    }
}

pub fn run(args: &[String]) -> Result<(), String> {
    let input = args.first().filter(|p| !p.starts_with('-')).ok_or("render requires an input design or script")?;
    let mut out = None;
    let mut setup = None;
    let mut width = None;
    let mut height = None;
    let mut exposure = None;
    let mut runtime = RuntimeOptions::default();
    let mut memory_policy = NativeMemoryPolicy::AvailableRam;
    let mut desktop_optics = false;
    let mut overwrite = false;
    let mut timeout = 120u64;
    let mut i = 1;
    while let Some(arg) = args.get(i) {
        match arg.as_str() {
            "--progressive" => runtime.progressive = true,
            "--transparent" => runtime.transparent = true,
            "--overwrite" => overwrite = true,
            "--desktop-optics" => desktop_optics = true,
            "--legacy-memory-admission" => memory_policy = NativeMemoryPolicy::SoftwarePoolOnly,
            "--out" | "--setup" | "--width" | "--height" | "--timeout" | "--samples" | "--max-depth" | "--seed" | "--exposure" | "--lighting"
            | "--tone-map" | "--environment" => {
                i += 1;
                let value = args.get(i).ok_or_else(|| format!("missing value for {arg}"))?;
                match arg.as_str() {
                    "--out" => out = Some(value.clone()),
                    "--setup" => setup = Some(value.clone()),
                    "--width" => width = Some(value.parse::<u32>().map_err(|_| "invalid width")?),
                    "--height" => height = Some(value.parse::<u32>().map_err(|_| "invalid height")?),
                    "--samples" => runtime.samples = Some(value.parse::<u32>().map_err(|_| "invalid samples")?),
                    "--max-depth" => runtime.max_depth = Some(value.parse::<u32>().map_err(|_| "invalid depth")?),
                    "--seed" => runtime.seed = Some(value.parse::<u32>().map_err(|_| "invalid seed")?),
                    "--exposure" => exposure = Some(value.parse::<f64>().map_err(|_| "invalid exposure")?),
                    // Defer file reads until a saved job has rejected conflicting controls.
                    "--environment" => runtime.environment = Some(value.clone()),
                    "--lighting" => runtime.lighting = Some(value.clone()),
                    "--tone-map" => {
                        runtime.tone_map = Some(match value.as_str() {
                            "reinhard" => ToneMap::Reinhard,
                            "aces_fitted" => ToneMap::AcesFitted,
                            _ => return Err("tone-map must be reinhard or aces_fitted".into()),
                        })
                    }
                    _ => timeout = value.parse::<u64>().map_err(|_| "invalid timeout")?,
                }
            }
            _ => return Err(format!("unknown render option: {arg}")),
        }
        i += 1;
    }
    if !(1..=3600).contains(&timeout) {
        return Err("render timeout must be 1..3600 seconds".into());
    }
    let out = out.ok_or("render requires --out FILE.png")?;
    let mut session = crate::load(input)?;
    let mut settings = if let Some(name) = setup.as_deref() {
        session.doc.render.setups.get(name).cloned().ok_or("no saved render setup with that name")?
    } else {
        RenderSetup::default()
    };
    if let Some(width) = width {
        settings.width = width;
    }
    if let Some(height) = height {
        settings.height = height;
    }
    if let Some(exposure) = exposure {
        settings.exposure_ev = exposure;
    }
    // Resolve saved intent before opening a GPU or explicitly settling geometry.
    // Width/height/exposure only change this validated inline settings clone.
    let params = runtime.request(&session, settings)?;
    let gpu_host = if desktop_optics {
        solidcraft_engine::note!("Penumbra desktop optics enabled. Ambiguous optical paths may retain finite contributions.");
        solidcraft_gpu::wavefront::desktop_optics_host()
    } else {
        solidcraft_gpu::wavefront::final_host()
    }
    .map_err(|e| e.to_string())?;
    gpu_host.set_native_memory_policy(memory_policy);
    session.register_render_job_host(gpu_host.clone()).map_err(|e| e.to_string())?;
    let rendered = render(&mut session, params, setup.is_none(), &out, overwrite, timeout);
    // The process exits next: a worker still dropping a GPU job, cancelled at the timeout or
    // done, races the driver's exit handlers (a crash on Linux with NVIDIA, #26384).
    if !gpu_host.close(std::time::Duration::from_secs(5)) {
        solidcraft_engine::note!("warning: the GPU render was still stopping as the command ended");
    }
    rendered
}

/// Capture the scene, render it (with a fitted camera when `fit_camera`), and export the image to
/// `out`, waiting at most `timeout` seconds for the job.
fn render(session: &mut Session, mut params: Value, fit_camera: bool, out: &str, overwrite: bool, timeout: u64) -> Result<(), String> {
    session.execute("render.scene", &json!({})).map_err(|e| e.to_string())?;
    if fit_camera {
        let camera = if let Some(camera) = session.camera {
            camera
        } else {
            let mut camera = RenderSetup::default().camera;
            camera
                .fit(&solidcraft_engine::render::view_bounds(&solidcraft_engine::product_scene::extract(session).map_err(|e| e.to_string())?.bounds));
            camera
        };
        params["settings"]["camera"] = json!(camera);
    }
    params["experimental_executor"] = json!("wavefront_v2");
    let preflight = session.execute("render.preflight", &params).map_err(|e| e.to_string())?;
    if preflight["resolved"]["executor"] != solidcraft_gpu::wavefront::EXECUTOR_ID {
        return Err("Penumbra preflight resolved a different executor".into());
    }
    let started = session.execute("render.start", &params).map_err(|e| e.to_string())?;
    let id: JobId = serde_json::from_value(started["job"].clone()).map_err(|e| e.to_string())?;
    let handle = match session.render_job_handle(id) {
        Ok(handle) => handle,
        Err(error) => {
            // A fast preparation failure may already have moved to history.
            let status = session.execute("render.status", &json!({"job":id})).map_err(|_| error.to_string())?;
            return Err(status["error"]["message"].as_str().map_or_else(|| error.to_string(), str::to_owned));
        }
    };
    let status = match handle.wait_timeout(std::time::Duration::from_secs(timeout)) {
        Ok(status) => status,
        Err(e) => {
            let _ = session.execute("render.cancel", &json!({"job":id}));
            return Err(e.to_string());
        }
    };
    if status.progress.phase != Phase::Completed {
        return Err(status.error.map_or_else(|| "render cancelled".into(), |e| e.to_string()));
    }
    {
        let frame = handle.frame().map_err(|e| e.to_string())?.ok_or("Penumbra returned no frame")?;
        if frame.info.executor.as_str() != solidcraft_gpu::wavefront::EXECUTOR_ID {
            return Err("Refusing to export a frame produced outside Penumbra".into());
        }
    }
    let exported = session.execute("render.export", &json!({"job":id,"path":out,"overwrite":overwrite})).map_err(|e| e.to_string())?;
    println!("{}", crate::pretty(&json!({"preflight":preflight,"export":exported})));
    Ok(())
}

#[test]
fn unnamed_render_uses_the_same_gpu_request_with_or_without_progressive() {
    let session = Session::default();
    let default = RuntimeOptions::default().request(&session, RenderSetup::default()).unwrap();
    let explicit = RuntimeOptions { progressive: true, ..Default::default() }.request(&session, RenderSetup::default()).unwrap();
    assert_eq!(default, explicit);
    assert_eq!(default["progressive"], true);
}

#[test]
#[ignore = "requires a queued hardware GPU"]
fn penumbra_saved_legacy_exports() {
    let mut session = Session::default();
    session.execute("solid.box", &json!({"length":10.,"width":10.,"height":10.})).unwrap();
    let host = solidcraft_gpu::wavefront::final_host().unwrap();
    session.register_render_job_host(host.clone()).unwrap();
    for job in
        [RenderJob::Raster { transparent_background: false }, RenderJob::CpuRaytrace { transparent_background: true, options: Default::default() }]
    {
        let settings = RenderSetup { width: 64, height: 64, job: Some(job), ..Default::default() };
        let params = RuntimeOptions::default().request(&session, settings.clone()).unwrap();
        assert_eq!(params["settings"]["job"]["method"], "gpu_path");
        assert_eq!(params["settings"]["camera"], json!(settings.camera));
        let out = std::env::temp_dir().join(format!("legacy-{}.png", std::process::id()));
        render(&mut session, params, false, out.to_str().unwrap(), false, 60).unwrap();
        assert!(std::fs::read(&out).unwrap().starts_with(b"\x89PNG\r\n\x1a\n"));
        std::fs::remove_file(out).unwrap();
    }
    assert!(host.close(std::time::Duration::from_secs(5)));
}

#[test]
fn penumbra_saved_preserves_sampling_and_refuses_unrepresentable_shadows() {
    use solidcraft_engine::{
        doc::render_settings::CpuJob,
        render::job::{CpuPathOptions, CpuProgressiveOptions},
    };
    let session = Session::default();
    let cpu = CpuJob {
        path: Some(CpuPathOptions { max_depth: 8 }),
        progressive: Some(CpuProgressiveOptions { samples_per_pixel: 17, seed: 123 }),
        ..Default::default()
    };
    let preset = |options| RenderSetup {
        job: Some(RenderJob::CpuRaytrace { transparent_background: true, options: Box::new(options) }),
        exposure_ev: 0.5,
        ..Default::default()
    };
    let saved = preset(cpu);
    let params = RuntimeOptions::default().request(&session, saved.clone()).unwrap();
    let job = &params["settings"]["job"];
    assert_eq!(job["transparent_background"], true);
    assert_eq!(job["options"]["samples"], 17);
    assert_eq!(job["options"]["max_depth"], 8);
    assert_eq!(job["options"]["seed"], 123);
    assert_eq!(params["settings"]["exposure_ev"], 0.5);
    assert!(matches!(saved.job, Some(RenderJob::CpuRaytrace { .. })));
    let refused = preset(CpuJob { shadows: false, ..Default::default() });
    assert!(RuntimeOptions::default().request(&session, refused).unwrap_err().contains("shadows=false"));
}
