use adamantine_app::data_operation::DataOperation;
use adamantine_app::passkey_change::{self, PasskeyChange, PasskeyChangeError};
use adamantine_core::config::BackupConfig;
use adamantine_core::text::error_chain;
use gpui::{App, AppContext as _, Context, Entity, Window};

use super::work::Read;
use super::{AppView, OpenDirectory, feedback};
use crate::launch::Failure;
use crate::passkey_dialog::{PasskeyDialog, PasskeyDialogEvent};
use crate::settings_modal::INDEX_UNAVAILABLE_NOTE;
use crate::tokio_bridge::{self, TokioBridgeError};

pub(super) const NOT_ENCRYPTED_NOTE: &str =
    "This data directory is not encrypted, so there is no passkey to change.";
const PASSKEY_WHILE_GENERATING_NOTE: &str =
    "Wait for the reply to finish before changing the passkey.";
/// Why the chat cannot send or count while a passkey change has the database.
const CHANGING_PASSKEY_REASON: &str = "The passkey is being changed.";

/// What the worker thread of a passkey change hands back: the database and keys it was lent and
/// how the change went.
type PasskeyOutcome = (OpenDirectory, Result<PasskeyChange, PasskeyChangeError>);

impl AppView {
    /// The change-passkey form, while Settings shows it.
    pub fn passkey_dialog<'a>(&self, cx: &'a App) -> Option<&'a Entity<PasskeyDialog>> {
        self.settings_modal()?.read(cx).passkey_form()
    }

    /// Starts a passkey change in place of Settings' content. Settings must be open: the change
    /// is asked for there.
    pub(super) fn open_passkey_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(modal) = self.settings_modal().cloned() else {
            tracing::warn!("app_view.passkey_change.settings_closed");
            return;
        };
        if modal.read(cx).passkey_form().is_some() {
            return;
        }
        let refusal = if self.keys().is_none() {
            Some(NOT_ENCRYPTED_NOTE)
        } else if self.backup_index_unavailable() {
            Some(INDEX_UNAVAILABLE_NOTE)
        } else if self.chat.read(cx).is_generating() {
            Some(PASSKEY_WHILE_GENERATING_NOTE)
        } else {
            None
        };
        if let Some(note) = refusal {
            modal.update(cx, |modal, cx| modal.fail(note, cx));
            return;
        }
        let form = cx.new(|cx| PasskeyDialog::new(window, cx));
        cx.subscribe_in(
            &form,
            window,
            |view, form, event: &PasskeyDialogEvent, window, cx| match event {
                PasskeyDialogEvent::Submit => view.submit_passkey_change(form.clone(), cx),
                PasskeyDialogEvent::Cancel => view.close_passkey_dialog(window, cx),
            },
        )
        .detach();
        let focus = form.read(cx).current_focus(cx);
        modal.update(cx, |modal, cx| modal.show_passkey_form(form, cx));
        window.focus(&focus, cx);
        cx.notify();
    }

    fn close_passkey_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(modal) = self.settings_modal() {
            modal.update(cx, |modal, cx| modal.close_passkey_form(window, cx));
        }
        cx.notify();
    }

    /// Checks the current passkey typed in `form`, takes a backup point and changes the passkey to
    /// the new one on the worker thread, all as one passkey change data operation, so nothing
    /// starts between the backup and the re-key. A failed backup aborts the change and the form
    /// reports it. The re-key starts only once the counts' database reads have ended. The database
    /// and the keys travel with the work and come back with its result, because the database is
    /// re-keyed in place and nothing else may use it meanwhile. All of it waits for every write
    /// asked for so far, which the re-key would otherwise fail under its key, and is dropped when
    /// `form` is gone by then.
    ///
    /// The settings of the backup are read before the entries are taken, so that a config that
    /// cannot be read keeps what was typed.
    fn submit_passkey_change(&mut self, form: Entity<PasskeyDialog>, cx: &mut Context<Self>) {
        let config_path = self.config_path(cx);
        self.read_files(
            Read::BackupSettings,
            move || adamantine_config::load_at(&config_path).map(|config| config.backup),
            move |view, backup, window, cx| match backup {
                // Writes may have been asked for since the read was.
                Ok(backup) => view.after_writes(
                    move |view, window, cx| {
                        if view.passkey_dialog(cx) == Some(&form) {
                            view.change_passkey(&form, backup, window, cx);
                        }
                    },
                    cx,
                ),
                Err(error) => {
                    let reason = error_chain(error.as_ref());
                    form.update(cx, |form, cx| form.fail(reason, window, cx));
                }
            },
            cx,
        );
    }

    fn change_passkey(
        &mut self,
        form: &Entity<PasskeyDialog>,
        backup: BackupConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A Macro looked up before the form opened can have begun a reply under it, and the change
        // would wait for all of it.
        let begun = if self.chat.read(cx).is_generating() {
            Err(PASSKEY_WHILE_GENERATING_NOTE.to_owned())
        } else {
            // The database is re-keyed in place, so nothing else may write to the directory
            // meanwhile.
            self.data_operations
                .begin(DataOperation::PasskeyChange)
                .map_err(|busy| busy.to_string())
        };
        let operation = match begun {
            Ok(operation) => operation,
            Err(note) => {
                form.update(cx, |form, cx| form.fail(note, window, cx));
                return;
            }
        };
        let keys = self.keys().cloned();
        let Some((keys, mut open)) = keys.and_then(|keys| Some((keys, self.session.open.take()?)))
        else {
            form.update(cx, |form, cx| {
                form.fail("An encrypted data directory must be open.", window, cx);
            });
            return;
        };
        let (current_passkey, new_passkey) =
            form.update(cx, |form, cx| form.take_entries(window, cx));
        self.work.forget_stored_reads();
        // Takes the chat's connection away while the database is gone, so that no count holds a
        // connection across the re-key. `finish_passkey_change` connects it again.
        self.chat.update(cx, |chat, cx| {
            chat.disconnect(CHANGING_PASSKEY_REASON.to_owned(), cx);
        });
        // A count already reading the database, or a turn no longer shown that is being stored,
        // still has it open under the old key.
        let in_flight = self.chat.update(cx, |chat, _| chat.take_in_flight());
        let store = self
            .process
            .credential_store
            .as_ref()
            .filter(|_| self.saved(cx).unlock.remember_device)
            .cloned();
        let directory_lock = open.directory.clone();
        let work = tokio_bridge::spawn_blocking(cx, move || {
            in_flight.wait();
            let path = open.directory.path();
            let outcome = passkey_change::verify_current_passkey(path, &keys, current_passkey)
                .and_then(|()| {
                    passkey_change::change_passkey(
                        path,
                        &mut open.database,
                        &keys,
                        new_passkey,
                        &backup,
                        store.as_deref(),
                    )
                });
            (open, outcome)
        });
        cx.spawn_in(window, async move |this, cx| {
            let joined = work.await;
            this.update_in(cx, |view, window, cx| {
                // The database and keys go back to the session in the same turn, so nothing can
                // start in between.
                drop(operation);
                view.finish_passkey_change(joined, window, cx);
                drop(directory_lock);
            })
            .ok();
        })
        .detach();
    }

    fn finish_passkey_change(
        &mut self,
        joined: Result<PasskeyOutcome, TokioBridgeError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (mut open, outcome) = match joined {
            Ok(returned) => returned,
            Err(error) => {
                tracing::error!(error = %error_chain(&error), "app_view.passkey_change");
                self.hourly_backup = None;
                self.focus_availability = None;
                self.focus_requests = None;
                self.close_every_dialog(window, cx);
                self.show_failure(
                    Failure::fatal(format!(
                        "The passkey change worker failed ({}). Restart the app.",
                        error_chain(&error)
                    )),
                    window,
                    cx,
                );
                return;
            }
        };
        match outcome {
            Ok(PasskeyChange {
                keys,
                cleanup_failures,
            }) => {
                open.keys = Some(keys);
                self.session.open = Some(open);
                self.reload_after_loan(window, cx);
                let problems = cleanup_failures
                    .iter()
                    .map(|failure| error_chain(failure))
                    .collect();
                if self.saved(cx).unlock.remember_device {
                    self.record_remembered(
                        false,
                        |view, recorded, window, cx| {
                            let mut problems: Vec<String> = problems;
                            if let Err(error) = recorded {
                                problems.push(format!(
                                    "The remembered device could not be switched off in \
                                     config.toml: {}",
                                    error_chain(error.as_ref())
                                ));
                            }
                            view.passkey_changed(&problems, window, cx);
                        },
                        cx,
                    );
                } else {
                    self.passkey_changed(&problems, window, cx);
                }
            }
            Err(error) => {
                self.session.open = Some(open);
                self.reload_after_loan(window, cx);
                tracing::warn!(error = %error_chain(&error), "app_view.passkey_change");
                self.fail_passkey_dialog(error_chain(&error), window, cx);
            }
        }
    }

    fn fail_passkey_dialog(
        &mut self,
        message: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(form) = self.passkey_dialog(cx).cloned() {
            form.update(cx, |form, cx| form.fail(message, window, cx));
        }
    }

    /// Leaves the form and says that the passkey is changed, and which `problems` its cleanup had.
    fn passkey_changed(
        &mut self,
        problems: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The chains of the old passkey are archived now.
        self.load_backup_points(cx);
        self.close_passkey_dialog(window, cx);
        if problems.is_empty() {
            feedback::success(
                "The passkey is changed. Use the new one to unlock next time.",
                window,
                cx,
            );
        } else {
            feedback::failure(
                "The passkey changed, but cleanup failed",
                format!("The passkey is changed. {}", problems.join(". ")),
                window,
                cx,
            );
        }
    }
}
