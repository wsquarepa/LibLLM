//! A group's turn chain in the chat: how a request starts one, and how the view follows its
//! events. Each reply streams under its speaker, stays on screen once stored, and the chain's end
//! settles the generation.

use adamantine_app::chat::turn_chain::{ChainEnd, ChainEvent, ChainStart, UserMessage};
use adamantine_app::message_header::sent_label;
use adamantine_core::character::CharacterId;
use adamantine_core::session::{NodeId, Role, now_iso8601};
use gpui::Context;

use super::{
    Answerer, ChatMessage, ChatView, DraftReasoning, DraftSpeaker, EMPTY_REPLY,
    REPLY_REMOVED_BY_RULES, Request, describe_failure,
};
use crate::composer_chips::ChainTurn;

impl Request {
    /// How the turn chain starts for this request when `answerer` answers it, or `None` for a
    /// request answered by one reply or none.
    pub(super) fn chain_start(&self, answerer: Answerer) -> Option<ChainStart<'_>> {
        match (self, answerer) {
            (Self::Send { text, attachments }, Answerer::Cast) => {
                Some(ChainStart::AfterMessage(UserMessage { text, attachments }))
            }
            (
                Self::EditUser {
                    node_id,
                    text,
                    attachments,
                },
                Answerer::Cast,
            ) => Some(ChainStart::AfterEdit {
                node_id: *node_id,
                message: UserMessage { text, attachments },
            }),
            (Self::Retry | Self::Next, Answerer::Cast) => Some(ChainStart::Rerun),
            (Self::Forced { speaker, message }, Answerer::Cast) => Some(ChainStart::Forced {
                speaker: speaker.clone(),
                message: message.as_ref().map(|message| UserMessage {
                    text: &message.text,
                    attachments: &message.attachments,
                }),
            }),
            _ => None,
        }
    }
}

impl ChatView {
    /// The member who wrote the group reply that `request` retries or continues, as its reply row
    /// is headed until the chain announces the speaker. `None` for any other request, outside a
    /// group, and for a reply that records no speaker.
    pub(super) fn regenerated_speaker(
        &self,
        request: &Request,
        answerer: Answerer,
    ) -> Option<DraftSpeaker> {
        if answerer != Answerer::Cast {
            return None;
        }
        let shown = self.shown.as_ref()?;
        let regenerated = match request {
            Request::RetryReply(node_id) => shown
                .messages
                .iter()
                .find(|message| message.node_id == Some(*node_id)),
            Request::Continue => shown
                .messages
                .last()
                .filter(|message| message.role == Role::Assistant),
            _ => None,
        }?;
        let id = regenerated.speaker.clone()?;
        let name = shown
            .authors
            .author(Role::Assistant, Some(&id))
            .name
            .to_owned();
        Some(DraftSpeaker { id, name })
    }

    /// Follows a group's turn chain: each reply streams under its speaker, is kept on screen
    /// once stored, and the chain's end is reported as a solo reply's would be.
    pub(super) fn apply_chain(&mut self, event: ChainEvent, cx: &mut Context<Self>) {
        match event {
            ChainEvent::SpeakerStarted { speaker, name } => self.speaker_started(speaker, name, cx),
            ChainEvent::Reply(event) => self.apply(event, cx),
            ChainEvent::ReplyFinished { node_id } => self.reply_stored(node_id, cx),
            ChainEvent::Ended(end) => self.chain_ended(end, cx),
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
    /// the chain has ended and the session is shown as stored.
    fn reply_stored(&mut self, node_id: NodeId, cx: &mut Context<Self>) {
        if let Some(generation) = self.generation.as_mut() {
            generation.chain_replies += 1;
        }
        let Some(draft) = self.draft.take() else {
            return;
        };
        let speaker = self.draft_speaker.take().map(|speaker| speaker.id);
        self.show_chain_turn(ChainTurn::Running { speaking: None }, cx);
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
        if let Some(open) = self.draft_reasoning_choice.take() {
            self.reasoning_choices.insert(node_id, open);
        }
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

    fn chain_ended(&mut self, end: ChainEnd, cx: &mut Context<Self>) {
        self.show_chain_turn(ChainTurn::Idle, cx);
        self.ask_who_speaks_after(&end);
        match end {
            ChainEnd::HandedBack
            | ChainEnd::NoMemberEligible
            | ChainEnd::TurnCap
            | ChainEnd::TimeBudgetSpent => self.replies_complete(cx),
            ChainEnd::Stopped { .. } => self.finish_generation(cx),
            ChainEnd::StreamError {
                url,
                status,
                body_excerpt,
            } => self.generation_failed(describe_failure(&url, status, &body_excerpt), cx),
            ChainEnd::EmptyReply => self.generation_failed(EMPTY_REPLY, cx),
            ChainEnd::ReplyRemovedByRules => self.generation_failed(REPLY_REMOVED_BY_RULES, cx),
            ChainEnd::Unreadable { message } => {
                self.generation_failed(format!("The chat could not be read: {message}"), cx);
            }
            ChainEnd::StorageFailed { message, reply } => {
                self.reply_not_saved(&message, reply.map(|reply| *reply), cx);
            }
        }
    }
}
