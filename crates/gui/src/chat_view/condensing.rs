//! Condensing the open session's branch: in the background once a reply has finished, or first
//! when a send finds it due. A request made meanwhile waits for it; Stop or Escape cancels it,
//! and the request then goes out with the oldest messages left out instead (ADR-0031).

use adamantine_app::chat::StopHandle;
use adamantine_app::condensing::{self, Condensed};
use adamantine_core::text::error_chain;
use adamantine_protocol::error::user_text;
use gpui::{Context, Task, Window};
use tokio::sync::{oneshot, watch};

use super::{ChatView, ChatViewEvent};
use crate::app_view::feedback::show_report;
use crate::tokio_bridge;

/// What the line over the composer reads while a request waits for the summary.
pub(super) const CONDENSING_STATUS: &str = "Condensing conversation\u{2026}";
/// The title of the docked banner, and of its report, about a condensing that failed.
pub(super) const CONDENSE_FAILED_TITLE: &str = "Couldn't condense the conversation";

/// Condensing under way. Dropping it, as showing another session does, cancels it, and its end
/// releases the requests waiting on it.
pub(super) struct ActiveCondensing {
    stop: StopHandle,
    /// Whether the summary is being asked for, rather than whether one is due.
    summarizing: bool,
    /// Never sent on: a waiting request is released when this is dropped.
    released: watch::Sender<()>,
    _task: Task<()>,
}

impl Drop for ActiveCondensing {
    fn drop(&mut self) {
        self.stop.stop();
    }
}

impl ChatView {
    /// Why the last condensing failed, while its banner shows.
    pub fn condense_failure(&self) -> Option<&str> {
        self.condense_failure.as_deref()
    }

    /// Condenses the shown session's branch if it is due, counting `draft`, a message about to be
    /// sent, toward the trigger. Nothing starts while condensing already runs.
    pub(super) fn start_condensing(&mut self, draft: String, cx: &mut Context<Self>) {
        if self.condensing.is_some() {
            return;
        }
        let (Some(shown), Some(connection)) = (&self.shown, self.connection.clone()) else {
            return;
        };
        let session_id = shown.id.clone();
        let session_write = self.session_write.clone();
        let stop = StopHandle::default();
        let run_stop = stop.clone();
        let (summarizing_tx, summarizing_rx) = oneshot::channel();
        let condensing = tokio_bridge::spawn(cx, async move {
            let ctx = tokio::task::spawn_blocking(move || {
                if let Some(write) = session_write {
                    write.wait();
                }
                connection.read_context()
            })
            .await??;
            let outcome = match condensing::plan(&ctx, &session_id, &draft).await? {
                None => Condensed::NotNeeded,
                Some(plan) => {
                    // Nobody listens once the view has gone.
                    summarizing_tx.send(()).ok();
                    plan.run(&ctx, &run_stop).await?
                }
            };
            Ok::<_, anyhow::Error>(outcome)
        });
        let task = cx.spawn(async move |this, cx| {
            if summarizing_rx.await.is_ok() {
                this.update(cx, |view, cx| view.condensing_summarizes(cx))
                    .ok();
            }
            let outcome = condensing.await.map_err(anyhow::Error::from).flatten();
            this.update(cx, |view, cx| view.condensing_finished(outcome, cx))
                .ok();
        });
        self.condensing = Some(ActiveCondensing {
            stop,
            summarizing: false,
            released: watch::channel(()).0,
            _task: task,
        });
    }

    fn condensing_summarizes(&mut self, cx: &mut Context<Self>) {
        if let Some(condensing) = self.condensing.as_mut() {
            condensing.summarizing = true;
            cx.notify();
        }
    }

    fn condensing_finished(&mut self, outcome: anyhow::Result<Condensed>, cx: &mut Context<Self>) {
        self.condensing = None;
        match outcome {
            Ok(Condensed::Stored { .. }) => {
                self.condense_failure = None;
                cx.emit(ChatViewEvent::Condensed);
            }
            Ok(Condensed::NotNeeded | Condensed::Cancelled) => {}
            Err(error) => {
                let error: &(dyn std::error::Error + 'static) = error.as_ref();
                tracing::warn!(error = %error_chain(error), "chat.condense");
                self.condense_failure = Some(user_text(error).into());
            }
        }
        cx.notify();
    }

    /// Something that resolves once the condensing under way ends, or `None` when none is.
    pub(super) fn condensing_released(&self) -> Option<watch::Receiver<()>> {
        self.condensing
            .as_ref()
            .map(|condensing| condensing.released.subscribe())
    }

    /// Cancels the condensing under way. Returns whether there was one.
    pub(super) fn cancel_condensing(&self) -> bool {
        self.condensing
            .as_ref()
            .inspect(|condensing| condensing.stop.stop())
            .is_some()
    }

    /// Whether a request waits while the summary is asked for, which the line over the composer
    /// then says.
    pub(super) fn waits_for_summary(&self) -> bool {
        self.generation.is_some()
            && self
                .condensing
                .as_ref()
                .is_some_and(|condensing| condensing.summarizing)
    }

    /// Forgets the condensing of the session no longer shown.
    pub(super) fn forget_condensing(&mut self) {
        self.condensing = None;
        self.condense_failure = None;
    }

    /// Condenses again after a failure, from the banner's Retry.
    pub(super) fn retry_condensing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.condense_failure = None;
        window.focus(&self.composer_focus(cx), cx);
        self.start_condensing(String::new(), cx);
        cx.notify();
    }

    /// Shows why condensing failed, from the banner's Details.
    pub(super) fn show_condense_details(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(report) = self.condense_failure.clone() {
            show_report(CONDENSE_FAILED_TITLE, report, window, cx);
        }
    }
}
