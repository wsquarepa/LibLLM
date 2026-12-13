use adamantine_app::update_check;
use adamantine_core::text::error_chain;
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
            let status = match lookup.await {
                Ok(Ok(Some(release))) => UpdateStatus::Newer(release),
                Ok(Ok(None)) => UpdateStatus::UpToDate,
                Ok(Err(_)) => UpdateStatus::Failed,
                Err(error) => {
                    tracing::warn!(error = %error_chain(&error), "app_view.update_task_failed");
                    UpdateStatus::Failed
                }
            };
            this.update(cx, |view, cx| {
                if let UpdateStatus::Newer(release) = &status
                    && view.settings.read(cx).window().dismissed_release.as_ref()
                        != Some(&release.version)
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
