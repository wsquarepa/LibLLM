//! Condensing the open session's branch: in the background once a reply has finished, or first
//! when a request that asks for a reply finds it due. Condensing and requests never run side by
//! side: a request made meanwhile waits for it, and none starts while a request runs. Stop or
//! Escape while a request waits cancels it, and the request then goes out with the oldest
//! messages left out instead (ADR-0031).

use adamantine_app::attachments::Attachment;
use adamantine_app::chat::turn::Ask;
use adamantine_app::chat::{StopHandle, sent_messages};
use adamantine_app::condensing::{self, CondenseError, Condensed};
use adamantine_core::session::{Message, NodeId, Role};
use adamantine_core::text::error_chain;
use adamantine_protocol::error::user_text;
use gpui::{Context, Task, Window};
use tokio::sync::{oneshot, watch};

use super::{ChatView, ChatViewEvent, Request};
use crate::app_view::feedback::show_report;
use crate::tokio_bridge;

/// The title of the docked banner, and of its report, about a condensing that failed.
pub(super) const CONDENSE_FAILED_TITLE: &str = "Couldn't condense the conversation";

/// What condensing is asked for.
pub(super) enum CondensingRequest {
    /// Condensing the branch a request is answered from, if it is due, as [`condensing::plan`]
    /// reads it from `replaced` and `sent`.
    Automatic {
        replaced: Option<NodeId>,
        sent: Vec<Message>,
    },
    /// The same, for the edit of user message `node_id` (see [`condensing::plan_edit`]).
    Edit {
        node_id: NodeId,
        text: String,
        attachments: Vec<Attachment>,
    },
    Regenerate(NodeId),
}

impl CondensingRequest {
    /// What condensing before `ask` reads: the branch the reply is asked from and what the ask
    /// stores after it.
    pub(super) fn before(ask: &Ask) -> Self {
        let (replaced, sent) = match ask {
            Ask::Send {
                text, attachments, ..
            } => (None, sent_messages(text, attachments)),
            Ask::Edit {
                node_id,
                text,
                attachments,
            } => {
                return Self::Edit {
                    node_id: *node_id,
                    text: text.clone(),
                    attachments: attachments.clone(),
                };
            }
            Ask::Answer { .. } | Ask::Continue => (None, Vec::new()),
            Ask::RetryReply(node_id) => (Some(*node_id), Vec::new()),
        };
        Self::Automatic { replaced, sent }
    }
}

/// Condensing under way. Dropping it, as showing another session does, cancels it, and its end
/// releases the requests waiting on it.
pub(super) struct ActiveCondensing {
    stop: StopHandle,
    /// The Summary whose text this run asks for again, which keeps its place; `None` when the
    /// run condenses the branch into a new Summary.
    regenerating: Option<NodeId>,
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

    /// Condenses the branch the shown session's next request is answered from if it is due, as
    /// [`condensing::plan`] reads it from `replaced` and `sent`. Nothing starts while
    /// condensing already runs, or while a request runs, since both may store a message.
    pub(super) fn start_condensing(
        &mut self,
        replaced: Option<NodeId>,
        sent: Vec<Message>,
        cx: &mut Context<Self>,
    ) {
        self.start_condensing_request(CondensingRequest::Automatic { replaced, sent }, cx);
    }

    pub(super) fn regenerate_summary(&mut self, node_id: NodeId, cx: &mut Context<Self>) {
        self.start_condensing_request(CondensingRequest::Regenerate(node_id), cx);
    }

    pub(super) fn is_regenerating_summary(&self, node_id: NodeId) -> bool {
        self.condensing
            .as_ref()
            .is_some_and(|active| active.regenerating == Some(node_id))
    }

    /// Runs `request` unless condensing or a request already runs.
    pub(super) fn start_condensing_request(
        &mut self,
        request: CondensingRequest,
        cx: &mut Context<Self>,
    ) {
        if self.can_condense() {
            self.run_condensing(request, cx);
        }
    }

    /// Runs `request`, for a caller that knows nothing else stores messages meanwhile.
    fn run_condensing(&mut self, request: CondensingRequest, cx: &mut Context<Self>) {
        let (Some(shown), Some(connection)) = (&self.shown, self.connection.clone()) else {
            return;
        };
        let session_id = shown.id.clone();
        let regenerating = match request {
            CondensingRequest::Automatic { .. } | CondensingRequest::Edit { .. } => None,
            CondensingRequest::Regenerate(node_id) => {
                self.summary_failures.remove(&node_id);
                Some(node_id)
            }
        };
        let last_write = self.last_write.clone();
        let stop = StopHandle::default();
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
            let plan = match request {
                CondensingRequest::Automatic { replaced, sent } => {
                    condensing::plan(&ctx, &session_id, replaced, sent, None).await?
                }
                CondensingRequest::Edit {
                    node_id,
                    text,
                    attachments,
                } => condensing::plan_edit(&ctx, &session_id, node_id, text, attachments).await?,
                CondensingRequest::Regenerate(summary) => {
                    Some(condensing::plan_regeneration(&ctx, &session_id, summary).await?)
                }
            };
            let outcome = match plan {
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
            regenerating,
            summarizing: false,
            released: watch::channel(()).0,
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

    fn condensing_finished(&mut self, outcome: anyhow::Result<Condensed>, cx: &mut Context<Self>) {
        let regenerating = self
            .condensing
            .take()
            .and_then(|active| active.regenerating);
        // A Stop from here on stops the waiting request itself, since there is no condensing
        // left to cancel.
        if let Some(generation) = self.generation.as_mut() {
            generation.awaits_condensing = false;
        }
        match outcome {
            Ok(Condensed::Stored { .. }) => {
                if regenerating.is_none() {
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
                tracing::warn!(summary = ?regenerating, error = %error_chain(error), "chat.condense");
                if let Some(node_id) = regenerating {
                    self.summary_failures.insert(
                        node_id,
                        format!("Couldn't regenerate the summary. {}", user_text(error)).into(),
                    );
                } else if uncounted {
                    // A prompt the server could not count asked for no summary, so the banner
                    // has nothing to report: the next request counts again, and goes out with
                    // the oldest messages left out meanwhile.
                } else {
                    self.condense_failure = Some(user_text(error).into());
                }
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

    /// Starts the condensing the waiting request asks for now that the one it waited for has
    /// ended, and returns what resolves once that ends, or `None` when none started.
    pub(super) fn condense_after_wait(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<watch::Receiver<()>> {
        let target = self.generation.as_mut()?.condense_after_wait.take()?;
        // The waiting request is the one that stores next, so only condensing could be running.
        if self.condensing.is_none() {
            self.run_condensing(target, cx);
        }
        let released = self.condensing_released();
        if let Some(generation) = self.generation.as_mut() {
            generation.awaits_condensing = released.is_some();
        }
        released
    }

    /// Cancels the condensing under way, if any.
    pub(super) fn cancel_condensing(&self) {
        if let Some(condensing) = &self.condensing {
            condensing.stop.stop();
        }
    }

    /// Whether a request waits while the summary is asked for, which the line over the composer
    /// then says.
    pub(super) fn waits_for_summary(&self) -> bool {
        self.generation
            .as_ref()
            .is_some_and(|generation| generation.awaits_condensing)
            && self
                .condensing
                .as_ref()
                .is_some_and(|condensing| condensing.summarizing)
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
        self.start_condensing(None, Vec::new(), cx);
        cx.notify();
    }

    /// Shows why condensing failed, from the banner's Details.
    pub(super) fn show_condense_details(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(report) = self.condense_failure.clone() {
            show_report(CONDENSE_FAILED_TITLE, report, window, cx);
        }
    }
}
