//! The "Require OS sign-in to unlock" row of Settings: reading whether the remembered entry
//! requires OS re-authentication and whether the check can run here, turning it on or off, and
//! setting up OS sign-in where its polkit action is missing.

use std::path::Path;

use adamantine_app::os_reauth::Availability;
use adamantine_app::os_reauth::policy_install::PolicyInstallError;
use adamantine_app::remembered_device::{self, Gate, RememberedDeviceError};
use adamantine_core::text::error_chain;
use gpui::Context;

use super::AppView;
use super::remembered_device::NO_STORE;
use super::work::run_blocking;
use crate::settings_modal::{OsSignIn, OsSignInActivity, OsSignInLock, PolkitInstall};
use crate::tokio_bridge;

const NOTHING_REMEMBERED: &str = "There is no remembered entry for this directory.";
/// polkitd reloads its actions when it sees the new file, which can come after the install
/// returns, so the action can still be missing when it is asked again at once.
pub const POLKIT_NOT_RELOADED: &str =
    "OS sign-in is set up but not active yet. Reopen Settings in a moment.";
/// The lock reason while the polkit action is not installed. The app's own reason names the
/// action, which the manual steps do too.
const NOT_SET_UP: &str = "OS sign-in is not set up yet";

fn locked(reason: impl Into<String>) -> OsSignIn {
    OsSignIn {
        lock: Some(OsSignInLock {
            reason: reason.into(),
            install: PolkitInstall::NotOffered,
        }),
        ..OsSignIn::default()
    }
}

/// What a missing polkit action offers: nothing when this build has no installer
/// (`installer_runs` is `None`), the install when the installer can run, and the manual steps
/// when it cannot, because there is no `pkexec`.
fn missing_action_offer(installer_runs: Option<bool>) -> PolkitInstall {
    match installer_runs {
        None => PolkitInstall::NotOffered,
        Some(true) => PolkitInstall::Offered,
        Some(false) => PolkitInstall::ManualSteps,
    }
}

/// The lock reason of a missing polkit action that only the manual steps can install.
fn manual_steps_reason() -> String {
    format!(
        "{NOT_SET_UP}; {}, so set it up with the manual steps",
        PolicyInstallError::NoPkexec
    )
}

/// The row for a switch at `gate` once the check's availability is known. A missing polkit
/// action locks the row as not set up and gets `offer`, with the reason pointing to the manual
/// steps when that is all it offers.
fn available_row(gate: Gate, availability: Availability, offer: PolkitInstall) -> OsSignIn {
    let lock = match availability {
        Availability::Available => None,
        Availability::Unavailable { reason } => Some(OsSignInLock {
            reason,
            install: PolkitInstall::NotOffered,
        }),
        Availability::PolkitActionMissing { .. } => Some(OsSignInLock {
            reason: if offer == PolkitInstall::ManualSteps {
                manual_steps_reason()
            } else {
                NOT_SET_UP.to_owned()
            },
            install: offer,
        }),
    };
    OsSignIn {
        gate,
        lock,
        ..OsSignIn::default()
    }
}

/// What the row shows once the remembered entry's gate, the check's availability and whether
/// the installer can run (`None` without one) are read, or why they could not be.
fn read_row(read: anyhow::Result<(Option<Gate>, Availability, Option<bool>)>) -> OsSignIn {
    match read {
        Ok((Some(gate), availability, installer_runs)) => {
            available_row(gate, availability, missing_action_offer(installer_runs))
        }
        Ok((None, _, _)) => locked(NOTHING_REMEMBERED),
        Err(error) => locked(format!("{error:#}")),
    }
}

/// What the row shows after an install started from `shown`: on success, what polkit now says,
/// locked as not active yet when it has not loaded the action; without `pkexec`, a lock pointing
/// to the manual steps; on any other failure, the failure, with the install offered again.
fn installed_row(shown: OsSignIn, installed: Result<Availability, PolicyInstallError>) -> OsSignIn {
    match installed {
        Ok(Availability::PolkitActionMissing { .. }) => OsSignIn {
            gate: shown.gate,
            lock: Some(OsSignInLock {
                reason: POLKIT_NOT_RELOADED.to_owned(),
                install: PolkitInstall::Offered,
            }),
            ..OsSignIn::default()
        },
        Ok(availability) => available_row(shown.gate, availability, PolkitInstall::Offered),
        Err(PolicyInstallError::NoPkexec) => OsSignIn {
            lock: Some(OsSignInLock {
                reason: manual_steps_reason(),
                install: PolkitInstall::ManualSteps,
            }),
            problem: None,
            activity: OsSignInActivity::Idle,
            ..shown
        },
        Err(error) => failed(shown, error_chain(&error)),
    }
}

/// `shown` with nothing running and `problem` said in the row.
fn failed(shown: OsSignIn, problem: String) -> OsSignIn {
    OsSignIn {
        problem: Some(problem),
        activity: OsSignInActivity::Idle,
        ..shown
    }
}

impl AppView {
    /// Reads off the UI thread what the open Settings' OS sign-in row shows. Runs no check.
    /// Without a remembered device the row is hidden, so there is nothing to read. While a
    /// read, change or install still runs, the row shows it instead, so a Settings opened again
    /// meanwhile cannot start a second one.
    pub(super) fn read_os_sign_in(&mut self, cx: &mut Context<Self>) {
        if !self.saved(cx).unlock.remember_device || self.settings_modal().is_none() {
            return;
        }
        if self.os_sign_in.busy() {
            self.show_os_sign_in(self.os_sign_in.clone(), cx);
            return;
        }
        let (Some(store), Some(path)) = (
            self.process.credential_store.clone(),
            self.data_dir().map(Path::to_path_buf),
        ) else {
            self.show_os_sign_in(locked(NO_STORE), cx);
            return;
        };
        let authenticator = self.process.authenticator.clone();
        let installer = self.process.policy_installer.clone();
        self.show_os_sign_in(
            OsSignIn {
                activity: OsSignInActivity::Working,
                ..OsSignIn::default()
            },
            cx,
        );
        let work = run_blocking(cx, move || {
            let gate = remembered_device::remembered_gate(store.as_ref(), &path)?;
            let installer_runs = installer.map(|installer| installer.can_run());
            Ok::<_, RememberedDeviceError>((gate, authenticator.availability(), installer_runs))
        });
        self.os_sign_in_work = Some(cx.spawn(async move |this, cx| {
            let row = read_row(work.await);
            this.update(cx, |view, cx| view.show_os_sign_in(row, cx))
                .ok();
        }));
    }

    /// Rewrites the remembered entry from the keys in memory so that it requires OS
    /// re-authentication or not; requiring it runs the check once first. Turning it off works
    /// even while the check cannot run here. On failure the switch stays as it was and the row
    /// says why.
    pub(super) fn require_os_sign_in(&mut self, gate: Gate, cx: &mut Context<Self>) {
        let Some(modal) = self.settings_modal() else {
            return;
        };
        let shown = modal.read(cx).os_sign_in().clone();
        if !shown.can_turn(gate) {
            return;
        }
        let (Some(store), Some(path), Some(keys)) = (
            self.process.credential_store.clone(),
            self.data_dir().map(Path::to_path_buf),
            self.keys().cloned(),
        ) else {
            return;
        };
        let authenticator = self.process.authenticator.clone();
        self.show_os_sign_in(
            OsSignIn {
                activity: OsSignInActivity::Working,
                problem: None,
                ..shown.clone()
            },
            cx,
        );
        let work = run_blocking(cx, move || {
            remembered_device::set_gate(store.as_ref(), authenticator.as_ref(), &path, &keys, gate)
        });
        self.os_sign_in_work = Some(cx.spawn(async move |this, cx| {
            let row = match work.await {
                Ok(()) => OsSignIn {
                    gate,
                    problem: None,
                    ..shown
                },
                Err(error) => failed(shown, format!("{error:#}")),
            };
            this.update(cx, |view, cx| view.show_os_sign_in(row, cx))
                .ok();
        }));
    }

    /// Installs the missing polkit action, which asks for administrator authentication, then
    /// asks polkit again whether the check can run. The row shows the install running until
    /// it ends.
    pub(super) fn install_polkit_action(&mut self, cx: &mut Context<Self>) {
        let Some(modal) = self.settings_modal() else {
            return;
        };
        let shown = modal.read(cx).os_sign_in().clone();
        let Some(installer) = self.process.policy_installer.clone() else {
            return;
        };
        if !shown.can_install() {
            return;
        }
        let authenticator = self.process.authenticator.clone();
        self.show_os_sign_in(
            OsSignIn {
                activity: OsSignInActivity::Installing,
                problem: None,
                ..shown.clone()
            },
            cx,
        );
        let work = tokio_bridge::spawn_blocking(cx, move || {
            installer.install()?;
            Ok(authenticator.availability())
        });
        self.os_sign_in_work = Some(cx.spawn(async move |this, cx| {
            let row = match work.await {
                Ok(installed) => installed_row(shown, installed),
                Err(error) => failed(shown, error_chain(&error)),
            };
            this.update(cx, |view, cx| view.show_os_sign_in(row, cx))
                .ok();
        }));
    }

    /// Shows `row` in the open Settings and keeps it for a Settings opened while it is busy.
    fn show_os_sign_in(&mut self, row: OsSignIn, cx: &mut Context<Self>) {
        if let Some(modal) = self.settings_modal() {
            modal.update(cx, |modal, cx| modal.show_os_sign_in(row.clone(), cx));
        }
        self.os_sign_in = row;
    }
}
