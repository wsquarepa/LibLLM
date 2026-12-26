//! A turn in the chat: who is shown to answer an ask, and how the view follows the turn's events.
//! Each reply streams in a row of its own, under its speaker in a group, stays on screen once
//! stored, and the turn's end settles the generation.

use adamantine_app::attachments::Attachment;
use adamantine_app::chat::UnsavedReply;
use adamantine_app::chat::failure::{FrontEnd, ReplyFailure};
use adamantine_app::chat::turn::{Ask, TurnEnd, TurnEvent};
use adamantine_app::condensing::Wanted;
use adamantine_app::message_header::sent_label;
use adamantine_core::character::CharacterId;
use adamantine_core::session::{NodeId, Role, now_iso8601};
use adamantine_core::text::error_chain;
use gpui::{App, AsyncWindowContext, Context, SharedString, WeakEntity, Window};
use tokio::sync::mpsc;

use super::{
    Answerer, Asked, ChatMessage, ChatView, ChatViewEvent, Draft, Failure, Progress, Thought,
    TurnState,
};
use crate::app_view::feedback;

const EMPTY_REPLY: &str = "The model returned an empty reply";
const REPLY_REMOVED_BY_RULES: &str = "Your regex rules removed the whole reply";

const REPLY_NOT_SAVED: &str = "A reply is not saved";

/// The title of the report of a message that is in no composer any more.
pub(crate) const MESSAGE_NOT_SENT: &str = "A message was not sent";

/// Reports what the user loses by `event` of a turn whose session is no longer shown: the reply
/// that arrived, or the message that `ask` posts.
pub(super) fn report_if_lost(ask: &Ask, event: &TurnEvent, window: &mut Window, cx: &mut App) {
    match event {
        TurnEvent::Ended(TurnEnd::StorageFailed {
            error,
            request,
            reply,
        }) => {
            let why = error.described(request.as_deref(), FrontEnd::DesktopApp);
            let report = format!("{why}\n\n{}", reply.text());
            feedback::failure_to_go_by(REPLY_NOT_SAVED, report, window, cx);
        }
        TurnEvent::Ended(TurnEnd::Refused(error)) => {
            report_not_sent(ask, &error_chain(error), window, cx);
        }
        _ => {}
    }
}

/// Reports that `ask` was refused for `reason`, with the text and the files of the message it
/// posts, if any, which the composer does not take back.
pub(super) fn report_not_sent(ask: &Ask, reason: &str, window: &mut Window, cx: &mut App) {
    let (Ask::Send {
        text, attachments, ..
    }
    | Ask::Edit {
        text, attachments, ..
    }) = ask
    else {
        return;
    };
    let message = message_report(text, attachments.iter().map(Attachment::basename));
    feedback::failure_to_go_by(
        MESSAGE_NOT_SENT,
        format!("{reason}\n\n{message}"),
        window,
        cx,
    );
}

/// What a report of a lost message says of it: its `text` and the names of its `files`.
pub(super) fn message_report<'a>(text: &str, files: impl Iterator<Item = &'a str>) -> String {
    let mut report = text.to_owned();
    for file in files {
        report.push_str("\n\nFile: ");
        report.push_str(file);
    }
    report
}

impl ChatView {
    /// The reply `ask` gets as it shows before anything of it has arrived: at once when its writer
    /// is known, in a chat with one character and for a group's reply written again, and
    /// otherwise once the chain has chosen its speaker. A continued reply starts with its text.
    pub(super) fn first_draft(&self, ask: &Ask) -> Option<Draft> {
        let messages = self.messages();
        let rewritten = match ask {
            Ask::RetryReply(node_id) => messages
                .iter()
                .find(|message| message.node_id == Some(*node_id)),
            Ask::Continue => messages
                .last()
                .filter(|message| message.role == Role::Assistant),
            Ask::Send { .. } | Ask::Edit { .. } | Ask::Answer { .. } => {
                return (self.answerer() == Answerer::Solo).then(Draft::default);
            }
        };
        let continued = rewritten.filter(|_| *ask == Ask::Continue);
        Some(Draft {
            speaker: rewritten
                .filter(|_| self.answerer() == Answerer::Cast)
                .and_then(|reply| reply.speaker.clone()),
            text: continued.map_or_else(String::new, |reply| reply.stored_text.clone()),
            ..Draft::default()
        })
    }

    /// Applies the events of condensing until there are no more, or the view is gone.
    pub(super) async fn follow(
        this: &WeakEntity<Self>,
        events: &mut mpsc::Receiver<TurnEvent>,
        cx: &mut AsyncWindowContext,
    ) {
        while let Some(event) = events.recv().await {
            let applied = this.update_in(cx, |view, window, cx| view.apply(event, window, cx));
            if applied.is_err() {
                return;
            }
        }
    }

    pub(super) fn apply(&mut self, event: TurnEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            TurnEvent::Posted => {
                if let Some(running) = self.open.turn.running_mut() {
                    running.posted = true;
                }
                cx.emit(ChatViewEvent::Stored);
                cx.notify();
            }
            TurnEvent::Condensing => {
                self.open.summarizing = true;
                cx.notify();
            }
            TurnEvent::Condensed(outcome) => self.condensed(outcome, cx),
            TurnEvent::SpeakerStarted { speaker, name } => self.speaker_started(speaker, name, cx),
            TurnEvent::PromptSent { activations } => {
                if let Some(shown) = &self.open.session {
                    self.active_entries.insert(shown.id.clone(), activations);
                    self.show_active_entries(cx);
                }
            }
            TurnEvent::Received(_) | TurnEvent::ReplyWhole => {}
            TurnEvent::Token(text) => {
                if let Some(draft) = self.open.turn.streaming_draft() {
                    draft.text.push_str(&text);
                }
                cx.notify();
            }
            TurnEvent::ReasoningToken(text) => {
                if let Some(draft) = self.open.turn.streaming_draft() {
                    draft.reasoning.push_str(&text);
                }
                cx.notify();
            }
            TurnEvent::ReasoningFinished { seconds } => {
                if let Some(draft) = self.open.turn.streaming_draft() {
                    draft.thought = Thought::Finished(seconds);
                }
                cx.notify();
            }
            TurnEvent::ReplyStored { node_id } => self.reply_stored(node_id, cx),
            TurnEvent::Ended(end) => self.turn_ended(end, window, cx),
        }
    }

    fn speaker_started(&mut self, speaker: CharacterId, name: String, cx: &mut Context<Self>) {
        if let Some(shown) = self.open.session.as_mut() {
            shown.authors.add_speaker(speaker.clone(), name);
        }
        self.restart_speaker_clock(cx);
        if let Some(draft) = self.open.turn.streaming_draft() {
            // A continued reply streams after its stored text.
            *draft = Draft {
                speaker: Some(speaker),
                text: std::mem::take(&mut draft.text),
                ..Draft::default()
            };
        }
        cx.notify();
    }

    /// In a group, counts the line over the composer from now: each speaker, and the choosing of
    /// the next one, has its own wait.
    fn restart_speaker_clock(&mut self, cx: &App) {
        if self.answerer() == Answerer::Cast
            && let Some(running) = self.open.turn.running_mut()
        {
            running.started_at = cx.background_executor().now();
        }
    }

    /// The member the reply on screen is by, in a group.
    pub(super) fn draft_speaker(&self) -> Option<&CharacterId> {
        self.open.turn.draft()?.speaker.as_ref()
    }

    /// Shows the reply streaming in as the message stored as `node_id`, as it streamed, until
    /// the turn has ended and the session is shown as stored.
    fn reply_stored(&mut self, node_id: NodeId, cx: &mut Context<Self>) {
        let Some(running) = self.open.turn.running_mut() else {
            return;
        };
        running.replies += 1;
        let Some(draft) = running.draft.take() else {
            return;
        };
        self.restart_speaker_clock(cx);
        self.look_mut(node_id).reasoning_open = draft.reasoning_open;
        let reply = draft.show(self.open.session.as_ref(), &self.display);
        let thought_seconds = match draft.thought {
            Thought::Finished(seconds) => seconds,
            Thought::Thinking => None,
        };
        if let Some(shown) = self.open.session.as_mut() {
            shown.messages.push(ChatMessage {
                node_id: Some(node_id),
                role: Role::Assistant,
                speaker: draft.speaker,
                sent_at: sent_label(&now_iso8601()),
                text: reply.text,
                matched_display_rules: reply.matched_display_rules,
                reasoning: reply.reasoning,
                thought_seconds,
                stored_text: draft.text,
                sibling_index: 0,
                sibling_count: 1,
                attachments: Vec::new(),
            });
        }
        cx.emit(ChatViewEvent::Stored);
        cx.notify();
    }

    fn turn_ended(&mut self, end: TurnEnd, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_who_speaks_after(&end);
        if let TurnEnd::Stopped { node_id } | TurnEnd::Failed { node_id, .. } = &end
            && let (Some(node_id), Some(draft)) = (*node_id, self.open.turn.draft())
        {
            let reasoning_open = draft.reasoning_open;
            self.look_mut(node_id).reasoning_open = reasoning_open;
        }
        match end {
            TurnEnd::HandedBack
            | TurnEnd::NoMemberEligible
            | TurnEnd::TurnCap
            | TurnEnd::TimeBudgetSpent => {
                self.finish_generation(cx);
                self.start_condensing(Wanted::IfDue, window, cx);
            }
            TurnEnd::Stopped { node_id } => {
                self.ask_again(node_id);
                self.finish_generation(cx);
            }
            TurnEnd::Failed { failure, node_id } => self.reply_failed(&failure, node_id, cx),
            TurnEnd::EmptyReply => self.generation_failed(EMPTY_REPLY, cx),
            TurnEnd::ReplyRemovedByRules => self.generation_failed(REPLY_REMOVED_BY_RULES, cx),
            TurnEnd::Refused(error) => self.request_refused(error_chain(&error), window, cx),
            TurnEnd::Unreadable(error) => {
                let message = format!("The session could not be read: {}", error_chain(&error));
                self.generation_failed(message, cx);
            }
            TurnEnd::StorageFailed {
                error,
                request,
                reply,
            } => {
                let why = error.described(request.as_deref(), FrontEnd::DesktopApp);
                self.reply_not_saved(&why, reply, cx);
            }
        }
    }

    /// The task running the turn ended without reporting why, which only a panic in it does.
    pub(super) fn ended_without_result(&mut self, cx: &mut Context<Self>) {
        if self.is_generating() {
            self.open.summarizing = false;
            self.generation_failed("The reply ended without a result.", cx);
        }
    }

    /// The reply's request failed, with what arrived of the reply stored as `partial`.
    fn reply_failed(
        &mut self,
        failure: &ReplyFailure,
        partial: Option<NodeId>,
        cx: &mut Context<Self>,
    ) {
        self.open.failure = Some(Failure {
            reason: failure.words(FrontEnd::DesktopApp).into(),
            report: whole_report(failure).into(),
            retry: self.ask_again(partial),
            set_right_in_connection_settings: failure.is_set_right_in_connection_settings(),
        });
        self.finish_generation(cx);
    }

    /// Storage failed with `message`. The `reply` that arrived stays on screen, marked unsaved,
    /// with a Save under the reason that stores it, until a request that waits for the reload takes its place.
    fn reply_not_saved(&mut self, message: &str, reply: Box<UnsavedReply>, cx: &mut Context<Self>) {
        let message = format!("The reply could not be saved: {message}");
        // Nothing is stored, so a wait for the last reply becomes one for this. No new reply is
        // offered for it while it is on screen: see the failure line's Save.
        self.ask_again(None);
        self.open.failure = Some(Failure::plain(message, None));
        let Some(running) = self.open.turn.running_mut() else {
            return;
        };
        self.open.turn = TurnState::Unsaved {
            draft: running.draft.take().unwrap_or_default(),
            reply,
            progress: Progress::NotSaving,
            next: running.next.take(),
        };
        cx.emit(ChatViewEvent::Settled);
        cx.notify();
    }

    /// Reports with its text the reply on screen that is not stored, if any, whose place something
    /// else takes.
    pub(super) fn report_unsaved_reply(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(reply) = self.open.turn.unsaved_reply() {
            let report = format!(
                "The session went on before it was saved.\n\n{}",
                reply.text()
            );
            feedback::failure_to_go_by(REPLY_NOT_SAVED, report, window, cx);
        }
    }

    fn generation_failed(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.open.failure = Some(Failure::plain(message, self.ask_again(None)));
        self.finish_generation(cx);
    }

    /// What asks again for the reply of the generation in progress, which ended before it was whole,
    /// with what arrived stored as `partial`. With nothing stored, a wait for the last reply becomes
    /// a wait for this: the last one stored is another.
    fn ask_again(&mut self, partial: Option<NodeId>) -> Option<Ask> {
        let running = self.open.turn.running_mut()?;
        let again = running.request.ask.after_failure(partial);
        if partial.is_none()
            && let Some(next @ Asked::LastReply) = &mut running.next
        {
            *next = again.clone().into();
        }
        Some(again)
    }
}

/// All there is to say of a request that failed, for Details.
pub(super) fn whole_report(failure: &ReplyFailure) -> String {
    format!(
        "{}\n\n{}",
        failure.described(FrontEnd::DesktopApp),
        failure.details
    )
}
