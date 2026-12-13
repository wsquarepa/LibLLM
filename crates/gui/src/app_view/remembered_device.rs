use std::error::Error;
use std::path::Path;

use adamantine_app::remembered_device::{self, CredentialStore, RememberedDeviceError};
use adamantine_core::crypto::KeySet;
use adamantine_core::text::error_chain;
use anyhow::Context as _;
use gpui::{App, Context, Window};

use super::work::{DATABASE_CLOSED, EveryTime, run_blocking};
use super::{AppView, feedback};
use crate::tokio_bridge::{self, TokioBridgeError};

/// What happened to the remembered device while unlocking.
pub(super) enum Remembering {
    /// The user did not ask to remember it.
    NotAsked,
    /// The keys are in the credential store; the opt-in still has to be recorded.
    Stored,
    Failed(RememberedDeviceError),
}

/// Stores `keys` in `store` when the user asked for it (`store` is then `Some`), keeping an
/// existing entry's OS re-authentication: the app never turns it off on its own.
pub(super) fn remember_if_asked(
    store: Option<&dyn CredentialStore>,
    path: &Path,
    keys: &KeySet,
) -> Remembering {
    let Some(store) = store else {
        return Remembering::NotAsked;
    };
    match remembered_device::remember_directory_keeping_gate(store, path, keys) {
        Ok(()) => Remembering::Stored,
        Err(error) => Remembering::Failed(error),
    }
}

pub(super) const NO_STORE: &str =
    "This app has no credential store, so no device can be remembered.";

const FORGOTTEN_WITHOUT_STORE: &str = "This device is no longer remembered. This app has no \
    credential store, so an entry saved earlier could not be deleted.";

const COULD_NOT_FORGET: &str = "Could not forget this device";
const KEY_NOT_REMOVED: &str = "Could not remove the stored key";

/// The failure toast about forgetting this device: its title and the report behind "Details".
#[derive(Debug)]
struct ForgetProblem {
    title: &'static str,
    report: String,
}

impl ForgetProblem {
    fn could_not_forget(report: String) -> Self {
        Self {
            title: COULD_NOT_FORGET,
            report,
        }
    }

    fn show(self, window: &mut Window, cx: &mut App) {
        feedback::failure(self.title, self.report, window, cx);
    }
}

fn still_stored_report(reason: &dyn Error) -> String {
    format!(
        "Could not forget this device, its entry is still in the credential store. {}",
        error_chain(reason)
    )
}

/// How forgetting went when the credential store could not be reached to delete the entry.
/// `recorded` is whether the device was still switched off in `config.toml`.
fn unreachable_store_problem(message: String, recorded: anyhow::Result<()>) -> ForgetProblem {
    match recorded {
        Ok(()) => ForgetProblem {
            title: KEY_NOT_REMOVED,
            report: format!(
                "This device is no longer remembered, so the passkey is needed to unlock next \
                 time. The stored key could not be removed and may remain in the system \
                 credential store, under the service {}. You can remove it there. The system \
                 credential store is unavailable: {message}",
                remembered_device::SERVICE
            ),
        },
        Err(error) => {
            let unavailable = RememberedDeviceError::Unavailable { message };
            ForgetProblem::could_not_forget(format!(
                "{} The setting was not updated either. {}",
                still_stored_report(&unavailable),
                error_chain(error.as_ref())
            ))
        }
    }
}

/// The notice after remembered keys were stored but could not be switched on: whether they were
/// taken out of the credential store again, and why switching on failed.
fn take_back_report(recording_error: &dyn Error, deleted: anyhow::Result<()>) -> String {
    let recording_error = error_chain(recording_error);
    match deleted {
        Ok(()) => format!(
            "The device could not be remembered: the setting could not be recorded, so the keys were removed from the credential store again. {recording_error}"
        ),
        Err(delete_error) => format!(
            "The device could not be remembered and its keys are still in the credential store: the setting could not be recorded and the entry could not be removed. {recording_error} {delete_error:#}"
        ),
    }
}

impl AppView {
    /// Records in `config.toml` whether this device is remembered, then gives `done` the outcome.
    /// On an error neither the file nor the app changes.
    pub(super) fn record_remembered(
        &mut self,
        remembered: bool,
        done: impl FnOnce(&mut Self, anyhow::Result<()>, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let file = self.settings.read(cx).file();
        self.write_files(
            EveryTime,
            move || {
                let file = file.context(DATABASE_CLOSED)?;
                remembered_device::set_enabled(file.path(), remembered).map_err(anyhow::Error::new)
            },
            move |view, recorded, window, cx| {
                if recorded.is_ok() {
                    view.settings.update(cx, |settings, cx| {
                        settings.device_remembered(remembered, cx);
                    });
                }
                done(view, recorded, window, cx);
            },
            cx,
        );
    }

    /// The keys are in the credential store but `[unlock] remember_device` could not be turned
    /// on, so nothing would ever use them: delete the entry and report both steps.
    pub(super) fn take_back_remembered_keys(
        &mut self,
        recording_error: anyhow::Error,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(store), Some(path)) = (
            self.process.credential_store.clone(),
            self.data_dir().map(Path::to_path_buf),
        ) else {
            feedback::failure(
                "Could not remember this device",
                take_back_report(recording_error.as_ref(), Err(anyhow::Error::msg(NO_STORE))),
                window,
                cx,
            );
            return;
        };
        let work = run_blocking(cx, move || remembered_device::forget(store.as_ref(), &path));
        cx.spawn_in(window, async move |this, cx| {
            let deleted = work.await;
            this.update_in(cx, |_, window, cx| {
                feedback::failure(
                    "Could not remember this device",
                    take_back_report(recording_error.as_ref(), deleted),
                    window,
                    cx,
                );
            })
            .ok();
        })
        .detach();
    }

    /// Deletes the remembered device's entry for this directory, turns the setting off and says
    /// so. Without a credential store, or with one that is unavailable, the setting is still
    /// turned off so the store is no longer consulted.
    pub(super) fn forget_this_device(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.data_dir().map(Path::to_path_buf) else {
            feedback::failure("Nothing to forget", NO_STORE, window, cx);
            return;
        };
        let Some(store) = self.process.credential_store.clone() else {
            self.forget_without_store(window, cx);
            return;
        };
        let work = tokio_bridge::spawn_blocking(cx, move || {
            remembered_device::forget(store.as_ref(), &path)
        });
        cx.spawn_in(window, async move |this, cx| {
            let deleted = work.await;
            this.update_in(cx, |view, window, cx| {
                view.finish_forgetting(deleted, window, cx);
            })
            .ok();
        })
        .detach();
    }

    fn forget_without_store(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.saved(cx).unlock.remember_device {
            feedback::failure("Nothing to forget", NO_STORE, window, cx);
            return;
        }
        self.record_remembered(
            false,
            |_, recorded, window, cx| match recorded {
                Ok(()) => feedback::success(FORGOTTEN_WITHOUT_STORE, window, cx),
                Err(error) => feedback::failure(
                    COULD_NOT_FORGET,
                    format!(
                        "The setting could not be updated. {}",
                        error_chain(error.as_ref())
                    ),
                    window,
                    cx,
                ),
            },
            cx,
        );
    }

    /// Turns the remembered device off once its entry is deleted, or cannot be because the
    /// store is unavailable, and says how forgetting went. After any other failure the device
    /// stays remembered.
    fn finish_forgetting(
        &mut self,
        deleted: Result<Result<(), RememberedDeviceError>, TokioBridgeError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let unavailable = match deleted {
            Ok(Ok(())) => None,
            Ok(Err(RememberedDeviceError::Unavailable { message })) => Some(message),
            Ok(Err(error)) => {
                return ForgetProblem::could_not_forget(still_stored_report(&error))
                    .show(window, cx);
            }
            Err(error) => {
                return ForgetProblem::could_not_forget(still_stored_report(&error))
                    .show(window, cx);
            }
        };
        self.record_remembered(
            false,
            |_, recorded, window, cx| match (unavailable, recorded) {
                (Some(message), recorded) => {
                    unreachable_store_problem(message, recorded).show(window, cx);
                }
                (None, Ok(())) => feedback::success(
                    "This device is forgotten. The passkey is needed to unlock next time.",
                    window,
                    cx,
                ),
                (None, Err(error)) => ForgetProblem::could_not_forget(format!(
                    "The entry was removed from the credential store but the setting was not \
                     updated, so the passkey is still needed to unlock. {}",
                    error_chain(error.as_ref())
                ))
                .show(window, cx),
            },
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use std::io;

    use super::take_back_report;

    #[test]
    fn a_failed_rollback_reports_that_the_keys_remain_and_names_both_errors() {
        let report = take_back_report(
            &io::Error::other("config.toml is read-only"),
            Err(anyhow::Error::msg("keychain locked")),
        );

        assert!(report.contains("keys are still in the credential store"));
        assert!(report.contains("config.toml is read-only"));
        assert!(report.contains("keychain locked"));
    }
}
