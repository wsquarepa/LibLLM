use std::path::Path;

use adamantine_app::session_backup;
use gpui::{App, Context, Div, ParentElement as _, Styled as _, Window, div};
use gpui_component::ActiveTheme as _;

use super::{AppView, feedback};
use crate::library::Leave;
use crate::tokio_bridge;

/// Where the backup taken when the window closes stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CloseBackup {
    NotStarted,
    Running,
    /// It was written or it failed; either way the next close request closes.
    Attempted,
}

impl AppView {
    /// Whether the window may close now; `quit` says the app quits with it. Once a data
    /// directory has been unlocked, the first request takes the end-of-session backup instead and
    /// closes when it is written. A backup that fails keeps the window open with a report, and
    /// the next request closes without one. A request while the backup is still being written
    /// closes at once, so a slow backup never holds the app open.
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
        self.save_geometry_now(window);
        if let Some(library) = self.library.clone()
            && library.read(cx).has_unsaved_draft(cx)
        {
            library.update(cx, |library, cx| {
                library.request_leave(Leave::CloseWindow { quit }, window, cx);
            });
            return false;
        }
        match self.close_backup {
            CloseBackup::NotStarted if self.session.database.is_some() => {
                self.start_close_backup(quit, window, cx);
                false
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
        if self.close_requested(quit, window, cx) {
            window.remove_window();
            if quit {
                cx.quit();
            }
        }
    }

    /// Snapshots the open data directory with the backup settings `config.toml` holds now, as
    /// 3.x did after a session, off the foreground thread.
    fn start_close_backup(&mut self, quit: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(data_dir) = self
            .session
            .directory
            .as_ref()
            .map(|directory| directory.path().to_path_buf())
        else {
            return;
        };
        let backup = match adamantine_config::load() {
            Ok(config) => config.backup,
            Err(error) => {
                self.close_backup_failed(&data_dir, error.to_string(), window, cx);
                return;
            }
        };
        self.close_backup = CloseBackup::Running;
        cx.notify();
        let keys = self.session.keys.clone();
        let snapshot_dir = data_dir.clone();
        let work = tokio_bridge::spawn_blocking(cx, move || {
            session_backup::snapshot_session(&snapshot_dir, keys.as_ref(), &backup)
        });
        cx.spawn_in(window, async move |this, cx| {
            let outcome = match work.await {
                Ok(result) => result.map_err(|error| error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            this.update_in(cx, |view, window, cx| match outcome {
                Ok(backup) => {
                    tracing::info!(data_dir = %data_dir.display(), outcome = ?backup, "app_view.close_backup");
                    view.close_backup = CloseBackup::Attempted;
                    window.remove_window();
                    if quit {
                        cx.quit();
                    }
                }
                Err(error) => view.close_backup_failed(&data_dir, error, window, cx),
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

    fn close_backup_failed(
        &mut self,
        data_dir: &Path,
        error: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        tracing::error!(data_dir = %data_dir.display(), error = %error, "app_view.close_backup");
        self.close_backup = CloseBackup::Attempted;
        feedback::show_report(
            "The backup taken on closing failed",
            format!("{error}\n\nClose the window again to quit without a backup.").into(),
            window,
            cx,
        );
        cx.notify();
    }
}
