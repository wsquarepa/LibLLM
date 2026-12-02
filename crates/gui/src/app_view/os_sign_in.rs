//! The "Require OS sign-in to unlock" row of Settings: reading whether the remembered entry
//! requires OS re-authentication and whether the check can run here, and turning it on or off.

use std::path::Path;

use adamantine_app::os_reauth::Availability;
use adamantine_app::remembered_device::{self, Gate, RememberedDeviceError};
use gpui::Context;

use super::AppView;
use super::remembered_device::NO_STORE;
use super::worker::run_blocking;
use crate::settings_modal::OsSignIn;

const NOTHING_REMEMBERED: &str = "There is no remembered entry for this directory.";

fn locked(reason: impl Into<String>) -> OsSignIn {
    OsSignIn {
        locked: Some(reason.into()),
        ..OsSignIn::default()
    }
}

/// What the row shows once the remembered entry's gate and the check's availability are read,
/// or why they could not be.
fn read_row(read: anyhow::Result<(Option<Gate>, Availability)>) -> OsSignIn {
    match read {
        Ok((Some(gate), availability)) => OsSignIn {
            required: gate == Gate::Gated,
            locked: match availability {
                Availability::Available => None,
                Availability::Unavailable { reason }
                | Availability::PolkitActionMissing { reason } => Some(reason),
            },
            ..OsSignIn::default()
        },
        Ok((None, _)) => locked(NOTHING_REMEMBERED),
        Err(error) => locked(format!("{error:#}")),
    }
}

impl AppView {
    /// Reads off the UI thread what the open Settings' OS sign-in row shows. Runs no check.
    /// Without a remembered device the row is hidden, so there is nothing to read.
    pub(super) fn read_os_sign_in(&mut self, cx: &mut Context<Self>) {
        if !self.remember_device || self.settings_modal.is_none() {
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
            let row = read_row(work.await);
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

    fn show_os_sign_in(&self, row: OsSignIn, cx: &mut Context<Self>) {
        if let Some(modal) = &self.settings_modal {
            modal.update(cx, |modal, cx| modal.show_os_sign_in(row, cx));
        }
    }
}
