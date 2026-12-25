//! Condensing the open session on its own, in the background once a reply has finished or from a
//! button, and what the chat shows of any condensing: the line over the composer, the docked
//! banner and the failure on a Summary's row. A turn condenses by itself (ADR-0031).

use std::sync::Arc;

use adamantine_app::chat::failure::FrontEnd;
use adamantine_app::chat::{ChatContext, StopHandle};
use adamantine_app::condensing::{self, CondenseError, Condensed, Wanted};
use adamantine_core::session::NodeId;
use adamantine_core::text::error_chain;
use adamantine_protocol::error::user_text;
use gpui::{Context, SharedString, Task, Window};
use tokio::sync::OwnedMutexGuard;

use super::enter::Blocked;
use super::turn::whole_report;
use super::{ChatView, ChatViewEvent};
use crate::app_view::feedback::show_report;
use crate::tokio_bridge;

/// The title of the docked banner, and of its report, about a condensing that failed.
pub(super) const CONDENSE_FAILED_TITLE: &str = "The session could not be condensed";

/// Why a Summary could not be made.
pub(super) struct CondenseFailure {
    pub(super) reason: SharedString,
    /// What its Details shows.
    pub(super) report: SharedString,
}

impl CondenseFailure {
    /// A failure that `reason` says everything about.
    fn plain(reason: impl Into<SharedString>) -> Self {
        let reason = reason.into();
        Self {
            report: reason.clone(),
            reason,
        }
    }

    fn of(error: &CondenseError) -> Self {
        match error {
            CondenseError::Request { failure, .. } => Self {
                reason: failure.words(FrontEnd::DesktopApp).into(),
                report: whole_report(failure).into(),
            },
            error => Self::plain(user_text(error)),
        }
    }
}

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
        self.open
            .condense_failure
            .as_ref()
            .map(|failure| failure.reason.as_ref())
    }

    pub(super) fn is_regenerating_summary(&self, node_id: NodeId) -> bool {
        self.open
            .condensing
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
        let (Some(shown), Some(connection)) = (&self.open.session, self.connection.clone()) else {
            return;
        };
        let Ok(lane) = Arc::clone(&self.open.lane).try_lock_owned() else {
            return;
        };
        let session_id = shown.id.clone();
        if let Wanted::Again(node_id) = wanted {
            self.look_mut(node_id).summary_failure = None;
        }
        let last_write = self.last_write.clone();
        // Held until nothing is left to store, even once condensing is stopped.
        let in_flight = self.in_flight.guard();
        let connection_guard = in_flight.clone();
        let read_context = move || {
            if let Some(write) = last_write {
                write.wait();
            }
            Ok(ChatContext {
                connection_guard: Some(connection_guard),
                ..connection.read_context()?
            })
        };
        let stop = StopHandle::default();
        let (work, mut events) =
            condensing::run_condensing(read_context, session_id, wanted, stop.clone());
        // It is followed through its events; once dropped, it goes on on its own.
        drop(tokio_bridge::spawn(cx, async move {
            let _in_flight = in_flight;
            work.await;
        }));
        let events = cx.spawn_in(window, async move |this, cx| {
            Self::follow(&this, &mut events, cx).await;
            this.update(cx, |view, cx| view.condensing_ended_without_result(cx))
                .ok();
        });
        self.open.condensing = Some(ActiveCondensing {
            stop,
            wanted,
            _lane: lane,
            _events: events,
        });
        cx.notify();
    }

    /// Whether condensing, or saving an unsaved reply or an edit, can start now: none of them nor a
    /// request is running, since each stores messages.
    pub(super) fn can_condense(&self) -> bool {
        self.condense_blocked().is_none()
    }

    /// Why no Summary can be made now, or `None` while one can.
    pub(super) fn condense_blocked(&self) -> Option<Blocked> {
        if self.open.condensing.is_some() {
            Some(Blocked::Condensing)
        } else if self.is_generating() {
            Some(Blocked::Replying)
        } else {
            self.saving()
        }
    }

    /// Shows how making a Summary ended, on its own or in a turn.
    pub(super) fn condensed(
        &mut self,
        outcome: Result<Condensed, CondenseError>,
        cx: &mut Context<Self>,
    ) {
        self.open.summarizing = false;
        // A turn that condenses holds the lane, so nothing condenses on its own meanwhile.
        let wanted = self
            .open
            .condensing
            .take()
            .map_or(Wanted::IfDue, |active| active.wanted);
        match outcome {
            Ok(Condensed::Stored { .. }) => {
                if wanted == Wanted::IfDue {
                    self.open.condense_failure = None;
                }
                cx.emit(ChatViewEvent::Condensed);
            }
            Ok(Condensed::NotNeeded | Condensed::Cancelled) => {}
            Err(error) => {
                tracing::warn!(?wanted, error = %error_chain(&error), "chat.condense");
                match wanted {
                    Wanted::Again(node_id) => {
                        self.look_mut(node_id).summary_failure = Some(CondenseFailure::of(&error));
                    }
                    // A prompt the server could not count asked for no summary, so the banner
                    // has nothing to report: the next request counts again, and goes out with
                    // the oldest messages left out meanwhile.
                    Wanted::IfDue if matches!(error, CondenseError::Count(_)) => {}
                    Wanted::IfDue => self.open.condense_failure = Some(CondenseFailure::of(&error)),
                }
            }
        }
        cx.notify();
    }

    /// The task condensing ended without reporting how, which only a panic in it does.
    fn condensing_ended_without_result(&mut self, cx: &mut Context<Self>) {
        if self.open.condensing.take().is_some() {
            self.open.summarizing = false;
            self.open.condense_failure =
                Some(CondenseFailure::plain("Condensing ended without a result."));
            cx.notify();
        }
    }

    /// Why the banner's Retry does nothing now, or `None` while it condenses again.
    pub(super) fn condense_retry_blocked(&self) -> Option<Blocked> {
        self.condense_blocked().or_else(|| {
            self.connection
                .is_none()
                .then(|| Blocked::NotConnected(self.unavailable.clone()))
        })
    }

    /// Condenses again after a failure, from the banner's Retry.
    pub(super) fn retry_condensing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.condense_retry_blocked().is_some() {
            return;
        }
        self.start_condensing(Wanted::IfDue, window, cx);
        if self.open.condensing.is_some() {
            self.open.condense_failure = None;
        }
    }

    /// Shows why condensing failed, from the banner's Details.
    pub(super) fn show_condense_details(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(failure) = &self.open.condense_failure {
            show_report(CONDENSE_FAILED_TITLE, failure.report.clone(), window, cx);
        }
    }
}
