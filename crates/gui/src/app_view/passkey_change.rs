use adamantine_app::data_operation::DataOperation;
use adamantine_app::passkey_change::{self, CleanupFailure, PasskeyChange, PasskeyChangeError};
use adamantine_app::remembered_device;
use adamantine_core::text::error_chain;
use gpui::{Context, Entity, Window, prelude::*, px};
use gpui_component::WindowExt as _;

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
    /// The change-passkey form, while it is open in its own dialog or in Settings.
    pub fn passkey_dialog(&self) -> Option<&Entity<PasskeyDialog>> {
        self.passkey_dialog.as_ref()
    }

    /// Starts a passkey change: in place while Settings is open, else in a dialog of its own.
    pub(super) fn open_passkey_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.passkey_dialog.is_some() {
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
            match &self.settings_modal {
                Some(modal) => modal.update(cx, |modal, cx| modal.fail(note, cx)),
                None => self.chat.update(cx, |chat, cx| chat.show_note(note, cx)),
            }
            return;
        }
        let form = cx.new(|cx| PasskeyDialog::new(window, cx));
        self._passkey_subscription = Some(cx.subscribe_in(
            &form,
            window,
            |view, _, event: &PasskeyDialogEvent, window, cx| match event {
                PasskeyDialogEvent::Submit => view.submit_passkey_change(window, cx),
                PasskeyDialogEvent::Cancel => view.close_passkey_dialog(window, cx),
            },
        ));
        let focus = form.read(cx).current_focus(cx);
        match &self.settings_modal {
            Some(modal) => modal.update(cx, |modal, cx| modal.show_passkey_form(form.clone(), cx)),
            None => self.open_passkey_window(form.clone(), window, cx),
        }
        self.passkey_dialog = Some(form);
        window.focus(&focus, cx);
        cx.notify();
    }

    fn open_passkey_window(
        &self,
        form: Entity<PasskeyDialog>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let shown = form.clone();
            let busy = form.clone();
            let closed = this.clone();
            dialog
                .title("Change passkey")
                .w(px(460.))
                .content(move |body, _, _| body.child(shown.clone()))
                .on_cancel(move |_, _, cx| !busy.read(cx).is_busy())
                .on_close(move |_, _, cx| {
                    closed.update(cx, |view, _| view.forget_passkey_form()).ok();
                })
        });
    }

    /// Drops the passkey form, once whatever showed it is gone.
    pub(super) fn forget_passkey_form(&mut self) {
        self.passkey_dialog = None;
        self._passkey_subscription = None;
    }

    fn close_passkey_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.forget_passkey_form();
        match &self.settings_modal {
            Some(modal) => modal.update(cx, |modal, cx| modal.close_passkey_form(window, cx)),
            None => window.close_dialog(cx),
        }
        cx.notify();
    }

    /// Checks the typed current passkey, takes a backup point and changes the passkey to the new
    /// one on the worker thread, all as one passkey change data operation, so nothing starts
    /// between the backup and the re-key. A failed backup aborts the change and the form reports
    /// it. The re-key starts only once the counts' database reads have ended. The database and
    /// the keys travel with the work and come back with its result, because
    /// the database is re-keyed in place and nothing else may use it meanwhile.
    fn submit_passkey_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.after_settings_writes(Self::change_passkey_with_saved_settings, window, cx);
    }

    fn change_passkey_with_saved_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.passkey_dialog.clone() else {
            return;
        };
        // The database is re-keyed in place, so nothing else may write to the directory meanwhile.
        let operation = match self.data_operations.begin(DataOperation::PasskeyChange) {
            Ok(operation) => operation,
            Err(busy) => {
                form.update(cx, |form, cx| form.fail(busy.to_string(), window, cx));
                return;
            }
        };
        // The backup taken first uses the retention settings `config.toml` holds once the settings
        // changes asked for before are written. They are
        // read before the entries are taken, so a config that cannot be read keeps what was typed.
        let backup = match adamantine_config::load() {
            Ok(config) => config.backup,
            Err(error) => {
                form.update(cx, |form, cx| form.fail(error_chain(&error), window, cx));
                return;
            }
        };
        let Some(keys) = self.keys().cloned() else {
            form.update(cx, |form, cx| {
                form.fail("An encrypted data directory must be open.", window, cx);
            });
            return;
        };
        let Some(mut open) = self.session.open.take() else {
            return;
        };
        let Some((current_passkey, new_passkey)) =
            form.update(cx, |form, cx| form.take_entries(window, cx))
        else {
            self.session.open = Some(open);
            return;
        };
        self.global_presets.forget_readings();
        // Takes the chat's connection away while the database is gone, so that no count holds a
        // connection across the re-key. `finish_passkey_change` connects it again.
        self.chat.update(cx, |chat, cx| {
            chat.disconnect(CHANGING_PASSKEY_REASON.to_owned(), cx);
        });
        // A count already reading the database still has it open under the old key.
        let reads = self.chat.update(cx, |chat, _| chat.take_prompt_reads());
        let store = self
            .process
            .credential_store
            .as_ref()
            .filter(|_| self.remember_device)
            .cloned();
        let directory_lock = open.directory.clone();
        let work = tokio_bridge::spawn_blocking(cx, move || {
            reads.wait();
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
                self.settings.disallow_writes();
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
                self.connect_chat(cx);
                let problems = self.finish_passkey_cleanup(&cleanup_failures);
                self.publish_security(cx);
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
            Err(error) => {
                self.session.open = Some(open);
                self.connect_chat(cx);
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
        if let Some(form) = self.passkey_dialog.clone() {
            form.update(cx, |form, cx| form.fail(message, window, cx));
        }
    }

    /// Turns the remembered device off and returns any cleanup problems.
    fn finish_passkey_cleanup(&mut self, cleanup_failures: &[CleanupFailure]) -> Vec<String> {
        let mut problems: Vec<String> = cleanup_failures
            .iter()
            .map(|failure| error_chain(failure))
            .collect();
        if self.remember_device {
            match remembered_device::set_enabled(false) {
                Ok(()) => self.remember_device = false,
                Err(error) => problems.push(format!(
                    "The remembered device could not be switched off in config.toml: {}",
                    error_chain(&error)
                )),
            }
        }
        problems
    }
}
