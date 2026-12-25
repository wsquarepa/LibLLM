use std::convert::Infallible;
use std::future::Future;
use std::path::Path;
use std::rc::Rc;

use adamantine_app::data_operation::{DataOperation, DataOperationGuard};
use adamantine_app::session_backup::{self, SessionBackup};
use adamantine_app::settings::SettingChange;
use adamantine_core::author_note::AuthorNote;
use adamantine_core::text::error_chain;
use gpui::{App, Context, Div, ParentElement as _, Styled as _, Window, div};
use gpui_component::ActiveTheme as _;
use gpui_component::dialog::DialogId;

use super::AppView;
use super::feedback::{self, ReportAnswer};
use super::sessions::SessionWrite;
use super::work::{EveryTime, Then};
use crate::chat_view::{Refused, Unkept};
use crate::confirm;
use crate::library::editing::Leave;
use crate::open_dialogs::{close_dialog, is_open};
use crate::settings_modal::setting_title;

pub const CLOSE_WITHOUT_BACKUP_SELECTOR: &str = "close-without-backup";

/// How far closing the window has got: the backup taken on the way out, or the writes a close
/// without a backup waits for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum CloseProgress {
    #[default]
    NotStarted,
    BackingUp,
    /// The backup was written, or the user goes without one; the next close request closes.
    BackupAttempted,
    /// No backup is taken and the close waits for the writes under way; the next close request
    /// closes at once.
    FinishingWrites,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum CloseRequest {
    /// The user asked for it.
    #[default]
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

/// One attempt to close the window. [`AppView::stay_open`] puts a new one in its place, so what
/// belongs to an attempt ends with it.
#[derive(Default)]
pub(super) struct Closing {
    /// Tells this attempt from the ones before it.
    attempt: usize,
    /// The requests made so far, joined.
    request: CloseRequest,
    progress: CloseProgress,
    /// Whether the request waits for the database to come back from its loan.
    held: bool,
    /// What the user agreed to lose with the window.
    given_up: Unkept,
    /// What was to be stored since this attempt began and could not be.
    refused: Refused,
    /// The last question or report that asked whether to close all the same. While it is open,
    /// which [`is_open`] says, only its answer or a signal begins another attempt.
    question: Option<DialogId>,
    /// What goes on once the message sent on the start screen is sent in the session about to
    /// open for it.
    after_first_send: Option<Then>,
}

impl AppView {
    /// Whether the window may close now, which quits the app with it. Once a data directory has been
    /// unlocked, the first request takes the end-of-session backup instead and closes when it is
    /// written. A backup that fails keeps the window open with a report, which offers to close
    /// without one. A further request while the backup is still being written closes at once, so a
    /// slow backup never holds the app open, unless it finds something to ask about. Cmd+Q, held or
    /// pressed again, is no such further request ([`Self::quit_from_menu`]).
    ///
    /// The close backup is a backup data operation: while another data operation runs it waits
    /// for that one to end, with the window open. No other operation can begin while it waits, so
    /// the wait ends with the one that runs. While the database is lent to a worker that replaces
    /// it (see [`AppView::lend_database`]), every further request is held instead, signals
    /// included, because closing mid-swap could leave no database behind: it is answered once the
    /// database is back. So is one made while the directory is set up on a first run, or opened
    /// with nothing to type.
    ///
    /// A note typed in the open Prompt menu is stored before the window goes, and so are what was
    /// typed in Settings and what has arrived of a reply, which is stopped: before the backup is
    /// taken, or, when none is, before the window closes, which then waits for the writes under
    /// way. An interactive request, the first or a further one, that finds an edit or a reply on
    /// screen that is neither stored nor being stored, or a message not sent anywhere, keeps the
    /// window open and asks whether to discard it. So does a note or a setting whose write failed
    /// while the close waited for it, which comes before the backup. A message sent on the start
    /// screen is not asked about while its session is being stored and opened: every interactive
    /// request waits until the message is stored there. Discarding makes the request again, which
    /// goes on without what the question named and asks again about anything else.
    ///
    /// Whatever is asked, here or by the guard below, first ends the close that waits, with what
    /// the user agreed to lose before ([`Self::stay_open`]). While a question about closing is on
    /// screen a further interactive request does nothing, so one left unanswered or cancelled
    /// leaves the window open until it is asked to close again. A signal takes the question away
    /// and closes.
    ///
    /// A changed Library draft comes first: the request is refused and the unsaved-changes guard
    /// asks about the change. Discarding it, or saving it successfully, makes the request again. A
    /// request while a save runs waits for its answer, and a further one closes at once, so a save
    /// that never ends does not hold the app open, unless the draft holds more than that save was
    /// sent: the guard then asks about the rest. Once the user discards that, the editor stays
    /// until the save has answered: the window closes when the draft is stored, or on a further
    /// request, and when it is refused the guard asks about all of it. A guard already open for
    /// another way out keeps its own destination, so the close has to be asked for again
    /// afterwards. A close that waited asks the same before it ends, so a draft changed while it
    /// waited is never discarded, and one that waited for the writes is held instead when the
    /// database went on loan meanwhile.
    ///
    /// A request that closes at once waits for nothing, but it too stores the note, what was typed
    /// in Settings and the reply, and asks about what would be lost, which is all that is neither
    /// stored nor sent to be: a message, an edit, and what a Library draft holds since its save. A
    /// note or a setting whose refusal was on screen before the close is not among that, since only
    /// the close's own write of it brings the question.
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
        let request = self.closing.request.joined(request);
        self.closing.request = request;
        let interactive = request == CloseRequest::Interactive;
        if let Some(question) = self.closing.question
            && is_open(question, window, cx)
        {
            if interactive {
                return false;
            }
            close_dialog(question, window, cx);
        }
        let ends_with_save = interactive && self.library_save_closes_window(cx);
        // A save that is to close the window is let go on, and only what was changed since it was
        // sent is asked about.
        let asks = interactive
            && if ends_with_save {
                self.asks_about_rest(window, cx)
            } else {
                self.asks_before(Leave::CloseWindow, window, cx)
            };
        if asks {
            self.stay_open(cx);
            return false;
        }
        if let Some(availability) = &self.focus_availability {
            availability.pause();
        }
        if self.is_setting_up(cx) {
            self.closing.held = true;
            return false;
        }
        // What is being written may be what is not stored yet, so that is waited for first. So is
        // the database, since the window takes no answer while it is lent.
        let begins = !ends_with_save
            && matches!(
                self.closing.progress,
                CloseProgress::NotStarted | CloseProgress::BackupAttempted
            );
        let sends_first = self.is_sending_first_message();
        if sends_first && !begins && interactive {
            tracing::info!(result = "waits", "app_view.close");
            return false;
        }
        if !(self.input_blocked() || begins && (sends_first || self.work.is_writing()))
            && let Some(unkept) = self.unkept(cx)
        {
            self.ask_to_discard(unkept, window, cx);
            return false;
        }
        match self.closing.progress {
            CloseProgress::NotStarted if !ends_with_save && self.unlocked() => {
                self.start_close_backup(window, cx);
                false
            }
            _ if self.input_blocked() => {
                tracing::info!(request = ?request, result = "held", "app_view.close");
                self.closing.held = true;
                false
            }
            _ if ends_with_save => {
                tracing::warn!(result = "abandoned", "app_view.close_library_save");
                self.close_at_once(window, cx)
            }
            CloseProgress::BackingUp => {
                tracing::warn!(result = "abandoned", "app_view.close_backup");
                self.close_at_once(window, cx)
            }
            CloseProgress::FinishingWrites => {
                tracing::warn!(result = "abandoned", "app_view.close_writes");
                self.close_at_once(window, cx)
            }
            CloseProgress::NotStarted | CloseProgress::BackupAttempted => {
                self.hand_over_unstored(window, cx);
                if sends_first || self.work.is_writing() {
                    self.finish_after_writes(cx);
                    return false;
                }
                true
            }
        }
    }

    /// Whether the message sent on the start screen is on its way to a session of its own, which is
    /// being stored or opened. Until it is sent there, the composer still holds it.
    fn is_sending_first_message(&self) -> bool {
        self.is_opening_for_draft()
            || self
                .work
                .asked()
                .any(|asked| matches!(asked, SessionWrite::CreateForDraft))
    }

    /// Goes on with a close that waited for the message sent on the start screen.
    pub(super) fn close_after_first_send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_opening_for_draft()
            && let Some(then) = self.closing.after_first_send.take()
        {
            then(self, window, cx);
        }
    }

    /// Answers a request that no longer waits for what is under way: the window may close, and the
    /// writes that store what is handed over here end without it.
    fn close_at_once(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.hand_over_unstored(window, cx);
        true
    }

    /// Stores what the user would otherwise lose with the window, so that [`Self::after_writes`]
    /// called next waits for it. The reply under way is stopped, and what arrived of it is stored.
    /// The note typed in the open Prompt menu is stored too, or one that could not be stored
    /// before, and so is what was typed in Settings, which are otherwise stored on blur or when the
    /// menu or Settings closes: none of the ways out of the app moves focus first. Without a
    /// database to write to, the note is left in the menu.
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
    /// once: a value that is refused is not written again and again, but asked about, as
    /// [`Self::unkept`] finds it.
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

    /// What the window has to stay open for: everything that closing it would lose, unless the user
    /// agreed to lose all of it. A signal asks about nothing.
    fn unkept(&self, cx: &App) -> Option<Unkept> {
        if self.closing.request == CloseRequest::Signal {
            return None;
        }
        let mut unkept = self.chat.read(cx).unkept(cx);
        unkept.refused = self.closing.refused.clone();
        (!unkept.is_within(&self.closing.given_up)).then_some(unkept)
    }

    /// Takes in that the author's note of `session` was stored.
    pub(super) fn note_stored(&mut self, session: &str) {
        self.closing.refused.forget_note(session);
    }

    /// Has the close under way, if there is one, ask about `note`, which could not be stored for
    /// `session`. A later write of that session's note answers for it instead.
    pub(super) fn note_refused(&mut self, session: String, note: AuthorNote) {
        let written_again = self.work.asked().any(
            |asked| matches!(asked, SessionWrite::SetAuthorNote { session: later, .. } if *later == session),
        );
        if self.is_closing() && !written_again {
            self.closing.refused.add_note(session, note);
        }
    }

    /// Takes in that `changes` were written, except the `refused` ones, which the close under way,
    /// if there is one, asks about. A later write of a setting answers for it instead.
    pub(super) fn settings_answered(
        &mut self,
        changes: &[SettingChange],
        refused: impl Fn(&str) -> bool,
        cx: &App,
    ) {
        let is_closing = self.is_closing();
        let settings = self.settings.read(cx);
        for change in changes {
            self.closing.refused.forget_setting(change.field());
            if is_closing && refused(change.field()) && !settings.is_asked(change.field()) {
                self.closing.refused.add_setting(change.clone());
            }
        }
    }

    /// Whether a close is going through: it waits for a backup or for writes, or has only to end.
    pub(super) fn is_closing(&self) -> bool {
        self.closing.progress != CloseProgress::NotStarted
    }

    /// Keeps the window open and asks whether to close all the same. A Library save the close
    /// waited for no longer closes the window, unless the user discards.
    fn ask_to_discard(&mut self, unkept: Unkept, window: &mut Window, cx: &mut Context<Self>) {
        tracing::warn!(result = "refused", reason = "unsaved", "app_view.close");
        self.stay_open(cx);
        let ended_with_save = self.library().cloned().and_then(|library| {
            let rest = library.update(cx, |library, _| library.stay_open_after_save())?;
            Some((library, rest))
        });
        let question = self.what_closing_discards(&unkept, cx);
        let this = cx.weak_entity();
        let discard = move |window: &mut Window, cx: &mut App| {
            this.update(cx, |view, cx| {
                view.closing.given_up = unkept.clone();
                if let Some((library, rest)) = &ended_with_save {
                    library.update(cx, |library, _| library.close_window_after_save(*rest));
                }
                view.close_window(window, cx);
            })
            .ok();
        };
        let dialog = confirm::destructive_or_cancelled(
            "Close the window",
            question,
            "Discard and close",
            window,
            cx,
            discard,
            |_, _| {},
        );
        self.closing.question = Some(dialog);
    }

    /// Names everything in `unkept` and where it was left.
    fn what_closing_discards(&self, unkept: &Unkept, cx: &App) -> String {
        let mut said: Vec<String> = unkept
            .unsaved
            .iter()
            .map(|(session, unsaved)| {
                let place = self.place_of_message(session.as_deref(), cx);
                format!("The {} {place} is not saved.", unsaved.noun())
            })
            .collect();
        let Refused { notes, settings } = &unkept.refused;
        said.extend(notes.iter().map(|(session, _)| {
            let place = self.place_of_message(Some(session), cx);
            format!("The author's note {place} is not saved.")
        }));
        let settings: Vec<String> = settings
            .iter()
            .map(|change| format!("\"{}\"", setting_title(change.field())))
            .collect();
        match settings.as_slice() {
            [] => {}
            [setting] => said.push(format!("The setting {setting} is not saved.")),
            settings => said.push(format!("The settings {} are not saved.", listed(settings))),
        }
        let places: Vec<String> = unkept
            .unsent_in()
            .map(|session| self.place_of_message(session, cx))
            .collect();
        match places.as_slice() {
            [] => {}
            [place] => said.push(format!("The message {place} is not sent.")),
            places => said.push(format!("The messages {} are not sent.", listed(places))),
        }
        let lost = unkept.unsaved.len() + notes.len() + settings.len() + places.len();
        let them = if lost == 1 { "it" } else { "them" };
        said.push(format!("Closing discards {them}."));
        said.join(" ")
    }

    /// Where something not stored or not sent was left: in the session `id`, or on the start screen.
    pub(super) fn place_of_message(&self, id: Option<&str>, cx: &App) -> String {
        let Some(id) = id else {
            return "on the start screen".to_owned();
        };
        let sidebar = self.sidebar.read(cx);
        let listed = sidebar.sessions().iter().find(|session| session.id == id);
        listed.map_or_else(
            || "in a session that is not listed".to_owned(),
            |session| format!("in \"{}\"", session.name),
        )
    }

    /// Ends the attempt to close, with everything that waits for it or was agreed to for it, so
    /// that the window stays open and the next request starts over. Every question or report on
    /// the way out calls it before it opens. The backup points cannot be read again while the
    /// attempt holds a data operation. [`Self::while_closing`] then reads them once that ends.
    fn stay_open(&mut self, cx: &mut Context<Self>) {
        self.closing = Closing {
            attempt: self.closing.attempt + 1,
            ..Closing::default()
        };
        if let Some(availability) = &self.focus_availability {
            availability.resume();
        }
        // A Settings opened while the close waited left the point list unread.
        self.load_backup_points(cx);
        cx.notify();
    }

    /// `then` for the attempt to close under way, to run later: once the window stays open instead,
    /// what it was to be handed is dropped, and the backup points, whose reading that may have held
    /// up, are read again.
    fn while_closing<T, F>(
        &self,
        then: F,
    ) -> impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + use<T, F>
    where
        F: FnOnce(&mut Self, T, &mut Window, &mut Context<Self>),
    {
        let attempt = self.closing.attempt;
        move |view, handed, window, cx| {
            if view.closing.attempt == attempt {
                then(view, handed, window, cx);
            } else {
                drop(handed);
                view.load_backup_points(cx);
            }
        }
    }

    /// Whether the window closes once its backup is taken.
    pub(super) fn is_backing_up_to_close(&self) -> bool {
        self.closing.progress == CloseProgress::BackingUp
    }

    /// Takes back a close whose backup failed for `error`, and offers to close without one, which
    /// still loses nothing the user has not agreed to.
    fn stay_open_without_backup(
        &mut self,
        error: &anyhow::Error,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let given_up = std::mem::take(&mut self.closing.given_up);
        self.stay_open(cx);
        let this = cx.weak_entity();
        let close = move |window: &mut Window, cx: &mut App| {
            this.update(cx, |view, cx| {
                view.closing.given_up = given_up.clone();
                view.closing.progress = CloseProgress::BackupAttempted;
                view.close_window(window, cx);
            })
            .ok();
        };
        let dialog = feedback::show_report_with_answer(
            "The backup taken on closing failed",
            format!("{error:#}").into(),
            ReportAnswer {
                label: "Close without a backup",
                selector: CLOSE_WITHOUT_BACKUP_SELECTOR,
                chosen: Rc::new(close),
            },
            window,
            cx,
        );
        self.closing.question = Some(dialog);
    }

    fn hand_over_note(&mut self, cx: &mut Context<Self>) {
        if self.session.open.is_none() {
            return;
        }
        let unstored = self
            .composer_chips(cx)
            .update(cx, |chips, cx| chips.take_note_to_close(cx));
        if let Some((session_id, note)) = unstored {
            self.set_session_author_note(session_id, note, cx);
        }
    }

    /// Closes the window, which quits the app with it, once nothing holds the close back.
    pub(crate) fn close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close(CloseRequest::Interactive, window, cx);
    }

    /// Closes the window for Quit of the app's menu, which only macOS shows, as its close button
    /// does. Cmd+Q held down asks again with each repeat of the key, so with that key down a
    /// request that follows another changes nothing.
    pub(crate) fn quit_from_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let goes_on = match self.closing.progress {
            CloseProgress::BackingUp | CloseProgress::FinishingWrites => true,
            CloseProgress::NotStarted | CloseProgress::BackupAttempted => {
                self.library_save_closes_window(cx)
            }
        };
        if !(goes_on && window.modifiers().platform) {
            self.close_window(window, cx);
        }
    }

    /// Whether the window closes once a save of a Library draft that runs has ended.
    fn library_save_closes_window(&self, cx: &App) -> bool {
        self.library()
            .is_some_and(|library| library.read(cx).saves_to_close_window())
    }

    /// Closes the window as the user asked of the Library, whose draft is now stored or discarded.
    /// A close that a signal began meanwhile goes on by itself: this is no further request, which
    /// would close at once and give up its backup.
    pub(super) fn close_after_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_closing() {
            self.close_window(window, cx);
        }
    }

    /// Quits after saving window geometry and attempting the close backup, without prompting.
    pub(crate) fn quit_from_signal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close(CloseRequest::Signal, window, cx);
    }

    /// Saves the window geometry not written yet. A quit that comes from the platform (Dock Quit,
    /// logging out) arrives here without a close request and skips the closing backup: GPUI waits
    /// only `gpui::SHUTDOWN_TIMEOUT` for quit observers and cannot put the quit off, so taking the
    /// backup here needs a GPUI that can. What arrived of a reply, the note in the open Prompt menu
    /// and what was typed in Settings are stored in that time, and so are the writes under way: the
    /// returned future ends once they are. Nothing can be asked by then, so a message not sent, an
    /// edit and a Library draft go with the app.
    pub(super) fn app_quitting(
        &mut self,
        cx: &mut Context<Self>,
    ) -> impl Future<Output = ()> + use<> {
        self.save_window_now(cx);
        let backup_unfinished = match self.closing.progress {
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
        self.hand_over_note(cx);
        self.write_typed_settings(cx);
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
        if !self.is_backing_up_to_close() && std::mem::take(&mut self.closing.held) {
            self.close(self.closing.request, window, cx);
        }
    }

    /// Closes the window once the writes under way are over, so that quitting never drops what the
    /// user just changed. A further request closes at once.
    fn finish_after_writes(&mut self, cx: &mut Context<Self>) {
        self.closing.progress = CloseProgress::FinishingWrites;
        let finish = self.while_closing(|view, (), window, cx| {
            // The writes are over, so a request held for a loan is answered as one that
            // follows an attempted backup, and not as a second request that closes at once.
            view.closing.progress = CloseProgress::BackupAttempted;
            view.finish_close(window, cx);
        });
        self.after_writes(move |view, window, cx| finish(view, (), window, cx), cx);
    }

    /// Closes the window, or holds that when the database went on loan meanwhile. What
    /// [`Self::holds_unstored`] finds is stored first, and every write under way is waited for. A
    /// draft changed meanwhile keeps an interactive request from ending: the unsaved-changes guard
    /// asks about it, and discarding or saving it asks for the close again.
    fn finish_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.input_blocked() {
            self.closing.held = true;
            return;
        }
        if self.is_opening_for_draft() {
            self.closing.after_first_send = Some(Box::new(Self::finish_close));
            return;
        }
        let unstored = self.holds_unstored(cx);
        if unstored {
            self.hand_over_unstored(window, cx);
        }
        if unstored || self.work.is_writing() {
            self.finish_after_writes(cx);
            return;
        }
        if self.closing.request == CloseRequest::Interactive
            && self.asks_before(Leave::CloseWindow, window, cx)
        {
            self.stay_open(cx);
            return;
        }
        match self.unkept(cx) {
            Some(unkept) => self.ask_to_discard(unkept, window, cx),
            None => window.remove_window(),
        }
    }

    /// Waits for any running data operation to end, stores what [`Self::hand_over_unstored`] hands
    /// over and waits for every write, then takes the close backup as a backup data operation of
    /// its own. A running Verify or Rebuild index is cancelled first, since either stops only where
    /// nothing partial is left (a rebuild already saving is waited for), and a long one would
    /// otherwise hold the close back. An open "Replace the backup index" is answered with Cancel,
    /// keeping the old index, for the same reason.
    fn start_close_backup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.closing.progress = CloseProgress::BackingUp;
        // Now rather than once the operation under way is over, so that nothing more is asked of
        // the model for a window that closes.
        self.chat.read(cx).end_generation();
        self.cancel_row_operation();
        self.keep_old_index_on_close(window, cx);
        cx.notify();
        let operations = self.data_operations.clone();
        let hand_over = self.while_closing(Self::back_up_once_stored);
        cx.spawn_in(window, async move |this, cx| {
            let operation = operations.begin_when_free(DataOperation::Backup).await;
            // The database is back from any loan by now, so the note and the reply can be written,
            // and the snapshot then holds them.
            this.update_in(cx, |view, window, cx| {
                hand_over(view, operation, window, cx);
            })
            .ok();
        })
        .detach();
    }

    fn back_up_once_stored(
        &mut self,
        operation: DataOperationGuard,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hand_over_unstored(window, cx);
        let back_up = self.while_closing(Self::take_close_backup);
        self.after_writes(
            move |view, window, cx| back_up(view, operation, window, cx),
            cx,
        );
    }

    /// Snapshots the open data directory with the backup settings `config.toml` holds now, as
    /// 3.x did after a session, off the foreground thread. A directory whose database could not be
    /// opened again after a loan is not backed up, and neither is one whose backup index cannot
    /// open, which the backup would fail on: the window closes without it.
    fn take_close_backup(
        &mut self,
        operation: DataOperationGuard,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_opening_for_draft() {
            self.closing.after_first_send = Some(Box::new(move |view, window, cx| {
                view.back_up_once_stored(operation, window, cx);
            }));
            return;
        }
        cx.notify();
        self.closing.held = false;
        if let Some(unkept) = self.unkept(cx) {
            drop(operation);
            self.ask_to_discard(unkept, window, cx);
            return;
        }
        if self.backup_index_unavailable() {
            tracing::warn!(
                result = "skipped",
                reason = "backup_index_unavailable",
                "app_view.close_backup"
            );
            self.closing.progress = CloseProgress::BackupAttempted;
            self.finish_close(window, cx);
            return;
        }
        let Some(directory) = self.session.directory().cloned() else {
            tracing::info!(result = "skipped", "app_view.close_backup");
            self.closing.progress = CloseProgress::BackupAttempted;
            self.finish_close(window, cx);
            return;
        };
        let data_dir = directory.path().to_path_buf();
        let finish = self.while_closing(Self::finish_close_backup);
        // The directory stays open meanwhile, so that what the window still changes is stored.
        self.back_up_in_background(
            (directory, self.keys().cloned()),
            operation,
            session_backup::snapshot_session,
            move |view, outcome, window, cx| {
                log_close_backup(&data_dir, &outcome);
                finish(view, outcome, window, cx);
            },
            cx,
        );
    }

    pub(super) fn close_backup_progress(&self, cx: &App) -> Option<Div> {
        self.is_backing_up_to_close().then(|| {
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
        outcome: anyhow::Result<SessionBackup>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.closing.progress = CloseProgress::BackupAttempted;
        match outcome {
            Err(error) if self.closing.request == CloseRequest::Interactive => {
                self.stay_open_without_backup(&error, window, cx);
            }
            _ => self.finish_close(window, cx),
        }
    }
}

/// `items` as a sentence lists them: "a, b and c".
fn listed(items: &[String]) -> String {
    match items.split_last() {
        Some((last, before)) if !before.is_empty() => format!("{} and {last}", before.join(", ")),
        _ => items.concat(),
    }
}

fn log_close_backup(data_dir: &Path, outcome: &anyhow::Result<SessionBackup>) {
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
        }
    }
}
