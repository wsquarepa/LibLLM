//! Lending the open database and key set to a worker that replaces the database file: a restore,
//! and a database replace.
//!
//! While the database is lent the window takes no input: a dialog that cannot be dismissed
//! covers it and names the work. The worker closes the connection before the work runs, so no
//! connection is open while the file is replaced, then reopens the database through the same
//! path the unlock takes, running any migrations (ADR-0002). The foreground puts the database and
//! keys back on the session, reloads what shows stored data, and ends the data operation in one
//! update, so nothing that needs the keys (a waiting close backup, an hourly tick) can start in
//! between.

use std::path::Path;

use adamantine_app::data_dir::{self, DataDirError};
use adamantine_app::data_operation::{DataOperationBusy, DataOperationGuard};
use adamantine_app::file_summarizer::SummariesInFlight;
use adamantine_core::crypto::KeySet;
use adamantine_core::text::error_chain;
use gpui::{Context, Role, Window, div, prelude::*, px};
use gpui_component::WindowExt as _;
use gpui_component::dialog::DialogEntrance;
use thiserror::Error;

use super::presets::{StoredLibrary, read_library};
use super::{
    AppView, MacroMigrationReport, OpenDirectory, RejectedPresetFile, UnimportedRegexRules,
    feedback,
};
use crate::chat_view::EDIT_IS_OPEN;
use crate::launch::Failure;
use crate::tokio_bridge::{self, TokioBridgeError};

pub const LOAN_PROGRESS_SELECTOR: &str = "database-loan-progress";

const BLOCKING_DIALOG_WIDTH: gpui::Pixels = px(380.);

/// Why the database could not be lent: the session has no data directory or no open database.
#[derive(Debug, Error)]
#[error("no database is open")]
pub(super) struct NothingToLend;

/// The database open again with its chat library, and what opening it left for the user to hear.
struct Reopened {
    open: OpenDirectory,
    library: StoredLibrary,
    rejected_presets: Vec<RejectedPresetFile>,
    unimported_regex_rules: Option<UnimportedRegexRules>,
    macro_migration: Option<MacroMigrationReport>,
}

/// What the worker hands back: the keys it was lent, the database reopened after the work with
/// its preset library, and the work's outcome.
struct Returned<T> {
    reopened: Result<Reopened, DataDirError>,
    outcome: T,
}

impl AppView {
    /// Whether the window takes no input because the database is lent to a worker.
    pub fn input_blocked(&self) -> bool {
        self.loan_progress.is_some()
    }

    /// Why the database cannot be lent now: a reply streams, which `streaming` asks to wait for, an
    /// edit that changed is open, whose message may not be in the database that comes back, or
    /// another data operation runs. A write under way is no reason, as the loan waits for it, and
    /// neither is a reply that could not be stored, so that a broken database can be replaced.
    pub(super) fn loan_refusal(&self, streaming: &str, cx: &Context<Self>) -> Option<String> {
        let chat = self.chat.read(cx);
        if chat.is_generating() {
            return Some(streaming.to_owned());
        }
        if chat.has_unsaved_edit(cx) {
            return Some(EDIT_IS_OPEN.to_owned());
        }
        self.data_operations
            .running()
            .map(|running| DataOperationBusy { running }.to_string())
    }

    /// Says why an operation that lends the database did not start or failed: in Settings
    /// while it is open, else as a failure toast titled `title`.
    pub(super) fn report_loan_problem(
        &self,
        title: &'static str,
        message: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.settings_modal() {
            Some(modal) => modal.update(cx, |modal, cx| modal.fail(message, cx)),
            None => feedback::failure(title, message, window, cx),
        }
    }

    /// Lends the open database and keys to `work` on a worker thread, as the data operation
    /// `operation` holds, while the window takes no input and shows `progress`. The loan begins
    /// once every write asked for so far is over, and input is blocked before that, so no write is
    /// lost with the file that is replaced. `work` gets the data directory and the keys (`None` for
    /// a plaintext directory) with no connection to the database open, and cannot be cancelled.
    /// Afterwards the database is reopened, migrations and all, whether or not `work` succeeded,
    /// the sidebar and the open session reload, and then `finished` gets the outcome with the
    /// window taking input again.
    ///
    /// A database that cannot be reopened, or a worker that never returns it, leaves the app
    /// with no database: the error screen says so and `finished` does not run. `finished` gets
    /// [`NothingToLend`], with nothing changed, when the session has no open database.
    pub(super) fn lend_database<T: Send + 'static>(
        &mut self,
        operation: DataOperationGuard,
        progress: &'static str,
        work: impl FnOnce(&Path, Option<&KeySet>) -> T + Send + 'static,
        finished: impl FnOnce(&mut Self, Result<T, NothingToLend>, &mut Window, &mut Context<Self>)
        + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.block_input(progress, window, cx);
        self.work.forget_stored_reads();
        self.after_writes(
            move |view, window, cx| view.lend_now(operation, work, finished, window, cx),
            cx,
        );
    }

    fn lend_now<T: Send + 'static>(
        &mut self,
        operation: DataOperationGuard,
        work: impl FnOnce(&Path, Option<&KeySet>) -> T + Send + 'static,
        finished: impl FnOnce(&mut Self, Result<T, NothingToLend>, &mut Window, &mut Context<Self>)
        + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(OpenDirectory {
            directory,
            database,
            keys,
            file_summaries: _,
        }) = self.session.open.take()
        else {
            drop(operation);
            self.unblock_input(window, cx);
            finished(self, Err(NothingToLend), window, cx);
            self.release_held_close(window, cx);
            return;
        };
        // The writes waited for may have asked for reads of their own.
        self.work.forget_stored_reads();
        // Takes the chat's connection away while the database is gone.
        self.connect_chat(cx);
        let worker = tokio_bridge::spawn_blocking(cx, move || {
            drop(database);
            let path = directory.path();
            let outcome = work(path, keys.as_ref());
            let reopened =
                data_dir::open_database(path, keys.as_ref().map(KeySet::db_key)).map(|opened| {
                    let library = read_library(&opened.database);
                    Reopened {
                        open: OpenDirectory {
                            directory,
                            database: opened.database,
                            keys,
                            file_summaries: SummariesInFlight::default(),
                        },
                        library,
                        rejected_presets: opened.rejected_presets,
                        unimported_regex_rules: opened.unimported_regex_rules,
                        macro_migration: opened.macro_migration,
                    }
                });
            Returned { reopened, outcome }
        });
        cx.spawn_in(window, async move |this, cx| {
            let returned = worker.await;
            this.update_in(cx, |view, window, cx| {
                let outcome = view.take_back_database(returned, window, cx);
                // The database and keys are back on the session in this same update, so
                // nothing can start in between.
                drop(operation);
                view.redraw_settings(cx);
                if let Some(outcome) = outcome {
                    finished(view, Ok(outcome), window, cx);
                }
                view.release_held_close(window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Covers the window with a dialog that names `progress` and that nothing dismisses.
    fn block_input(&mut self, progress: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let shown = window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .w(BLOCKING_DIALOG_WIDTH)
                .entrance(DialogEntrance::None)
                .close_button(false)
                .overlay_closable(false)
                .keyboard(false)
                .on_ok(|_, _, _| false)
                .on_cancel(|_, _, _| false)
                .child(
                    div()
                        .id(LOAN_PROGRESS_SELECTOR)
                        .debug_selector(|| LOAN_PROGRESS_SELECTOR.to_owned())
                        .role(Role::Status)
                        .child(progress),
                )
        });
        self.loan_progress = Some(shown);
        cx.notify();
    }

    fn unblock_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(shown) = self.loan_progress.take() {
            window.close_dialog_by_id(shown, cx);
        }
    }

    /// Puts what the worker returned back on the session and lets the window take input again.
    /// Gives the work's outcome once the database is open again, and `None` after showing the
    /// error screen when it is not.
    fn take_back_database<T>(
        &mut self,
        returned: Result<Returned<T>, TokioBridgeError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<T> {
        self.unblock_input(window, cx);
        let failure = match returned {
            Ok(Returned {
                reopened:
                    Ok(Reopened {
                        open,
                        library,
                        rejected_presets,
                        unimported_regex_rules,
                        macro_migration,
                    }),
                outcome,
            }) => {
                self.session.open = Some(open);
                self.session.library = Some(library);
                self.rejected_presets.extend(rejected_presets);
                self.unimported_regex_rules.extend(unimported_regex_rules);
                self.macro_migrations.extend(macro_migration);
                self.reload_after_loan(window, cx);
                return Some(outcome);
            }
            Ok(Returned {
                reopened: Err(error),
                ..
            }) => format!(
                "The database could not be opened again: {}",
                error_chain(&error)
            ),
            Err(error) => format!(
                "The database was not handed back ({}). Restart the app.",
                error_chain(&error)
            ),
        };
        tracing::error!(error = %failure, "app_view.database_loan");
        self.hourly_backup = None;
        self.close_every_dialog(window, cx);
        self.show_failure(Failure::fatal(failure), window, cx);
        None
    }

    /// Shows the database that is back on the session: its presets and reasoning display, the
    /// chat's connection, the sidebar, and the session that was open if it still exists, otherwise
    /// none, and reads again whatever else is on screen and lost its read to
    /// [`Work::forget_stored_reads`]. The composer's draft is left as it is.
    ///
    /// [`Work::forget_stored_reads`]: super::work::Work::forget_stored_reads
    pub(super) fn reload_after_loan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.load_display(cx);
        self.connect_chat(cx);
        self.relist_sessions_after_loan(cx);
        self.chat.update(cx, |chat, cx| chat.relist_macros(cx));
        self.resume_template_decision(cx);
        if let Some(modal) = self.settings_modal().cloned() {
            self.publish_presets(&modal, window, cx);
            self.publish_personas(&modal, cx);
            self.read_dismissed_templates(cx);
        }
        self.report_skipped_imports(window, cx);
    }
}
