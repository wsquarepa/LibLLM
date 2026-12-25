use adamantine_app::data_operation::DataOperation;
use adamantine_app::passkey_change::{self, CleanupFailure, PasskeyChange, PasskeyChangeError};
use adamantine_backup::snapshot::Snapshot;
use adamantine_core::config::BackupConfig;
use adamantine_core::text::error_chain;
use gpui::{App, AppContext as _, Context, Entity, Window};

use super::feedback::TAKEN_IN_FULL;
use super::work::Read;
use super::{AppView, feedback};
use crate::passkey_dialog::{PasskeyDialog, PasskeyDialogEvent};
use crate::settings_modal::INDEX_UNAVAILABLE_NOTE;

const PASSKEY_WHILE_GENERATING_NOTE: &str =
    "Wait for the reply to finish before changing the passkey.";
const PASSKEY_CHANGED: &str = "The passkey is changed. Use the new one to unlock next time.";
/// Why the chat cannot send or count while a passkey change has the database.
const CHANGING_PASSKEY_REASON: &str = "The passkey is being changed.";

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
        let refusal = if self.backup_index_unavailable() {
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
        let encrypted = self.session.open.take_if(|open| open.keys.is_some());
        let Some((open, keys)) = encrypted.and_then(|mut open| {
            let keys = open.keys.take()?;
            Some((open, keys))
        }) else {
            form.update(cx, |form, cx| {
                form.fail("An encrypted data directory must be open.", window, cx);
            });
            return;
        };
        let (current_passkey, new_passkey) =
            form.update(cx, |form, cx| form.take_entries(window, cx));
        let store = self
            .process
            .credential_store
            .as_ref()
            .filter(|_| self.saved(cx).unlock.remember_device)
            .cloned();
        self.hand_over_database(
            open,
            operation,
            CHANGING_PASSKEY_REASON,
            move |mut open| {
                let path = open.directory.path();
                let changed = passkey_change::verify_current_passkey(path, &keys, current_passkey)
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
                let (keys, changed) = match changed {
                    Ok(PasskeyChange {
                        keys,
                        backup,
                        cleanup_failures,
                    }) => (keys, Ok((backup, cleanup_failures))),
                    Err(error) => (keys, Err(error)),
                };
                open.keys = Some(keys);
                (open, changed)
            },
            |view, (open, changed), window, cx| {
                view.session.open = Some(open);
                view.reload_after_loan(window, cx);
                view.finish_passkey_change(changed, window, cx);
            },
            cx,
        );
    }

    fn finish_passkey_change(
        &mut self,
        changed: Result<(Snapshot, Vec<CleanupFailure>), PasskeyChangeError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (backup, cleanup_failures) = match changed {
            Ok(changed) => changed,
            Err(error) => {
                tracing::warn!(error = %error_chain(&error), "app_view.passkey_change");
                if let Some(form) = self.passkey_dialog(cx).cloned() {
                    // A wrong current passkey says nothing against the new one.
                    let keeps_new = matches!(error, PasskeyChangeError::WrongCurrentPasskey);
                    form.update(cx, |form, cx| {
                        if !keeps_new {
                            form.clear_new_entries(window, cx);
                        }
                        form.fail(error_chain(&error), window, cx);
                    });
                }
                return;
            }
        };
        let mut problems: Vec<String> = cleanup_failures
            .iter()
            .map(|failure| error_chain(failure))
            .collect();
        if !self.saved(cx).unlock.remember_device {
            self.passkey_changed(backup, &problems, window, cx);
            return;
        }
        self.record_remembered(
            false,
            move |view, recorded, window, cx| {
                if let Err(error) = recorded {
                    problems.push(format!(
                        "The remembered device could not be switched off in config.toml: {}",
                        error_chain(error.as_ref())
                    ));
                }
                view.passkey_changed(backup, &problems, window, cx);
            },
            cx,
        );
    }

    /// Leaves the form and says that the passkey is changed, which `problems` its cleanup had, and
    /// whether the `backup` before it found the last full one lost.
    fn passkey_changed(
        &mut self,
        backup: Snapshot,
        problems: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The chains of the old passkey are archived now.
        self.load_backup_points(cx);
        self.close_passkey_dialog(window, cx);
        let lost = backup.found_base_unreadable();
        if !problems.is_empty() {
            let mut report = format!("The passkey is changed. {}", problems.join(". "));
            if lost {
                report = format!("{report}. {TAKEN_IN_FULL}");
            }
            feedback::failure(
                "The passkey changed, but cleanup failed",
                report,
                window,
                cx,
            );
        } else if lost {
            feedback::warning(format!("{PASSKEY_CHANGED} {TAKEN_IN_FULL}"), window, cx);
        } else {
            feedback::success(PASSKEY_CHANGED, window, cx);
        }
    }
}
