//! One-shot feedback for an explicit still Render action. Preview, Check,
//! batch and programmatic commands keep their existing reporting.
use crate::{SolveApp, ui_kit};
use solidcraft_engine::render::job::{ErrorCode, JobError, JobHandle, JobId, Phase};

#[derive(Clone)]
pub(super) struct Watch {
    handle: JobHandle,
}

impl std::fmt::Debug for Watch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(&self.handle.id(), f)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Notice {
    pub(super) message: String,
    pub(super) capacity: bool,
    pub(super) output: Option<(u32, u32)>,
}

impl Notice {
    pub(super) fn job(error: &JobError) -> Option<Self> {
        (error.code != ErrorCode::Cancelled).then(|| Self {
            message: error.to_string(),
            capacity: matches!(error.code, ErrorCode::LimitExceeded | ErrorCode::AllocationFailed),
            output: None,
        })
    }

    fn generic(message: String) -> Self {
        Self { message, capacity: false, output: None }
    }

    pub(super) fn help(&self) -> Option<&'static str> {
        // LimitExceeded also covers geometry, samples and optical work.
        // Match only the host's own diagnostics, never infer free VRAM or a
        // configurable cap from a byte count. Preserve all technical detail.
        if self.message.starts_with("InvalidScene: Penumbra rejects touching or overlapping surfaces (render.scene indices:")
            || self.message.starts_with("InvalidScene: Penumbra cannot certify sufficient optical clearance (render.scene indices:")
        {
            return Some("render.failure.optical_gap");
        }
        if !self.capacity {
            return None;
        }
        let message = self.message.as_str();
        if message.starts_with("LimitExceeded: native render memory needs ") {
            Some("render.failure.host_ram")
        } else if message.starts_with("LimitExceeded: native render shared software pool needs ")
            || message.starts_with("LimitExceeded: image host admission pool is full (")
        {
            Some("render.failure.host_pool")
        } else if message.starts_with("AllocationFailed: ") {
            Some("render.failure.capacity_help")
        } else {
            None
        }
    }
}

fn queue(app: &mut SolveApp, notice: Notice) {
    // Preserve the first unacknowledged failure. The view state is per document.
    app.render_workspace.view.failure_notice.get_or_insert(notice);
}

pub(super) fn watch(app: &mut SolveApp, job: JobId) {
    app.render_workspace.view.explicit_failure_watch = app.session.render_job_handle(job).ok().map(|handle| Watch { handle });
}

pub(super) fn preparation(app: &mut SolveApp, error: &str, request: &serde_json::Value) {
    // The preparation worker returns EngineError::Other(JobError::to_string()).
    // Only its leading code carries meaning, not keywords in arbitrary details.
    if error.starts_with("Cancelled: ") {
        return;
    }
    let mut notice = Notice::generic(error.to_owned());
    notice.capacity = error.starts_with("LimitExceeded: ") || error.starts_with("AllocationFailed: ");
    notice.output = if let Some(name) = request["setup"].as_str() {
        app.session.doc.render.setups.get(name).map(|shot| (shot.width, shot.height))
    } else {
        let dimension = |key: &str| request["settings"][key].as_u64().and_then(|n| u32::try_from(n).ok()).filter(|n| *n > 0);
        dimension("width").zip(dimension("height"))
    };
    queue(app, notice);
}

pub(super) fn poll(app: &mut SolveApp, ctx: &egui::Context) {
    let Some(watch) = &app.render_workspace.view.explicit_failure_watch else { return };
    let Ok(status) = watch.handle.status() else {
        app.render_workspace.view.explicit_failure_watch = None;
        return;
    };
    if !status.progress.phase.terminal() {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
        return;
    }
    app.render_workspace.view.explicit_failure_watch = None;
    if status.progress.phase == Phase::Failed {
        let notice = match status.error.as_ref() {
            Some(error) => Notice::job(error),
            None => Some(Notice::generic(tr!(app, "render.failure.no_detail").into())),
        };
        if let Some(mut notice) = notice {
            notice.output = Some((status.request.width, status.request.height));
            queue(app, notice);
        }
    }
}

pub(super) fn show(app: &mut SolveApp, ctx: &egui::Context) {
    // Do not take focus from an in-progress operation or a native file picker.
    if app.dialog.is_some() || app.file_picker.is_some() || app.file_load_holds() || super::inspector::confirmation_open(app) {
        return;
    }
    let Some(notice) = &app.render_workspace.view.failure_notice else { return };
    let (closed, answer) = ui_kit::Confirm::new(egui::Id::unique("render_explicit_failure"), "status_warning", tr!(app, "render.image_failed"))
        .tone(ui_kit::Tone::Warning)
        .actions(tr!(app, "ui.heading_ok"), "", None)
        .show(ctx, true, |ui| {
            egui::ScrollArea::vertical().max_height(solidcraft_theme::Tokens::get().control_height * 6.0).show(ui, |ui| {
                if let Some((width, height)) = notice.output {
                    let size = format!("{} · {width} × {height} px", tr!(app, "render.frame_output_size"));
                    ui_kit::text(ui, &size, ui_kit::Text::Report("render-failure-size", false));
                }
                if let Some(help) = notice.help() {
                    ui_kit::text(ui, app.tr_by_id(help), ui_kit::Text::Report("render-failure-help", false));
                }
                ui_kit::text(ui, &notice.message, ui_kit::Text::Report("render-failure-detail", false));
            });
        });
    if closed || answer != ui_kit::Action::None {
        app.render_workspace.view.failure_notice = None;
    }
}
