use std::future::Future;
use std::path::Path;

use adamantine_app::data_operation::{DataOperation, DataOperationGuard};
use adamantine_app::session_backup::{self, SessionBackup};
use adamantine_core::text::error_chain;
use gpui::{App, Context, Div, ParentElement as _, Styled as _, Window, div};
use gpui_component::ActiveTheme as _;
use tokio::sync::oneshot;

use super::{AppView, Screen, feedback};
use crate::library::Leave;

/// How far closing the window has got: the backup taken on the way out, or the session writes a
/// close without a backup waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CloseProgress {
    NotStarted,
    BackingUp,
    /// The backup was written or it failed; either way the next close request closes.
    BackupAttempted,
    /// No backup is taken and the close waits for the session writes asked for before it; the
    /// next close request closes at once.
    FinishingWrites,
}

/// What a close the user asked for ends: the window alone, or the app with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CloseTarget {
    Window,
    App,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum CloseRequest {
    Interactive(CloseTarget),
    Signal,
}

impl CloseRequest {
    /// The request that answers both `self` and `other`: either one quitting quits, and a
    /// signal wins over an interactive request, whose failed backup would keep the window open.
    fn joined(self, other: Self) -> Self {
        match (self, other) {
            (Self::Signal, _) | (_, Self::Signal) => Self::Signal,
            (Self::Interactive(CloseTarget::Window), Self::Interactive(CloseTarget::Window)) => {
                Self::Interactive(CloseTarget::Window)
            }
            (Self::Interactive(_), Self::Interactive(_)) => Self::Interactive(CloseTarget::App),
        }
    }

    fn finish(self, window: &mut Window, cx: &App) {
        window.remove_window();
        if !matches!(self, Self::Interactive(CloseTarget::Window)) {
            cx.quit();
        }
    }
}

impl AppView {
    /// Whether the window may close now, ending `target`. Once a data
    /// directory has been unlocked, the first request takes the end-of-session backup instead and
    /// closes when it is written. A backup that fails keeps the window open with a report, and
    /// the next request closes without one. A request while the backup is still being written
    /// closes at once, so a slow backup never holds the app open.
    ///
    /// The close backup is a backup data operation: while another data operation runs it waits
    /// for that one to end, with the window open, and a further request closes at once. No
    /// other operation can begin while it waits, so the wait ends with the one that runs. While
    /// the database is lent to a worker that replaces it (see [`AppView::lend_database`]),
    /// every further request is held instead, signals included, because closing mid-swap could
    /// leave no database behind: it is answered once the database is back.
    ///
    /// A note typed in the open Prompt menu is stored before the window goes: before the backup
    /// is taken, or, when none is, before the window closes, which then waits for the session
    /// writes under way. A further request while it waits closes at once.
    ///
    /// A Library draft that changed comes first: the request is refused and the unsaved-changes
    /// guard asks about the draft. Discarding it, or saving it successfully, makes the request
    /// again. A guard already open for another way out keeps its own destination, so the close
    /// has to be asked for again afterwards. A close that waited asks the same before it ends, so
    /// a draft changed while it waited is never discarded, and one that waited for the session
    /// writes is held instead when the database went on loan meanwhile.
    pub(super) fn close_requested(
        &mut self,
        target: CloseTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.request_close(CloseRequest::Interactive(target), window, cx)
    }

    fn request_close(
        &mut self,
        request: CloseRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.save_geometry_now(window);
        if let CloseRequest::Interactive(target) = request
            && let Some(library) = self.library.clone()
            && library.read(cx).has_unsaved_draft(cx)
        {
            library.update(cx, |library, cx| {
                library.request_leave(Leave::CloseWindow(target), window, cx);
            });
            return false;
        }
        if let Some(availability) = &self.focus_availability {
            availability.pause();
        }
        if matches!(self.screen, Screen::Opening) {
            self.held_close = Some(self.held_close.map_or(request, |held| held.joined(request)));
            return false;
        }
        match self.close_progress {
            CloseProgress::NotStarted if self.unlocked() => {
                self.start_close_backup(request, window, cx);
                false
            }
            _ if self.input_blocked() => {
                tracing::info!(request = ?request, result = "held", "app_view.close");
                self.held_close =
                    Some(self.held_close.map_or(request, |held| held.joined(request)));
                false
            }
            CloseProgress::BackingUp => {
                tracing::warn!(result = "abandoned", "app_view.close_backup");
                true
            }
            CloseProgress::FinishingWrites => {
                tracing::warn!(result = "abandoned", "app_view.close_session_writes");
                true
            }
            CloseProgress::NotStarted | CloseProgress::BackupAttempted => {
                self.hand_over_note(cx);
                if self.session_writes == 0 {
                    return true;
                }
                self.finish_after_session_writes(request, window, cx);
                false
            }
        }
    }

    /// Stores the note typed in the open Prompt menu, which is otherwise stored on blur or when
    /// the menu closes: none of the ways out of the app moves focus first. The write is queued
    /// at once, so [`Self::session_writes_over`] called next waits for it. Without a database
    /// to write to, the note is left in the menu.
    fn hand_over_note(&mut self, cx: &mut Context<Self>) {
        if self.database_location().is_none() {
            return;
        }
        let unstored = self
            .composer_chips(cx)
            .update(cx, |chips, cx| chips.take_unstored_note(cx));
        if let Some((session_id, note)) = unstored {
            self.set_session_author_note(session_id, note, cx);
        }
    }

    /// Closes the window, and quits with it when `target` is the app, once nothing holds the
    /// close back.
    pub(crate) fn close_window(
        &mut self,
        target: CloseTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close(CloseRequest::Interactive(target), window, cx);
    }

    /// Quits after saving window geometry and attempting the close backup, without prompting.
    pub(crate) fn quit_from_signal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close(CloseRequest::Signal, window, cx);
    }

    /// Saves the window geometry not written yet. A quit that comes from the platform (Dock Quit,
    /// logging out) arrives here without a close request and skips the closing backup: GPUI waits
    /// only `gpui::SHUTDOWN_TIMEOUT` for quit observers and cannot put the quit off, so taking the
    /// backup here needs a GPUI that can.
    pub(super) fn app_quitting(&mut self) {
        self.settings.flush();
        let backup_unfinished = match self.close_progress {
            CloseProgress::NotStarted => self.unlocked(),
            CloseProgress::BackingUp => true,
            CloseProgress::BackupAttempted | CloseProgress::FinishingWrites => false,
        };
        if backup_unfinished {
            tracing::warn!(
                result = "skipped",
                reason = "platform_quit",
                "app_view.close_backup"
            );
        }
    }

    /// Whether the data directory is unlocked. A passkey change or a restore has the database on
    /// loan, so a running operation also means that it is.
    fn unlocked(&self) -> bool {
        self.session.open.is_some() || self.data_operations.running().is_some()
    }

    fn close(&mut self, request: CloseRequest, window: &mut Window, cx: &mut Context<Self>) {
        if self.request_close(request, window, cx) {
            request.finish(window, cx);
        }
    }

    /// Answers a close request held while the database was lent, now that it is back. A close
    /// backup already waiting takes the held request with it when it begins.
    pub(super) fn release_held_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_progress == CloseProgress::BackingUp {
            return;
        }
        if let Some(request) = self.held_close.take() {
            self.close(request, window, cx);
        }
    }

    /// Resolves once no session write is under way: every write asked for so far is stored and
    /// its result handled, so the write count is zero.
    fn session_writes_over(&mut self) -> impl Future<Output = ()> + use<> {
        let settled = (self.session_writes > 0).then(|| {
            let (sender, settled) = oneshot::channel();
            self.writes_settled.push(sender);
            settled
        });
        async move {
            if let Some(settled) = settled {
                // A view that went away has nothing left to wait for.
                settled.await.ok();
            }
        }
    }

    /// Finishes `request` once the session writes under way are stored, so that quitting never
    /// drops what the user just changed. A further request closes at once.
    fn finish_after_session_writes(
        &mut self,
        request: CloseRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_progress = CloseProgress::FinishingWrites;
        let writes = self.session_writes_over();
        cx.spawn_in(window, async move |this, cx| {
            writes.await;
            this.update_in(cx, |view, window, cx| {
                view.finish_when_writes_are_over(request, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Finishes `request`, which waited for the session writes, as [`after_session_writes`]
    /// decides from what began since they were reported over.
    fn finish_when_writes_are_over(
        &mut self,
        request: CloseRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match after_session_writes(self.session_writes, self.input_blocked()) {
            AfterSessionWrites::Finish => {
                self.close_progress = CloseProgress::BackupAttempted;
                self.finish_close(request, window, cx);
            }
            AfterSessionWrites::WaitAgain => self.finish_after_session_writes(request, window, cx),
            AfterSessionWrites::Hold => {
                self.held_close =
                    Some(self.held_close.map_or(request, |held| held.joined(request)));
            }
        }
    }

    /// Ends `request`, unless it was asked for interactively and the Library holds a draft that
    /// changed meanwhile: then the unsaved-changes guard asks about the draft, and discarding or
    /// saving it asks for the close again.
    fn finish_close(&mut self, request: CloseRequest, window: &mut Window, cx: &mut Context<Self>) {
        if let CloseRequest::Interactive(target) = request
            && let Some(library) = self.library.clone()
            && library.read(cx).has_unsaved_draft(cx)
        {
            if let Some(availability) = &self.focus_availability {
                availability.resume();
            }
            library.update(cx, |library, cx| {
                library.request_leave(Leave::CloseWindow(target), window, cx);
            });
            cx.notify();
            return;
        }
        request.finish(window, cx);
    }

    /// Waits for any running data operation to end, stores the note typed in the open Prompt
    /// menu and waits for the session writes, then takes the close backup as a backup data
    /// operation of its own. A running Verify or Rebuild index is cancelled first, since
    /// either stops only where nothing partial is left (a rebuild already saving is waited
    /// for), and a long one would otherwise hold the close back. An open "Replace the backup
    /// index" is answered with Cancel, keeping the old index, for the same reason.
    fn start_close_backup(
        &mut self,
        request: CloseRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_progress = CloseProgress::BackingUp;
        self.cancel_row_operation();
        self.keep_old_index_on_close(window, cx);
        cx.notify();
        let operations = self.data_operations.clone();
        cx.spawn_in(window, async move |this, cx| {
            let operation = operations.begin_when_free(DataOperation::Backup).await;
            // The database is back from any loan by now, so the note can be written, and the
            // snapshot then holds it.
            let writes = this.update(cx, |view, cx| {
                view.hand_over_note(cx);
                view.session_writes_over()
            });
            if let Ok(writes) = writes {
                writes.await;
            }
            this.update_in(cx, |view, window, cx| {
                view.take_close_backup(request, operation, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Snapshots the open data directory with the backup settings `config.toml` holds now, as
    /// 3.x did after a session, off the foreground thread. A request held while the database was
    /// lent joins `request`. A directory whose database could not be opened again after a loan
    /// is not backed up, and neither is one whose backup index cannot open, which the backup
    /// would fail on: the window closes without it.
    fn take_close_backup(
        &mut self,
        request: CloseRequest,
        operation: DataOperationGuard,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        let request = self
            .held_close
            .take()
            .map_or(request, |held| request.joined(held));
        if self.backup_index_unavailable() {
            tracing::warn!(
                result = "skipped",
                reason = "backup_index_unavailable",
                "app_view.close_backup"
            );
            self.close_progress = CloseProgress::BackupAttempted;
            self.finish_close(request, window, cx);
            return;
        }
        let Some(open) = self.session.open.take() else {
            tracing::info!(result = "skipped", "app_view.close_backup");
            self.close_progress = CloseProgress::BackupAttempted;
            self.finish_close(request, window, cx);
            return;
        };
        let data_dir = open.directory.path().to_path_buf();
        self.back_up_in_background(
            (open.directory.clone(), open.keys.clone()),
            operation,
            session_backup::snapshot_session,
            move |view, outcome, window, cx| {
                view.session.open = Some(open);
                view.finish_close_backup(request, &data_dir, outcome, window, cx);
            },
            window,
            cx,
        );
    }

    pub(super) fn close_backup_progress(&self, cx: &App) -> Option<Div> {
        (self.close_progress == CloseProgress::BackingUp).then(|| {
            let progress = match self.data_operations.running() {
                Some(running) if running != DataOperation::Backup => {
                    format!("Waiting for {running} to finish, then taking a backup before closing…")
                }
                _ => "Taking a backup before closing…".to_owned(),
            };
            div()
                .px_3()
                .py_1()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(progress)
        })
    }

    fn finish_close_backup(
        &mut self,
        request: CloseRequest,
        data_dir: &Path,
        outcome: anyhow::Result<SessionBackup>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_progress = CloseProgress::BackupAttempted;
        match outcome {
            Ok(backup) => {
                tracing::info!(data_dir = %data_dir.display(), outcome = ?backup, "app_view.close_backup");
            }
            Err(error) => {
                tracing::error!(
                    data_dir = %data_dir.display(),
                    error = %error_chain(error.as_ref()),
                    "app_view.close_backup"
                );
                if matches!(request, CloseRequest::Interactive { .. }) {
                    if let Some(availability) = &self.focus_availability {
                        availability.resume();
                    }
                    // A Settings opened while the close waited left the point list unread.
                    self.load_backup_points(cx);
                    feedback::show_report(
                        "The backup taken on closing failed",
                        format!("{error:#}\n\nClose the window again to quit without a backup.")
                            .into(),
                        window,
                        cx,
                    );
                    cx.notify();
                    return;
                }
            }
        }
        self.finish_close(request, window, cx);
    }
}

/// What a close that waited for the session writes does once they were reported over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AfterSessionWrites {
    Finish,
    /// A write asked for since then is still being stored.
    WaitAgain,
    /// The database went on loan since then, so the close waits until it is back.
    Hold,
}

/// What a close does once the session writes it waited for were reported over, with
/// `session_writes` now under way and the database lent when `input_blocked` holds.
fn after_session_writes(session_writes: usize, input_blocked: bool) -> AfterSessionWrites {
    if input_blocked {
        AfterSessionWrites::Hold
    } else if session_writes > 0 {
        AfterSessionWrites::WaitAgain
    } else {
        AfterSessionWrites::Finish
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_close_after_the_writes_waits_for_new_writes_and_holds_for_a_loan() {
        assert_eq!(after_session_writes(0, false), AfterSessionWrites::Finish);
        assert_eq!(
            after_session_writes(1, false),
            AfterSessionWrites::WaitAgain
        );
        assert_eq!(after_session_writes(0, true), AfterSessionWrites::Hold);
        assert_eq!(after_session_writes(2, true), AfterSessionWrites::Hold);
    }
}
