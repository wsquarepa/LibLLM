//! The "Require OS sign-in to unlock" row of Settings: reading whether the remembered entry
//! requires OS re-authentication and whether the check can run here, turning it on or off, and
//! installing a missing polkit action.

use std::path::Path;

use adamantine_app::os_reauth::Availability;
use adamantine_app::os_reauth::policy_install::PolicyInstallError;
use adamantine_app::remembered_device::{self, Gate, RememberedDeviceError};
use gpui::Context;

use super::AppView;
use super::remembered_device::NO_STORE;
use super::worker::run_blocking;
use crate::settings_modal::{OsSignIn, PolkitInstall};

const NOTHING_REMEMBERED: &str = "There is no remembered entry for this directory.";

fn locked(reason: impl Into<String>) -> OsSignIn {
    OsSignIn {
        locked: Some(reason.into()),
        ..OsSignIn::default()
    }
}

/// The row for a switch at `required` once the check's availability is known. A missing polkit
/// action is offered for install when this build has an installer.
fn available_row(required: bool, availability: Availability, installable: bool) -> OsSignIn {
    let (locked, install) = match availability {
        Availability::Available => (None, PolkitInstall::NotOffered),
        Availability::Unavailable { reason } => (Some(reason), PolkitInstall::NotOffered),
        Availability::PolkitActionMissing { reason } => {
            let install = if installable {
                PolkitInstall::Offered
            } else {
                PolkitInstall::NotOffered
            };
            (Some(reason), install)
        }
    };
    OsSignIn {
        required,
        locked,
        install,
        ..OsSignIn::default()
    }
}

/// What the row shows once the remembered entry's gate and the check's availability are read,
/// or why they could not be.
fn read_row(read: anyhow::Result<(Option<Gate>, Availability)>, installable: bool) -> OsSignIn {
    match read {
        Ok((Some(gate), availability)) => {
            available_row(gate == Gate::Gated, availability, installable)
        }
        Ok((None, _)) => locked(NOTHING_REMEMBERED),
        Err(error) => locked(format!("{error:#}")),
    }
}

/// What the row shows after an install started from `shown`: on success, what polkit now says;
/// without `pkexec`, a lock pointing to the manual steps; on any other failure, the failure,
/// with the install offered again.
fn installed_row(shown: OsSignIn, installed: anyhow::Result<Availability>) -> OsSignIn {
    let error = match installed {
        Ok(availability) => return available_row(shown.required, availability, true),
        Err(error) => error,
    };
    if let Some(PolicyInstallError::NoPkexec) = error.downcast_ref::<PolicyInstallError>() {
        let reason = shown.locked.unwrap_or_default();
        return OsSignIn {
            locked: Some(format!(
                "{reason}; {error}, so install it by hand with the manual steps"
            )),
            install: PolkitInstall::ManualSteps,
            busy: false,
            problem: None,
            ..shown
        };
    }
    OsSignIn {
        problem: Some(format!("{error:#}")),
        install: PolkitInstall::Offered,
        busy: false,
        ..shown
    }
}

impl AppView {
    /// Reads off the UI thread what the open Settings' OS sign-in row shows. Runs no check.
    /// Without a remembered device the row is hidden, so there is nothing to read. While a
    /// read, change or install still runs, the row shows it instead, so a Settings opened again
    /// meanwhile cannot start a second one.
    pub(super) fn read_os_sign_in(&mut self, cx: &mut Context<Self>) {
        if !self.remember_device || self.settings_modal.is_none() {
            return;
        }
        if self.os_sign_in.busy {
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
        let installable = self.process.policy_installer.is_some();
        self.show_os_sign_in(
            OsSignIn {
                busy: true,
                ..OsSignIn::default()
            },
            cx,
        );
        let work = run_blocking(cx, move || {
            let gate = remembered_device::remembered_gate(store.as_ref(), &path)?;
            Ok::<_, RememberedDeviceError>((gate, authenticator.availability()))
        });
        self.os_sign_in_work = Some(cx.spawn(async move |this, cx| {
            let row = read_row(work.await, installable);
            this.update(cx, |view, cx| view.show_os_sign_in(row, cx))
                .ok();
        }));
    }

    /// Rewrites the remembered entry from the keys in memory so that it requires OS
    /// re-authentication or not; requiring it runs the check once first. Turning it off works
    /// even while the check cannot run here. On failure the switch stays as it was and the row
    /// says why.
    pub(super) fn require_os_sign_in(&mut self, required: bool, cx: &mut Context<Self>) {
        let Some(modal) = &self.settings_modal else {
            return;
        };
        let shown = modal.read(cx).os_sign_in().clone();
        if !shown.can_turn(required) {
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
        let gate = if required { Gate::Gated } else { Gate::Ungated };
        self.show_os_sign_in(
            OsSignIn {
                busy: true,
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
                    required,
                    problem: None,
                    ..shown
                },
                Err(error) => OsSignIn {
                    problem: Some(format!("{error:#}")),
                    ..shown
                },
            };
            this.update(cx, |view, cx| view.show_os_sign_in(row, cx))
                .ok();
        }));
    }

    /// Installs the missing polkit action, which asks for administrator authentication, then
    /// asks polkit again whether the check can run. The row shows the install running until
    /// it ends.
    pub(super) fn install_polkit_action(&mut self, cx: &mut Context<Self>) {
        let Some(modal) = &self.settings_modal else {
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
                busy: true,
                install: PolkitInstall::Running,
                problem: None,
                ..shown.clone()
            },
            cx,
        );
        let work = run_blocking(cx, move || {
            installer.install()?;
            Ok::<_, PolicyInstallError>(authenticator.availability())
        });
        self.os_sign_in_work = Some(cx.spawn(async move |this, cx| {
            let row = installed_row(shown, work.await);
            this.update(cx, |view, cx| view.show_os_sign_in(row, cx))
                .ok();
        }));
    }

    /// Shows `row` in the open Settings and keeps it for a Settings opened while it is busy.
    fn show_os_sign_in(&mut self, row: OsSignIn, cx: &mut Context<Self>) {
        if let Some(modal) = &self.settings_modal {
            modal.update(cx, |modal, cx| modal.show_os_sign_in(row.clone(), cx));
        }
        self.os_sign_in = row;
    }
}
