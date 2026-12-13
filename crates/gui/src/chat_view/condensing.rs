//! Condensing the open session on its own, in the background once a reply has finished or from a
//! button, and what the chat shows of any condensing: the line over the composer, the docked
//! banner and the failure on a Summary's row. A turn condenses by itself (ADR-0031).

use adamantine_app::chat::StopHandle;
use adamantine_app::chat::lane::{LaneGuard, SessionLane};
use adamantine_app::condensing::{self, CondenseError, Condensed, Wanted};
use adamantine_core::session::{NodeId, Role};
use adamantine_core::text::error_chain;
use adamantine_protocol::error::user_text;
use gpui::{Context, Task, Window};
use tokio::sync::oneshot;

use super::{ChatView, ChatViewEvent, Request};
use crate::app_view::feedback::show_report;
use crate::tokio_bridge;

/// The title of the docked banner, and of its report, about a condensing that failed.
pub(super) const CONDENSE_FAILED_TITLE: &str = "Couldn't condense the conversation";

/// Condensing under way on its own. Dropping it, as showing another session does, cancels it.
pub(super) struct ActiveCondensing {
    stop: StopHandle,
    wanted: Wanted,
    /// Whether the summary is being asked for, rather than whether one is due.
    summarizing: bool,
    /// Held until the view has heard how it ended, so that a turn that waits for it starts with
    /// nothing of it left to show.
    _lane: LaneGuard,
    _task: Task<()>,
}

impl Drop for ActiveCondensing {
    fn drop(&mut self) {
        self.stop.end();
    }
}

impl ChatView {
    /// Why the last condensing failed, while its banner shows.
    pub fn condense_failure(&self) -> Option<&str> {
        self.condense_failure.as_deref()
    }

    pub(super) fn is_regenerating_summary(&self, node_id: NodeId) -> bool {
        self.condensing
            .as_ref()
            .is_some_and(|active| active.wanted == Wanted::Again(node_id))
    }

    /// Makes the Summary `wanted` of the shown session, unless [`Self::can_condense`] says no.
    pub(super) fn start_condensing(&mut self, wanted: Wanted, cx: &mut Context<Self>) {
        if !self.can_condense() {
            return;
        }
        let (Some(shown), Some(connection)) = (&self.shown, self.connection.clone()) else {
            return;
        };
        let stop = StopHandle::default();
        let Some(lane) = self.lane.hold_to_condense(&stop) else {
            return;
        };
        let session_id = shown.id.clone();
        if let Wanted::Again(node_id) = wanted {
            self.summary_failures.remove(&node_id);
        }
        let last_write = self.last_write.clone();
        let run_stop = stop.clone();
        let (summarizing_tx, summarizing_rx) = oneshot::channel();
        let condensing = tokio_bridge::spawn(cx, async move {
            let ctx = tokio::task::spawn_blocking(move || {
                if let Some(write) = last_write {
                    write.wait();
                }
                connection.read_context()
            })
            .await??;
            anyhow::Ok(
                condensing::condense(&ctx, &session_id, wanted, &run_stop, summarizing_tx).await?,
            )
        });
        let task = cx.spawn(async move |this, cx| {
            if summarizing_rx.await.is_ok() {
                this.update(cx, |view, cx| view.condensing_summarizes(cx))
                    .ok();
            }
            let outcome = condensing.await.map_err(anyhow::Error::from).flatten();
            this.update(cx, |view, cx| {
                view.condensing = None;
                view.condensed(wanted, outcome, cx);
            })
            .ok();
        });
        self.condensing = Some(ActiveCondensing {
            stop,
            wanted,
            summarizing: false,
            _lane: lane,
            _task: task,
        });
        cx.notify();
    }

    /// Whether condensing can start now: neither it, a request, nor saving an unsaved reply is
    /// running, since each of them stores messages.
    pub(super) fn can_condense(&self) -> bool {
        self.condensing.is_none() && self.generation.is_none() && self.reply_save.is_none()
    }

    fn condensing_summarizes(&mut self, cx: &mut Context<Self>) {
        if let Some(condensing) = self.condensing.as_mut() {
            condensing.summarizing = true;
            cx.notify();
        }
    }

    /// Shows how making the Summary `wanted` ended, on its own or in a turn.
    pub(super) fn condensed(
        &mut self,
        wanted: Wanted,
        outcome: anyhow::Result<Condensed>,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(Condensed::Stored { .. }) => {
                if wanted == Wanted::IfDue {
                    self.condense_failure = None;
                }
                cx.emit(ChatViewEvent::Condensed);
            }
            Ok(Condensed::NotNeeded | Condensed::Cancelled) => {}
            Err(error) => {
                let uncounted = matches!(
                    error.downcast_ref::<CondenseError>(),
                    Some(CondenseError::Count(_))
                );
                let error: &(dyn std::error::Error + 'static) = error.as_ref();
                tracing::warn!(?wanted, error = %error_chain(error), "chat.condense");
                match wanted {
                    Wanted::Again(node_id) => {
                        let failure =
                            format!("Couldn't regenerate the summary. {}", user_text(error));
                        self.summary_failures.insert(node_id, failure.into());
                    }
                    // A prompt the server could not count asked for no summary, so the banner
                    // has nothing to report: the next request counts again, and goes out with
                    // the oldest messages left out meanwhile.
                    Wanted::IfDue if uncounted => {}
                    Wanted::IfDue => self.condense_failure = Some(user_text(error).into()),
                }
            }
        }
        cx.notify();
    }

    /// Whether a request that asks for a reply, which runs, waits while a summary is asked for, as
    /// the line over the composer then says: by its own turn, or by the condensing it waits for.
    pub(super) fn waits_for_summary(&self) -> bool {
        self.generation.as_ref().is_some_and(|it| it.condensing)
            || self.condensing.as_ref().is_some_and(|it| it.summarizing)
    }

    /// Forgets why the last regeneration of a Summary failed once the edit of it that the
    /// generation in progress made has stored the user's own text in its place.
    pub(super) fn forget_fixed_summary_failure(&mut self) {
        if let Some(generation) = &self.generation
            && let Request::Edit {
                node_id,
                role: Role::Summary,
                ..
            } = &generation.request
        {
            self.summary_failures.remove(node_id);
        }
    }

    /// Forgets the condensing of the session no longer shown.
    pub(super) fn forget_condensing(&mut self) {
        self.condensing = None;
        self.lane = SessionLane::default();
        self.condense_failure = None;
        self.summary_failures.clear();
    }

    /// Condenses again after a failure, from the banner's Retry, unless a request or condensing
    /// runs; the banner's Retry is disabled then.
    pub(super) fn retry_condensing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_condense() {
            return;
        }
        self.condense_failure = None;
        window.focus(&self.composer_focus(cx), cx);
        self.start_condensing(Wanted::IfDue, cx);
    }

    /// Shows why condensing failed, from the banner's Details.
    pub(super) fn show_condense_details(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(report) = self.condense_failure.clone() {
            show_report(CONDENSE_FAILED_TITLE, report, window, cx);
        }
    }
}
