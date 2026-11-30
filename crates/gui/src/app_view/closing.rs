use std::path::Path;
use std::sync::Arc;

use adamantine_app::data_operation::{DataOperation, DataOperationGuard};
use adamantine_app::session_backup::{self, SessionBackup};
use gpui::{App, Context, Div, ParentElement as _, Styled as _, Window, div};
use gpui_component::ActiveTheme as _;

use super::{AppView, feedback};
use crate::library::Leave;

/// Where the backup taken when the window closes stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CloseBackup {
    NotStarted,
    Running,
    /// It was written or it failed; either way the next close request closes.
    Attempted,
}

#[derive(Clone, Copy)]
enum CloseRequest {
    Interactive { quit: bool },
    Signal,
}

impl CloseRequest {
    fn finish(self, window: &mut Window, cx: &App) {
        window.remove_window();
        if !matches!(self, Self::Interactive { quit: false }) {
            cx.quit();
        }
    }
}

impl AppView {
    /// Whether the window may close now; `quit` says the app quits with it. Once a data
    /// directory has been unlocked, the first request takes the end-of-session backup instead and
    /// closes when it is written. A backup that fails keeps the window open with a report, and
    /// the next request closes without one. A request while the backup is still being written
    /// closes at once, so a slow backup never holds the app open.
    ///
    /// The close backup is a backup data operation. While another data operation runs (Back up
    /// now, say) the window closes without it, as it would for a close backup still running.
    ///
    /// A Library draft that changed comes first: the request is refused and the unsaved-changes
    /// guard asks about the draft. Discarding it, or saving it successfully, makes the request
    /// again. A guard already open for another way out keeps its own destination, so the close
    /// has to be asked for again afterwards.
    pub(super) fn close_requested(
        &mut self,
        quit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.request_close(CloseRequest::Interactive { quit }, window, cx)
    }

    fn request_close(
        &mut self,
        request: CloseRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.save_geometry_now(window);
        if let CloseRequest::Interactive { quit } = request
            && let Some(library) = self.library.clone()
            && library.read(cx).has_unsaved_draft(cx)
        {
            library.update(cx, |library, cx| {
                library.request_leave(Leave::CloseWindow { quit }, window, cx);
            });
            return false;
        }
        match self.close_backup {
            CloseBackup::NotStarted if self.session.database.is_some() => {
                match self.data_operations.begin(DataOperation::Backup) {
                    Ok(operation) => {
                        self.start_close_backup(request, operation, window, cx);
                        false
                    }
                    Err(busy) => {
                        tracing::warn!(running = %busy.running, result = "skipped", "app_view.close_backup");
                        true
                    }
                }
            }
            CloseBackup::Running => {
                tracing::warn!(result = "abandoned", "app_view.close_backup");
                true
            }
            CloseBackup::NotStarted | CloseBackup::Attempted => true,
        }
    }

    /// Closes the window, and quits with it if `quit`, once nothing holds the close back.
    pub(super) fn close_window(&mut self, quit: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.close(CloseRequest::Interactive { quit }, window, cx);
    }

    /// Quits after saving window geometry and attempting the close backup, without prompting.
    pub(crate) fn quit_from_signal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close(CloseRequest::Signal, window, cx);
    }

    fn close(&mut self, request: CloseRequest, window: &mut Window, cx: &mut Context<Self>) {
        if self.request_close(request, window, cx) {
            request.finish(window, cx);
        }
    }

    /// Snapshots the open data directory with the backup settings `config.toml` holds now, as
    /// 3.x did after a session, off the foreground thread.
    fn start_close_backup(
        &mut self,
        request: CloseRequest,
        operation: DataOperationGuard,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(directory) = self.session.directory.as_ref().map(Arc::clone) else {
            return;
        };
        let data_dir = directory.path().to_path_buf();
        let backup = match adamantine_config::load() {
            Ok(config) => config.backup,
            Err(error) => {
                self.finish_close_backup(request, &data_dir, Err(error.to_string()), window, cx);
                return;
            }
        };
        self.close_backup = CloseBackup::Running;
        cx.notify();
        let keys = self.session.keys.clone();
        // Tokio joins its blocking workers on shutdown. GPUI can quit with this snapshot still
        // running, so the worker keeps the writer lock for as long as it can write to the directory.
        let work = cx.background_executor().spawn(async move {
            let outcome =
                session_backup::snapshot_session(directory.path(), keys.as_ref(), &backup);
            drop(operation);
            outcome
        });
        cx.spawn_in(window, async move |this, cx| {
            let outcome = work.await.map_err(|error| error.to_string());
            this.update_in(cx, |view, window, cx| {
                view.finish_close_backup(request, &data_dir, outcome, window, cx);
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn close_backup_progress(&self, cx: &App) -> Option<Div> {
        (self.close_backup == CloseBackup::Running).then(|| {
            div()
                .px_3()
                .py_1()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("Taking a backup before closing…")
        })
    }

    fn finish_close_backup(
        &mut self,
        request: CloseRequest,
        data_dir: &Path,
        outcome: Result<SessionBackup, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_backup = CloseBackup::Attempted;
        match outcome {
            Ok(backup) => {
                tracing::info!(data_dir = %data_dir.display(), outcome = ?backup, "app_view.close_backup");
            }
            Err(error) => {
                tracing::error!(data_dir = %data_dir.display(), error = %error, "app_view.close_backup");
                if matches!(request, CloseRequest::Interactive { .. }) {
                    feedback::show_report(
                        "The backup taken on closing failed",
                        format!("{error}\n\nClose the window again to quit without a backup.")
                            .into(),
                        window,
                        cx,
                    );
                    cx.notify();
                    return;
                }
            }
        }
        request.finish(window, cx);
    }
}
