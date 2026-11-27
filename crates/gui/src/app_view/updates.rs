use adamantine_app::update_check;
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
                if let UpdateStatus::Newer(release) = &status
                    && view.settings.window().dismissed_release.as_ref() != Some(&release.version)
                {
                    view.sidebar.update(cx, |sidebar, cx| {
                        sidebar.offer_update(
                            release.clone(),
                            view.update_check.version.clone(),
                            cx,
                        );
                    });
                }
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
}
