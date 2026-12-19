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
}

impl Notice {
    pub(super) fn job(error: &JobError) -> Option<Self> {
        (error.code != ErrorCode::Cancelled)
            .then(|| Self { message: error.to_string(), capacity: matches!(error.code, ErrorCode::LimitExceeded | ErrorCode::AllocationFailed) })
    }

    fn generic(message: String) -> Self {
        Self { message, capacity: false }
    }
}

fn queue(app: &mut SolveApp, notice: Notice) {
    // Preserve the first unacknowledged failure. The view state is per document.
    app.render_workspace.view.failure_notice.get_or_insert(notice);
}

pub(super) fn watch(app: &mut SolveApp, job: JobId) {
    app.render_workspace.view.explicit_failure_watch = app.session.render_job_handle(job).ok().map(|handle| Watch { handle });
}

pub(super) fn preparation(app: &mut SolveApp, error: &str) {
    queue(app, Notice::generic(error.to_owned()));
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
        if let Some(notice) = notice {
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
                ui_kit::text(ui, &notice.message, ui_kit::Text::Inline);
                if notice.capacity {
                    ui_kit::text(ui, tr!(app, "render.failure.capacity_help"), ui_kit::Text::Inline);
                }
            });
        });
    if closed || answer != ui_kit::Action::None {
        app.render_workspace.view.failure_notice = None;
    }
}
