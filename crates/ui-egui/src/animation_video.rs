//! One native Penumbra image at a time, published atomically after encoding.
//! The live design and CAD timeline are never mutated by this worker.
#[path = "animation_export_range.rs"]
mod export_range;
#[path = "animation_video_outputs.rs"]
pub(crate) mod outputs;
#[path = "animation_video_receipt.rs"]
mod receipt;
use crate::SolveApp;
use export_range::{ExportSpan, MAX_MP4_FRAMES};
pub(crate) use receipt::FileReceipt;
use serde_json::{Value, json};
use solidcraft_engine::doc::render_settings::{GpuJob, RenderJob, RenderSetup};
use solidcraft_engine::render::job::{JobError, Progress as RenderProgress};
use std::io::Write;
use std::ops::Range;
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

struct StopGuard {
    child: Child,
    signalled: bool,
}
impl StopGuard {
    fn check_exit(&mut self, input_open: bool) -> Result<()> {
        if let Some(status) = self.child.try_wait().map_err(|e| e.to_string())?
            && (input_open || !status.success())
            && !self.interrupted_by_us(status)
        {
            return Err(format!("FFmpeg exited before video publication: {status}"));
        }
        Ok(())
    }

    fn interrupted_by_us(&self, status: std::process::ExitStatus) -> bool {
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            self.signalled && status.signal() == Some(9)
        }
        #[cfg(not(unix))]
        {
            self.signalled && !status.success()
        }
    }
}

impl Drop for StopGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Only the worker owns the lease. Cancellation can signal its encoder while a
/// full stdin pipe blocks the worker. Never hold the slot across a write or wait.
struct EncoderLease<'a>(&'a JobControl);
impl<'a> EncoderLease<'a> {
    fn attach(control: &'a JobControl, child: Child) -> Result<(Self, std::process::ChildStdin)> {
        let mut guard = StopGuard { child, signalled: false };
        let input = guard.child.stdin.take().ok_or("FFmpeg input unavailable.")?;
        let mut slot = control.encoder.lock().unwrap_or_else(|e| e.into_inner());
        // There is no attached encoder to poll yet. We already hold its slot.
        if let Err(cancel) = check(&control.cancelled) {
            guard.check_exit(true)?;
            control.cancel_observed.store(true, Ordering::Relaxed);
            return Err(cancel);
        }
        if slot.is_some() {
            return Err("Video encoder already active.".into());
        }
        *slot = Some(guard);
        Ok((Self(control), input))
    }

    // Synchronize with the signal sender before attributing a broken pipe
    // to our own stop request. A normal encoder error still wins.
    fn interrupted(&self) -> bool {
        let mut slot = self.0.encoder.lock().unwrap_or_else(|e| e.into_inner());
        if !slot.as_mut().is_some_and(|guard| guard.signalled) {
            return false;
        }
        if let Some(guard) = slot.as_mut()
            && let Ok(Some(status)) = guard.child.try_wait()
        {
            return guard.interrupted_by_us(status);
        }
        true
    }

    fn try_wait(&self) -> Result<Option<std::process::ExitStatus>> {
        let mut slot = self.0.encoder.lock().unwrap_or_else(|e| e.into_inner());
        let guard = slot.as_mut().ok_or("Video encoder unavailable.")?;
        guard.child.try_wait().map_err(|e| e.to_string())
    }
}
impl Drop for EncoderLease<'_> {
    fn drop(&mut self) {
        let guard = self.0.encoder.lock().unwrap_or_else(|e| e.into_inner()).take();
        // Reap here, outside the lock, even on an early return or unwind.
        drop(guard);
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
        // Only our known staging files, never recursively delete an external path.
        for profile in [VideoProfile::SceneMp4, VideoProfile::CoverageWebm, VideoProfile::CoverageMov] {
            let _ = std::fs::remove_file(self.0.join(profile.filename()));
        }
        let _ = std::fs::remove_file(self.0.join("encoder.log"));
        let _ = std::fs::remove_file(self.0.join("captions.vtt"));
        let _ = std::fs::remove_dir(&self.0);
    }
}

#[derive(Clone, Copy, Default)]
struct Telemetry {
    prior_frames: usize,
    done: usize,
    frame: f32,
    active_frame_s: f64,
    parked: bool,
    encoding: bool,
}

#[derive(Default)]
struct JobControl {
    cancelled: AtomicBool,
    cancel_observed: AtomicBool,
    pause_requested: AtomicBool,
    status: Mutex<Telemetry>,
    encoder: Mutex<Option<StopGuard>>,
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

    // A paused producer no longer writes to the pipe, so it cannot discover
    // a dead encoder through BrokenPipe. Poll only while paused or stopping.
    fn check_encoder(&self, input_open: bool) -> Result<()> {
        let mut slot = self.encoder.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(guard) = slot.as_mut() {
            guard.check_exit(input_open)?;
        }
        Ok(())
    }

    // Only the worker acknowledges cancellation. A late click cannot turn
    // a file collision, host failure or completed publication into a cancel.
    fn check_cancelled(&self) -> Result<()> {
        if let Err(cancel) = check(&self.cancelled) {
            self.check_encoder(false)?;
            self.cancel_observed.store(true, Ordering::Relaxed);
            return Err(cancel);
        }
        Ok(())
    }

    fn finish(&self, result: Result<String>) -> VideoResult {
        result.map_err(|message| if self.cancel_observed.load(Ordering::Relaxed) { VideoError::Cancelled } else { VideoError::Failed(message) })
    }

    fn wait_at_boundary(&self) -> Result<()> {
        self.check_cancelled()?;
        while self.requested() {
            self.record(|s| s.parked = true);
            if let Err(error) = self.check_encoder(true).and_then(|()| self.check_cancelled()) {
                self.record(|s| s.parked = false);
                return Err(error);
            }
            std::thread::sleep(POLL);
        }
        self.record(|s| s.parked = false);
        self.check_cancelled()
    }

    fn begin_output(&self, completed_frames: usize) {
        self.record(|s| *s = Telemetry { prior_frames: completed_frames, ..Telemetry::default() });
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
    document: std::sync::Weak<solidcraft_engine::doc::Document>,
    transfer: mpsc::Sender<Result<VideoHost>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum VideoError {
    Cancelled,
    Failed(String),
}

pub(crate) type VideoResult = std::result::Result<String, VideoError>;

/// Ordered per request. A pair starts together and publishes individually.
/// The range and indexes refer to the original zero-based list. Only a
/// Published event confirms a file. Finished carries the task result (the
/// last path on success). A disconnect before Finished is a worker failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum OutputEvent {
    Started(Range<usize>),
    /// The optional digest covers the staged file just before linking it.
    /// Recheck the file before trusting a path that may since have changed.
    Published {
        index: usize,
        receipt: Option<FileReceipt>,
    },
    Finished(VideoResult),
}

pub(crate) struct Task {
    control: Arc<JobControl>,
    total: usize,
    rx: mpsc::Receiver<VideoResult>,
    pending_host: Option<PendingHost>,
}
impl Task {
    pub(crate) fn preparing(&self) -> bool {
        self.pending_host.is_some()
    }

    pub(crate) fn cancel(&self) {
        self.control.cancelled.store(true, Ordering::Release);
        if let Some(guard) = self.control.encoder.lock().unwrap_or_else(|e| e.into_inner()).as_mut()
            && !matches!(guard.child.try_wait(), Ok(Some(_)))
        {
            guard.signalled |= guard.child.kill().is_ok();
        }
    }

    pub(crate) fn set_paused(&self, paused: bool) {
        self.control.pause_requested.store(paused, Ordering::Release);
    }

    pub(crate) fn progress(&self) -> Progress {
        progress(&self.control, self.total)
    }
    pub(crate) fn poll(&self) -> Option<VideoResult> {
        match self.rx.try_recv() {
            Ok(outcome) => Some(outcome),
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(VideoError::Failed("Penumbra video worker stopped.".into()))),
            Err(mpsc::TryRecvError::Empty) => None,
        }
    }
}
fn progress(control: &JobControl, total: usize) -> Progress {
    let s = control.snapshot();
    let pausing = control.requested();
    let cancelling = control.cancelled();
    let done = s.prior_frames + s.done;
    let completed = (done as f64 + f64::from(s.frame)).min(total as f64);
    // Wait for two whole frame costs. Preparation/GPU waits count; time
    // parked does not. This is a forecast, not an encoding deadline.
    let remaining = (s.done >= 2 && done < total && !pausing && !s.parked && !cancelling && !s.encoding)
        .then(|| Duration::try_from_secs_f64((total as f64 - completed) * s.active_frame_s).ok())
        .flatten();
    Progress {
        done,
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

/// Native encoder profiles. The existing MP4 picker always supplies SceneMp4.
/// Container, pixel layout, subtitle codec and render coverage travel together.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum VideoProfile {
    SceneMp4,
    CoverageWebm,
    CoverageMov,
}

impl VideoProfile {
    fn from_path(path: &Path) -> Result<Self> {
        let ext = path.extension().and_then(|s| s.to_str()).unwrap_or_default();
        if ext.eq_ignore_ascii_case("mp4") {
            Ok(Self::SceneMp4)
        } else if ext.eq_ignore_ascii_case("webm") {
            Ok(Self::CoverageWebm)
        } else if ext.eq_ignore_ascii_case("mov") {
            Ok(Self::CoverageMov)
        } else {
            Err("Choose an MP4, WebM or MOV destination.".into())
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Self::SceneMp4 => "mp4",
            Self::CoverageWebm => "webm",
            Self::CoverageMov => "mov",
        }
    }

    fn filename(self) -> String {
        format!("movie.{}", self.extension())
    }

    fn subtitles(self) -> &'static str {
        if self == Self::CoverageWebm { "webvtt" } else { "mov_text" }
    }

    fn encoder_args(self) -> &'static [&'static str] {
        match self {
            Self::SceneMp4 => &[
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
            ],
            // Convert colour separately, then restore the original 8-bit coverage.
            // '+' makes FFmpeg reject encoder pixel format substitutions.
            Self::CoverageWebm => &[
                "-an",
                "-c:v",
                "libvpx-vp9",
                "-threads",
                "2",
                "-vf",
                "split=2[c][a];[a]alphaextract[mask];[c]scale=iw:ih,format=yuva420p[rgb];[rgb][mask]alphamerge",
                "-lossless",
                "1",
                "-auto-alt-ref",
                "0",
                "-pix_fmt",
                "+yuva420p",
                "-f",
                "webm",
            ],
            Self::CoverageMov => &["-an", "-c:v", "qtrle", "-threads", "2", "-vf", "scale=iw:ih,format=argb", "-pix_fmt", "+argb", "-f", "mov"],
        }
    }
}

fn validate(path: &Path, size: (u32, u32), frames: usize) -> Result<VideoProfile> {
    let (w, h) = size;
    if !(1..=MAX_MP4_FRAMES).contains(&frames) {
        return Err("Penumbra video requires 1–3600 frames per export.".into());
    }
    if w < 16 || h < 16 || w % 2 != 0 || h % 2 != 0 {
        return Err("Video export requires even width and height, at least 16 pixels each.".into());
    }
    if !path.is_absolute() {
        return Err("Choose an absolute video destination.".into());
    }
    let profile = VideoProfile::from_path(path)?;
    if path.exists() {
        return Err("The video destination already exists. Choose a new name.".into());
    }
    Ok(profile)
}

pub(crate) fn open_picker_in_range(app: &mut SolveApp, selection: Value, label: &str, frames: usize, output: Option<Range<usize>>, options: Options) {
    open_picker_for_profile(app, selection, label, frames, output, options, VideoProfile::SceneMp4)
}

/// Native entry point for a caller with an explicit output profile.
/// Keep the document, revision and pending-host guards shared with MP4.
pub(crate) fn open_picker_for_profile(
    app: &mut SolveApp,
    selection: Value,
    label: &str,
    frames: usize,
    output: Option<Range<usize>>,
    options: Options,
    profile: VideoProfile,
) {
    if !crate::render_workspace::animation_video_available(app) {
        app.set_status(tr!(app, "render.gpu_unavailable").to_string(), true);
        return;
    }
    open_picker_with(app, selection, label, frames, output, (options, profile), crate::render_workspace::request_animation_video_host);
}

fn open_picker_with(
    app: &mut SolveApp,
    selection: Value,
    label: &str,
    frames: usize,
    output: Option<Range<usize>>,
    (options, profile): (Options, VideoProfile),
    request_host: impl FnOnce(&mut SolveApp) -> std::result::Result<VideoHost, &'static str> + 'static,
) {
    if let Err(message) = ExportSpan::new(frames, output.clone()) {
        app.set_status(message.to_owned(), true);
        return;
    }
    if app.animation_workspace_state.video.is_some() {
        return;
    }
    let camera = crate::viewport::inspection_camera(app);
    let document = Arc::downgrade(&app.session.doc);
    let design = app.session.uid;
    let revision = app.session.revision;
    let view = app.docs.views.active().id;
    let ext = profile.extension();
    app.pick_save(&format!("{}.{ext}", label.trim()), &[ext], move |app, path| {
        let Some(mut path) = path else { return };
        if !Path::new(&path).extension().is_some_and(|suffix| suffix.eq_ignore_ascii_case(ext)) {
            path.push('.');
            path.push_str(ext);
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
        let row = outputs::Output { path, size: options.size, profile };
        let request = VideoRequest { selection, frames, output, options, camera, pair_starts: vec![], verify_files: false };
        if let Err(e) = start_outputs(app, request, &[row], request_host) {
            app.set_status(e, true);
        }
    });
}

/// One source study, trim and camera for every output in this export.
pub(crate) struct VideoRequest {
    pub(crate) selection: Value,
    pub(crate) frames: usize,
    pub(crate) output: Option<Range<usize>>,
    pub(crate) options: Options,
    pub(crate) camera: solidcraft_viewport::Camera,
    /// Sorted zero-based starts of disjoint equal-size WebM + MOV pairs.
    /// Each pair shares one render pass and encoder. Both encodings must
    /// finish before publication. Progress counts input frames once per
    /// pass. Each file retains its own index and publication receipt.
    pub(crate) pair_starts: Vec<usize>,
    /// Read each encoded file once to identify its bytes in Published.
    /// The single-file picker does not consume receipts and skips this I/O.
    pub(crate) verify_files: bool,
}

/// Run through the app's existing task and pending-host lifecycle. Reading
/// the event stream is optional and never consumes the app's completion.
/// At most eight starts, eight file receipts and one terminal event.
pub(crate) fn start_outputs(
    app: &mut SolveApp,
    request: VideoRequest,
    rows: &[outputs::Output],
    request_host: impl FnOnce(&mut SolveApp) -> std::result::Result<VideoHost, &'static str>,
) -> Result<mpsc::Receiver<OutputEvent>> {
    if app.animation_workspace_state.video.is_some() {
        return Err("Video export already active.".into());
    }
    let VideoRequest { selection, frames, output, options, camera, pair_starts, verify_files } = request;
    let span = ExportSpan::new(frames, output)?;
    let per_output = span.output_frames();
    let mut prepared = outputs::preflight(rows, per_output, &options)?;
    let groups = outputs::groups(rows, &pair_starts)?;
    let total = per_output.checked_mul(groups.len()).ok_or("Video frame count overflow.")?;
    let shared = match request_host(app) {
        Ok(host) => Some(host),
        Err("render.gpu_path_preparing") => {
            app.set_status(tr!(app, "render.gpu_path_preparing").to_owned(), false);
            None
        }
        Err(reason) => return Err(app.tr_by_id(reason).to_owned()),
    };
    let mut source = app.session.scratch();
    let (transfer, receiver) = mpsc::channel();
    let pending_host = shared.is_none().then(|| PendingHost {
        design: app.session.uid,
        view: app.docs.views.active().id,
        revision: app.session.revision,
        document: Arc::downgrade(&app.session.doc),
        transfer,
    });
    let scope = solidcraft_engine::io::vfs::current_scope();
    let control = Arc::new(JobControl::default());
    let worker = control.clone();
    let (tx, rx) = mpsc::channel();
    let (events, updates) = mpsc::channel();
    solidcraft_engine::kernel::kernel_thread("penumbra-video")
        .spawn(move || {
            let outcome = solidcraft_engine::io::vfs::scoped(scope, || {
                let host = shared.map_or_else(|| await_video_host(&receiver, &worker), Ok)?;
                worker.wait_at_boundary()?;
                source.register_render_job_host(host).map_err(|e| e.to_string())?;
                if prepared.len() > 1 {
                    preflight_profiles(&source, &prepared, &selection, span, camera, &worker)?;
                }
                for (index, range) in groups.into_iter().enumerate() {
                    let start = range.start;
                    let group = prepared.get(range.clone()).ok_or("Missing video group.")?;
                    let (path, opts, _) = group.first().ok_or("Missing video destination.")?;
                    let targets = Targets {
                        first_index: start,
                        first: Path::new(path),
                        companion: group.get(1).map(|row| Path::new(&row.0)),
                        verify_files,
                        published: &|index, receipt| {
                            let _ = events.send(OutputEvent::Published { index, receipt });
                        },
                    };
                    worker.begin_output(index * per_output);
                    worker.wait_at_boundary()?;
                    let _ = events.send(OutputEvent::Started(range));
                    if prepared.len() == 1 {
                        encode_group(&mut source, &selection, targets, span, opts, camera, &worker)?;
                    } else {
                        encode_group(&mut source.scratch(), &selection, targets, span, opts, camera, &worker)?;
                    }
                }
                prepared.pop().map(|row| row.0).ok_or_else(|| "Video export has no outputs.".to_owned())
            });
            let outcome = worker.finish(outcome);
            let _ = events.send(OutputEvent::Finished(outcome.clone()));
            let _ = tx.send(outcome);
        })
        .map_err(|e| e.to_string())?;
    app.animation_workspace_state.video = Some(Task { control, total, rx, pending_host });
    Ok(updates)
}

// Receipts use zero-based row indices. Diagnostics use the same one-based
// numbering as the path checks, even when two files share a render pass.
fn output_error(index: usize, profile: VideoProfile, cause: impl std::fmt::Display) -> String {
    let format = match profile {
        VideoProfile::SceneMp4 => "MP4",
        VideoProfile::CoverageWebm => "WebM",
        VideoProfile::CoverageMov => "MOV",
    };
    format!("Video output {} ({format}): {cause}", index + 1)
}

fn preflight_profiles(
    source: &solidcraft_engine::Session,
    prepared: &[(String, Options, VideoProfile)],
    selection: &Value,
    span: ExportSpan,
    camera: solidcraft_viewport::Camera,
    worker: &JobControl,
) -> Result<()> {
    // A preset can modify its scratch document. Give each row a fresh copy.
    let validate = |opts: &Options, profile| -> Result<()> {
        let request = plan(&mut source.scratch(), opts, camera, profile)?;
        let setup: RenderSetup = serde_json::from_value(request["settings"].clone()).map_err(|e| e.to_string())?;
        setup.validate().map_err(|e| e.to_string())?;
        let study = source.animation_study(selection).map_err(|e| e.to_string())?;
        check_shadow_views(&setup, study, span, worker)?;
        if let Some(study) = study.filter(|s| !s.light_muted && !s.light_keys.is_empty()) {
            let base = serde_json::from_value(request["settings"]["job"]["options"].clone()).map_err(|e| e.to_string())?;
            frame_lighting(&base, study.light_keys[0])?;
        }
        Ok(())
    };
    for (index, (_, opts, profile)) in prepared.iter().enumerate() {
        worker.wait_at_boundary()?;
        validate(opts, *profile).map_err(|e| output_error(index, *profile, e))?;
    }
    Ok(())
}

fn await_video_host(receiver: &mpsc::Receiver<Result<VideoHost>>, worker: &JobControl) -> Result<VideoHost> {
    loop {
        match receiver.recv_timeout(POLL) {
            Ok(outcome) => return outcome,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                worker.check_cancelled()?;
                return Err("Penumbra video preparation stopped.".into());
            }
            Err(mpsc::RecvTimeoutError::Timeout) => worker.check_cancelled()?,
        }
    }
}

/// Keep the saved request and its original path in the existing export task
/// while the app-owned host compiles. The GUI thread never waits for the GPU.
pub(crate) fn poll_host(app: &mut SolveApp, ctx: &egui::Context) {
    poll_host_with(app, ctx, crate::render_workspace::request_animation_video_host);
}

/// Drain the result in every workspace, including after switching documents.
pub(crate) fn tick(app: &mut SolveApp, ctx: &egui::Context) {
    poll_host(app, ctx);
    if let Some(result) = app.animation_workspace_state.video.as_ref().and_then(Task::poll) {
        app.animation_workspace_state.video = None;
        match result {
            Ok(path) => app.set_localized_status(tr!("ui.saved_to", path = crate::display_user_path(&path)), false),
            Err(VideoError::Cancelled) => {}
            Err(VideoError::Failed(error)) => app.set_status(error, true),
        }
        ctx.request_repaint();
    } else if app.animation_workspace_state.video.is_some() {
        ctx.request_repaint_after(POLL);
    }
}

fn poll_host_with(app: &mut SolveApp, ctx: &egui::Context, request_host: impl FnOnce(&mut SolveApp) -> std::result::Result<VideoHost, &'static str>) {
    let Some(pending) = app.animation_workspace_state.video.as_mut().and_then(|task| task.pending_host.take()) else {
        return;
    };
    let Some(task) = app.animation_workspace_state.video.as_ref() else { return };
    if task.control.cancelled() {
        return;
    }
    let outcome = if pending.design != app.session.uid
        || pending.view != app.docs.views.active().id
        || pending.revision != app.session.revision
        || !pending.document.ptr_eq(&Arc::downgrade(&app.session.doc))
    {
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

fn plan(s: &mut solidcraft_engine::Session, options: &Options, camera: solidcraft_viewport::Camera, profile: VideoProfile) -> Result<Value> {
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
    let coverage = profile != VideoProfile::SceneMp4;
    if !coverage {
        // This receiver contributes only to alpha. Drop it on the export
        // copy before validating the opaque shot or applying a studio.
        job.shadow_catcher = None;
    }
    setup.job = Some(RenderJob::GpuPath { options: job, transparent_background: coverage });
    if let Some(environment) = options.environment.as_deref() {
        // This is the worker's private scratch session. The source shot
        // has already been copied. Make room only here, retaining resources.
        // Never patch an existing name: omitted fields could leak into the video.
        if s.doc.render.setups.len() == solidcraft_engine::doc::render_settings::MAX_RENDER_SETUPS {
            let slot = s.doc.render.setups.keys().next().ok_or("Missing scratch shot.")?;
            let remove = json!({"name":slot,"expected_revision":s.revision});
            command(s, "render.shot.remove", &remove)?;
        }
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
    if coverage {
        let Some(RenderJob::GpuPath { options, transparent_background: true }) = &setup.job else {
            return Err("This studio cannot preserve transparent video coverage.".into());
        };
        // Surface bindings survive the studio copy. Fail the profile check
        // before an earlier MP4 can be published from this same shot.
        if options.shadow_catcher.is_some() && !setup.surfaces.is_empty() {
            return Err("A shadow catcher requires untextured bodies. Remove the surface maps or disable the shadow catcher.".into());
        }
        if !setup.optics.is_empty() {
            return Err("Transparent video coverage cannot represent physical transmission.".into());
        }
        setup.validate().map_err(|e| e.to_string())?;
    }
    Ok(json!({"settings":setup,"experimental_executor":"wavefront_v2"}))
}

/// Place the preset-generated floor once for the exact exported poses. An
/// authored stage (Scene lighting) is not part of this automatic adjustment.
fn fit_studio_ground(source: &solidcraft_engine::Session, motion: &Value, span: ExportSpan, request: &mut Value, control: &JobControl) -> Result<()> {
    use solidcraft_engine::{geom::Aabb3, render::stage::Stage};

    let mut setup: RenderSetup = serde_json::from_value(request["settings"].clone()).map_err(|error| error.to_string())?;
    if !setup.stage.iter().any(|panel| panel.id == "studio_ground") {
        return Ok(());
    }

    let mut swept = Aabb3::EMPTY;
    source
        .visit_animation_poses(
            motion,
            span.solver_pose_count(),
            span.output(),
            || control.wait_at_boundary().is_err(),
            |index, pose| {
                let subject = solidcraft_engine::product_scene::extract(pose)
                    .map_err(|error| solidcraft_engine::EngineError::Other(format!("Studio fit at timeline frame {}: {error}", index + 1)))?;
                swept = swept.union(&subject.bounds);
                Ok(())
            },
        )
        .map_err(|error| error.to_string())?;
    control.check_cancelled()?;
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

fn png(
    pose: &solidcraft_engine::Session,
    request: &Value,
    control: &JobControl,
    progress: Range<f32>,
) -> Result<(Arc<solidcraft_engine::render::job::RenderFrame>, f64)> {
    if progress.start == 0.0 {
        control.wait_at_boundary()?;
    } else {
        control.check_cancelled()?;
    }
    // Pause waits for a completed frame on this render host; do not
    // charge time spent waiting at the frame boundary to the estimate.
    let start = Instant::now();
    let mut owner = pose.scratch();
    let reply = command(&mut owner, "render.start", request)?;
    let id = serde_json::from_value(reply["job"].clone()).map_err(|e| e.to_string())?;
    let job = owner.render_job_handle(id).map_err(|e| e.to_string())?;
    wait_for_frame(
        control,
        progress,
        || {
            // The native host signals terminal state. The timeout keeps progress
            // and cancellation responsive even when the host has nothing to say.
            #[cfg(not(target_arch = "wasm32"))]
            let status = match job.wait_timeout(POLL) {
                Err(error) if error.code == solidcraft_engine::render::job::ErrorCode::TimedOut => job.status(),
                other => other,
            };
            #[cfg(target_arch = "wasm32")]
            let status = {
                std::thread::sleep(POLL);
                job.status()
            };
            status.map(|s| (s.progress, s.error)).map_err(|e| e.to_string())
        },
        || {
            let _ = job.cancel();
        },
        #[cfg(not(target_arch = "wasm32"))]
        || job.wait_work_released_timeout(POLL),
        #[cfg(target_arch = "wasm32")]
        || {
            if !job.work_released() {
                std::thread::sleep(Duration::from_millis(1));
            }
            job.work_released()
        },
    )?;
    let frame = job.frame().map_err(|e| e.to_string())?.ok_or("Penumbra did not return a frame.")?;
    Ok((frame, start.elapsed().as_secs_f64()))
}

fn wait_for_frame(
    control: &JobControl,
    progress: Range<f32>,
    mut wait: impl FnMut() -> Result<(RenderProgress, Option<JobError>)>,
    mut cancel: impl FnMut(),
    mut wait_release: impl FnMut() -> bool,
) -> Result<()> {
    use solidcraft_engine::render::job::Phase;
    let mut cancelling = false;
    loop {
        if control.cancelled() && !cancelling {
            cancel();
            cancelling = true;
        }
        let (state, error) = wait()?;
        control.record(|s| {
            if state.total > 0 {
                let fraction = (state.done as f64 / state.total as f64).min(0.99) as f32;
                s.frame = s.frame.max(progress.start + fraction * (progress.end - progress.start));
            }
        });
        if state.phase.terminal() {
            // Terminal status can precede the drop of the work lease. Waiting
            // for terminal status again would return immediately and spin.
            while !wait_release() {}
            if state.phase != Phase::Failed {
                control.check_cancelled()?;
            }
            if state.phase != Phase::Completed {
                return Err(error.map_or_else(|| "Penumbra did not complete the frame.".into(), |e| e.to_string()));
            }
            return Ok(());
        }
    }
}

// Penumbra PNGs carry straight alpha. Weight the display colours by
// coverage before the dissolve, then return to straight alpha for FFmpeg.
// The largest numerator including rounding is 255 * 255 * 65536 + 255 * 32768.
fn blend_coverage(a: &mut [u8], b: &[u8], weight: u32) {
    let x = u32::from(a[3]) * (65536 - weight);
    let y = u32::from(b[3]) * weight;
    let sum = x + y;
    a[3] = ((sum + 32768) >> 16) as u8;
    if a[3] == 0 {
        a[..3].fill(0);
    } else {
        for c in 0..3 {
            a[c] = ((u32::from(a[c]) * x + u32::from(b[c]) * y + sum / 2) / sum) as u8;
        }
    }
}

// A display-referred dissolve between the two finished Penumbra pictures.
// Keep the original PNG channel layout throughout the FFmpeg image pipe.
fn dissolve(outgoing: Vec<u8>, incoming: &[u8], mix: f64, control: &JobControl) -> Result<Vec<u8>> {
    use image::{ImageEncoder, ImageFormat, codecs::png::PngEncoder};
    control.check_cancelled()?;
    let a = image::load_from_memory_with_format(&outgoing, ImageFormat::Png).map_err(|e| e.to_string())?;
    // The caller copied this PNG to release the first render lease. Its
    // storage need not overlap the second full-size decoded image.
    drop(outgoing);
    control.check_cancelled()?;
    let b = image::load_from_memory_with_format(incoming, ImageFormat::Png).map_err(|e| e.to_string())?;
    let (w, h, color) = (a.width(), a.height(), a.color());
    if !matches!(color, image::ColorType::Rgb8 | image::ColorType::Rgba8) || (w, h, color) != (b.width(), b.height(), b.color()) {
        return Err("Incompatible Penumbra crossfade pictures.".into());
    }
    if !(0.0..=1.0).contains(&mix) {
        return Err("Invalid Penumbra crossfade weight.".into());
    }
    let mut pixels = a.into_bytes();
    let weight = (mix * 65536.0).round() as u32;
    for (lhs, rhs) in pixels.chunks_mut(65536).zip(b.as_bytes().chunks(65536)) {
        control.check_cancelled()?;
        if color == image::ColorType::Rgba8 {
            for (x, y) in lhs.chunks_exact_mut(4).zip(rhs.chunks_exact(4)) {
                blend_coverage(x, y, weight);
            }
        } else {
            for (x, y) in lhs.iter_mut().zip(rhs) {
                *x = ((u32::from(*x) * (65536 - weight) + u32::from(*y) * weight + 32768) >> 16) as u8;
            }
        }
    }
    // Keep only the blended pixels while allocating the output PNG.
    drop(b);
    control.check_cancelled()?;
    let mut result = Vec::new();
    PngEncoder::new(&mut result).write_image(&pixels, w, h, color.into()).map_err(|e| e.to_string())?;
    control.check_cancelled()?;
    Ok(result)
}

/// Sample exactly the exported poses. An annotation already active at In
/// begins at zero, even when its original start was between two poses.
fn caption_track(study: &solidcraft_engine::doc::motion::MotionStudy, span: ExportSpan) -> Option<String> {
    if !study.markers.iter().any(|marker| marker.caption_duration.is_some()) {
        return None;
    }
    let timestamp = |frame: usize| {
        let ms = frame * 1000 / FPS as usize;
        format!("00:{:02}:{:02}.{:03}", ms / 60000, ms / 1000 % 60, ms % 1000)
    };
    let mut track = String::new();
    let mut frames = span.output().enumerate().peekable();
    let at = |i: usize| study.caption_at(i as f64 / (span.solver_pose_count() - 1) as f64);
    while let Some((start, i)) = frames.next() {
        let Some(marker) = at(i) else { continue };
        while frames.peek().is_some_and(|&(_, next)| at(next) == Some(marker)) {
            frames.next();
        }
        let end = frames.peek().map_or(span.output_frames(), |&(index, _)| index);
        let text = marker.name.trim().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        track.push_str(&format!("{} --> {}\n{text}\n\n", timestamp(start), timestamp(end)));
    }
    (!track.is_empty()).then(|| format!("WEBVTT\n\n{track}"))
}

// Rebuild the rig from the immutable shot for every pose. In particular,
// a second camera during a dissolve must not append the same light twice.
fn frame_lighting(base: &GpuJob, key: solidcraft_engine::doc::study_light::LightKey) -> Result<Value> {
    use solidcraft_engine::render::job::{DirectionalLightOptions, DirectionalLights};
    if base.shadow_catcher.is_some() {
        return Err("A shadow catcher requires implicit sunlight. Mute the animated light track or use scene MP4.".into());
    }
    let mut rig = base.lighting.unwrap_or_default();
    let mut lights: Vec<_> = rig.directional_lights.iter().copied().collect();
    if base.lighting.is_none() && base.environment.is_none() && base.hdr.is_none() {
        // Match wavefront::lighting's implicit setup when moving to explicit lights.
        rig.environment = [0.08; 3];
        lights.push(DirectionalLightOptions { direction: [0., 0.6, 0.8], color: [1.; 3], intensity: 1.4 });
    }
    lights.push(DirectionalLightOptions { direction: key.direction(), color: [1.; 3], intensity: key.intensity });
    rig.directional_lights = DirectionalLights::new(&lights).map_err(|e| e.to_string())?;
    rig.validate().map_err(|e| e.to_string())?;
    serde_json::to_value(rig).map_err(|e| e.to_string())
}

struct Targets<'a> {
    first_index: usize,
    first: &'a Path,
    companion: Option<&'a Path>,
    verify_files: bool,
    published: &'a dyn Fn(usize, Option<FileReceipt>),
}

struct StagedVideo<'a> {
    path: &'a Path,
    profile: VideoProfile,
    workspace: Workspace,
    staged: PathBuf,
}

impl<'a> StagedVideo<'a> {
    fn new(path: &'a Path, profile: VideoProfile) -> Result<Self> {
        let workspace = Workspace::new(path.parent().ok_or("Missing video destination directory.")?)?;
        let staged = workspace.0.join(profile.filename());
        Ok(Self { path, profile, workspace, staged })
    }

    fn append(&self, encoder: &mut Command, captions: bool) {
        // FFmpeg output options, including the subtitle codec and stream
        // maps, apply only to the next output file.
        encoder.args(["-map", "0:v:0"]);
        if captions {
            encoder.args(["-map", "1:s:0", "-c:s", self.profile.subtitles(), "-disposition:s:0", "default"]);
        }
        encoder.args(self.profile.encoder_args()).arg(&self.staged);
    }
}

#[cfg(test)]
fn encode(
    source: &mut solidcraft_engine::Session,
    motion: &Value,
    path: &Path,
    span: ExportSpan,
    options: &Options,
    camera: solidcraft_viewport::Camera,
    control: &JobControl,
) -> Result<()> {
    encode_group(
        source,
        motion,
        Targets { first_index: 0, first: path, companion: None, verify_files: false, published: &|_, _| {} },
        span,
        options,
        camera,
        control,
    )
}

// Resolve exactly the views that reach Penumbra. At the start of a
// dissolve only the outgoing camera contributes. A gap uses the shot.
fn frame_views(
    study: Option<&solidcraft_engine::doc::motion::MotionStudy>,
    fraction: f64,
    fixed: solidcraft_viewport::Camera,
) -> (solidcraft_viewport::Camera, Option<(solidcraft_viewport::Camera, f64)>) {
    let incoming = study.and_then(|s| s.camera_at(fraction));
    let fade = study.and_then(|s| s.camera_clips.as_ref()?.crossfade_at(fraction * f64::from(s.steps)));
    let first = fade.map(|(camera, _)| camera).or(incoming).unwrap_or(fixed);
    let next = fade.filter(|(camera, mix)| *mix > 0.0 && Some(*camera) != incoming).map(|(_, mix)| (incoming.unwrap_or(fixed), mix));
    (first, next)
}

fn check_shadow_views(
    setup: &RenderSetup,
    study: Option<&solidcraft_engine::doc::motion::MotionStudy>,
    span: ExportSpan,
    control: &JobControl,
) -> Result<()> {
    let Some(RenderJob::GpuPath { options, .. }) = &setup.job else { return Ok(()) };
    let Some(receiver) = options.shadow_catcher else { return Ok(()) };
    for i in span.output() {
        control.check_cancelled()?;
        let fraction = i as f64 / (span.solver_pose_count() - 1) as f64;
        let (first, next) = frame_views(study, fraction, setup.camera);
        if !receiver.admits_camera(&first) || next.is_some_and(|(camera, _)| !receiver.admits_camera(&camera)) {
            return Err(format!("Frame {}: the shadow catcher needs a downward view from above the receiver.", i + 1));
        }
    }
    Ok(())
}

fn publish_group(
    targets: &Targets<'_>,
    first: &StagedVideo<'_>,
    companion: Option<&StagedVideo<'_>>,
    frames: usize,
    control: &JobControl,
) -> Result<()> {
    let files = || std::iter::once(first).chain(companion).enumerate();
    let mut receipts = Vec::with_capacity(2);
    // Validate the entire encoder result first. Publication is atomic per
    // file. A late collision cannot revoke a receipt or replace a new file.
    for (offset, file) in files() {
        let index = targets.first_index + offset;
        let metadata = std::fs::metadata(&file.staged).map_err(|e| output_error(index, file.profile, e))?;
        if !metadata.is_file() || metadata.len() == 0 || control.snapshot().done != frames {
            return Err(output_error(index, file.profile, "The video is incomplete."));
        }
        let receipt = if targets.verify_files {
            control.check_cancelled()?;
            let reader = std::fs::File::open(&file.staged).map_err(|e| output_error(index, file.profile, e))?;
            // Resume is disabled while finishing an encoding. A pause
            // racing the last frame belongs to the next group, if any.
            Some(receipt::measure(reader, metadata.len(), || control.check_cancelled()).map_err(|e| output_error(index, file.profile, e))?)
        } else {
            None
        };
        receipts.push(receipt);
    }
    for ((offset, file), receipt) in files().zip(receipts) {
        control.check_cancelled()?;
        let index = targets.first_index + offset;
        std::fs::hard_link(&file.staged, file.path)
            .map_err(|e| output_error(index, file.profile, format_args!("Could not publish the video: {e}")))?;
        (targets.published)(index, receipt);
    }
    Ok(())
}

fn encode_group(
    source: &mut solidcraft_engine::Session,
    motion: &Value,
    targets: Targets<'_>,
    span: ExportSpan,
    options: &Options,
    camera: solidcraft_viewport::Camera,
    control: &JobControl,
) -> Result<()> {
    let started = Instant::now();
    let trace = std::env::var_os("SOLIDCRAFT_VIDEO_TIMING").is_some_and(|v| v == "1");
    let frames = span.output_frames();
    let validate_row = |index, path: &Path| {
        validate(path, options.size, frames).map_err(|e| match VideoProfile::from_path(path) {
            Ok(profile) => output_error(index, profile, e),
            Err(_) => e,
        })
    };
    let profile = validate_row(targets.first_index, targets.first)?;
    let first_error = |e: String| output_error(targets.first_index, profile, e);
    let mut request = plan(source, options, camera, profile).map_err(first_error)?;
    let camera_study = source.animation_study(motion).map_err(|e| output_error(targets.first_index, profile, e))?.cloned();
    let setup: RenderSetup = serde_json::from_value(request["settings"].clone()).map_err(|e| output_error(targets.first_index, profile, e))?;
    check_shadow_views(&setup, camera_study.as_ref(), span, control).map_err(first_error)?;
    let fixed_camera = setup.camera;
    if options.environment.is_some() {
        fit_studio_ground(source, motion, span, &mut request, control).map_err(first_error)?;
    }
    let animated = if let Some(study) = camera_study.as_ref().filter(|s| !s.light_muted && !s.light_keys.is_empty()) {
        let base: GpuJob =
            serde_json::from_value(request["settings"]["job"]["options"].clone()).map_err(|e| output_error(targets.first_index, profile, e))?;
        // Reject a full rig before starting the encoder.
        frame_lighting(&base, study.light_keys[0]).map_err(first_error)?;
        Some((study, base))
    } else {
        None
    };
    let first = StagedVideo::new(targets.first, profile).map_err(first_error)?;
    let companion = targets
        .companion
        .map(|path| {
            let index = targets.first_index + 1;
            let profile = validate_row(index, path)?;
            StagedVideo::new(path, profile).map_err(|e| output_error(index, profile, e))
        })
        .transpose()?;
    let files = || std::iter::once(&first).chain(companion.iter());
    let log_path = first.workspace.0.join("encoder.log");
    let log = std::fs::File::create_new(&log_path).map_err(|e| e.to_string())?;
    let mut encoder = Command::new("ffmpeg");
    encoder
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-n", "-f", "image2pipe", "-framerate"])
        .arg(FPS.to_string())
        .args(["-c:v", "png", "-i", "pipe:0"]);
    let track = camera_study.as_ref().and_then(|study| caption_track(study, span));
    if let Some(track) = &track {
        let captions = first.workspace.0.join("captions.vtt");
        std::fs::File::create_new(&captions).and_then(|mut file| file.write_all(track.as_bytes())).map_err(|e| e.to_string())?;
        encoder.args(["-f", "webvtt", "-i"]).arg(captions);
    }
    for file in files() {
        file.append(&mut encoder, track.is_some());
    }
    let ffmpeg = encoder
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
        .map_err(|e| format!("Could not start FFmpeg (required for video): {e}"))?;
    let (child, mut input) = EncoderLease::attach(control, ffmpeg)?;
    // The editor timeline has an inclusive endpoint; the video's exact duration uses [0, frames).
    let prepared = started.elapsed();
    let mut pipe_wait = Duration::ZERO;
    let mut render_time = 0.0;
    let rendered = source.visit_animation_poses(
        motion,
        span.solver_pose_count(),
        span.output(),
        || control.cancelled(),
        |i, pose| {
            let fraction = i as f64 / (span.solver_pose_count() - 1) as f64;
            let (first, dual) = frame_views(camera_study.as_ref(), fraction, fixed_camera);
            let fail = |e: String| solidcraft_engine::EngineError::Other(format!("Frame {}: {e}", i + 1));
            if let Some((study, base)) = &animated {
                let key = solidcraft_engine::doc::study_light::sample(&study.light_keys, fraction * f64::from(study.steps))
                    .ok_or_else(|| fail("Missing animation light sample".into()))?;
                request["settings"]["job"]["options"]["lighting"] = frame_lighting(base, key).map_err(fail)?;
            }
            let render = |request: &mut Value, camera: solidcraft_viewport::Camera, progress| {
                request["settings"]["camera"] = serde_json::to_value(camera).map_err(|e| e.to_string())?;
                png(pose, request, control, progress)
            };
            let (frame, mut elapsed) = render(&mut request, first, 0.0..if dual.is_some() { 0.5 } else { 1.0 }).map_err(fail)?;
            let dissolved;
            let picture = if let Some((incoming, mix)) = dual {
                // Release the outgoing render reservation before starting the second view.
                let outgoing = frame.png().to_vec();
                drop(frame);
                let (next, seconds) = render(&mut request, incoming, 0.5..1.0).map_err(fail)?;
                let start = Instant::now();
                dissolved = dissolve(outgoing, next.png(), mix, control).map_err(fail)?;
                elapsed += seconds + start.elapsed().as_secs_f64();
                dissolved.as_slice()
            } else {
                frame.png()
            };
            // Penumbra emits PNG. Its IHDR must contain eight-bit RGBA
            // for coverage profiles, never synthesize an opaque alpha plane.
            if profile != VideoProfile::SceneMp4 && picture.get(24..26) != Some(&[8, 6][..]) {
                return Err(fail("Penumbra returned a frame without RGBA coverage.".into()));
            }
            // FFmpeg runs concurrently. This is the caller's pipe latency,
            // including backpressure, not the encoder's CPU time.
            let writing = Instant::now();
            if let Err(e) = input.write_all(picture) {
                if e.kind() == std::io::ErrorKind::BrokenPipe && child.interrupted() {
                    control.check_cancelled().map_err(fail)?;
                }
                return Err(fail(format!("FFmpeg input: {e}")));
            }
            let output_index = span.output_index(i).ok_or_else(|| solidcraft_engine::EngineError::Other("Frame outside export range.".into()))?;
            let write_time = writing.elapsed();
            render_time += elapsed;
            pipe_wait += write_time;
            control.complete_frame(output_index, elapsed + write_time.as_secs_f64());
            if trace {
                eprintln!(
                    "solidcraft.video frame={} output={} render_us={:.0} pipe_us={} bytes={}",
                    i,
                    output_index,
                    elapsed * 1e6,
                    write_time.as_micros(),
                    picture.len()
                );
            }
            // Park only after the current frame has reached the encoder.
            // A requested pause never discards a completed frame.
            control.wait_at_boundary().map_err(solidcraft_engine::EngineError::Other)?;
            Ok(())
        },
    );
    let closing = Instant::now();
    drop(input);
    // The pose visitor only accepts a boolean. Resolve the cause on the
    // worker while the encoder status is still available.
    if matches!(&rendered, Err(solidcraft_engine::EngineError::Cancelled(_))) {
        control.check_cancelled()?;
    }
    rendered.map_err(|e| e.to_string())?;
    control.record(|s| s.encoding = true);
    let result = loop {
        if let Some(result) = child.try_wait()? {
            break result;
        }
        control.check_cancelled()?;
        std::thread::sleep(POLL);
    };
    let drain = closing.elapsed();
    if !result.success() {
        if child.interrupted() {
            control.check_cancelled()?;
        }
        use std::io::Read;
        let mut detail = String::new();
        if let Ok(file) = std::fs::File::open(&log_path) {
            let _ = file.take(4096).read_to_string(&mut detail);
        }
        return Err(format!("FFmpeg did not encode the video: {}", detail.trim()));
    }
    control.check_cancelled()?;
    // The encoder has exited successfully. A pause during verification
    // must not mistake it for a process that died with an open input.
    drop(child);
    publish_group(&targets, &first, companion.as_ref(), frames, control)?;
    if trace {
        // Total includes pose evaluation, pauses and publication. Drain includes
        // the polling interval and is independent of per-frame input writes.
        eprintln!(
            "solidcraft.video frames={} setup_us={} render_us={:.0} pipe_us={} drain_us={} wall_us={}",
            frames,
            prepared.as_micros(),
            render_time * 1e6,
            pipe_wait.as_micros(),
            drain.as_micros(),
            started.elapsed().as_micros()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    fn idle_encoder() -> Child {
        // Keep the read end open without consuming a frame. Bound failures
        // independently of the cancellation path under test.
        Command::new("sleep").arg("8").stdin(Stdio::piped()).spawn().unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn encoder_cancel_breaks_backpressure_and_releases_the_worker_slot() {
        let control = Arc::new(JobControl::default());
        let task = Task { control: control.clone(), total: 1, rx: mpsc::channel().1, pending_host: None };
        let (lease, mut input) = EncoderLease::attach(&control, idle_encoder()).unwrap();
        assert!(lease.try_wait().unwrap().is_none());
        let (started, writing) = mpsc::channel();
        let writer = std::thread::spawn(move || {
            let frame = vec![0; 8 * 1024 * 1024];
            started.send(()).unwrap();
            input.write_all(&frame)
        });
        writing.recv().unwrap();
        assert!(!writer.is_finished());
        task.cancel();
        task.cancel();
        assert!(writer.join().unwrap().is_err());
        let status = control.encoder.lock().unwrap().as_mut().unwrap().child.wait().unwrap();
        assert!(!status.success(), "encoder exited naturally instead of being stopped");
        assert!(lease.interrupted());
        drop(lease);
        assert!(control.encoder.lock().unwrap().is_none());
        assert!(control.cancelled());
    }

    #[cfg(unix)]
    #[test]
    fn encoder_failure_before_boundary_cancel_keeps_the_exit_status() {
        let control = Arc::new(JobControl::default());
        let task = Task { control: control.clone(), total: 1, rx: mpsc::channel().1, pending_host: None };
        let child = Command::new("sh").args(["-c", "exit 17"]).stdin(Stdio::piped()).spawn().unwrap();
        let (_lease, _input) = EncoderLease::attach(&control, child).unwrap();
        let status = control.encoder.lock().unwrap().as_mut().unwrap().child.wait().unwrap();
        assert_eq!(status.code(), Some(17));
        task.cancel();
        let result = control.finish(control.wait_at_boundary().map(|()| String::new()));
        assert!(matches!(result, Err(VideoError::Failed(e)) if e.contains("17")));
    }

    #[cfg(unix)]
    #[test]
    fn paused_video_notices_encoder_exit_and_distinguishes_a_live_cancel() {
        for cancel in [false, true] {
            let control = Arc::new(JobControl::default());
            let task = Task { control: control.clone(), total: 1, rx: mpsc::channel().1, pending_host: None };
            let child = Command::new("sh").args(["-c", "read line; exit 17"]).stdin(Stdio::piped()).spawn().unwrap();
            let (_lease, mut input) = EncoderLease::attach(&control, child).unwrap();
            task.set_paused(true);
            let worker = control.clone();
            let (tx, rx) = mpsc::channel();
            let thread = std::thread::spawn(move || {
                let result = worker.finish(worker.wait_at_boundary().map(|()| String::new()));
                let _ = tx.send(result);
            });
            let deadline = Instant::now() + Duration::from_secs(3);
            while !control.snapshot().parked && Instant::now() < deadline {
                std::thread::yield_now();
            }
            let parked = control.snapshot().parked;
            if cancel {
                task.cancel();
            } else {
                input.write_all(b"finish\n").unwrap();
            }
            let result = rx.recv_timeout(Duration::from_secs(3));
            task.set_paused(false);
            thread.join().unwrap();
            assert!(parked);
            assert!(!control.snapshot().parked);
            if cancel {
                assert_eq!(result.unwrap(), Err(VideoError::Cancelled));
            } else {
                assert!(matches!(result.unwrap(), Err(VideoError::Failed(e)) if e.contains("17")));
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn encoder_cancel_before_registration_cannot_leave_a_process_attached() {
        let control = Arc::new(JobControl::default());
        let task = Task { control: control.clone(), total: 1, rx: mpsc::channel().1, pending_host: None };
        drop(task);
        assert!(matches!(EncoderLease::attach(&control, idle_encoder()), Err(e) if e.contains("cancelled")));
        assert!(control.encoder.lock().unwrap().is_none());
    }

    #[test]
    fn frame_wait_keeps_the_lease_until_release_even_when_cancelled() {
        use solidcraft_engine::render::job::{Phase, Progress};
        for cancelled in [false, true] {
            let control = JobControl::default();
            let mut phases = [Phase::Running, Phase::Running, Phase::Completed].into_iter();
            let mut cancellations = 0;
            let mut checks = 0;
            let result = wait_for_frame(
                &control,
                0.0..0.5,
                || {
                    let phase = phases.next().unwrap();
                    control.cancelled.store(cancelled, Ordering::Release);
                    Ok((Progress { phase, done: 1, total: 2 }, None))
                },
                || cancellations += 1,
                || {
                    checks += 1;
                    checks == 2
                },
            );
            assert_eq!(control.snapshot().frame, 0.25);
            assert_eq!(checks, 2);
            assert_eq!(cancellations, usize::from(cancelled));
            assert_eq!(result, check(&control.cancelled));
        }
    }

    #[test]
    fn frame_wait_honours_cancel_during_terminal_release() {
        use solidcraft_engine::render::job::{Phase, Progress};
        let control = JobControl::default();
        let mut waits = 0;
        let result = wait_for_frame(
            &control,
            0.0..1.0,
            || Ok((Progress { phase: Phase::Completed, done: 1, total: 1 }, None)),
            || panic!("terminal job"),
            || {
                control.cancelled.store(true, Ordering::Release);
                waits += 1;
                waits == 2
            },
        );
        assert_eq!(waits, 2, "cancellation cannot bypass the work lease");
        assert!(result.unwrap_err().contains("cancelled"));
    }

    #[test]
    fn crossfade_straight_alpha_preserves_colour_without_hidden_edge_tints() {
        for (mut a, b, expected) in [
            ([255, 0, 0, 255], [0, 0, 255, 0], [255, 0, 0, 128]),
            ([255, 0, 0, 0], [0, 0, 255, 255], [0, 0, 255, 128]),
            ([255, 0, 0, 128], [0, 0, 255, 64], [170, 0, 85, 96]),
            ([255, 0, 0, 0], [0, 0, 255, 0], [0; 4]),
            ([255; 4], [255; 4], [255; 4]),
        ] {
            blend_coverage(&mut a, &b, 32768);
            assert_eq!(a, expected);
        }
        // Every opaque red/green pair must still use the original rounding.
        for weight in [0, 1, 16384, 32768, 49152, 65535, 65536] {
            for channel in 0..=255u8 {
                let mut a = [channel, 255 - channel, 255, 255];
                blend_coverage(&mut a, &[255 - channel, channel, 255, 255], weight);
                let old = |x: u8| ((u32::from(x) * (65536 - weight) + u32::from(255 - x) * weight + 32768) >> 16) as u8;
                assert_eq!(a, [old(channel), old(255 - channel), 255, 255]);
            }
        }
    }

    #[test]
    fn crossfade_blends_final_pixels_and_checks_cancellation_before_decoding() {
        use image::{ImageEncoder, codecs::png::PngEncoder};
        let encode_pixel = |pixel: [u8; 4]| {
            let mut png = Vec::new();
            PngEncoder::new(&mut png).write_image(&pixel, 1, 1, image::ExtendedColorType::Rgba8).unwrap();
            png
        };
        let a = encode_pixel([10, 0, 40, 255]);
        let b = encode_pixel([110, 200, 0, 255]);
        let png = dissolve(a.clone(), &b, 0.25, &JobControl::default()).unwrap();
        assert_eq!(image::load_from_memory(&png).unwrap().as_bytes(), &[35, 50, 30, 255]);
        let clear = encode_pixel([255, 0, 0, 0]);
        let png = dissolve(a.clone(), &clear, 0.5, &JobControl::default()).unwrap();
        assert_eq!(image::load_from_memory(&png).unwrap().as_bytes(), &[10, 0, 40, 128]);
        for bad in [f64::NAN, -0.01, 1.01] {
            assert!(dissolve(a.clone(), &b, bad, &JobControl::default()).is_err());
        }
        let stopped = JobControl { cancelled: AtomicBool::new(true), ..JobControl::default() };
        assert!(dissolve(Vec::new(), &[], 0.5, &stopped).unwrap_err().contains("cancelled"));
        assert!(stopped.cancel_observed.load(Ordering::Relaxed));
    }

    #[test]
    #[ignore = "native Penumbra and FFmpeg integration"]
    fn native_crossfade_inside_trim_renders_two_cameras_as_one_frame() {
        let (mut source, _, camera, options) = swinging_studio_fixture();
        let id = source.doc.assembly.studies[0].id;
        let mut edit = |operation: Value| {
            let revision = source.revision;
            command(&mut source, "motion.study", &json!({"study":id,"camera_clip":{"revision":revision,"operation":operation}})).unwrap();
        };
        for (at, yaw) in [(0, 0.5), (8, 1.6)] {
            let view = solidcraft_viewport::Camera { yaw, ..camera };
            edit(json!({"op":"insert","at":at,"duration":8,"name":"Shot","keys":[{"at":0,"camera":view},{"at":1,"camera":view}]}));
        }
        edit(json!({"op":"crossfade","left":2,"right":4,"duration":4}));
        source.register_render_job_host(crate::render_workspace::animation_video_new_host().unwrap()).unwrap();
        let output = Workspace::new(&std::env::temp_dir()).unwrap();
        let path = output.0.join("movie.mp4");
        let control = JobControl::default();
        let span = ExportSpan::new(16, Some(9..12)).unwrap();
        encode(&mut source.scratch(), &json!({"study":id}), &path, span, &options, camera, &control).unwrap();
        assert_eq!(control.snapshot().done, 3);
        let decoded =
            Command::new("ffmpeg").args(["-v", "error", "-i"]).arg(path).args(["-f", "rawvideo", "-pix_fmt", "rgb24", "pipe:1"]).output().unwrap();
        assert!(decoded.status.success());
        assert_eq!(decoded.stdout.len(), 3 * 160 * 90 * 3);
    }

    #[test]
    fn caption_track_clips_to_output_frames_and_escapes_webvtt_markup() {
        let (mut source, _, _, _) = swinging_studio_fixture();
        let id = source.doc.assembly.studies[0].id;
        command(
            &mut source,
            "motion.study",
            &json!({"study":id,"markers":[
                {"step":1,"name":"A < B & C","caption_duration":5.5},
                {"step":4,"name":"Only a marker"},
                {"step":7,"name":"Giro","caption_duration":6}
            ]}),
        )
        .unwrap();
        let study = &source.doc.assembly.studies[0];
        let track = caption_track(study, ExportSpan::new(16, Some(4..10)).unwrap()).unwrap();
        assert_eq!(track, "WEBVTT\n\n00:00:00.000 --> 00:00:00.125\nA &lt; B &amp; C\n\n00:00:00.125 --> 00:00:00.250\nGiro\n\n");
        assert!(caption_track(study, ExportSpan::new(16, Some(13..16)).unwrap()).is_none());
    }

    #[test]
    #[ignore = "native Penumbra and FFmpeg integration"]
    fn native_caption_track_roundtrips_in_trimmed_penumbra_mp4() {
        let (mut source, _, camera, options) = swinging_studio_fixture();
        let id = source.doc.assembly.studies[0].id;
        command(
            &mut source,
            "motion.study",
            &json!({"study":id,"markers":[
                {"step":2,"name":"Girar 45°","caption_duration":5},{"step":7,"name":"Bookmark"}
            ]}),
        )
        .unwrap();
        source.register_render_job_host(crate::render_workspace::animation_video_new_host().unwrap()).unwrap();
        let output = Workspace::new(&std::env::temp_dir()).unwrap();
        let path = output.0.join("movie.mp4");
        let control = JobControl::default();
        let span = ExportSpan::new(16, Some(4..8)).unwrap();
        encode(&mut source.scratch(), &json!({"study":id}), &path, span, &options, camera, &control).unwrap();
        assert_eq!(control.snapshot().done, 4);
        let decoded = Command::new("ffmpeg").args(["-v", "error", "-i"]).arg(path).args(["-map", "0:s:0", "-f", "srt", "pipe:1"]).output().unwrap();
        assert!(decoded.status.success());
        let text = String::from_utf8(decoded.stdout).unwrap();
        assert!(text.contains("00:00:00,000 --> 00:00:00,125") && text.contains("Girar 45°") && !text.contains("Bookmark"), "{text}");
    }

    #[test]
    fn study_light_preserves_base_rig_and_refuses_overflow() {
        use solidcraft_engine::doc::study_light::LightKey;
        let key = LightKey { step: 4., intensity: 5., azimuth: 90., elevation: 0. };
        let mut job = GpuJob::default();
        job.lighting = None;
        let lit = frame_lighting(&job, key).unwrap();
        assert_eq!(lit["directional_lights"].as_array().unwrap().len(), 2);
        assert_eq!(lit["directional_lights"][1]["direction"][1], 1.);
        assert_eq!(lit["directional_lights"][1]["intensity"], 5.);
        assert!(job.lighting.is_none());
        let mut full = lit.clone();
        full["directional_lights"] = json!(vec![lit["directional_lights"][0].clone(); 8]);
        job.lighting = Some(serde_json::from_value(full).unwrap());
        assert!(frame_lighting(&job, key).is_err());
    }

    #[test]
    #[ignore = "native Penumbra and FFmpeg integration"]
    fn native_study_light_trim_uses_absolute_time() {
        let (mut source, motion, camera, mut options) = swinging_studio_fixture();
        options.environment = None;
        let id = source.doc.assembly.studies[0].id;
        let keys = json!([
            {"step":0,"intensity":0,"azimuth":45,"elevation":80},
            {"step":8,"intensity":12,"azimuth":45,"elevation":80}
        ]);
        command(&mut source, "motion.study", &json!({"study":id,"light_keys":keys})).unwrap();
        source.register_render_job_host(crate::render_workspace::animation_video_new_host().unwrap()).unwrap();
        let doc = source.doc.clone();
        let output = Workspace::new(&std::env::temp_dir()).unwrap();
        let render = |name: &str, motion: &Value, start: usize| {
            let path = output.0.join(name);
            let span = ExportSpan::new(16, Some(start..start + 1)).unwrap();
            encode(&mut source.scratch(), motion, &path, span, &options, camera, &JobControl::default()).unwrap();
            let decoded = Command::new("ffmpeg")
                .args(["-v", "error", "-i"])
                .arg(path)
                .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "pipe:1"])
                .output()
                .unwrap();
            assert!(decoded.status.success());
            assert_eq!(decoded.stdout.len(), 160 * 90 * 3);
            decoded.stdout
        };
        // The hinge holds its pose through step four. Only light changes.
        let first = render("start.mp4", &motion, 0);
        let lit = render("lit.mp4", &json!({"study":id}), 4);
        assert_eq!(lit, render("repeat.mp4", &motion, 4));
        assert!(lit.iter().zip(&first).filter(|(a, b)| a.abs_diff(**b) > 5).count() > 100);
        assert_eq!(doc, source.doc);
    }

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

    fn fill_shots(source: &mut solidcraft_engine::Session, limit: usize) {
        for i in source.doc.render.setups.len()..limit {
            let name = format!("Animation export {i}");
            let job = json!({"method":"gpu_path","options":{"samples":37,"clamp_indirect":8.0}});
            command(source, "render.settings.set", &json!({"name":name,"set":{"mode":"final","job":job}})).unwrap();
        }
        assert_eq!(source.doc.render.setups.len(), limit);
    }

    #[test]
    fn video_studio_at_shot_limit_matches_a_spare_slot_without_editing_the_original() {
        use solidcraft_engine::doc::render_settings::MAX_RENDER_SETUPS;
        let (mut source, _, camera, mut options) = swinging_studio_fixture();
        fill_shots(&mut source, MAX_RENDER_SETUPS - 1);
        let reference = |s: &solidcraft_engine::Session, opts: &Options| plan(&mut s.scratch(), opts, camera, VideoProfile::SceneMp4).unwrap();
        let from_view = reference(&source, &options);
        options.shot = Some("Animation export 0".into());
        let from_shot = reference(&source, &options);
        assert_ne!(from_view["settings"]["job"]["options"]["clamp_indirect"], from_shot["settings"]["job"]["options"]["clamp_indirect"]);
        fill_shots(&mut source, MAX_RENDER_SETUPS);
        let doc = source.doc.clone();
        let revision = source.revision;
        assert_eq!(reference(&source, &options), from_shot);
        options.shot = None;
        assert_eq!(reference(&source, &options), from_view);
        assert_eq!(source.revision, revision);
        assert!(Arc::ptr_eq(&source.doc, &doc));
        assert_eq!(source.doc.render.setups.len(), MAX_RENDER_SETUPS);
    }

    #[test]
    fn studio_ground_spans_every_exported_hinge_pose_without_moving_the_rig() {
        use solidcraft_engine::render::job::CancelToken;
        let (source, motion, camera, options) = swinging_studio_fixture();
        let source_doc = source.doc.clone();
        let span = ExportSpan::new(16, Some(4..16)).unwrap();
        let control = JobControl::default();
        let mut scratch = source.scratch();
        let mut request = plan(&mut scratch, &options, camera, VideoProfile::SceneMp4).unwrap();
        let original: RenderSetup = serde_json::from_value(request["settings"].clone()).unwrap();
        fit_studio_ground(&scratch, &motion, span, &mut request, &control).unwrap();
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
                span.solver_pose_count(),
                span.output(),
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
        assert_eq!(checks, span.output_frames());
        assert!(old_floor_failures > 0, "fixture did not reproduce the original failure");
        let full = ExportSpan::new(16, None).unwrap();
        let mut full_request = plan(&mut source.scratch(), &options, camera, VideoProfile::SceneMp4).unwrap();
        fit_studio_ground(&scratch, &motion, full, &mut full_request, &control).unwrap();
        let full_fitted: RenderSetup = serde_json::from_value(full_request["settings"].clone()).unwrap();
        assert!(ground(&full_fitted).center_mm[2] <= ground(&fitted).center_mm[2]);
        let first = ExportSpan::new(16, Some(0..4)).unwrap();
        let mut trimmed = plan(&mut source.scratch(), &options, camera, VideoProfile::SceneMp4).unwrap();
        fit_studio_ground(&scratch, &motion, first, &mut trimmed, &control).unwrap();
        let trimmed: RenderSetup = serde_json::from_value(trimmed["settings"].clone()).unwrap();
        assert_eq!(ground(&trimmed), ground(&original));
        assert!(ground(&trimmed).center_mm[2] > ground(&fitted).center_mm[2]);
        assert!(Arc::ptr_eq(&source_doc, &source.doc));

        let cancelled = JobControl::default();
        cancelled.cancelled.store(true, Ordering::Release);
        let before = request.clone();
        assert!(fit_studio_ground(&scratch, &motion, span, &mut request, &cancelled).is_err());
        assert_eq!(request, before);
    }

    #[test]
    #[ignore = "native Penumbra and FFmpeg integration"]
    fn native_studio_ground_mp4_renders_the_previously_intersecting_hinge() {
        let (mut source, motion, camera, options) = swinging_studio_fixture();
        fill_shots(&mut source, solidcraft_engine::doc::render_settings::MAX_RENDER_SETUPS);
        source.register_render_job_host(crate::render_workspace::animation_video_new_host().unwrap()).unwrap();
        let doc = source.doc.clone();
        for (span, expected) in [(ExportSpan::new(16, None).unwrap(), 16), (ExportSpan::new(16, Some(4..16)).unwrap(), 12)] {
            let output = Workspace::new(&std::env::temp_dir()).unwrap();
            let path = output.0.join("movie.mp4");
            let control = JobControl::default();
            encode(&mut source.scratch(), &motion, &path, span, &options, camera, &control).unwrap();
            assert_eq!(control.snapshot().done, expected);
            assert!(Arc::ptr_eq(&doc, &source.doc));
            let probe = Command::new("ffprobe")
                .args([
                    "-v",
                    "error",
                    "-select_streams",
                    "v:0",
                    "-count_frames",
                    "-show_entries",
                    "stream=codec_name,nb_read_frames,r_frame_rate,width,height",
                    "-of",
                    "json",
                ])
                .arg(&path)
                .output()
                .unwrap();
            assert!(probe.status.success());
            let meta: Value = serde_json::from_slice(&probe.stdout).unwrap();
            assert_eq!(
                meta["streams"][0],
                json!({"codec_name":"h264","nb_read_frames":expected.to_string(),"r_frame_rate":"24/1","width":160,"height":90})
            );
            let raw = Command::new("ffmpeg")
                .args(["-v", "error", "-i"])
                .arg(&path)
                .args(["-f", "rawvideo", "-pix_fmt", "gray", "pipe:1"])
                .output()
                .unwrap();
            assert!(raw.status.success());
            assert_eq!(raw.stdout.len(), expected * 160 * 90);
        }
    }

    #[test]
    fn coverage_video_keeps_shot_camera_and_studio_and_rejects_a_baked_backdrop() {
        let (mut source, _, camera, mut options) = swinging_studio_fixture();
        let saved = solidcraft_viewport::Camera { yaw: camera.yaw + 0.4, ..camera };
        let mut job = json!({"method":"gpu_path","options":{"samples":37,"linear_exr":true}});
        command(&mut source, "render.settings.set", &json!({"name":"Hero","set":{"mode":"final","camera":saved,"job":job}})).unwrap();
        options.shot = Some("Hero".into());
        let doc = source.doc.clone();
        for profile in [VideoProfile::CoverageWebm, VideoProfile::CoverageMov] {
            let request = plan(&mut source.scratch(), &options, camera, profile).unwrap();
            let setup: RenderSetup = serde_json::from_value(request["settings"].clone()).unwrap();
            assert_eq!(setup.camera, doc.render.setups["Hero"].camera);
            assert!(setup.stage.iter().any(|panel| panel.id == "studio_ground"));
            let Some(RenderJob::GpuPath { transparent_background, options }) = setup.job else { panic!() };
            assert!(transparent_background && !options.linear_exr);
            assert!(Arc::ptr_eq(&source.doc, &doc));
        }
        options.environment = None;
        job["options"]["backdrop"] = json!({"mode":"radial","first_srgb":[230,220,200],"second_srgb":[25,35,45],"center":[0.4,0.3],"radius":0.8});
        command(&mut source, "render.settings.set", &json!({"name":"Hero","set":{"job":job}})).unwrap();
        let doc = source.doc.clone();
        let error = plan(&mut source.scratch(), &options, camera, VideoProfile::CoverageWebm).unwrap_err();
        assert!(error.contains("backdrop"), "{error}");
        assert!(plan(&mut source.scratch(), &options, camera, VideoProfile::SceneMp4).is_ok());
        assert!(Arc::ptr_eq(&source.doc, &doc));
    }

    fn shadow_video_fixture() -> (solidcraft_engine::Session, Value, solidcraft_viewport::Camera, Options) {
        let (mut source, motion, _, mut options) = swinging_studio_fixture();
        // Keep both the hinged leaf and its projected shadow in view.
        let camera: solidcraft_viewport::Camera =
            serde_json::from_value(json!({"target":[4,-8,-10],"yaw":0.5,"pitch":1.23,"distance":125.0,"fov":0.85})).unwrap();
        for (name, opacity) in [("Shadow", 0.375), ("Control", 0.0)] {
            let panel = json!({"center_mm":[4.0,0.0,-30.0],"half_extent_mm":[70.0,70.0],"opacity":opacity});
            let job = json!({"method":"gpu_path","transparent_background":true,"options":{"shadow_catcher":panel}});
            command(&mut source, "render.settings.set", &json!({"name":name,"set":{"mode":"final","camera":camera,"job":job}})).unwrap();
        }
        options.shot = Some("Shadow".into());
        options.environment = None;
        (source, motion, camera, options)
    }

    #[test]
    fn video_shadow_preflight_checks_the_saved_camera_and_eye_clearance() {
        let (source, _, camera, options) = shadow_video_fixture();
        let mut setup = source.doc.render.setups["Shadow"].clone();
        let span = ExportSpan::new(16, Some(5..9)).unwrap();
        let control = JobControl::default();
        check_shadow_views(&setup, None, span, &control).unwrap();
        setup.camera.pitch = 0.0;
        assert!(check_shadow_views(&setup, None, span, &control).unwrap_err().contains("Frame 6:"));
        setup.camera = camera;
        setup.camera.target.z = -30.0 - setup.camera.distance;
        assert!(check_shadow_views(&setup, None, span, &control).is_err());
        let mp4 = plan(&mut source.scratch(), &options, camera, VideoProfile::SceneMp4).unwrap();
        let mut opaque: RenderSetup = serde_json::from_value(mp4["settings"].clone()).unwrap();
        opaque.camera = setup.camera;
        check_shadow_views(&opaque, None, span, &control).unwrap();
    }

    #[test]
    fn video_shadow_preflight_follows_both_views_only_inside_the_export_span() {
        for invalid_first in [true, false] {
            let (mut source, motion, camera, _) = shadow_video_fixture();
            let id = source.doc.assembly.studies[0].id;
            let mut edit = |operation: Value| {
                let revision = source.revision;
                command(&mut source, "motion.study", &json!({"study":id,"camera_clip":{"revision":revision,"operation":operation}})).unwrap();
            };
            for at in [0, 8] {
                let view = if (at == 0) == invalid_first { solidcraft_viewport::Camera { pitch: 0.0, ..camera } } else { camera };
                edit(json!({"op":"insert","at":at,"duration":8,"name":"Shot","keys":[{"at":0,"camera":view},{"at":1,"camera":view}]}));
            }
            edit(json!({"op":"crossfade","left":2,"right":4,"duration":4}));
            let study = source.animation_study(&motion).unwrap();
            // The bad saved view is unused while clips cover the export.
            let mut setup = source.doc.render.setups["Shadow"].clone();
            setup.camera.pitch = 0.0;
            let validate = |range| check_shadow_views(&setup, study, ExportSpan::new(16, Some(range)).unwrap(), &JobControl::default());
            assert_eq!(validate(8..9).is_err(), invalid_first);
            assert!(validate(9..10).unwrap_err().contains("Frame 10:"));
            assert_eq!(validate(12..16).is_ok(), invalid_first);
            assert_eq!(validate(0..8).is_err(), invalid_first);
        }
    }

    #[test]
    fn video_plan_rejects_mapped_receivers_before_the_first_output() {
        let (mut source, _, camera, mut options) = shadow_video_fixture();
        let scene = solidcraft_engine::product_scene::extract(&source).unwrap();
        let surface = json!({"id":"SURF-001","body_index":0,"body_name":scene.meshes[0].name,"scale":0.25});
        command(&mut source, "render.library.surface.bind", &json!({"name":"Shadow","surface":surface})).unwrap();
        let plain = json!({"mode":"final","camera":camera,"job":{"method":"gpu_path","options":{}}});
        command(&mut source, "render.library.surface.bind", &json!({"name":"Mapped","set":plain,"surface":surface})).unwrap();
        let doc = source.doc.clone();
        let maps = &doc.render.setups["Shadow"].surfaces;
        assert_eq!(maps.len(), 1);
        let mp4 = plan(&mut source.scratch(), &options, camera, VideoProfile::SceneMp4).unwrap();
        let setup: RenderSetup = serde_json::from_value(mp4["settings"].clone()).unwrap();
        assert_eq!(&setup.surfaces, maps);
        let Some(RenderJob::GpuPath { options: job, .. }) = setup.job else { panic!() };
        assert!(job.shadow_catcher.is_none());
        for profile in [VideoProfile::CoverageWebm, VideoProfile::CoverageMov] {
            options.shot = Some("Shadow".into());
            let error = plan(&mut source.scratch(), &options, camera, profile).unwrap_err();
            assert!(error.contains("shadow catcher") && error.contains("surface maps"), "{error}");
            options.shot = Some("Mapped".into());
            let request = plan(&mut source.scratch(), &options, camera, profile).unwrap();
            let setup: RenderSetup = serde_json::from_value(request["settings"].clone()).unwrap();
            assert_eq!(&setup.surfaces, maps);
        }
        assert!(Arc::ptr_eq(&source.doc, &doc));
    }

    #[test]
    fn video_shadow_catcher_is_only_removed_from_the_opaque_copy() {
        use solidcraft_engine::doc::study_light::LightKey;
        let (source, motion, camera, mut options) = shadow_video_fixture();
        let doc = source.doc.clone();
        let saved = doc.render.setups["Shadow"].clone();
        let Some(RenderJob::GpuPath { options: authored, .. }) = &saved.job else { panic!() };
        let receiver = authored.shadow_catcher.unwrap();
        assert_eq!(receiver.opacity, 0.375);
        let span = ExportSpan::new(16, Some(5..9)).unwrap();
        let mut count = 0;
        source
            .visit_animation_poses(
                &motion,
                span.solver_pose_count(),
                span.output(),
                || false,
                |_, pose| {
                    let bounds = solidcraft_engine::product_scene::extract(pose)?.bounds;
                    assert!(!bounds.is_empty() && bounds.min.z > receiver.center_mm[2]);
                    count += 1;
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(count, 4);
        let light = LightKey { step: 4., intensity: 5., azimuth: 90., elevation: 0. };
        for profile in [VideoProfile::SceneMp4, VideoProfile::CoverageWebm, VideoProfile::CoverageMov] {
            let request = plan(&mut source.scratch(), &options, camera, profile).unwrap();
            let setup: RenderSetup = serde_json::from_value(request["settings"].clone()).unwrap();
            setup.validate().unwrap();
            let Some(RenderJob::GpuPath { transparent_background, options: job }) = setup.job else { panic!() };
            let coverage = profile != VideoProfile::SceneMp4;
            assert_eq!(transparent_background, coverage);
            assert_eq!(job.shadow_catcher, if coverage { authored.shadow_catcher } else { None });
            assert_eq!(frame_lighting(&job, light).is_err(), coverage);
        }
        options.environment = Some("NATIVE-STUDIO-006".into());
        for profile in [VideoProfile::CoverageWebm, VideoProfile::CoverageMov] {
            let error = plan(&mut source.scratch(), &options, camera, profile).unwrap_err();
            assert!(error.contains("shadow catcher"), "{error}");
        }
        let mp4 = plan(&mut source.scratch(), &options, camera, VideoProfile::SceneMp4).unwrap();
        assert!(mp4["settings"]["job"]["options"].get("shadow_catcher").is_none());
        assert_eq!(source.doc.render.setups["Shadow"], saved);
        assert!(Arc::ptr_eq(&source.doc, &doc));
    }

    #[test]
    #[ignore = "native Penumbra and FFmpeg integration"]
    fn native_video_shadow_catcher_moves_in_both_coverage_profiles() {
        let (mut source, motion, camera, options) = shadow_video_fixture();
        source.register_render_job_host(crate::render_workspace::animation_video_new_host().unwrap()).unwrap();
        let doc = source.doc.clone();
        let span = ExportSpan::new(16, Some(5..9)).unwrap();
        let output = Workspace::new(&std::env::temp_dir()).unwrap();
        let alpha = |shot: &str, filename: &str| {
            let path = output.0.join(filename);
            let opts = Options { shot: Some(shot.into()), ..options.clone() };
            let control = JobControl::default();
            encode(&mut source.scratch(), &motion, &path, span, &opts, camera, &control).unwrap();
            assert_eq!(control.snapshot().done, 4);
            let mut decoder = Command::new("ffmpeg");
            decoder.args(["-v", "error", "-threads", "1"]);
            if filename.ends_with(".webm") {
                decoder.args(["-c:v", "libvpx-vp9"]);
            }
            let raw = decoder
                .arg("-i")
                .arg(path)
                .args(["-map", "0:v:0", "-fps_mode", "passthrough", "-pix_fmt", "rgba", "-f", "rawvideo", "pipe:1"])
                .output()
                .unwrap();
            assert!(raw.status.success(), "{}", String::from_utf8_lossy(&raw.stderr));
            assert_eq!(raw.stdout.len(), 4 * 160 * 90 * 4);
            raw.stdout.into_iter().skip(3).step_by(4).collect::<Vec<_>>()
        };
        let product = alpha("Control", "control.mov");
        let shadow = alpha("Shadow", "shadow.mov");
        assert_eq!(shadow, alpha("Shadow", "shadow.webm"));
        let extra: Vec<_> = shadow.iter().zip(product).map(|(&s, p)| s.checked_sub(p).unwrap()).collect();
        let pixels = 160 * 90;
        for frame in extra.chunks_exact(pixels) {
            assert!(frame.iter().any(|&a| a > 0) && frame.iter().all(|&a| a <= 96));
        }
        assert_ne!(&extra[..pixels], &extra[3 * pixels..]);
        assert!(alpha("Shadow", "scene.mp4").iter().all(|&a| a == 255));
        assert!(Arc::ptr_eq(&source.doc, &doc));
    }

    #[test]
    fn coverage_video_paths_select_an_explicit_profile_and_keep_the_saved_design() {
        let (source, _, camera, mut options) = swinging_studio_fixture();
        options.environment = None;
        let doc = source.doc.clone();
        let workspace = Workspace::new(&std::env::temp_dir()).unwrap();
        for (ext, profile) in [("webM", VideoProfile::CoverageWebm), ("MOV", VideoProfile::CoverageMov), ("mp4", VideoProfile::SceneMp4)] {
            let path = workspace.0.join(format!("test.{ext}"));
            assert_eq!(validate(&path, options.size, 4).unwrap(), profile);
            let request = plan(&mut source.scratch(), &options, camera, profile).unwrap();
            assert_eq!(request["settings"]["job"]["transparent_background"], profile != VideoProfile::SceneMp4);
            assert_eq!(request["experimental_executor"], "wavefront_v2");
            assert!(validate(&path, (161, 90), 4).is_err());
        }
        assert!(validate(&workspace.0.join("unknown.avi"), options.size, 4).is_err());
        assert!(validate(Path::new("relative.mov"), options.size, 4).is_err());
        assert!(Arc::ptr_eq(&doc, &source.doc));
    }

    #[test]
    #[ignore = "native Penumbra and FFmpeg alpha integration"]
    fn native_coverage_video_preserves_alpha_motion_and_captions() {
        let (mut source, motion, camera, mut options) = swinging_studio_fixture();
        options.environment = None;
        let id = source.doc.assembly.studies[0].id;
        command(&mut source, "motion.study", &json!({"study":id,"markers":[{"step":5,"name":"Alpha","caption_duration":3}]})).unwrap();
        source.register_render_job_host(crate::render_workspace::animation_video_new_host().unwrap()).unwrap();
        let output = Workspace::new(&std::env::temp_dir()).unwrap();
        let doc = source.doc.clone();
        let span = ExportSpan::new(16, Some(5..9)).unwrap();
        let mut reference = None;
        for profile in [VideoProfile::CoverageMov, VideoProfile::CoverageWebm] {
            let path = output.0.join(profile.filename());
            let control = JobControl::default();
            encode(&mut source.scratch(), &motion, &path, span, &options, camera, &control).unwrap();
            assert_eq!(control.snapshot().done, 4);
            assert!(validate(&path, options.size, 4).is_err());
            let mut decoder = Command::new("ffmpeg");
            decoder.args(["-v", "error"]);
            if profile == VideoProfile::CoverageWebm {
                decoder.args(["-c:v", "libvpx-vp9"]);
            }
            let raw = decoder
                .arg("-i")
                .arg(&path)
                .args(["-map", "0:v:0", "-fps_mode", "passthrough", "-pix_fmt", "rgba", "-f", "rawvideo", "pipe:1"])
                .output()
                .unwrap();
            assert!(raw.status.success(), "{}", String::from_utf8_lossy(&raw.stderr));
            let pixels = 160 * 90;
            assert_eq!(raw.stdout.len(), 4 * pixels * 4);
            let alpha: Vec<u8> = raw.stdout.iter().copied().skip(3).step_by(4).collect();
            for frame in alpha.chunks_exact(pixels) {
                assert!(frame.contains(&0) && frame.contains(&255));
            }
            assert_ne!(&alpha[..pixels], &alpha[3 * pixels..]);
            if let Some(first) = reference.replace(alpha) {
                assert_eq!(reference.as_ref(), Some(&first));
            }
            let cues = Command::new("ffmpeg").args(["-v", "error", "-i"]).arg(&path).args(["-map", "0:s:0", "-f", "srt", "pipe:1"]).output().unwrap();
            assert!(cues.status.success() && String::from_utf8_lossy(&cues.stdout).contains("Alpha"));
            assert!(Arc::ptr_eq(&source.doc, &doc));
        }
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
    fn late_cancel_keeps_a_failed_frame_and_an_already_failed_host() {
        use solidcraft_engine::render::job::{Phase, Progress};
        let control = JobControl::default();
        let result = wait_for_frame(
            &control,
            0.0..1.0,
            || Ok((Progress { phase: Phase::Failed, done: 0, total: 1 }, None)),
            || panic!("terminal job"),
            || {
                control.cancelled.store(true, Ordering::Release);
                true
            },
        );
        assert!(matches!(control.finish(result.map(|_| String::new())), Err(VideoError::Failed(_))));
        let control = JobControl::default();
        let (tx, rx) = mpsc::channel();
        tx.send(Err("Host error".to_owned())).unwrap();
        control.pause_requested.store(true, Ordering::Release);
        control.cancelled.store(true, Ordering::Release);
        let result = await_video_host(&rx, &control).map(|_| String::new());
        assert_eq!(control.finish(result), Err(VideoError::Failed("Host error".into())));
    }

    #[test]
    fn output_stream_survives_the_app_draining_a_cold_cancellation() {
        let (source, selection, camera, options) = swinging_studio_fixture();
        let mut h = crate::scenario::Harness::new();
        h.app.session = source;
        let temp = Workspace::new(&std::env::temp_dir()).unwrap();
        let path = temp.0.join("cold.mp4");
        let row = outputs::Output { path: path.to_string_lossy().into_owned(), size: (160, 90), profile: VideoProfile::SceneMp4 };
        let request = VideoRequest { selection, frames: 16, output: Some(5..9), options, camera, pair_starts: vec![], verify_files: true };
        let events = start_outputs(&mut h.app, request, &[row], |_| Err("render.gpu_path_preparing")).unwrap();
        h.app.animation_workspace_state.video.as_ref().unwrap().cancel();
        let deadline = Instant::now() + Duration::from_secs(5);
        while h.app.animation_workspace_state.video.is_some() {
            tick(&mut h.app, &h.ctx);
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(events.try_iter().collect::<Vec<_>>(), [OutputEvent::Finished(Err(VideoError::Cancelled))]);
        assert!(!matches!(h.app.status, Some((_, _, true))));
        assert!(!path.exists());
    }

    #[test]
    fn only_a_worker_acknowledged_cancel_is_silent() {
        for case in ["cancelled", "failure", "disconnected"] {
            let mut h = crate::scenario::Harness::new();
            let (tx, rx) = mpsc::channel();
            let control = Arc::new(JobControl::default());
            let task = Task { control: control.clone(), total: 1, rx, pending_host: None };
            task.cancel();
            if case == "cancelled" {
                let error = control.wait_at_boundary().unwrap_err();
                tx.send(control.finish(Err(error))).unwrap();
            } else if case == "failure" {
                tx.send(control.finish(Err("File collision".into()))).unwrap();
                assert_eq!(control.finish(Ok("saved".into())), Ok("saved".into()));
            }
            drop(tx);
            h.app.animation_workspace_state.video = Some(task);
            h.app.status = None;
            tick(&mut h.app, &h.ctx);
            assert!(h.app.animation_workspace_state.video.is_none());
            match case {
                "cancelled" => assert!(h.app.status.is_none()),
                "failure" => assert!(matches!(&h.app.status, Some((s, _, true)) if s.contains("File collision"))),
                _ => assert!(matches!(&h.app.status, Some((_, _, true)))),
            }
        }
    }

    fn publications(events: &[OutputEvent]) -> Vec<usize> {
        events
            .iter()
            .filter_map(|event| match event {
                OutputEvent::Published { index, .. } => Some(*index),
                _ => None,
            })
            .collect()
    }

    fn verify_events(rows: &[outputs::Output], events: &[OutputEvent], starts: &[Range<usize>], published: &[usize], result: &VideoResult) {
        let mut expected = Vec::new();
        for range in starts {
            expected.push(OutputEvent::Started(range.clone()));
            expected.extend(range.clone().filter(|i| published.contains(i)).map(|index| {
                use sha2::{Digest, Sha256};
                let data = std::fs::read(&rows[index].path).unwrap();
                let receipt = FileReceipt { bytes: data.len() as u64, sha256: Sha256::digest(&data).into() };
                OutputEvent::Published { index, receipt: Some(receipt) }
            }));
        }
        expected.push(OutputEvent::Finished(result.clone()));
        assert_eq!(events, expected);
    }

    fn wait_export_result(app: &SolveApp) -> VideoResult {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let task = app.animation_workspace_state.video.as_ref().expect("export task");
            if let Some(result) = task.poll() {
                return result;
            }
            assert!(Instant::now() < deadline, "export did not drain");
            std::thread::sleep(POLL);
        }
    }

    #[test]
    fn cold_export_picker_cancel_or_warmup_cancel_never_starts_encoding() {
        for case in ["picker cancel", "warming cancel", "changed source", "changed document", "host failed"] {
            let mut h = crate::scenario::Harness::new();
            let temp = Workspace::new(&std::env::temp_dir()).unwrap();
            let path = temp.0.join("cold.mp4");
            let reply = (case != "picker cancel").then(|| path.to_string_lossy().into_owned());
            h.app.services.pick_save = Some(Box::new(move |name, exts| {
                assert_eq!(name, "Cold.mp4");
                assert_eq!(exts, &["mp4"]);
                Box::pin(std::future::ready(reply.clone()))
            }));
            let requests = std::rc::Rc::new(std::cell::Cell::new(0));
            let calls = requests.clone();
            let options = Options { size: (160, 90), quality: "Q-001", environment: None, shot: None };
            open_picker_with(&mut h.app, json!({"study":"Cold"}), "Cold", 3, None, (options, VideoProfile::SceneMp4), move |_| {
                calls.set(calls.get() + 1);
                Err("render.gpu_path_preparing")
            });
            crate::file_picker::tick(&mut h.app, &h.ctx);
            if case == "picker cancel" {
                assert_eq!(requests.get(), 0);
                assert!(h.app.animation_workspace_state.video.is_none());
            } else {
                assert_eq!(requests.get(), 1);
                assert!(h.app.animation_workspace_state.video.as_ref().unwrap().pending_host.is_some());
                poll_host_with(&mut h.app, &h.ctx, |_| Err("render.gpu_path_preparing"));
                match case {
                    "warming cancel" => h.app.animation_workspace_state.video.as_ref().unwrap().cancel(),
                    "changed source" => h.app.session.revision += 1,
                    "changed document" => h.app.session = solidcraft_engine::Session::default(),
                    "host failed" => {}
                    _ => panic!("unexpected case: {case}"),
                }
                poll_host_with(&mut h.app, &h.ctx, |_| {
                    assert_eq!(case, "host failed", "cancelled/stale exports must not ask for a host");
                    Err("render.gpu_path_crashed")
                });
                let message = wait_export_result(&h.app).unwrap_err();
                match case {
                    "warming cancel" => assert_eq!(message, VideoError::Cancelled),
                    "changed source" | "changed document" => {
                        assert!(matches!(message, VideoError::Failed(e) if e.contains("animation source changed")))
                    }
                    "host failed" => assert_eq!(message, VideoError::Failed(h.app.tr_by_id("render.gpu_path_crashed").to_owned())),
                    _ => panic!("unexpected case: {case}"),
                }
            }
            assert!(!path.exists());
        }
    }

    #[test]
    fn video_outputs_keep_total_progress_across_row_boundaries() {
        let control = JobControl::default();
        for row in 0..3 {
            control.begin_output(row * 4);
            let fresh = progress(&control, 12);
            assert_eq!(fresh.done, row * 4);
            assert!(fresh.remaining.is_none() && !fresh.encoding);
            for frame in 0..4 {
                control.complete_frame(frame, 0.1);
                let current = progress(&control, 12);
                assert_eq!(current.done, row * 4 + frame + 1);
                assert_eq!(current.fraction, current.done as f32 / 12.);
            }
            control.record(|s| s.encoding = true);
        }
    }

    #[test]
    fn video_profile_preflight_identifies_the_incompatible_row_and_profile() {
        let (mut source, motion, camera, opts) = shadow_video_fixture();
        let scene = solidcraft_engine::product_scene::extract(&source).unwrap();
        let surface = json!({"id":"SURF-001","body_index":0,"body_name":scene.meshes[0].name,"scale":0.25});
        command(&mut source, "render.library.surface.bind", &json!({"name":"Shadow","surface":surface})).unwrap();
        let doc = source.doc.clone();
        let span = ExportSpan::new(16, Some(5..9)).unwrap();
        for (profile, label) in [(VideoProfile::CoverageWebm, "WebM"), (VideoProfile::CoverageMov, "MOV")] {
            let rows = [("a.mp4".into(), opts.clone(), VideoProfile::SceneMp4), (format!("b.{}", profile.extension()), opts.clone(), profile)];
            let result = preflight_profiles(&source, &rows, &motion, span, camera, &JobControl::default());
            let error = result.unwrap_err();
            assert!(error.starts_with(&format!("Video output 2 ({label}):")) && error.contains("surface maps"), "{error}");
        }
        assert!(Arc::ptr_eq(&doc, &source.doc));
    }

    #[test]
    fn video_receipt_does_not_park_during_finalization_on_a_late_pause() {
        let control = JobControl::default();
        control.complete_frame(0, 0.1);
        control.record(|s| s.encoding = true);
        control.pause_requested.store(true, Ordering::Release);
        let folder = Workspace::new(&std::env::temp_dir()).unwrap();
        let path = folder.0.join(VideoProfile::SceneMp4.filename());
        let first = StagedVideo::new(&path, VideoProfile::SceneMp4).unwrap();
        std::fs::write(&first.staged, b"complete").unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::scope(|scope| {
            let job = scope.spawn(|| {
                let targets = Targets {
                    first_index: 0,
                    first: &path,
                    companion: None,
                    verify_files: true,
                    published: &|row, receipt| tx.send((row, receipt)).unwrap(),
                };
                publish_group(&targets, &first, None, 1, &control)
            });
            let receipt = rx.recv_timeout(Duration::from_secs(3));
            if receipt.is_err() {
                control.pause_requested.store(false, Ordering::Release);
            }
            job.join().unwrap().unwrap();
            let (index, file) = receipt.unwrap();
            assert_eq!((index, file.unwrap().bytes), (0, 8));
        });
        assert!(control.requested() && !control.snapshot().parked);
        assert_eq!(std::fs::read(path).unwrap(), b"complete");
    }

    #[test]
    fn video_publication_uses_absolute_row_after_a_late_companion_collision() {
        let folder = Workspace::new(&std::env::temp_dir()).unwrap();
        let mov = folder.0.join("movie.mov");
        let webm = folder.0.join("movie.webm");
        let control = JobControl::default();
        control.complete_frame(0, 0.1);
        let (tx, rx) = mpsc::channel();
        {
            // The first pass already took row zero. Reverse the usual pair order.
            let targets = Targets {
                first_index: 1,
                first: &mov,
                companion: Some(&webm),
                verify_files: false,
                published: &|row, receipt| {
                    assert!(receipt.is_none());
                    tx.send(row).unwrap()
                },
            };
            let first = StagedVideo::new(&mov, VideoProfile::CoverageMov).unwrap();
            let second = StagedVideo::new(&webm, VideoProfile::CoverageWebm).unwrap();
            std::fs::write(&first.staged, b"complete").unwrap();
            std::fs::write(&second.staged, b"").unwrap();
            let error = publish_group(&targets, &first, Some(&second), 1, &control).unwrap_err();
            assert!(error.contains("Video output 3 (WebM)") && error.contains("incomplete"), "{error}");
            assert!(!mov.exists() && rx.try_recv().is_err());
            std::fs::write(&second.staged, b"complete").unwrap();
            std::fs::write(&webm, b"occupied").unwrap();
            let result = publish_group(&targets, &first, Some(&second), 1, &control);
            control.cancelled.store(true, Ordering::Release);
            let failure = control.finish(result.map(|()| String::new()));
            assert!(matches!(failure, Err(VideoError::Failed(e)) if e.contains("Video output 3 (WebM)") && e.contains("publish")));
        }
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), [1]);
        assert_eq!(std::fs::read(mov).unwrap(), b"complete");
        assert_eq!(std::fs::read(webm).unwrap(), b"occupied");
    }

    #[test]
    fn video_outputs_reject_late_path_collision_before_requesting_a_host() {
        let mut h = crate::scenario::Harness::new();
        let (_, selection, camera, options) = swinging_studio_fixture();
        let folder = Workspace::new(&std::env::temp_dir()).unwrap();
        let path = folder.0.join("movie.mp4").to_string_lossy().into_owned();
        let row = || outputs::Output { path: path.clone(), size: options.size, profile: VideoProfile::SceneMp4 };
        let request =
            VideoRequest { selection, frames: 16, output: Some(5..9), options: options.clone(), camera, pair_starts: vec![], verify_files: true };
        assert!(start_outputs(&mut h.app, request, &[row(), row()], |_| panic!("unexpected host")).is_err());
        assert!(h.app.animation_workspace_state.video.is_none());
        assert!(!Path::new(&path).exists());
    }

    #[test]
    #[ignore = "native Penumbra, one RGBA pipe with two coverage outputs"]
    fn native_paired_coverage_shares_frames_and_publishes_files_in_order() {
        let (mut source, motion, camera, options) = shadow_video_fixture();
        let id = source.doc.assembly.studies[0].id;
        command(&mut source, "motion.study", &json!({"study":id,"markers":[{"step":5,"name":"Swing","caption_duration":3}]})).unwrap();
        let mut h = crate::scenario::Harness::new();
        h.app.session = source;
        let document = h.app.session.doc.clone();
        let revision = h.app.session.revision;
        let temp = Workspace::new(&std::env::temp_dir()).unwrap();
        let evidence = std::env::var_os("SOLIDCRAFT_VIDEO_PAIR_EVIDENCE").map(PathBuf::from);
        let root = evidence.as_deref().unwrap_or(&temp.0);
        let mut cases = vec!["baseline", "paired", "reversed", "partial", "cancelled"];
        // Optional interleaved repetitions exercise the same live host.
        // No assertion relies on the machine's speed.
        if std::env::var_os("SOLIDCRAFT_VIDEO_TIMING").is_some_and(|v| v == "1") {
            cases.extend(["1-A", "2-B", "3-B", "4-A", "5-B", "6-A", "7-A", "8-B"]);
        }
        for name in cases {
            let folder = root.join(name);
            std::fs::create_dir(&folder).unwrap();
            let mut rows = [VideoProfile::CoverageWebm, VideoProfile::CoverageMov].map(|profile| outputs::Output {
                path: folder.join(format!("clip.{}", profile.extension())).to_string_lossy().into_owned(),
                size: (160, 90),
                profile,
            });
            if name == "reversed" {
                rows.reverse();
            }
            let pair_coverage = name != "baseline" && !name.ends_with("-A");
            let pair_starts = if pair_coverage { vec![0] } else { vec![] };
            let request = VideoRequest {
                selection: motion.clone(),
                frames: 16,
                output: Some(5..9),
                options: options.clone(),
                camera,
                pair_starts,
                verify_files: true,
            };
            let started = Instant::now();
            let receipts = start_outputs(&mut h.app, request, &rows, crate::render_workspace::request_animation_video_host).unwrap();
            let interrupt = matches!(name, "partial" | "cancelled");
            let mut events = Vec::new();
            let mut interrupted = false;
            let mut done = 0;
            loop {
                crate::render_workspace::sync_backend(&mut h.app);
                poll_host(&mut h.app, &h.ctx);
                let task = h.app.animation_workspace_state.video.as_ref().unwrap();
                let progress = task.progress();
                assert_eq!(progress.total, if pair_coverage { 4 } else { 8 });
                assert!((done..=progress.total).contains(&progress.done));
                done = progress.done;
                if interrupt && !interrupted && done > 0 {
                    task.set_paused(true);
                    if task.progress().paused {
                        assert!(task.control.encoder.lock().unwrap().is_some());
                        events.extend(receipts.try_iter());
                        assert_eq!(events, [OutputEvent::Started(0..2)]);
                        assert!(rows.iter().all(|row| !Path::new(&row.path).exists()));
                        if name == "partial" {
                            std::fs::File::create_new(&rows[1].path).unwrap().write_all(b"occupied").unwrap();
                            task.set_paused(false);
                        } else {
                            task.cancel();
                        }
                        interrupted = true;
                    }
                }
                if let Some(result) = task.poll() {
                    let elapsed = started.elapsed();
                    events.extend(receipts.try_iter());
                    let published = publications(&events);
                    let starts = if pair_coverage { std::iter::once(0..2).collect() } else { vec![0..1, 1..2] };
                    verify_events(&rows, &events, &starts, &published, &result);
                    assert_eq!(interrupted, interrupt);
                    assert!(task.control.encoder.lock().unwrap().is_none());
                    match name {
                        "cancelled" => {
                            assert_eq!(result, Err(VideoError::Cancelled));
                            assert!(published.is_empty());
                        }
                        "partial" => {
                            assert!(matches!(result, Err(VideoError::Failed(e)) if e.contains("Video output 2 (MOV)") && e.contains("publish")));
                            assert_eq!(published, [0]);
                            assert_eq!(std::fs::read(&rows[1].path).unwrap(), b"occupied");
                        }
                        _ => {
                            assert_eq!(result.unwrap(), rows[1].path);
                            assert_eq!(published, [0, 1]);
                            assert_eq!(task.progress().done, progress.total);
                        }
                    }
                    eprintln!("coverage_pair case={name} wall_us={} receipts={published:?}", elapsed.as_micros());
                    break;
                }
                assert!(started.elapsed() < Duration::from_secs(240));
                std::thread::sleep(Duration::from_millis(1));
            }
            h.app.animation_workspace_state.video = None;
            assert_eq!(h.app.session.revision, revision);
            assert!(Arc::ptr_eq(&document, &h.app.session.doc));
            assert_eq!(std::fs::read_dir(&folder).unwrap().count(), if name == "cancelled" { 0 } else { 2 });
            if name != "cancelled" {
                for row in rows {
                    assert!(std::fs::metadata(&row.path).unwrap().len() > 0);
                    if evidence.is_none() {
                        std::fs::remove_file(row.path).unwrap();
                    }
                }
            }
            if evidence.is_none() {
                std::fs::remove_dir(&folder).unwrap();
            }
        }
    }

    #[test]
    #[ignore = "native Penumbra and FFmpeg with independent and paired outputs"]
    fn native_video_groups_preserve_row_order_across_pairs_and_cancellation() {
        use VideoProfile::{CoverageMov, CoverageWebm, SceneMp4};
        let (mut source, motion, camera, options) = shadow_video_fixture();
        let id = source.doc.assembly.studies[0].id;
        command(&mut source, "motion.study", &json!({"study":id,"markers":[{"step":5,"name":"Swing","caption_duration":3}]})).unwrap();
        let mut h = crate::scenario::Harness::new();
        h.app.session = source;
        let document = h.app.session.doc.clone();
        let revision = h.app.session.revision;
        let temp = Workspace::new(&std::env::temp_dir()).unwrap();
        let evidence = std::env::var_os("SOLIDCRAFT_VIDEO_GROUP_EVIDENCE").map(PathBuf::from);
        let root = evidence.as_deref().unwrap_or(&temp.0);
        for name in ["independent", "interleaved", "cancelled"] {
            let folder = root.join(name);
            std::fs::create_dir(&folder).unwrap();
            let rows = [
                ("hero.mp4", (160, 90), SceneMp4),
                ("tall.webm", (90, 160), CoverageWebm),
                ("tall.mov", (90, 160), CoverageMov),
                ("square.mov", (108, 108), CoverageMov),
                ("square.webm", (108, 108), CoverageWebm),
                ("extra.mp4", (160, 90), SceneMp4),
            ]
            .map(|(file, size, profile)| outputs::Output { path: folder.join(file).to_string_lossy().into_owned(), size, profile });
            let pair_starts = if name == "independent" { vec![] } else { vec![1, 3] };
            let request = VideoRequest {
                selection: motion.clone(),
                frames: 16,
                output: Some(5..9),
                options: options.clone(),
                camera,
                pair_starts,
                verify_files: true,
            };
            let receipts = start_outputs(&mut h.app, request, &rows, crate::render_workspace::request_animation_video_host).unwrap();
            let deadline = Instant::now() + Duration::from_secs(240);
            let mut last = 0;
            let mut events = Vec::new();
            let published;
            let mut cancelled = false;
            loop {
                crate::render_workspace::sync_backend(&mut h.app);
                poll_host(&mut h.app, &h.ctx);
                let task = h.app.animation_workspace_state.video.as_ref().unwrap();
                let progress = task.progress();
                assert_eq!(progress.total, if name == "independent" { 24 } else { 16 });
                assert!((last..=progress.total).contains(&progress.done));
                last = progress.done;
                events.extend(receipts.try_iter());
                if name == "cancelled" && !cancelled && last >= 9 {
                    task.set_paused(true);
                    if task.progress().paused {
                        assert!(task.control.encoder.lock().unwrap().is_some());
                        assert_eq!(publications(&events), [0, 1, 2]);
                        task.cancel();
                        cancelled = true;
                    }
                }
                if let Some(result) = task.poll() {
                    events.extend(receipts.try_iter());
                    published = publications(&events);
                    let mut starts = if name == "independent" { (0..6).map(|i| i..i + 1).collect::<Vec<_>>() } else { vec![0..1, 1..3, 3..5, 5..6] };
                    if cancelled {
                        starts.pop();
                    }
                    verify_events(&rows, &events, &starts, &published, &result);
                    assert!(task.control.encoder.lock().unwrap().is_none());
                    if name == "cancelled" {
                        assert!(cancelled);
                        assert_eq!(result, Err(VideoError::Cancelled));
                        assert_eq!(published, [0, 1, 2]);
                    } else {
                        assert_eq!(result.unwrap(), rows[5].path);
                        assert_eq!(task.progress().done, progress.total);
                        assert_eq!(published, [0, 1, 2, 3, 4, 5]);
                    }
                    eprintln!("video_groups case={name} receipts={published:?}");
                    break;
                }
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(1));
            }
            h.app.animation_workspace_state.video = None;
            assert_eq!(h.app.session.revision, revision);
            assert!(Arc::ptr_eq(&document, &h.app.session.doc));
            assert_eq!(std::fs::read_dir(&folder).unwrap().count(), published.len());
            for (i, row) in rows.iter().enumerate() {
                let exists = Path::new(&row.path).is_file();
                assert_eq!(exists, published.contains(&i));
                if exists && evidence.is_none() {
                    std::fs::remove_file(&row.path).unwrap();
                }
            }
            if evidence.is_none() {
                std::fs::remove_dir(&folder).unwrap();
            }
        }
    }

    #[test]
    #[ignore = "native Penumbra, cancellation and three FFmpeg profiles"]
    fn native_video_series_rejects_bad_coverage_then_cancels_and_retries_in_order() {
        let (mut source, motion, camera, mut options) = swinging_studio_fixture();
        let id = source.doc.assembly.studies[0].id;
        command(&mut source, "motion.study", &json!({"study":id,"markers":[{"step":5,"name":"Swing","caption_duration":3}]})).unwrap();
        let mut job = json!({"method":"gpu_path","options":{"samples":37,"linear_exr":true}});
        command(&mut source, "render.settings.set", &json!({"name":"Hero","set":{"mode":"final","camera":camera,"job":job}})).unwrap();
        job["options"]["backdrop"] = json!({"mode":"radial","first_srgb":[230,220,200],"second_srgb":[25,35,45],"center":[0.4,0.3],"radius":0.8});
        command(&mut source, "render.settings.set", &json!({"name":"Baked","set":{"mode":"final","camera":camera,"job":job}})).unwrap();
        let scene = solidcraft_engine::product_scene::extract(&source).unwrap();
        let receiver = json!({"center_mm":[4.0,0.0,-30.0],"half_extent_mm":[70.0,70.0],"opacity":0.375});
        let mapped = json!({"method":"gpu_path","transparent_background":true,"options":{"shadow_catcher":receiver}});
        let surface = json!({"id":"SURF-001","body_index":0,"body_name":scene.meshes[0].name,"scale":0.25});
        let shot = json!({"name":"Mapped","surface":surface,"set":{"mode":"final","camera":camera,"job":mapped}});
        command(&mut source, "render.library.surface.bind", &shot).unwrap();
        let horizontal = solidcraft_viewport::Camera { pitch: 0.0, ..camera };
        let shot = json!({"name":"Horizontal","set":{"mode":"final","camera":horizontal,"job":mapped}});
        command(&mut source, "render.settings.set", &shot).unwrap();
        fill_shots(&mut source, solidcraft_engine::doc::render_settings::MAX_RENDER_SETUPS);
        options.shot = Some("Hero".into());
        options.environment = None;
        let mut h = crate::scenario::Harness::new();
        h.app.session = source;
        let document = h.app.session.doc.clone();
        let revision = h.app.session.revision;
        let temp = Workspace::new(&std::env::temp_dir()).unwrap();
        let evidence = std::env::var_os("SOLIDCRAFT_VIDEO_SERIES_EVIDENCE").map(PathBuf::from);
        let root = evidence.as_deref().unwrap_or(&temp.0);
        let cases = [
            ("hero.mp4", (160, 90), VideoProfile::SceneMp4),
            ("vertical.webm", (90, 160), VideoProfile::CoverageWebm),
            ("square.mov", (108, 108), VideoProfile::CoverageMov),
        ];
        for name in ["rejected", "mapped", "horizontal", "cancelled", "batch", "baseline"] {
            let folder = root.join(name);
            std::fs::create_dir(&folder).unwrap();
            let rows = cases.map(|(file, size, profile)| outputs::Output { path: folder.join(file).to_string_lossy().into_owned(), size, profile });
            let groups = if name == "baseline" { 1 } else { rows.len() };
            for group in rows.chunks(groups) {
                let mut opts = options.clone();
                if name == "rejected" {
                    opts.shot = Some("Baked".into());
                } else if name == "mapped" {
                    opts.shot = Some("Mapped".into());
                } else if name == "horizontal" {
                    opts.shot = Some("Horizontal".into());
                }
                let request = VideoRequest {
                    selection: motion.clone(),
                    frames: 16,
                    output: Some(5..9),
                    options: opts,
                    camera,
                    pair_starts: vec![],
                    verify_files: true,
                };
                let receipts = start_outputs(&mut h.app, request, group, crate::render_workspace::request_animation_video_host).unwrap();
                let deadline = Instant::now() + Duration::from_secs(240);
                let first_file = || {
                    let path = Path::new(&group[0].path);
                    let metadata = std::fs::metadata(path).unwrap();
                    #[cfg(unix)]
                    let ino = std::os::unix::fs::MetadataExt::ino(&metadata);
                    #[cfg(not(unix))]
                    let ino = 0u64;
                    (std::fs::read(path).unwrap(), metadata.modified().unwrap(), ino)
                };
                let mut before_cancel = None;
                let mut done = 0;
                let mut events = Vec::new();
                let published;
                loop {
                    crate::render_workspace::sync_backend(&mut h.app);
                    poll_host(&mut h.app, &h.ctx);
                    let task = h.app.animation_workspace_state.video.as_ref().unwrap();
                    let progress = task.progress();
                    assert_eq!(progress.total, group.len() * 4);
                    assert!(progress.done >= done);
                    done = progress.done;
                    events.extend(receipts.try_iter());
                    if name == "cancelled" && before_cancel.is_none() && publications(&events) == [0] && (5..=8).contains(&done) {
                        task.set_paused(true);
                        if task.progress().paused {
                            assert!(task.control.encoder.lock().unwrap().is_some());
                            before_cancel = Some(first_file());
                            task.cancel();
                        }
                    }
                    if let Some(result) = task.poll() {
                        events.extend(receipts.try_iter());
                        published = publications(&events);
                        let count = match name {
                            "rejected" | "mapped" | "horizontal" => 0,
                            "cancelled" => 2,
                            _ => group.len(),
                        };
                        let starts: Vec<_> = (0..count).map(|i| i..i + 1).collect();
                        verify_events(group, &events, &starts, &published, &result);
                        match name {
                            "rejected" => {
                                assert!(
                                    matches!(result, Err(VideoError::Failed(e)) if e.contains("Video output 2 (WebM)") && e.contains("backdrop"))
                                );
                                assert!(published.is_empty());
                            }
                            "horizontal" => {
                                assert!(
                                    matches!(result, Err(VideoError::Failed(e)) if e.contains("Video output 2 (WebM)") && e.contains("Frame 6: the shadow catcher"))
                                );
                                assert!(published.is_empty());
                            }
                            "mapped" => {
                                assert!(
                                    matches!(result, Err(VideoError::Failed(e)) if e.contains("Video output 2 (WebM)") && e.contains("surface maps"))
                                );
                                assert!(published.is_empty());
                            }
                            "cancelled" => {
                                assert_eq!(result, Err(VideoError::Cancelled));
                                let original = before_cancel.as_ref().unwrap();
                                assert_eq!(original, &first_file());
                                assert!(task.control.encoder.lock().unwrap().is_none());
                                assert_eq!(published, [0]);
                            }
                            _ => {
                                assert_eq!(result.unwrap(), group.last().unwrap().path);
                                assert_eq!(task.progress().done, group.len() * 4);
                                assert_eq!(published, (0..group.len()).collect::<Vec<_>>());
                            }
                        }
                        break;
                    }
                    assert!(Instant::now() < deadline);
                    std::thread::sleep(Duration::from_millis(1));
                }
                h.app.animation_workspace_state.video = None;
                for (i, row) in group.iter().enumerate() {
                    let expected = !matches!(name, "rejected" | "mapped" | "horizontal") && (name != "cancelled" || i == 0);
                    assert_eq!(Path::new(&row.path).is_file(), expected);
                }
                assert_eq!(h.app.session.revision, revision);
                assert!(Arc::ptr_eq(&document, &h.app.session.doc));
            }
            let count = match name {
                "rejected" | "mapped" | "horizontal" => 0,
                "cancelled" => 1,
                _ => 3,
            };
            assert_eq!(std::fs::read_dir(&folder).unwrap().count(), count);
            if evidence.is_none() {
                for (file, _, _) in cases.iter().take(count) {
                    std::fs::remove_file(folder.join(file)).unwrap();
                }
                std::fs::remove_dir(&folder).unwrap();
            }
        }
    }
    #[test]
    #[ignore = "native profile picker, Penumbra motion and FFmpeg integration"]
    fn native_profile_picker_exports_one_saved_hinge_range_in_all_three_formats() {
        let (mut source, motion, camera, mut options) = swinging_studio_fixture();
        let id = source.doc.assembly.studies[0].id;
        command(&mut source, "motion.study", &json!({"study":id,"markers":[{"step":5,"name":"Swing","caption_duration":3}]})).unwrap();
        let job = json!({"method":"gpu_path","options":{"samples":37,"linear_exr":true}});
        command(&mut source, "render.settings.set", &json!({"name":"Hero","set":{"mode":"final","camera":camera,"job":job}})).unwrap();
        options.shot = Some("Hero".into());
        // Keep the moving silhouette visible without a studio floor.
        options.environment = None;
        let mut h = crate::scenario::Harness::new();
        h.app.session = source;
        let document = h.app.session.doc.clone();
        let revision = h.app.session.revision;
        let temporary = Workspace::new(&std::env::temp_dir()).unwrap();
        let output = std::env::var_os("SOLIDCRAFT_VIDEO_PROFILE_EVIDENCE").map(PathBuf::from).unwrap_or_else(|| temporary.0.clone());
        for (profile, extension) in [(VideoProfile::SceneMp4, "mp4"), (VideoProfile::CoverageWebm, "webm"), (VideoProfile::CoverageMov, "mov")] {
            let path = output.join(format!("movie.{extension}"));
            assert!(!path.exists());
            let chosen = output.join("movie").to_string_lossy().into_owned();
            let picked = std::rc::Rc::new(std::cell::Cell::new(0));
            let calls = picked.clone();
            h.app.services.pick_save = Some(Box::new(move |name, ext| {
                assert_eq!(name, format!("Swing.{extension}"));
                assert_eq!(ext, &[extension]);
                calls.set(calls.get() + 1);
                Box::pin(std::future::ready(Some(chosen.clone())))
            }));
            open_picker_for_profile(&mut h.app, motion.clone(), "Swing", 16, Some(5..9), options.clone(), profile);
            crate::file_picker::tick(&mut h.app, &h.ctx);
            let deadline = Instant::now() + Duration::from_secs(240);
            loop {
                crate::render_workspace::sync_backend(&mut h.app);
                poll_host(&mut h.app, &h.ctx);
                let task = h.app.animation_workspace_state.video.as_ref().expect("picker must start one video task");
                if let Some(result) = task.poll() {
                    assert_eq!(result.unwrap(), path.to_string_lossy());
                    assert_eq!(task.progress().done, 4);
                    break;
                }
                assert!(Instant::now() < deadline, "{extension} export timed out");
                std::thread::sleep(POLL);
            }
            h.app.animation_workspace_state.video = None;
            assert_eq!(picked.get(), 1);
            assert!(path.is_file());
            assert_eq!(h.app.session.revision, revision);
            assert!(Arc::ptr_eq(&document, &h.app.session.doc));
        }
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
        open_picker_in_range(&mut h.app, selection, "Swing", 16, Some(4..7), options);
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
            .arg(&path)
            .output()
            .unwrap();
        assert!(result.status.success());
        let meta: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(meta["streams"][0], json!({"codec_name":"h264","width":160,"height":90,"r_frame_rate":"24/1","nb_frames":"3"}));
        let raw =
            Command::new("ffmpeg").args(["-v", "error", "-i"]).arg(&path).args(["-f", "rawvideo", "-pix_fmt", "gray", "pipe:1"]).output().unwrap();
        assert!(raw.status.success());
        assert_eq!(raw.stdout.len(), 3 * 160 * 90);
    }

    #[test]
    #[ignore = "native fresh Animation UI, Penumbra and FFmpeg integration"]
    fn native_public_video_first_click_through_export_ribbon() {
        assert!(crate::animation_workspace::enabled());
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
        h.app.run("motion.study", json!({"name":"Slide","steps":6,"keys":[{"joint":"Rail","points":[[0,10],[6,22]]}]})).unwrap();
        h.call("ui.resize", json!({"width":1280,"height":720}));
        h.call("ui.camera", json!({"target":[20,5,5],"distance":95}));
        let click = |h: &mut crate::scenario::Harness, handle: &str| h.step(&json!({"click":{"handle":handle}})).unwrap();
        click(&mut h, "ribbon:workspace");
        click(&mut h, "workspace:menu:animation");
        click(&mut h, "tab:ANIMATION EXPORT");
        click(&mut h, "animation:export:backend");
        click(&mut h, "animation:export:penumbra");
        click(&mut h, "animation:export:size");
        click(&mut h, "animation:export:size:720");
        click(&mut h, "animation:export:quality");
        click(&mut h, "animation:export:quality:quick");
        assert!(crate::render_workspace::animation_video_host_not_started(&h.app), "fixture prewarmed the renderer");
        let doc = h.app.session.doc.clone();
        let revision = h.app.session.revision;
        let output = Workspace::new(&std::env::temp_dir()).unwrap();
        let path = output.0.join("movie.mp4");
        let chosen = path.to_string_lossy().into_owned();
        let picked = std::rc::Rc::new(std::cell::Cell::new(0));
        let calls = picked.clone();
        h.app.services.pick_save = Some(Box::new(move |name, ext| {
            assert_eq!(name, "Slide.mp4");
            assert_eq!(ext, &["mp4"]);
            calls.set(calls.get() + 1);
            Box::pin(std::future::ready(Some(chosen.clone())))
        }));
        click(&mut h, "animation:export:video");
        let deadline = Instant::now() + Duration::from_secs(240);
        while !path.exists() || h.app.animation_workspace_state.video.is_some() {
            assert!(Instant::now() < deadline, "first click did not finish: {:?}", h.app.status);
            h.frame();
            std::thread::sleep(POLL);
        }
        assert_eq!(picked.get(), 1);
        assert!(Arc::ptr_eq(&doc, &h.app.session.doc));
        assert_eq!(revision, h.app.session.revision);
        let probe = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-count_frames",
                "-show_entries",
                "stream=codec_name,nb_read_frames,r_frame_rate,width,height",
                "-of",
                "json",
            ])
            .arg(&path)
            .output()
            .unwrap();
        assert!(probe.status.success());
        let meta: Value = serde_json::from_slice(&probe.stdout).unwrap();
        assert_eq!(meta["streams"][0], json!({"codec_name":"h264","nb_read_frames":"6","r_frame_rate":"24/1","width":1280,"height":720}));
        let raw =
            Command::new("ffmpeg").args(["-v", "error", "-i"]).arg(&path).args(["-f", "rawvideo", "-pix_fmt", "gray", "pipe:1"]).output().unwrap();
        assert!(raw.status.success());
        assert_eq!(raw.stdout.len(), 6 * 1280 * 720);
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
            ExportSpan::new(6, None).unwrap(),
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
