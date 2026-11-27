use adamantine_app::update_check::{self, NewerRelease};
use gpui::Context;

use super::{AppView, UpdateStatus};
use crate::tokio_bridge;

impl AppView {
    /// Looks for a newer release in the background, once per session. A failed lookup is logged
    /// and leaves the window as it was.
    pub(super) fn check_for_update(&mut self, cx: &mut Context<Self>) {
        if self.update_status != UpdateStatus::NotStarted {
            return;
        }
        self.update_status = UpdateStatus::Checking;
        let check = self.update_check.clone();
        let lookup =
            tokio_bridge::spawn(
                cx,
                async move { update_check::check_for_update(&check).await },
            );
        cx.spawn(async move |this, cx| {
            let outcome = match lookup.await {
                Ok(result) => result.map_err(|error| error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            let status = match outcome {
                Ok(Some(release)) => UpdateStatus::Newer(release),
                Ok(None) => UpdateStatus::UpToDate,
                Err(error) => {
                    tracing::warn!(error = %error, "app_view.update_check");
                    UpdateStatus::Failed
                }
            };
            this.update(cx, |view, cx| {
                view.update_status = status;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn update_status(&self) -> &UpdateStatus {
        &self.update_status
    }

    /// The newer release to announce, until the user dismisses it.
    pub fn update_notice(&self) -> Option<&NewerRelease> {
        match &self.update_status {
            UpdateStatus::Newer(release) if !self.update_notice_dismissed => Some(release),
            _ => None,
        }
    }

    /// Opens the announced release's page with the platform's URL opener.
    pub fn open_release_page(&self, cx: &mut Context<Self>) {
        if let Some(release) = self.update_notice() {
            cx.open_url(&release.html_url);
        }
    }

    /// Hides the notice for the rest of the session.
    pub fn dismiss_update_notice(&mut self, cx: &mut Context<Self>) {
        self.update_notice_dismissed = true;
        cx.notify();
    }
}
