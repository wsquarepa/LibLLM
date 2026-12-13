//! A turn in the chat: who is shown to answer an ask, and how the view follows the turn's events.
//! Each reply streams in a row of its own, under its speaker in a group, stays on screen once
//! stored, and the turn's end settles the generation.

use adamantine_app::chat::UnsavedReply;
use adamantine_app::chat::failure::ReplyFailure;
use adamantine_app::chat::turn::{Ask, TurnEnd, TurnEvent};
use adamantine_app::condensing::Wanted;
use adamantine_app::message_header::sent_label;
use adamantine_core::character::CharacterId;
use adamantine_core::session::{NodeId, Role, now_iso8601};
use adamantine_core::text::error_chain;
use gpui::{App, AsyncWindowContext, Context, SharedString, WeakEntity, Window};
use tokio::sync::mpsc;

use super::{
    Answerer, ChatMessage, ChatView, ChatViewEvent, Draft, DraftSpeaker, Failure, Progress,
    Thought, TurnState,
};
use crate::app_view::feedback;
use crate::composer_chips::ChainTurn;

const EMPTY_REPLY: &str = "The model returned an empty reply";
const REPLY_REMOVED_BY_RULES: &str = "The prompt receive rules removed the whole reply";

const REPLY_NOT_SAVED: &str = "A reply is not saved";

/// Reports what the user loses by `event` of a turn whose session is no longer shown: the reply
/// that arrived, or the message that `ask` posts.
pub(super) fn report_if_lost(ask: &Ask, event: &TurnEvent, window: &mut Window, cx: &mut App) {
    match event {
        TurnEvent::Ended(TurnEnd::StorageFailed { message, reply, .. }) => {
            let report = format!("{message}\n\n{}", reply.text());
            feedback::failure(REPLY_NOT_SAVED, report, window, cx);
        }
        TurnEvent::Ended(TurnEnd::Refused(error)) => {
            report_not_sent(ask, &error_chain(error), window, cx);
        }
        _ => {}
    }
}

/// Reports `reply`, which is not stored, as something else takes its place on screen.
fn report_went_on(reply: &UnsavedReply, window: &mut Window, cx: &mut App) {
    let report = format!("The chat went on before it was saved.\n\n{}", reply.text());
    feedback::failure(REPLY_NOT_SAVED, report, window, cx);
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
    let mut report = format!("{reason}\n\n{text}");
    for file in attachments {
        report.push_str("\n\nFile: ");
        report.push_str(file.basename());
    }
    feedback::failure("A message was not sent", report, window, cx);
}

impl ChatView {
    /// The reply `ask` gets as it shows before anything of it has arrived: at once when its writer
    /// is known, in a chat with one character and for a group's reply written again, and
    /// otherwise once the chain has chosen its speaker. A continued reply starts with its text.
    pub(super) fn first_draft(&self, ask: &Ask) -> Option<Draft> {
        let messages = self.messages();
        let (rewritten, text) = match ask {
            Ask::RetryReply(node_id) => {
                let reply = messages
                    .iter()
                    .find(|message| message.node_id == Some(*node_id));
                (reply, String::new())
            }
            Ask::Continue => {
                let reply = messages
                    .last()
                    .filter(|message| message.role == Role::Assistant);
                let text = reply.map(|reply| reply.stored_text.clone());
                (reply, text.unwrap_or_default())
            }
            Ask::Send { .. } | Ask::Edit { .. } | Ask::Answer { .. } => {
                return (self.answerer() == Answerer::Solo).then(Draft::default);
            }
        };
        Some(Draft {
            speaker: rewritten.and_then(|reply| self.speaker_of(reply)),
            text,
            ..Draft::default()
        })
    }

    /// The member who wrote `reply`, in a group. `None` for a reply that records no speaker.
    fn speaker_of(&self, reply: &ChatMessage) -> Option<DraftSpeaker> {
        let shown = self.open.session.as_ref()?;
        shown.speaker_mode?;
        let id = reply.speaker.clone()?;
        let name = shown
            .authors
            .author(Role::Assistant, Some(&id))
            .name
            .to_owned();
        Some(DraftSpeaker { id, name })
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
                    draft.thought = Thought::Finished { seconds };
                }
                cx.notify();
            }
            TurnEvent::ReplyStored { node_id } => self.reply_stored(node_id, cx),
            TurnEvent::Ended(end) => self.turn_ended(end, window, cx),
        }
    }

    fn speaker_started(&mut self, speaker: CharacterId, name: String, cx: &mut Context<Self>) {
        if let Some(shown) = self.open.session.as_mut() {
            shown.authors.add_speaker(speaker.clone(), name.clone());
        }
        if let Some(draft) = self.open.turn.streaming_draft() {
            // A continued reply streams after its stored text.
            *draft = Draft {
                speaker: Some(DraftSpeaker { id: speaker, name }),
                text: std::mem::take(&mut draft.text),
                ..Draft::default()
            };
        }
        cx.notify();
    }

    /// The member the reply on screen is by, in a group.
    pub(super) fn draft_speaker(&self) -> Option<&DraftSpeaker> {
        self.open.turn.draft()?.speaker.as_ref()
    }

    /// Gives the Cast menu where the group's turn chain is.
    pub(super) fn show_chain_turn(&self, cx: &mut Context<Self>) {
        let turn = match self.open.turn.running() {
            Some(_) if self.answerer() == Answerer::Cast => ChainTurn::Running {
                speaking: self.draft_speaker().map(|speaker| speaker.id.clone()),
            },
            _ => ChainTurn::Idle,
        };
        self.chips
            .update(cx, |chips, cx| chips.show_chain_turn(turn, cx));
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
        if self.answerer() == Answerer::Cast && draft.reasoning_open.is_some() {
            self.look_mut(node_id).reasoning_open = draft.reasoning_open;
        }
        let reply = draft.show(self.open.session.as_ref(), &self.display);
        let thought_seconds = match draft.thought {
            Thought::Finished { seconds } => seconds,
            Thought::Thinking => None,
        };
        if let Some(shown) = self.open.session.as_mut() {
            shown.messages.push(ChatMessage {
                node_id: Some(node_id),
                role: Role::Assistant,
                speaker: draft.speaker.map(|speaker| speaker.id),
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
        cx.notify();
    }

    fn turn_ended(&mut self, end: TurnEnd, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_who_speaks_after(&end);
        match end {
            TurnEnd::HandedBack
            | TurnEnd::NoMemberEligible
            | TurnEnd::TurnCap
            | TurnEnd::TimeBudgetSpent => {
                self.finish_generation(cx);
                self.start_condensing(Wanted::IfDue, window, cx);
            }
            TurnEnd::Stopped { .. } => self.finish_generation(cx),
            TurnEnd::Failed { failure, node_id } => self.reply_failed(&failure, node_id, cx),
            TurnEnd::EmptyReply => self.generation_failed(EMPTY_REPLY, cx),
            TurnEnd::ReplyRemovedByRules => self.generation_failed(REPLY_REMOVED_BY_RULES, cx),
            TurnEnd::Refused(error) => self.request_refused(error_chain(&error), window, cx),
            TurnEnd::Unreadable(error) => {
                let message = format!("The chat could not be read: {}", error_chain(&error));
                self.generation_failed(message, cx);
            }
            TurnEnd::StorageFailed { message, reply, .. } => {
                self.reply_not_saved(&message, reply, window, cx);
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
            reason: failure.to_string().into(),
            report: format!("{failure}\n\n{}", failure.details).into(),
            retry: self.retry_of_current(partial),
        });
        self.finish_generation(cx);
    }

    /// Storage failed with `message`. The `reply` that arrived stays on screen, marked unsaved,
    /// with a Save that stores it, unless a request waits to take its place: then it is reported.
    fn reply_not_saved(
        &mut self,
        message: &str,
        reply: Box<UnsavedReply>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let message = format!("The reply could not be saved: {message}");
        self.open.failure = Some(Failure::plain(message, self.retry_of_current(None)));
        let Some(running) = self.open.turn.running_mut() else {
            return;
        };
        let (draft, next) = (running.draft.take(), running.next.take());
        self.open.turn = if next.is_some() {
            report_went_on(&reply, window, cx);
            TurnState::Reloading { draft, next }
        } else {
            TurnState::Unsaved {
                draft: draft.unwrap_or_default(),
                reply,
                progress: Progress::NotSaving,
            }
        };
        cx.emit(ChatViewEvent::Settled);
        cx.notify();
    }

    /// Reports with its text the reply on screen that is not stored, if any, whose place something
    /// else takes.
    pub(super) fn report_unsaved_reply(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(reply) = self.open.turn.unsaved_reply() {
            report_went_on(reply, window, cx);
        }
    }

    fn generation_failed(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.open.failure = Some(Failure::plain(message, self.retry_of_current(None)));
        self.finish_generation(cx);
    }

    /// What asks again for the reply of the generation in progress, for when it fails with what
    /// arrived stored as `partial`.
    fn retry_of_current(&self, partial: Option<NodeId>) -> Option<Ask> {
        self.open
            .turn
            .running()
            .map(|running| running.request.ask.after_failure(partial))
    }
}
