use std::convert::Infallible;
use std::future::Future;
use std::path::Path;
use std::rc::Rc;

use adamantine_app::data_operation::{DataOperation, DataOperationGuard};
use adamantine_app::session_backup::{self, SessionBackup};
use adamantine_core::text::error_chain;
use gpui::{App, Context, Div, ParentElement as _, SharedString, Styled as _, Window, div};
use gpui_component::ActiveTheme as _;

use super::work::EveryTime;
use super::{AppView, feedback};
use crate::chat_view::CloseRefusal;
use crate::library::editing::Leave;

const HOW_TO_KEEP_UNSAVED: &str = "To keep it, choose Save or Send in the session. Closing the \
    window again does not save it.";

/// How far closing the window has got: the backup taken on the way out, or the writes a close
/// without a backup waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CloseProgress {
    NotStarted,
    BackingUp,
    /// The backup was written or it failed; either way the next close request closes.
    BackupAttempted,
    /// No backup is taken and the close waits for the writes under way; the next close request
    /// closes at once.
    FinishingWrites,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CloseRequest {
    /// The user asked for it.
    Interactive,
    Signal,
}

impl CloseRequest {
    /// The request that answers both `self` and `other`: a signal wins over an interactive
    /// request, whose failed backup would keep the window open.
    fn joined(self, other: Self) -> Self {
        match (self, other) {
            (Self::Signal, _) | (_, Self::Signal) => Self::Signal,
            (Self::Interactive, Self::Interactive) => Self::Interactive,
        }
    }
}

impl AppView {
    /// Whether the window may close now, which quits the app with it. Once a data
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
    /// leave no database behind: it is answered once the database is back. So is one made while the
    /// directory is set up on a first run, or opened with nothing to type.
    ///
    /// A note typed in the open Prompt menu is stored before the window goes, and so are what was
    /// typed in Settings and what has arrived of a reply, which is stopped: before the backup is
    /// taken, or, when none is, before the window closes, which then waits for the writes under
    /// way. A further request while it waits closes at once. An interactive request that finds an
    /// edit or a reply that is not stored on screen, or a message not sent in any session, keeps the
    /// window open once, so that it can be kept, and the next goes on without it.
    ///
    /// A Library draft or Edit group… that changed comes first: the request is refused and the
    /// unsaved-changes guard asks about the change. Discarding it, or saving it successfully, makes
    /// the request again. A request while a save runs waits for its answer, and a further one
    /// closes at once, so a save that never ends does not hold the app open. A guard already open
    /// for another way out keeps its own destination, so the close has to be asked for again
    /// afterwards. A close that waited asks the same before it ends, so a draft changed while it
    /// waited is never discarded, and one that waited for the writes is held instead when the
    /// database went on loan meanwhile.
    pub(super) fn close_requested(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.request_close(CloseRequest::Interactive, window, cx)
    }

    fn request_close(
        &mut self,
        request: CloseRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.save_geometry_now(window, cx);
        if request == CloseRequest::Interactive {
            let library = self.library();
            if library.is_some_and(|library| library.read(cx).saves_to_close_window()) {
                tracing::warn!(result = "abandoned", "app_view.close_library_save");
                return true;
            }
            if self.asks_before_closing(window, cx) {
                return false;
            }
        }
        if let Some(availability) = &self.focus_availability {
            availability.pause();
        }
        if self.is_setting_up(cx) {
            self.hold_close(request);
            return false;
        }
        // What is being written may be what is not stored yet, so that is waited for first.
        let begins = matches!(
            self.close_progress,
            CloseProgress::NotStarted | CloseProgress::BackupAttempted
        );
        if begins
            && !self.work.is_writing()
            && let Some(refusal) = self.refused_for(request, cx)
        {
            self.stay_open_for(refusal, window, cx);
            return false;
        }
        match self.close_progress {
            CloseProgress::NotStarted if self.unlocked() => {
                self.start_close_backup(request, window, cx);
                false
            }
            _ if self.input_blocked() => {
                tracing::info!(request = ?request, result = "held", "app_view.close");
                self.hold_close(request);
                false
            }
            CloseProgress::BackingUp => {
                tracing::warn!(result = "abandoned", "app_view.close_backup");
                true
            }
            CloseProgress::FinishingWrites => {
                tracing::warn!(result = "abandoned", "app_view.close_writes");
                true
            }
            CloseProgress::NotStarted | CloseProgress::BackupAttempted => {
                self.hand_over_unstored(window, cx);
                if self.work.is_writing() {
                    self.finish_after_writes(request, cx);
                    return false;
                }
                true
            }
        }
    }

    fn asks_before_closing(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.asks_before(Leave::CloseWindow, Rc::new(Self::close_window), window, cx)
    }

    /// Stores what the user would otherwise lose with the window, so that [`Self::after_writes`]
    /// called next waits for it. The reply under way is stopped, and what arrived of it is stored.
    /// The note typed in the open Prompt menu is stored too, and so is what was typed in Settings,
    /// which are otherwise stored on blur or when the menu or Settings closes: none of the ways out
    /// of the app moves focus first. Without a database to write to, the note is left in the menu.
    fn hand_over_unstored(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hand_over_note(cx);
        if let Some(settings) = self.settings_modal().cloned() {
            self.save_typed_settings(&settings, window, cx);
        }
        if let Some(turn) = self.chat.update(cx, |chat, _| chat.finish_for_close()) {
            let stored = move || {
                turn.wait();
                Ok::<_, Infallible>(())
            };
            self.write_files(EveryTime, stored, |_, _, _, _| {}, cx);
        }
    }

    /// Whether something came up since [`Self::hand_over_unstored`] was last called that it would
    /// store: a reply asked for, or text typed in Settings or the author's note. Each is found
    /// once, so a value that is refused does not hold the window open.
    fn holds_unstored(&self, cx: &Context<Self>) -> bool {
        if self.chat.read(cx).is_generating() {
            return true;
        }
        // Without an open directory nothing typed can be saved, so it would be asked for forever.
        self.session.open.is_some()
            && (self.composer_chips(cx).read(cx).holds_new_note(cx)
                || self
                    .settings_modal()
                    .is_some_and(|settings| settings.read(cx).holds_uncommitted_text()))
    }

    /// Refuses `request` once for each edit or reply that is not stored, and once for the messages
    /// not sent.
    fn refused_for(
        &mut self,
        request: CloseRequest,
        cx: &mut Context<Self>,
    ) -> Option<CloseRefusal> {
        (request == CloseRequest::Interactive)
            .then(|| self.chat.update(cx, |chat, cx| chat.refuse_close(cx)))
            .flatten()
    }

    /// Says with `refusal` what the window stays open for. The next request starts over.
    fn stay_open_for(
        &mut self,
        refusal: CloseRefusal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        tracing::warn!(result = "refused", reason = "unsaved", "app_view.close");
        self.close_progress = CloseProgress::NotStarted;
        let (title, report) = match refusal {
            CloseRefusal::Unsaved(unsaved) => (unsaved.title(), HOW_TO_KEEP_UNSAVED.to_owned()),
            CloseRefusal::Unsent(sessions) => {
                let sessions: Vec<String> = sessions
                    .iter()
                    .map(|session| self.call_session(session.as_deref(), cx))
                    .collect();
                let report = format!(
                    "It was left in {}. To keep it, send it there. Closing the window again \
                     discards it.",
                    sessions.join(" and in ")
                );
                ("A message is not sent", report)
            }
        };
        self.stay_open(title, report.into(), window, cx);
    }

    /// What a report calls the session `id`, or the lack of one.
    pub(super) fn call_session(&self, id: Option<&str>, cx: &App) -> String {
        let Some(id) = id else {
            return "no session".to_owned();
        };
        let sidebar = self.sidebar.read(cx);
        let listed = sidebar.sessions().iter().find(|session| session.id == id);
        listed.map_or_else(
            || "a session that is not listed".to_owned(),
            |session| format!("\u{201c}{}\u{201d}", session.name),
        )
    }

    /// Takes back a close that cannot go through, and reports why. Call it with no data operation
    /// held, since it reads the backup points again.
    fn stay_open(
        &mut self,
        title: &'static str,
        report: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(availability) = &self.focus_availability {
            availability.resume();
        }
        // A Settings opened while the close waited left the point list unread.
        self.load_backup_points(cx);
        feedback::show_report(title, report, window, cx);
        cx.notify();
    }

    fn hand_over_note(&mut self, cx: &mut Context<Self>) {
        if self.session.open.is_none() {
            return;
        }
        let unstored = self
            .composer_chips(cx)
            .update(cx, |chips, cx| chips.take_unstored_note(cx));
        if let Some((session_id, note)) = unstored {
            self.set_session_author_note(session_id, note, cx);
        }
    }

    /// Closes the window, which quits the app with it, once nothing holds the close back.
    pub(crate) fn close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close(CloseRequest::Interactive, window, cx);
    }

    /// Quits after saving window geometry and attempting the close backup, without prompting.
    pub(crate) fn quit_from_signal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close(CloseRequest::Signal, window, cx);
    }

    /// Saves the window geometry not written yet. A quit that comes from the platform (Dock Quit,
    /// logging out) arrives here without a close request and skips the closing backup: GPUI waits
    /// only `gpui::SHUTDOWN_TIMEOUT` for quit observers and cannot put the quit off, so taking the
    /// backup here needs a GPUI that can. What arrived of a reply is stored in that time, and so
    /// are the writes under way: the returned future ends once they are.
    pub(super) fn app_quitting(
        &mut self,
        cx: &mut Context<Self>,
    ) -> impl Future<Output = ()> + use<> {
        self.save_window_now(cx);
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
        let turn = self.chat.update(cx, |chat, _| chat.finish_for_quit());
        // A close asked for before has handed the reply over to a write that waits for it.
        let last_write = self.work.last_write();
        async move {
            turn.over().await;
            if let Some(last_write) = last_write {
                last_write.over().await;
            }
        }
    }

    /// Whether the data directory is unlocked. A passkey change or a restore has the database on
    /// loan, so a running operation also means that it is.
    fn unlocked(&self) -> bool {
        self.session.open.is_some() || self.data_operations.running().is_some()
    }

    fn close(&mut self, request: CloseRequest, window: &mut Window, cx: &mut Context<Self>) {
        if self.request_close(request, window, cx) {
            window.remove_window();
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

    /// Finishes `request` once the writes under way are over, so that quitting never drops what the
    /// user just changed. A further request closes at once.
    fn finish_after_writes(&mut self, request: CloseRequest, cx: &mut Context<Self>) {
        self.close_progress = CloseProgress::FinishingWrites;
        self.after_writes(
            move |view, window, cx| {
                // The writes are over, so a request held for a loan is answered as one that
                // follows an attempted backup, and not as a second request that closes at once.
                view.close_progress = CloseProgress::BackupAttempted;
                view.finish_close(request, window, cx);
            },
            cx,
        );
    }

    /// Keeps `request` until the database is back from its loan.
    fn hold_close(&mut self, request: CloseRequest) {
        self.held_close = Some(self.held_close.map_or(request, |held| held.joined(request)));
    }

    /// Ends `request`, or holds it when the database went on loan meanwhile. What
    /// [`Self::holds_unstored`] finds is stored first, and every write under way is waited for. A
    /// draft changed meanwhile keeps an interactive request from ending: the unsaved-changes guard
    /// asks about it, and discarding or saving it asks for the close again.
    fn finish_close(&mut self, request: CloseRequest, window: &mut Window, cx: &mut Context<Self>) {
        if self.input_blocked() {
            self.hold_close(request);
            return;
        }
        let unstored = self.holds_unstored(cx);
        if unstored {
            self.hand_over_unstored(window, cx);
        }
        if unstored || self.work.is_writing() {
            self.finish_after_writes(request, cx);
            return;
        }
        if request == CloseRequest::Interactive && self.asks_before_closing(window, cx) {
            if let Some(availability) = &self.focus_availability {
                availability.resume();
            }
            cx.notify();
            return;
        }
        match self.refused_for(request, cx) {
            Some(refusal) => self.stay_open_for(refusal, window, cx),
            None => window.remove_window(),
        }
    }

    /// Waits for any running data operation to end, stores what [`Self::hand_over_unstored`] hands
    /// over and waits for every write, then takes the close backup as a backup data operation of
    /// its own. A running Verify or Rebuild index is cancelled first, since either stops only where
    /// nothing partial is left (a rebuild already saving is waited for), and a long one would
    /// otherwise hold the close back. An open "Replace the backup index" is answered with Cancel,
    /// keeping the old index, for the same reason.
    fn start_close_backup(
        &mut self,
        request: CloseRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_progress = CloseProgress::BackingUp;
        // Now rather than once the operation under way is over, so that nothing more is asked of
        // the model for a window that closes.
        self.chat.read(cx).end_generation();
        self.cancel_row_operation();
        self.keep_old_index_on_close(window, cx);
        cx.notify();
        let operations = self.data_operations.clone();
        cx.spawn_in(window, async move |this, cx| {
            let operation = operations.begin_when_free(DataOperation::Backup).await;
            // The database is back from any loan by now, so the note and the reply can be written,
            // and the snapshot then holds them.
            this.update_in(cx, |view, window, cx| {
                view.hand_over_unstored(window, cx);
                view.after_writes(
                    move |view, window, cx| view.take_close_backup(request, operation, window, cx),
                    cx,
                );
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
        if let Some(refusal) = self.refused_for(request, cx) {
            drop(operation);
            self.stay_open_for(refusal, window, cx);
            return;
        }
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
        let Some(directory) = self.session.directory().cloned() else {
            tracing::info!(result = "skipped", "app_view.close_backup");
            self.close_progress = CloseProgress::BackupAttempted;
            self.finish_close(request, window, cx);
            return;
        };
        let data_dir = directory.path().to_path_buf();
        // The directory stays open meanwhile, so that what the window still changes is stored.
        self.back_up_in_background(
            (directory, self.keys().cloned()),
            operation,
            session_backup::snapshot_session,
            move |view, outcome, window, cx| {
                view.finish_close_backup(request, &data_dir, outcome, window, cx);
            },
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
                if request == CloseRequest::Interactive {
                    self.stay_open(
                        "The backup taken on closing failed",
                        format!("{error:#}\n\nClose the window again to quit without a backup.")
                            .into(),
                        window,
                        cx,
                    );
                    return;
                }
            }
        }
        self.finish_close(request, window, cx);
    }
}
