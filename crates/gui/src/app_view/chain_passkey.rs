//! Checking the passkey that an archived chain was made with, for the restore and the check of
//! the chain. The typed passkey leaves the question's field as it is taken and travels into the
//! worker that derives its keys. Passkey and keys are zeroized when they are dropped; they are
//! never stored, remembered, logged or written to config.

use adamantine_app::backup_verify::archived_chain_keys;
use adamantine_app::data_operation::DataOperationGuard;
use adamantine_core::crypto::KeySet;
use adamantine_core::text::error_chain;
use gpui::{Context, Window};

use super::AppView;
use super::work::DATABASE_CLOSED;
use crate::confirm::Reported;
use crate::tokio_bridge;

impl AppView {
    /// Derives the keys of the passkey typed into `question` off the foreground and checks that
    /// they open the chain of the backup point `point_id`, under `operation`, so that nothing else
    /// starts before `accepted` gets it along with the keys. `accepted` also closes the question.
    /// A passkey that is not accepted is reported in the question, which asks again and ends the
    /// operation. A question closed meanwhile drops the outcome, keys and operation included.
    pub(super) fn check_passkey(
        &mut self,
        question: Reported,
        point_id: String,
        operation: DataOperationGuard,
        accepted: impl FnOnce(&mut Self, DataOperationGuard, KeySet, &mut Window, &mut Context<Self>)
        + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(directory) = self.session.directory().cloned() else {
            question.refuse(DATABASE_CLOSED, window, cx);
            return;
        };
        let Some(passkey) = question.take_passkey(window, cx) else {
            return;
        };
        self.redraw_settings(cx);
        let keys = self.keys().cloned();
        let work = tokio_bridge::spawn_blocking(cx, move || {
            let checked = archived_chain_keys(directory.path(), keys.as_ref(), &point_id, passkey);
            (operation, checked)
        });
        cx.spawn_in(window, async move |this, cx| {
            let outcome = work.await;
            this.update_in(cx, |view, window, cx| {
                view.redraw_settings(cx);
                if !question.is_open() {
                    return;
                }
                let refused = match outcome {
                    Ok((operation, Ok(keys))) => {
                        accepted(view, operation, keys, window, cx);
                        return;
                    }
                    Ok((_, Err(error))) => {
                        tracing::info!(error = %error_chain(&error), "app_view.chain_passkey");
                        error_chain(&error)
                    }
                    Err(error) => {
                        tracing::error!(error = %error_chain(&error), "app_view.chain_passkey");
                        error_chain(&error)
                    }
                };
                question.refuse(refused, window, cx);
            })
            .ok();
        })
        .detach();
    }
}
