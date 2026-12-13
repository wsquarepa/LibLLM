//! Condensing the open session on its own, in the background once a reply has finished or from a
//! button, and what the chat shows of any condensing: the line over the composer, the docked
//! banner and the failure on a Summary's row. A turn condenses by itself (ADR-0031).

use std::sync::Arc;

use adamantine_app::chat::{SessionLane, StopHandle};
use adamantine_app::condensing::{self, CondenseError, Condensed, Wanted};
use adamantine_core::session::{NodeId, Role};
use adamantine_core::text::error_chain;
use adamantine_protocol::error::user_text;
use gpui::{Context, Task, Window};
use tokio::sync::OwnedMutexGuard;

use super::{ChatView, ChatViewEvent, Request};
use crate::app_view::feedback::show_report;
use crate::tokio_bridge;

/// The title of the docked banner, and of its report, about a condensing that failed.
pub(super) const CONDENSE_FAILED_TITLE: &str = "Couldn't condense the conversation";

/// Condensing under way on its own. Dropping it, as showing another session does, cancels it.
pub(super) struct ActiveCondensing {
    pub(super) stop: StopHandle,
    wanted: Wanted,
    /// Held until the view has heard how it ended, so that a turn that waits for it starts with
    /// nothing of it left to show.
    _lane: OwnedMutexGuard<()>,
    _events: Task<()>,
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

    pub(super) fn is_regenerating_summary(&self, node_id: NodeId) -> bool {
        self.condensing
            .as_ref()
            .is_some_and(|active| active.wanted == Wanted::Again(node_id))
    }

    /// Makes the Summary `wanted` of the shown session, unless [`Self::can_condense`] says no.
    pub(super) fn start_condensing(
        &mut self,
        wanted: Wanted,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_condense() {
            return;
        }
        let (Some(shown), Some(connection)) = (&self.shown, self.connection.clone()) else {
            return;
        };
        let Ok(lane) = Arc::clone(&self.lane).try_lock_owned() else {
            return;
        };
        let session_id = shown.id.clone();
        if let Wanted::Again(node_id) = wanted {
            self.summary_failures.remove(&node_id);
        }
        let last_write = self.last_write.clone();
        let read_context = move || {
            if let Some(write) = last_write {
                write.wait();
            }
            connection.read_context()
        };
        let stop = StopHandle::default();
        let (work, mut events) =
            condensing::run_condensing(read_context, session_id, wanted, stop.clone());
        // It is followed through its events; once dropped, it goes on on its own.
        drop(tokio_bridge::spawn(cx, work));
        let events = cx.spawn_in(window, async move |this, cx| {
            Self::follow(&this, &mut events, cx).await;
            this.update(cx, |view, cx| view.condensing_ended_without_result(cx))
                .ok();
        });
        self.condensing = Some(ActiveCondensing {
            stop,
            wanted,
            _lane: lane,
            _events: events,
        });
        cx.notify();
    }

    /// Whether condensing, or saving an unsaved reply, can start now: neither of them nor a request
    /// is running, since each stores messages.
    pub(super) fn can_condense(&self) -> bool {
        self.condensing.is_none() && self.generation.is_none() && self.reply_save.is_none()
    }

    /// Shows how making a Summary ended, on its own or in a turn.
    pub(super) fn condensed(
        &mut self,
        outcome: Result<Condensed, CondenseError>,
        cx: &mut Context<Self>,
    ) {
        self.summarizing = false;
        // A turn that condenses holds the lane, so nothing condenses on its own meanwhile.
        let wanted = self
            .condensing
            .take()
            .map_or(Wanted::IfDue, |active| active.wanted);
        match outcome {
            Ok(Condensed::Stored { .. }) => {
                if wanted == Wanted::IfDue {
                    self.condense_failure = None;
                }
                cx.emit(ChatViewEvent::Condensed);
            }
            Ok(Condensed::NotNeeded | Condensed::Cancelled) => {}
            Err(error) => {
                tracing::warn!(?wanted, error = %error_chain(&error), "chat.condense");
                match wanted {
                    Wanted::Again(node_id) => {
                        let failure =
                            format!("Couldn't regenerate the summary. {}", user_text(&error));
                        self.summary_failures.insert(node_id, failure.into());
                    }
                    // A prompt the server could not count asked for no summary, so the banner
                    // has nothing to report: the next request counts again, and goes out with
                    // the oldest messages left out meanwhile.
                    Wanted::IfDue if matches!(error, CondenseError::Count(_)) => {}
                    Wanted::IfDue => self.condense_failure = Some(user_text(&error).into()),
                }
            }
        }
        cx.notify();
    }

    /// The task condensing ended without reporting how, which only a panic in it does.
    fn condensing_ended_without_result(&mut self, cx: &mut Context<Self>) {
        if self.condensing.take().is_some() {
            self.summarizing = false;
            self.condense_failure = Some("Condensing ended without a result.".into());
            cx.notify();
        }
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
        self.summarizing = false;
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
        self.start_condensing(Wanted::IfDue, window, cx);
    }

    /// Shows why condensing failed, from the banner's Details.
    pub(super) fn show_condense_details(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(report) = self.condense_failure.clone() {
            show_report(CONDENSE_FAILED_TITLE, report, window, cx);
        }
    }
}
