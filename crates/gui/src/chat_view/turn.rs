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

use super::{Answerer, ChatMessage, ChatView, DraftReasoning, DraftSpeaker, Failure};
use crate::app_view::feedback;
use crate::composer_chips::ChainTurn;

const EMPTY_REPLY: &str = "The model returned an empty reply";
const REPLY_REMOVED_BY_RULES: &str = "The prompt receive rules removed the whole reply";

pub(super) const REPLY_NOT_SAVED: &str = "A reply is not saved";

/// Reports that `text` is no longer on screen and not stored, because of `reason`.
pub(super) fn report_lost(
    title: &'static str,
    reason: &str,
    text: &str,
    window: &mut Window,
    cx: &mut App,
) {
    feedback::failure(title, format!("{reason}\n\n{text}"), window, cx);
}

/// Reports what the user loses by `event` of a turn whose session is no longer shown: the reply
/// that arrived, or the message that `ask` posts.
pub(super) fn report_if_lost(ask: &Ask, event: &TurnEvent, window: &mut Window, cx: &mut App) {
    match event {
        TurnEvent::Ended(TurnEnd::StorageFailed { message, reply, .. }) => {
            report_lost(REPLY_NOT_SAVED, message, reply.text(), window, cx);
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
    let files: String = attachments
        .iter()
        .map(|file| format!("\n\nFile: {}", file.basename()))
        .collect();
    let message = format!("{text}{files}");
    report_lost("A message was not sent", reason, &message, window, cx);
}

impl ChatView {
    /// Shows who is about to answer `ask`, with no text yet. Its reply row appears at once when
    /// its writer is known: in a chat with one character, and for a group's reply written again.
    /// Otherwise it appears once the chain has chosen its speaker.
    pub(super) fn show_who_answers(&mut self, ask: &Ask, cx: &mut Context<Self>) {
        let cast = self.answerer() == Answerer::Cast;
        let rewrites = matches!(ask, Ask::RetryReply(_) | Ask::Continue);
        self.draft = (!cast || rewrites).then(String::new);
        if cast {
            self.draft_speaker = self.rewriting_speaker(ask);
            self.show_chain_turn(ChainTurn::Running { speaking: None }, cx);
        }
    }

    /// The member who wrote the group reply that `ask` retries or continues, as its reply row is
    /// headed until the turn announces the speaker. `None` for any other ask, and for a reply
    /// that records no speaker.
    fn rewriting_speaker(&self, ask: &Ask) -> Option<DraftSpeaker> {
        let shown = self.shown.as_ref()?;
        let rewritten = match ask {
            Ask::RetryReply(node_id) => shown
                .messages
                .iter()
                .find(|message| message.node_id == Some(*node_id)),
            Ask::Continue => shown
                .messages
                .last()
                .filter(|message| message.role == Role::Assistant),
            Ask::Send { .. } | Ask::Edit { .. } | Ask::Answer { .. } => None,
        }?;
        let id = rewritten.speaker.clone()?;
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
                if let Some(generation) = self.generation.as_mut() {
                    generation.posted = true;
                }
                cx.notify();
            }
            TurnEvent::Condensing => {
                self.summarizing = true;
                cx.notify();
            }
            TurnEvent::Condensed(outcome) => self.condensed(outcome, cx),
            TurnEvent::SpeakerStarted { speaker, name } => self.speaker_started(speaker, name, cx),
            TurnEvent::PromptSent { activations } => {
                if let Some(shown) = &self.shown {
                    self.active_entries.insert(shown.id.clone(), activations);
                    self.show_active_entries(cx);
                }
            }
            TurnEvent::Received(_) | TurnEvent::ReplyWhole => {}
            TurnEvent::Token(text) => {
                self.draft.get_or_insert_with(String::new).push_str(&text);
                cx.notify();
            }
            TurnEvent::ReasoningToken(text) => {
                self.reasoning.push_str(&text);
                cx.notify();
            }
            TurnEvent::ReasoningFinished { seconds } => {
                self.draft_reasoning = DraftReasoning::Finished { seconds };
                cx.notify();
            }
            TurnEvent::ReplyStored { node_id } => self.reply_stored(node_id, cx),
            TurnEvent::Ended(end) => self.turn_ended(end, window, cx),
        }
    }

    fn speaker_started(&mut self, speaker: CharacterId, name: String, cx: &mut Context<Self>) {
        if let Some(shown) = self.shown.as_mut() {
            shown.authors.add_speaker(speaker.clone(), name.clone());
        }
        // A continued reply streams after its stored text.
        self.draft.get_or_insert_with(String::new);
        self.reasoning.clear();
        self.draft_reasoning = DraftReasoning::Thinking;
        self.draft_reasoning_choice = None;
        self.draft_speaker = Some(DraftSpeaker {
            id: speaker.clone(),
            name,
        });
        self.show_chain_turn(
            ChainTurn::Running {
                speaking: Some(speaker),
            },
            cx,
        );
        cx.notify();
    }

    pub(super) fn show_chain_turn(&self, turn: ChainTurn, cx: &mut Context<Self>) {
        self.chips
            .update(cx, |chips, cx| chips.show_chain_turn(turn, cx));
    }

    /// Shows the reply streaming in as the message stored as `node_id`, as it streamed, until
    /// the turn has ended and the session is shown as stored.
    fn reply_stored(&mut self, node_id: NodeId, cx: &mut Context<Self>) {
        if let Some(generation) = self.generation.as_mut() {
            generation.replies += 1;
        }
        let Some(draft) = self.draft.take() else {
            return;
        };
        let speaker = self.draft_speaker.take().map(|speaker| speaker.id);
        let reasoning_choice = self.draft_reasoning_choice.take();
        if self.answerer() == Answerer::Cast {
            self.show_chain_turn(ChainTurn::Running { speaking: None }, cx);
            if let Some(open) = reasoning_choice {
                self.reasoning_choices.insert(node_id, open);
            }
        }
        let names = self
            .shown
            .as_ref()
            .and_then(|shown| shown.authors.role_names(Role::Assistant, speaker.as_ref()));
        let reply = self
            .display
            .shown_draft(names.as_ref(), &self.reasoning, &draft);
        let thought_seconds = match self.draft_reasoning {
            DraftReasoning::Finished { seconds } => seconds,
            DraftReasoning::Thinking => None,
        };
        self.reasoning.clear();
        self.draft_reasoning = DraftReasoning::Thinking;
        if let Some(shown) = self.shown.as_mut() {
            shown.messages.push(ChatMessage {
                node_id: Some(node_id),
                role: Role::Assistant,
                speaker,
                sent_at: sent_label(&now_iso8601()),
                text: reply.text,
                matched_display_rules: reply.matched_display_rules,
                reasoning: reply.reasoning,
                thought_seconds,
                stored_text: draft,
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
                self.reply_not_saved(&message, reply, cx);
            }
        }
    }

    /// The task running the turn ended without reporting why, which only a panic in it does.
    pub(super) fn ended_without_result(&mut self, cx: &mut Context<Self>) {
        if self.generation.is_some() {
            self.summarizing = false;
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
        self.failure = Some(Failure {
            reason: failure.to_string().into(),
            report: format!("{failure}\n\n{}", failure.details).into(),
            retry: self.retry_of_current(partial),
        });
        self.finish_generation(cx);
    }

    /// Storage failed with `message`. The `reply` that arrived stays on screen, marked unsaved,
    /// with a Save that stores it.
    fn reply_not_saved(&mut self, message: &str, reply: Box<UnsavedReply>, cx: &mut Context<Self>) {
        self.unsaved_reply = Some(reply);
        self.generation_failed(format!("The reply could not be saved: {message}"), cx);
    }

    fn generation_failed(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.failure = Some(Failure::plain(message, self.retry_of_current(None)));
        self.finish_generation(cx);
    }

    /// What asks again for the reply of the generation in progress, for when it fails with what
    /// arrived stored as `partial`.
    fn retry_of_current(&self, partial: Option<NodeId>) -> Option<Ask> {
        self.generation
            .as_ref()
            .map(|generation| generation.request.ask.after_failure(partial))
    }
}
