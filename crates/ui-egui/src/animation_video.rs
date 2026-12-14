//! One native Penumbra image at a time, encoded as an atomic MP4 export.
//! The live design and CAD timeline are never mutated by this worker.
use crate::SolveApp;
use serde_json::{Value, json};
use solidcraft_engine::doc::render_settings::{GpuJob, RenderJob, RenderSetup};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

pub(crate) const FPS: u32 = 24;
const POLL: Duration = Duration::from_millis(40);
type Result<T> = std::result::Result<T, String>;

#[derive(Clone)]
pub(crate) struct Options {
    pub(crate) size: (u32, u32),
    pub(crate) quality: &'static str,
    pub(crate) environment: Option<String>,
    pub(crate) shot: Option<String>,
}

struct StopGuard(Child);
impl Drop for StopGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Workspace(PathBuf);
impl Workspace {
    fn new(parent: &Path) -> Result<Self> {
        use std::sync::atomic::AtomicU64;
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        for _ in 0..64 {
            let path = parent.join(format!(".solidcraft-video-{}-{}", std::process::id(), SERIAL.fetch_add(1, Ordering::Relaxed)));
            match std::fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        Err("Could not reserve a private video staging directory.".into())
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        // Only our two known outputs, never recursively delete an external path.
        let _ = std::fs::remove_file(self.0.join("movie.mp4"));
        let _ = std::fs::remove_file(self.0.join("encoder.log"));
        let _ = std::fs::remove_dir(&self.0);
    }
}

#[derive(Clone, Copy, Default)]
struct Telemetry {
    done: usize,
    frame: f32,
    active_frame_s: f64,
    parked: bool,
    encoding: bool,
}

#[derive(Default)]
struct JobControl {
    cancelled: AtomicBool,
    pause_requested: AtomicBool,
    status: Mutex<Telemetry>,
}

impl JobControl {
    fn record(&self, edit: impl FnOnce(&mut Telemetry)) {
        edit(&mut self.status.lock().unwrap_or_else(|e| e.into_inner()));
    }

    fn snapshot(&self) -> Telemetry {
        *self.status.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn requested(&self) -> bool {
        self.pause_requested.load(Ordering::Acquire)
    }

    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    fn wait_at_boundary(&self) -> Result<()> {
        check(&self.cancelled)?;
        while self.requested() {
            self.record(|s| s.parked = true);
            check(&self.cancelled)?;
            std::thread::sleep(POLL);
        }
        self.record(|s| s.parked = false);
        check(&self.cancelled)
    }

    fn complete_frame(&self, index: usize, active_s: f64) {
        self.record(|s| {
            s.done = index + 1;
            s.frame = 0.0;
            s.active_frame_s = if index == 0 { active_s } else { 0.75 * s.active_frame_s + 0.25 * active_s };
        });
    }
}

pub(crate) struct Progress {
    pub(crate) done: usize,
    pub(crate) total: usize,
    pub(crate) fraction: f32,
    pub(crate) remaining: Option<Duration>,
    pub(crate) pausing: bool,
    pub(crate) paused: bool,
    pub(crate) cancelling: bool,
    pub(crate) encoding: bool,
}

type VideoHost = solidcraft_engine::render::job::ImageHost;

struct PendingHost {
    design: u64,
    view: u64,
    revision: u64,
    transfer: mpsc::Sender<Result<VideoHost>>,
}

pub(crate) struct Task {
    control: Arc<JobControl>,
    total: usize,
    rx: mpsc::Receiver<Result<String>>,
    pending_host: Option<PendingHost>,
}
impl Task {
    pub(crate) fn cancel(&self) {
        self.control.cancelled.store(true, Ordering::Release);
    }

    pub(crate) fn set_paused(&self, paused: bool) {
        self.control.pause_requested.store(paused, Ordering::Release);
    }

    pub(crate) fn progress(&self) -> Progress {
        progress(&self.control, self.total)
    }
    pub(crate) fn poll(&self) -> Option<Result<String>> {
        match self.rx.try_recv() {
            Ok(outcome) => Some(outcome),
            Err(mpsc::TryRecvError::Disconnected) => Some(Err("Penumbra video worker stopped.".into())),
            Err(mpsc::TryRecvError::Empty) => None,
        }
    }
}
fn progress(control: &JobControl, total: usize) -> Progress {
    let s = control.snapshot();
    let pausing = control.requested();
    let cancelling = control.cancelled();
    let completed = (s.done as f64 + f64::from(s.frame)).min(total as f64);
    // Wait for two whole frame costs. Preparation/GPU waits count; time
    // parked does not. This is a forecast, not an encoding deadline.
    let remaining = (s.done >= 2 && s.done < total && !pausing && !s.parked && !cancelling && !s.encoding)
        .then(|| Duration::try_from_secs_f64((total as f64 - completed) * s.active_frame_s).ok())
        .flatten();
    Progress {
        done: s.done,
        total,
        fraction: (completed / total.max(1) as f64) as f32,
        remaining,
        pausing,
        paused: s.parked,
        cancelling,
        encoding: s.encoding,
    }
}

impl Drop for Task {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn validate(path: &Path, size: (u32, u32), frames: usize) -> Result<()> {
    let (w, h) = size;
    if !(2..=3600).contains(&frames) {
        return Err("Penumbra video requires 2–3600 frames per export.".into());
    }
    if w < 16 || h < 16 || w % 2 != 0 || h % 2 != 0 {
        return Err("MP4 requires even width and height, at least 16 pixels each.".into());
    }
    if !path.is_absolute() || !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("mp4")) {
        return Err("Choose an absolute .mp4 destination.".into());
    }
    if path.exists() {
        return Err("The video destination already exists. Choose a new name.".into());
    }
    Ok(())
}

pub(crate) fn open_picker(app: &mut SolveApp, selection: Value, label: &str, frames: usize, options: Options) {
    if !crate::render_workspace::animation_video_available(app) {
        app.set_status(tr!(app, "render.gpu_unavailable").to_string(), true);
        return;
    }
    if app.animation_workspace_state.video.is_some() {
        return;
    }
    let camera = app.cam;
    let document = Arc::downgrade(&app.session.doc);
    let design = app.session.uid;
    let revision = app.session.revision;
    let view = app.docs.views.active().id;
    app.pick_save(&format!("{}.mp4", label.trim()), &["mp4"], move |app, path| {
        let Some(mut path) = path else { return };
        if !path.to_ascii_lowercase().ends_with(".mp4") {
            path.push_str(".mp4");
        }
        if app.session.uid != design
            || app.docs.views.active().id != view
            || app.session.revision != revision
            || !document.ptr_eq(&Arc::downgrade(&app.session.doc))
        {
            app.set_status("The animation source changed. Reopen Export from the intended design.", true);
            return;
        }
        if app.animation_workspace_state.video.is_some() {
            return;
        }
        let job = start(app, selection, path, frames, options, camera);
        match job {
            Ok(job) => app.animation_workspace_state.video = Some(job),
            Err(e) => app.set_status(e, true),
        }
    });
}

fn start(app: &mut SolveApp, selection: Value, path: String, frames: usize, options: Options, camera: solidcraft_viewport::Camera) -> Result<Task> {
    validate(Path::new(&path), options.size, frames)?;
    solidcraft_engine::io::vfs::check(&path).map_err(|e| e.to_string())?;
    let shared = match crate::render_workspace::request_animation_video_host(app) {
        Ok(host) => Some(host),
        Err("render.gpu_path_preparing") => {
            app.set_status(tr!(app, "render.gpu_path_preparing").to_owned(), false);
            None
        }
        Err(reason) => return Err(app.tr_by_id(reason).to_owned()),
    };
    let mut source = app.session.scratch();
    let (transfer, receiver) = mpsc::channel();
    let pending_host =
        shared.is_none().then(|| PendingHost { design: app.session.uid, view: app.docs.views.active().id, revision: app.session.revision, transfer });
    let scope = solidcraft_engine::io::vfs::current_scope();
    let control = Arc::new(JobControl::default());
    let worker = control.clone();
    let (tx, rx) = mpsc::channel();
    solidcraft_engine::kernel::kernel_thread("penumbra-video")
        .spawn(move || {
            let outcome = solidcraft_engine::io::vfs::scoped(scope, || {
                worker.wait_at_boundary()?;
                let host = shared.map_or_else(|| await_video_host(&receiver, &worker), Ok)?;
                source.register_render_job_host(host).map_err(|e| e.to_string())?;
                encode(&mut source, &selection, Path::new(&path), frames, &options, camera, &worker)?;
                Ok(path)
            });
            let _ = tx.send(outcome);
        })
        .map_err(|e| e.to_string())?;
    Ok(Task { control, total: frames, rx, pending_host })
}

fn await_video_host(receiver: &mpsc::Receiver<Result<VideoHost>>, worker: &JobControl) -> Result<VideoHost> {
    loop {
        worker.wait_at_boundary()?;
        match receiver.recv_timeout(POLL) {
            Ok(outcome) => {
                worker.wait_at_boundary()?;
                return outcome;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err("Penumbra video preparation stopped.".into()),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

/// Keep the saved request and its original path in the existing export task
/// while the app-owned host compiles. The GUI thread never waits for the GPU.
pub(crate) fn poll_host(app: &mut SolveApp, ctx: &egui::Context) {
    poll_host_with(app, ctx, crate::render_workspace::request_animation_video_host);
}

fn poll_host_with(app: &mut SolveApp, ctx: &egui::Context, request_host: impl FnOnce(&mut SolveApp) -> std::result::Result<VideoHost, &'static str>) {
    let Some(pending) = app.animation_workspace_state.video.as_mut().and_then(|task| task.pending_host.take()) else {
        return;
    };
    let Some(task) = app.animation_workspace_state.video.as_ref() else { return };
    if task.control.cancelled() {
        return;
    }
    let outcome = if pending.design != app.session.uid || pending.view != app.docs.views.active().id || pending.revision != app.session.revision {
        Err("The animation source changed. Reopen Export from the intended design.".into())
    } else {
        match request_host(app) {
            Ok(host) => Ok(host),
            Err("render.gpu_path_preparing") => {
                if let Some(task) = &mut app.animation_workspace_state.video {
                    task.pending_host = Some(pending);
                    ctx.request_repaint_after(POLL);
                }
                return;
            }
            Err(reason) => Err(app.tr_by_id(reason).to_owned()),
        }
    };
    let _ = pending.transfer.send(outcome);
    ctx.request_repaint();
}

fn check(stop: &AtomicBool) -> Result<()> {
    if stop.load(Ordering::Acquire) { Err("Penumbra video export cancelled.".into()) } else { Ok(()) }
}

fn command(s: &mut solidcraft_engine::Session, name: &str, params: &Value) -> Result<Value> {
    s.execute(name, params).map_err(|e| e.to_string())
}

fn plan(s: &mut solidcraft_engine::Session, options: &Options, camera: solidcraft_viewport::Camera) -> Result<Value> {
    let mut setup = match &options.shot {
        Some(name) => s.doc.render.setups.get(name).cloned().ok_or("The selected render shot no longer exists.")?,
        None => RenderSetup { camera, ..Default::default() },
    };
    (setup.width, setup.height) = options.size;
    let q = command(s, "render.quality.prepare", &json!({"id":options.quality, "variant":"fixed_samples_png", "acknowledge_omissions":true}))?;
    let q = &q["gpu_options"];
    let integer = |key: &str| q[key].as_u64().and_then(|n| u32::try_from(n).ok()).ok_or_else(|| format!("Quality profile has no {key}."));
    let mut job = match setup.job.take() {
        Some(RenderJob::GpuPath { options, .. }) => options,
        None => Box::<GpuJob>::default(),
        _ => return Err("Select a GPU render shot for Penumbra video; CAD/CPU options cannot be silently converted.".into()),
    };
    job.samples = integer("samples")?;
    job.max_depth = integer("max_depth")?;
    job.seed = integer("seed")?;
    job.adaptive = None;
    // Do not run a still-image filter independently on video frames: it can flicker.
    job.denoise = false;
    job.denoise_diagnostics = false;
    job.linear_exr = false;
    setup.job = Some(RenderJob::GpuPath { options: job, transparent_background: false });
    if let Some(environment) = options.environment.as_deref() {
        let name = (0..=s.doc.render.setups.len())
            .map(|i| format!("Animation export {i}"))
            .find(|name| !s.doc.render.setups.contains_key(name))
            .ok_or("No private render setup name.")?;
        let revision = s.revision;
        let reply = command(
            s,
            "render.preset.apply",
            &json!({
                "id":environment,"name":name,"set":setup,"expected_revision":revision,
                "replace_lighting_and_environment":true,"replace_stage":true
            }),
        )?;
        setup = serde_json::from_value(reply["setup"].clone()).map_err(|e| e.to_string())?;
    }
    Ok(json!({"settings":setup,"experimental_executor":"wavefront_v2"}))
}

/// Place the preset-generated floor once for the exact exported poses. An
/// authored stage (Scene lighting) is not part of this automatic adjustment.
fn fit_studio_ground(source: &solidcraft_engine::Session, motion: &Value, frames: usize, request: &mut Value, control: &JobControl) -> Result<()> {
    use solidcraft_engine::{geom::Aabb3, render::stage::Stage};

    let mut setup: RenderSetup = serde_json::from_value(request["settings"].clone()).map_err(|error| error.to_string())?;
    if !setup.stage.iter().any(|panel| panel.id == "studio_ground") {
        return Ok(());
    }

    let mut swept = Aabb3::EMPTY;
    source
        .visit_animation_poses(
            motion,
            frames + 1,
            0..frames,
            || control.wait_at_boundary().is_err(),
            |index, pose| {
                let subject = solidcraft_engine::product_scene::extract(pose)
                    .map_err(|error| solidcraft_engine::EngineError::Other(format!("Studio fit at timeline frame {}: {error}", index + 1)))?;
                swept = swept.union(&subject.bounds);
                Ok(())
            },
        )
        .map_err(|error| error.to_string())?;
    check(&control.cancelled)?;
    if swept.is_empty() {
        return Ok(());
    }

    let mut panels: Vec<_> = setup.stage.iter().cloned().collect();
    let ground = panels.iter_mut().find(|panel| panel.id == "studio_ground").ok_or("Missing preset ground.")?;
    // The automatic preset owns an axis-aligned horizontal floor. Preserve
    // its fit if possible; never move lighting, other cards, or the camera.
    if ground.half_u_mm[1..] != [0.0, 0.0] || ground.half_v_mm[0] != 0.0 || ground.half_v_mm[2] != 0.0 {
        return Err("The studio preset floor is not horizontal and axis-aligned.".into());
    }
    const CLEARANCE_MM: f64 = 0.1;
    ground.center_mm[2] = ground.center_mm[2].min(swept.min.z - CLEARANCE_MM);
    ground.half_u_mm[0] =
        ground.half_u_mm[0].max((swept.min.x - ground.center_mm[0]).abs().max((swept.max.x - ground.center_mm[0]).abs()) + CLEARANCE_MM);
    ground.half_v_mm[1] =
        ground.half_v_mm[1].max((swept.min.y - ground.center_mm[1]).abs().max((swept.max.y - ground.center_mm[1]).abs()) + CLEARANCE_MM);
    setup.stage = Stage::new(panels).map_err(|error| error.to_string())?;
    request["settings"] = serde_json::to_value(setup).map_err(|error| error.to_string())?;
    Ok(())
}

fn png(pose: &solidcraft_engine::Session, request: &Value, control: &JobControl) -> Result<(Arc<solidcraft_engine::render::job::RenderFrame>, f64)> {
    use solidcraft_engine::render::job::Phase;
    control.wait_at_boundary()?;
    // Pause waits for a completed frame on this render host; do not
    // charge time spent waiting at the frame boundary to the estimate.
    let start = Instant::now();
    let mut owner = pose.scratch();
    let reply = command(&mut owner, "render.start", request)?;
    let id = serde_json::from_value(reply["job"].clone()).map_err(|e| e.to_string())?;
    let job = owner.render_job_handle(id).map_err(|e| e.to_string())?;
    let mut cancelling = false;
    loop {
        if control.cancelled() && !cancelling {
            let _ = job.cancel();
            cancelling = true;
        }
        let status = job.status().map_err(|e| e.to_string())?;
        control.record(|s| {
            if status.progress.total > 0 {
                let fraction = (status.progress.done as f64 / status.progress.total as f64).min(0.99) as f32;
                s.frame = s.frame.max(fraction);
            }
        });
        if status.progress.phase.terminal() && job.work_released() {
            check(&control.cancelled)?;
            if status.progress.phase != Phase::Completed {
                return Err(status.error.map_or_else(|| "Penumbra did not complete the frame.".into(), |e| e.to_string()));
            }
            let frame = job.frame().map_err(|e| e.to_string())?.ok_or("Penumbra did not return a frame.")?;
            return Ok((frame, start.elapsed().as_secs_f64()));
        }
        std::thread::sleep(POLL);
    }
}

fn encode(
    source: &mut solidcraft_engine::Session,
    motion: &Value,
    path: &Path,
    frames: usize,
    options: &Options,
    camera: solidcraft_viewport::Camera,
    control: &JobControl,
) -> Result<()> {
    validate(path, options.size, frames)?;
    let mut request = plan(source, options, camera)?;
    if options.environment.is_some() {
        fit_studio_ground(source, motion, frames, &mut request, control)?;
    }
    let workspace = Workspace::new(path.parent().ok_or("Missing video destination directory.")?)?;
    let output = workspace.0.join("movie.mp4");
    let log_path = workspace.0.join("encoder.log");
    let log = std::fs::File::create_new(&log_path).map_err(|e| e.to_string())?;
    let ffmpeg = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-n", "-f", "image2pipe", "-framerate"])
        .arg(FPS.to_string())
        .args([
            "-c:v",
            "png",
            "-i",
            "pipe:0",
            "-an",
            "-c:v",
            "libx264",
            "-threads",
            "2",
            "-preset",
            "fast",
            "-crf",
            "17",
            "-pix_fmt",
            "yuv420p",
            "-movflags",
            "+faststart",
            "-f",
            "mp4",
        ])
        .arg(&output)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
        .map_err(|e| format!("Could not start FFmpeg (required for MP4): {e}"))?;
    let mut child = StopGuard(ffmpeg);
    let mut input = child.0.stdin.take().ok_or("FFmpeg input unavailable.")?;
    // The editor timeline has an inclusive endpoint; the video's exact duration uses [0, frames).
    let rendered = source.visit_animation_poses(
        motion,
        frames + 1,
        0..frames,
        || control.cancelled(),
        |i, pose| {
            let (frame, elapsed) =
                png(pose, &request, control).map_err(|e| solidcraft_engine::EngineError::Other(format!("Frame {}: {e}", i + 1)))?;
            input.write_all(frame.png()).map_err(|e| solidcraft_engine::EngineError::Other(format!("Frame {}: FFmpeg input: {e}", i + 1)))?;
            control.complete_frame(i, elapsed);
            // Park only after the current frame has reached the encoder.
            // A requested pause never discards a completed frame.
            control.wait_at_boundary().map_err(solidcraft_engine::EngineError::Other)?;
            Ok(())
        },
    );
    drop(input);
    check(&control.cancelled)?;
    if let Err(e) = rendered {
        return Err(e.to_string());
    }
    control.record(|s| s.encoding = true);
    let result = loop {
        check(&control.cancelled)?;
        match child.0.try_wait().map_err(|e| e.to_string())? {
            Some(result) => break result,
            None => std::thread::sleep(POLL),
        }
    };
    if !result.success() {
        use std::io::Read;
        let mut detail = String::new();
        if let Ok(file) = std::fs::File::open(&log_path) {
            let _ = file.take(4096).read_to_string(&mut detail);
        }
        return Err(format!("FFmpeg did not encode the video: {}", detail.trim()));
    }
    if std::fs::metadata(&output).map_err(|e| e.to_string())?.len() == 0 || control.snapshot().done != frames {
        return Err("The video is incomplete.".into());
    }
    check(&control.cancelled)?;
    // Hard link on the same filesystem: publish atomically, never overwrite a file
    // created since the picker opened. Drop then removes only the staging link.
    std::fs::hard_link(&output, path).map_err(|e| format!("Could not publish the video: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn swinging_studio_fixture() -> (solidcraft_engine::Session, Value, solidcraft_viewport::Camera, Options) {
        let mut source = solidcraft_engine::Session::default();
        for (name, corner, lengths) in [("Base", [0, -2, 0], [2, 4, 4]), ("Leaf", [3, 0, 2], [2, 20, 2])] {
            command(&mut source, "component.activate", &json!({"component":"root"})).unwrap();
            command(&mut source, "component.create", &json!({"name":name})).unwrap();
            command(&mut source, "solid.box", &json!({"length":lengths[0],"width":lengths[1],"height":lengths[2],"corner":corner,"body_name":name}))
                .unwrap();
        }
        command(&mut source, "component.activate", &json!({"component":"root"})).unwrap();
        command(&mut source, "occurrence.ground", &json!({"occurrence":"Base","grounded":true})).unwrap();
        command(&mut source, "joint.as_built", &json!({"type":"revolute","a":"Base","b":"Leaf","at":{"face":[3,1,3]},"name":"Hinge"})).unwrap();
        command(
            &mut source,
            "motion.study",
            &json!({"name":"Swing","steps":16,"keys":[{"joint":"Hinge","points":[[0,0],[4,0],[9,75],[15,-75],[16,0]]}]}),
        )
        .unwrap();
        let camera: solidcraft_viewport::Camera =
            serde_json::from_value(json!({"target":[4,8,-2],"yaw":0.5,"pitch":0.29,"distance":60.0,"fov":0.61})).unwrap();
        let options = Options { size: (160, 90), quality: "Q-001", environment: Some("NATIVE-STUDIO-006".into()), shot: None };
        (source, json!({"study":"Swing"}), camera, options)
    }

    #[test]
    fn studio_ground_spans_every_exported_hinge_pose_without_moving_the_rig() {
        use solidcraft_engine::render::job::CancelToken;
        let (source, motion, camera, options) = swinging_studio_fixture();
        let source_doc = source.doc.clone();
        let frames = 16;
        let control = JobControl::default();
        let mut scratch = source.scratch();
        let mut request = plan(&mut scratch, &options, camera).unwrap();
        let original: RenderSetup = serde_json::from_value(request["settings"].clone()).unwrap();
        fit_studio_ground(&scratch, &motion, frames, &mut request, &control).unwrap();
        let fitted: RenderSetup = serde_json::from_value(request["settings"].clone()).unwrap();
        let ground = |setup: &RenderSetup| setup.stage.iter().find(|panel| panel.id == "studio_ground").unwrap().clone();
        assert!(ground(&fitted).center_mm[2] < ground(&original).center_mm[2]);
        assert_eq!(fitted.job, original.job);
        assert_eq!(fitted.camera, original.camera);
        assert_eq!(
            fitted.stage.iter().filter(|panel| panel.id != "studio_ground").collect::<Vec<_>>(),
            original.stage.iter().filter(|panel| panel.id != "studio_ground").collect::<Vec<_>>(),
        );
        let mut checks = 0;
        let mut old_floor_failures = 0;
        scratch
            .visit_animation_poses(
                &motion,
                frames + 1,
                0..frames,
                || false,
                |_, pose| {
                    let product = solidcraft_engine::product_scene::extract(pose)?;
                    let mut originally_staged = product.clone();
                    if let Err(error) = original.stage.append_to(&mut originally_staged, &CancelToken::default()) {
                        assert!(error.to_string().contains("stage panel studio_ground intersects or touches"), "{error}");
                        old_floor_failures += 1;
                    }
                    assert!(ground(&fitted).separated_from(product.bounds).unwrap());
                    fitted.stage.append_to(&mut product.clone(), &CancelToken::default()).unwrap();
                    checks += 1;
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(checks, frames);
        assert!(old_floor_failures > 0, "fixture did not reproduce the original failure");
        assert!(Arc::ptr_eq(&source_doc, &source.doc));

        let cancelled = JobControl::default();
        cancelled.cancelled.store(true, Ordering::Release);
        let before = request.clone();
        assert!(fit_studio_ground(&scratch, &motion, frames, &mut request, &cancelled).is_err());
        assert_eq!(request, before);
    }

    #[test]
    #[ignore = "native Penumbra and FFmpeg integration"]
    fn native_studio_ground_mp4_renders_the_previously_intersecting_hinge() {
        let (mut source, motion, camera, options) = swinging_studio_fixture();
        source.register_render_job_host(crate::render_workspace::animation_video_new_host().unwrap()).unwrap();
        let doc = source.doc.clone();
        let output = Workspace::new(&std::env::temp_dir()).unwrap();
        let path = output.0.join("movie.mp4");
        let frames = 16;
        let control = JobControl::default();
        encode(&mut source.scratch(), &motion, &path, frames, &options, camera, &control).unwrap();
        assert_eq!(control.snapshot().done, frames);
        assert!(Arc::ptr_eq(&doc, &source.doc));
        let probe = Command::new("ffprobe")
            .args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=codec_name,nb_frames,r_frame_rate,width,height", "-of", "json"])
            .arg(path)
            .output()
            .unwrap();
        assert!(probe.status.success());
        let meta: Value = serde_json::from_slice(&probe.stdout).unwrap();
        assert_eq!(meta["streams"][0], json!({"codec_name":"h264","nb_frames":"16","r_frame_rate":"24/1","width":160,"height":90}));
    }

    #[test]
    fn refuses_odd_sizes_and_unbounded_ranges() {
        let path = std::env::temp_dir().join("nonexistent-solidcraft-movie-validation.mp4");
        assert!(validate(&path, (1921, 1080), 1440).is_err());
        assert!(validate(&path, (1920, 1080), 3601).is_err());
        assert!(validate(&path, (1920, 1080), 1440).is_ok());
    }
    #[test]
    fn estimate_uses_completed_frames_and_disappears_on_pause() {
        let c = JobControl::default();
        assert_eq!(progress(&c, 8).remaining, None);
        c.complete_frame(0, 3.0);
        assert_eq!(progress(&c, 8).remaining, None);
        c.complete_frame(1, 3.0);
        c.record(|s| s.frame = 0.5);
        let before = progress(&c, 8);
        assert_eq!(before.fraction, 2.5 / 8.0);
        assert_eq!(before.remaining, Some(Duration::from_millis(16_500)));
        c.pause_requested.store(true, Ordering::Release);
        let paused = progress(&c, 8);
        assert_eq!(paused.remaining, None);
        assert_eq!(paused.fraction, before.fraction);
        c.cancelled.store(true, Ordering::Release);
        assert!(c.wait_at_boundary().is_err());
    }

    #[test]
    fn video_pause_preserves_the_completed_frame_at_the_boundary() {
        let control = JobControl::default();
        control.complete_frame(0, 0.25);
        control.pause_requested.store(true, Ordering::Release);
        std::thread::scope(|scope| {
            let worker = scope.spawn(|| control.wait_at_boundary());
            let deadline = Instant::now() + Duration::from_secs(2);
            while !control.snapshot().parked && Instant::now() < deadline {
                std::thread::yield_now();
            }
            let parked = progress(&control, 4);
            control.pause_requested.store(false, Ordering::Release);
            assert!(worker.join().unwrap().is_ok());
            assert!(parked.paused);
            assert_eq!(parked.fraction, 0.25);
            assert!(!progress(&control, 4).paused);
            assert_eq!(control.snapshot().done, 1);
            assert_eq!(control.snapshot().active_frame_s, 0.25);
        });
    }

    #[test]
    #[ignore = "native cold Penumbra, save picker, and FFmpeg integration"]
    fn native_public_video_completes_the_first_cold_export() {
        let (source, selection, camera, options) = swinging_studio_fixture();
        let mut h = crate::scenario::Harness::new();
        h.app.session = source;
        h.app.cam = camera;
        let document = h.app.session.doc.clone();
        let revision = h.app.session.revision;
        let output = Workspace::new(&std::env::temp_dir()).unwrap();
        let path = output.0.join("cold-chosen.mp4");
        let chosen = path.to_string_lossy().into_owned();
        let picked = std::rc::Rc::new(std::cell::Cell::new(0));
        let calls = picked.clone();
        h.app.services.pick_save = Some(Box::new(move |name, ext| {
            assert_eq!(name, "Swing.mp4");
            assert_eq!(ext, &["mp4"]);
            calls.set(calls.get() + 1);
            Box::pin(std::future::ready(Some(chosen.clone())))
        }));
        open_picker(&mut h.app, selection, "Swing", 3, options);
        crate::file_picker::tick(&mut h.app, &h.ctx);
        let task = h.app.animation_workspace_state.video.as_ref().expect("single click retained the chosen export");
        assert!(task.pending_host.is_some(), "test did not exercise a cold host");
        assert_eq!(picked.get(), 1);
        assert!(!path.exists());
        let deadline = Instant::now() + Duration::from_secs(240);
        let saved = loop {
            crate::render_workspace::sync_backend(&mut h.app);
            poll_host(&mut h.app, &h.ctx);
            let task = h.app.animation_workspace_state.video.as_ref().unwrap();
            if let Some(result) = task.poll() {
                break result.unwrap();
            }
            assert!(Instant::now() < deadline, "cold video never completed");
            std::thread::sleep(POLL);
        };
        assert_eq!(picked.get(), 1, "cold continuation opened a second picker");
        assert_eq!(saved, path.to_string_lossy());
        assert_eq!(h.app.session.revision, revision);
        assert!(Arc::ptr_eq(&document, &h.app.session.doc));
        let result = Command::new("ffprobe")
            .args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height,nb_frames,r_frame_rate,codec_name", "-of", "json"])
            .arg(path)
            .output()
            .unwrap();
        assert!(result.status.success());
        let meta: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(meta["streams"][0], json!({"codec_name":"h264","width":160,"height":90,"r_frame_rate":"24/1","nb_frames":"3"}));
    }

    /// Opt in locally: requires FFmpeg/FFprobe and a working Penumbra adapter.
    #[test]
    #[ignore = "native Penumbra and FFmpeg integration"]
    fn native_penumbra_mp4_contains_motion() {
        let mut s = solidcraft_engine::Session::default();
        for (name, x) in [("A", 0), ("B", 20)] {
            command(&mut s, "component.activate", &json!({"component":"root"})).unwrap();
            command(&mut s, "component.create", &json!({"name":name})).unwrap();
            command(&mut s, "solid.box", &json!({"length":10,"width":10,"height":10,"corner":[x,0,0],"body_name":name})).unwrap();
        }
        command(&mut s, "component.activate", &json!({"component":"root"})).unwrap();
        command(&mut s, "occurrence.ground", &json!({"occurrence":"A","grounded":true})).unwrap();
        command(&mut s, "joint.create", &json!({"type":"slider","a":{"face":[10,5,5]},"b":{"face":[20,5,5]},"name":"Rail"})).unwrap();
        command(&mut s, "motion.study", &json!({"name":"Slide","steps":6,"keys":[{"joint":"Rail","points":[[0,10],[6,22]]}]})).unwrap();
        s.register_render_job_host(crate::render_workspace::animation_video_new_host().unwrap()).unwrap();
        let camera: solidcraft_viewport::Camera =
            serde_json::from_value(json!({"target":[20,5,5],"yaw":0.35,"pitch":0.32,"distance":95.0,"fov":0.55})).unwrap();
        let temp = Workspace::new(&std::env::temp_dir()).unwrap();
        let path = temp.0.join("movie.mp4");
        let control = JobControl::default();
        let document = s.doc.clone();
        let mut sc = s.scratch();
        encode(
            &mut sc,
            &json!({"study":"Slide"}),
            &path,
            6,
            &Options { size: (160, 90), quality: "Q-001", environment: None, shot: None },
            camera,
            &control,
        )
        .unwrap();
        assert_eq!(control.snapshot().done, 6);
        assert!(Arc::ptr_eq(&document, &s.doc));
        let probe = Command::new("ffprobe")
            .args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height,nb_frames,r_frame_rate,codec_name", "-of", "json"])
            .arg(&path)
            .output()
            .unwrap();
        assert!(probe.status.success());
        let meta: Value = serde_json::from_slice(&probe.stdout).unwrap();
        assert_eq!(meta["streams"][0], json!({"codec_name":"h264","width":160,"height":90,"r_frame_rate":"24/1","nb_frames":"6"}));
        let raw =
            Command::new("ffmpeg").args(["-v", "error", "-i"]).arg(&path).args(["-f", "rawvideo", "-pix_fmt", "gray", "pipe:1"]).output().unwrap();
        assert!(raw.status.success());
        let pixels = 160 * 90;
        assert_eq!(raw.stdout.len(), 6 * pixels);
        assert!(raw.stdout[..pixels].iter().zip(&raw.stdout[5 * pixels..]).filter(|(a, b)| a.abs_diff(**b) > 16).count() > 70);
    }
}
