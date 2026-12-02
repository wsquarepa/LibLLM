use std::error::Error;
use std::path::Path;

use adamantine_app::remembered_device::{self, CredentialStore, RememberedDeviceError};
use adamantine_config::ConfigError;
use adamantine_core::crypto::KeySet;
use adamantine_core::text::error_chain;
use gpui::{Context, Window};

use super::worker::run_blocking;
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
}

fn still_stored_report(reason: &dyn Error) -> String {
    format!(
        "Could not forget this device, its entry is still in the credential store. {}",
        error_chain(reason)
    )
}

/// How forgetting went when the credential store could not be reached to delete the entry.
/// `recorded` is whether the device was still switched off in `config.toml`.
fn unreachable_store_problem(message: String, recorded: Result<(), ConfigError>) -> ForgetProblem {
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
                error_chain(&error)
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
    /// The keys are in the credential store but `[unlock] remember_device` could not be turned
    /// on, so nothing would ever use them: delete the entry and report both steps.
    pub(super) fn take_back_remembered_keys(
        &mut self,
        recording_error: ConfigError,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(store), Some(path)) = (
            self.process.credential_store.clone(),
            self.data_dir().map(Path::to_path_buf),
        ) else {
            feedback::failure(
                "Could not remember this device",
                take_back_report(&recording_error, Err(anyhow::Error::msg(NO_STORE))),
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
                    take_back_report(&recording_error, deleted),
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
                match view.finish_forgetting(deleted) {
                    Ok(()) => feedback::success(
                        "This device is forgotten. The passkey is needed to unlock next time.",
                        window,
                        cx,
                    ),
                    Err(problem) => feedback::failure(problem.title, problem.report, window, cx),
                }
                view.publish_security(cx);
            })
            .ok();
        })
        .detach();
    }

    fn forget_without_store(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.remember_device {
            feedback::failure("Nothing to forget", NO_STORE, window, cx);
            return;
        }
        match self.stop_remembering() {
            Ok(()) => feedback::success(FORGOTTEN_WITHOUT_STORE, window, cx),
            Err(error) => feedback::failure(
                COULD_NOT_FORGET,
                format!("The setting could not be updated. {}", error_chain(&error)),
                window,
                cx,
            ),
        }
        self.publish_security(cx);
    }

    /// Turns the remembered device off, so the credential store is no longer consulted. On an
    /// error neither the file nor the app changes.
    fn stop_remembering(&mut self) -> Result<(), ConfigError> {
        remembered_device::set_enabled(false)?;
        self.remember_device = false;
        Ok(())
    }

    /// Turns the remembered device off once its entry is deleted, or cannot be because the
    /// store is unavailable. After any other failure the device stays remembered.
    fn finish_forgetting(
        &mut self,
        deleted: Result<Result<(), RememberedDeviceError>, TokioBridgeError>,
    ) -> Result<(), ForgetProblem> {
        match deleted {
            Ok(Ok(())) => self.stop_remembering().map_err(|error| {
                ForgetProblem::could_not_forget(format!(
                    "The entry was removed from the credential store but the setting was not \
                     updated, so the passkey is still needed to unlock. {}",
                    error_chain(&error)
                ))
            }),
            Ok(Err(RememberedDeviceError::Unavailable { message })) => {
                let recorded = self.stop_remembering();
                Err(unreachable_store_problem(message, recorded))
            }
            Ok(Err(error)) => Err(ForgetProblem::could_not_forget(still_stored_report(&error))),
            Err(error) => Err(ForgetProblem::could_not_forget(still_stored_report(&error))),
        }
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
