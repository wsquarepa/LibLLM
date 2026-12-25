//! Turns (ADR-0019): everything that asks the model for replies, in a chat with one character and
//! in a group.
//!
//! A [`Turn`] says what is asked. [`read_prompt`] reads the prompt it would send first, to count
//! or show it, and [`run_turn`] stores what it posts, condenses the older part of the branch when
//! that is due (ADR-0031), then streams and stores the replies, reported as [`TurnEvent`]s whose
//! last is [`TurnEvent::Ended`]. All of them apply the [`Ask`] to the stored session with the same
//! code, so the prompt that is counted is the one that is sent.
//!
//! In a group an ask that names no member runs a turn chain: members reply one at a time, each
//! chosen by the session's speaker mode, until the chain ends for a reason it reports. The cast,
//! mode and action values are read again before every speaker is chosen, so a change to the group
//! made while a reply streams applies from the next choice. Every other ask is a chain of one
//! reply.

use std::sync::Arc;

use adamantine_core::character::CharacterId;
use adamantine_core::group_chat::{
    ActionValueChange, ActionValueSnapshot, ChatMode, DEFAULT_TURN_TIME_BUDGET, Round,
    speaker_candidates,
};
use adamantine_core::preset::ReasoningPreset;
use adamantine_core::sampling::SamplingParams;
use adamantine_core::session::{Message, NodeId, Role, Session};
use adamantine_storage::db::{Database, Under};
use futures_util::TryStreamExt as _;
use tokio::sync::{OwnedMutexGuard, mpsc};

use crate::attachments::Attachment;
use crate::branches::{self, UserEdit};
use crate::characters::deleted_cast;
use crate::chat::failure::ReplyFailure;
use crate::chat::{
    ChatContext, ChatError, GroupReply, NextPrompt, Outcome, ReplyStorage, ReplyStream,
    ReplyTarget, SessionLane, StopHandle, StoreError, TurnOverrides, UnsavedReply,
    load_turn_prompt, sent_messages,
};
use crate::condensing::{self, CondenseError, Condensed};
use crate::prompt::{Activation, TurnPrompt};
use crate::sampling_presets;

const EVENT_BUFFER: usize = 64;

/// What the user asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    /// Post a file snapshot of each of `attachments`, then `text`, at the end of the branch, and
    /// answer it: by `speaker` alone (a forced turn) when one is named, and otherwise by whoever
    /// the chat has reply.
    Send {
        text: String,
        attachments: Vec<Attachment>,
        speaker: Option<CharacterId>,
    },
    /// Post a new version of user message `node_id` and answer it. With the attachments the
    /// message has, by name and stored text in order, it is a sibling of the message; with others
    /// it is a sibling of the message's first file snapshot, below a fresh snapshot of each.
    Edit {
        node_id: NodeId,
        text: String,
        attachments: Vec<Attachment>,
    },
    /// Post nothing and answer the branch as it is: by `speaker` alone when one is named, and
    /// otherwise as a new round of the group's chain, or as the reply to the user message that
    /// ends a one-character chat.
    Answer { speaker: Option<CharacterId> },
    /// Write another version of this reply, as a sibling of it. The prompt is the branch down to
    /// the message it answers, wherever the session's head is.
    RetryReply(NodeId),
    /// Add to the reply that ends the branch, stored with what arrives as a sibling of it.
    Continue,
}

impl Ask {
    /// What to ask to try again after this failed with its message posted: another version of
    /// the `partial` reply when one was stored, and an answer to the posted message when not.
    pub fn after_failure(&self, partial: Option<NodeId>) -> Self {
        match (self, partial) {
            (Self::Continue, _) => Self::Continue,
            (_, Some(node_id)) => Self::RetryReply(node_id),
            (Self::RetryReply(node_id), None) => Self::RetryReply(*node_id),
            (Self::Send { speaker, .. } | Self::Answer { speaker }, None) => Self::Answer {
                speaker: speaker.clone(),
            },
            (Self::Edit { .. }, None) => Self::Answer { speaker: None },
        }
    }
}

/// An [`Ask`] of a session.
#[derive(Clone, Debug, PartialEq)]
pub struct Turn {
    pub session_id: String,
    pub ask: Ask,
    /// Applied to the prompt of every reply of the turn.
    pub overrides: TurnOverrides,
    pub storing: Storing,
}

impl Turn {
    /// The id the session is stored under, or `None` while it is the new one the turn starts.
    pub(crate) fn stored_session(&self) -> Option<&str> {
        match self.storing {
            Storing::WithReply {
                new_session: Some(_),
            } => None,
            Storing::MessageFirst | Storing::WithReply { new_session: None } => {
                Some(&self.session_id)
            }
        }
    }
}

/// When a turn stores what it posts.
#[derive(Clone, Debug, PartialEq)]
pub enum Storing {
    /// Before anything else happens, so that nothing that happens to the turn later loses it. What
    /// arrived of a reply is stored too, however it ended.
    MessageFirst,
    /// Together with the reply, once that is whole and the receiver has handled every event before
    /// [`TurnEvent::ReplyWhole`]. A turn that ends in any other way stores nothing but a Summary.
    /// Not for a turn chain, whose replies are stored one by one.
    WithReply {
        /// The session the turn starts, stored with them. `None` when it is stored already.
        new_session: Option<Box<Session>>,
    },
}

/// What a turn reports, in order.
#[derive(Debug)]
pub enum TurnEvent {
    /// The turn is no longer refused. With [`Storing::MessageFirst`], what the ask posts is stored.
    /// Comes first.
    Posted,
    /// The older part of the branch is being condensed, and the Summary is asked for. With
    /// [`Storing::MessageFirst`], what the turn posts is stored already.
    Condensing,
    /// That ended, with the Summary stored or not; or condensing failed before one was asked for.
    /// A turn goes on either way, and condensing on its own is over.
    Condensed(Result<Condensed, CondenseError>),
    /// Group member `speaker`, named `name`, is about to reply. Never reported for a reply that
    /// records no speaker.
    SpeakerStarted { speaker: CharacterId, name: String },
    /// The server accepted the prompt, fitted to the context: `activations` are its Active
    /// entries, in injection order. Comes once per reply, before its first fragment, and never
    /// for a request the server did not accept.
    PromptSent { activations: Vec<Activation> },
    /// A fragment of what the server sent, as it was sent. What it adds to the thinking and to the
    /// reply follows.
    Received(String),
    /// A fragment of the reply.
    Token(String),
    /// A fragment of the model's thinking, split from the reply by the reasoning preset.
    ReasoningToken(String),
    /// The closing marker arrived. Subsecond thinking has no recorded duration.
    ReasoningFinished { seconds: Option<u32> },
    /// The request for a reply that is stored with its message ([`Storing::WithReply`]) completed.
    /// Taking this event stores both, so a receiver takes it only once it is done with the events
    /// before it. One that dropped the events by then stores nothing.
    ReplyWhole,
    /// The reply is complete and stored as this node.
    ReplyStored { node_id: NodeId },
    /// The turn is over, for this reason. Always the last event.
    Ended(TurnEnd),
}

/// Why a turn ended.
#[derive(Debug)]
pub enum TurnEnd {
    /// The turn is the user's again: after the one reply of a chain of one; and in a chain,
    /// Directed always hands it back, Round robin and Weighted random after one reply, and
    /// Action value once every member has spoken this round or is muted.
    HandedBack,
    /// The chain could not produce any reply, because no member is eligible to be chosen: each
    /// has spoken this round or is muted.
    NoMemberEligible,
    /// The chain reached `[group_chat] max_consecutive_turns` replies.
    TurnCap,
    /// In Action value mode, the next turn would take longer than the time left of the
    /// message's budget.
    TimeBudgetSpent,
    /// The turn was stopped. The reply that was streaming is stored as this node, or `None` when
    /// none was, nothing of it had arrived, or the turn stores only a whole reply.
    Stopped { node_id: Option<NodeId> },
    /// The reply's request did not complete. The partial reply is stored as this node, as it is
    /// when the turn is stopped, or `None` when nothing had arrived yet or the turn stores only a
    /// whole reply.
    Failed {
        failure: ReplyFailure,
        node_id: Option<NodeId>,
    },
    /// The request completed without reply text; nothing of the reply is stored.
    EmptyReply,
    /// The request completed with reply text, and the rules for replies before saving removed all
    /// of it; nothing of the reply is stored.
    ReplyRemovedByRules,
    /// What was asked cannot be done, or could not be read or posted. Nothing is stored or sent.
    Refused(ChatError),
    /// What was asked can be done, and then the session could not be read to choose the next speaker
    /// of the chain, or to have the one asked for reply. What the turn stored before stays stored.
    Unreadable(ChatError),
    /// The reply could not be stored, because of `error`. What had streamed so far is not saved,
    /// and `reply` can store it later (see [`super::store_unsaved_reply`]). `request` says why
    /// the request failed, when it did too.
    StorageFailed {
        error: StoreError,
        request: Option<Box<ReplyFailure>>,
        reply: Box<UnsavedReply>,
    },
}

/// Reads the prompt of the first reply to `turn`, as [`run_turn`] would send it now, not yet
/// counted. In a chain, whose speaker is chosen only when it runs, that is the prompt of the
/// member most likely to be chosen. Blank text, which cannot be posted, adds no message, so a
/// blank draft leaves the branch as the whole history. Nothing is stored.
///
/// This blocks on the database, so call it off the UI thread. Errors with
/// [`ChatError::SessionNotFound`] for an unknown session, [`ChatError::NodeNotFound`],
/// [`ChatError::NotEditable`], [`ChatError::NotRetryable`] or [`ChatError::NothingToContinue`]
/// for an ask that does not fit the message it names, [`ChatError::UnreadableSnapshot`] for the
/// retry of a group reply whose action values cannot be decoded, and [`ChatError::Storage`] when
/// the database, or a card, persona or world book the prompt names, cannot be read.
pub fn read_prompt(ctx: &ChatContext, turn: &Turn) -> Result<NextPrompt, ChatError> {
    let (db, session) = open_turn(ctx, turn)?;
    let prompt = asked(session, &turn.ask)?.prompt(ctx, &db, turn)?;
    Ok(NextPrompt::new(ctx, prompt))
}

/// The session of `turn` as the turn sees it: the stored one or the one it starts, with the
/// persona and scenario the turn gives it.
pub(crate) fn open_turn(ctx: &ChatContext, turn: &Turn) -> Result<(Database, Session), ChatError> {
    let db = Database::open_current(&ctx.database_path, ctx.database_key.as_ref())?;
    let mut session = match &turn.storing {
        Storing::WithReply {
            new_session: Some(session),
        } => (**session).clone(),
        Storing::MessageFirst | Storing::WithReply { new_session: None } => {
            db.load_session(&turn.session_id)?
        }
    };
    turn.overrides.apply(&mut session);
    Ok((db, session))
}

/// Runs `turn`: returns the work, to be spawned on a tokio runtime, and what it reports. The work
/// is over once nothing is left to store. The prompt of a chain of one is read before its message
/// is posted, and posting is all or nothing.
///
/// What is posted is stored when [`Turn::storing`] says, and first unless it says otherwise. The
/// turn then waits for `lane`, which condensing may hold, and holds it to its end. It condenses the
/// branch above what it posts when that is due, counting the prompt of the reply it is about to
/// ask for. Condensing that fails or is cancelled holds nothing back: the oldest messages are left
/// out of the prompt instead. Each reply goes under the message it answers, wherever another writer
/// has moved the session's head meanwhile.
///
/// [`StopHandle::stop`] ends the turn: what arrived of the reply that streams is kept and no other
/// starts, and a turn that stores its message first and has not asked for a reply yet still posts
/// it.
/// [`StopHandle::cancel_summary`] has it go on without a Summary. Dropping the events ends it at the
/// next event.
pub fn run_turn(
    ctx: ChatContext,
    turn: Turn,
    lane: SessionLane,
    stop: StopHandle,
) -> (
    impl Future<Output = ()> + Send + 'static,
    mpsc::Receiver<TurnEvent>,
) {
    let (events_tx, events) = mpsc::channel(EVENT_BUFFER);
    let work = async move {
        let end = match reading(move || TurnSource::post(ctx, turn)).await {
            Ok(source) => {
                // The runner finds out at its next event that the receiver is gone.
                events_tx.send(TurnEvent::Posted).await.ok();
                let runner = Runner {
                    source: Arc::new(source),
                    lane,
                    stop,
                    events: events_tx.clone(),
                };
                runner.run().await
            }
            Err(error) => TurnEnd::Refused(error),
        };
        // A receiver that is gone has nobody left to tell.
        events_tx.send(TurnEvent::Ended(end)).await.ok();
    };
    (work, events)
}

/// A session with an [`Ask`] applied to it, in memory only.
pub(crate) struct Asked {
    /// Its branch is the history the reply is written after.
    pub(crate) session: Session,
    /// The messages the ask posts, pushed to `session` and not yet stored.
    posted: Vec<Message>,
    /// Where the first of them goes, or the reply when there are none.
    under: Under,
    /// The group member who replies: the one the ask names, or who the reply it writes again
    /// records. `None` leaves it to the chat.
    speaker: Option<CharacterId>,
    placement: Placement,
}

impl Asked {
    /// The prompt of the first reply of `turn`, whose ask this is.
    pub(crate) fn prompt(
        &self,
        ctx: &ChatContext,
        db: &Database,
        turn: &Turn,
    ) -> Result<TurnPrompt, ChatError> {
        let prompt = load_turn_prompt(ctx, db, turn, &self.session, self.speaker.as_ref())?;
        Ok(match self.placement {
            Placement::Next(_) | Placement::Retry(_) => prompt,
            Placement::Continue(_) => prompt.continuing(),
        })
    }
}

/// Which version of which reply is written.
pub(crate) enum Placement {
    /// A new reply at the end of the branch. A group's records the action values as they stand
    /// and is stored with this change.
    Next(Option<ActionValueChange>),
    /// Another version of a reply. A group's records this snapshot of the action values from
    /// before the reply it replaces and restores them as it is stored; with no snapshot, it
    /// records none and changes no action value.
    Retry(Option<ActionValueSnapshot>),
    /// This reply, which ends the branch, with what arrives added to it. It is stored as a new
    /// sibling of it that keeps the speaker and snapshot it records, changing no action value.
    Continue(Message),
}

/// Applies `ask` to `session`. Errors as [`read_prompt`] does for an ask that does not fit the
/// session.
pub(crate) fn asked(mut session: Session, ask: &Ask) -> Result<Asked, ChatError> {
    let (head, under, posted, speaker, placement) = match ask {
        Ask::Send {
            text,
            attachments,
            speaker,
        } => (
            session.tree.head(),
            Under::Head,
            sent_messages(text, attachments),
            speaker.clone(),
            Placement::Next(None),
        ),
        Ask::Edit {
            node_id,
            text,
            attachments,
        } => {
            let UserEdit { replaced, messages } =
                branches::user_edit(&session, *node_id, text, attachments)?;
            let parent = session.tree.node(replaced).and_then(|node| node.parent);
            let under = Under::Beside(replaced);
            (parent, under, messages, None, Placement::Next(None))
        }
        Ask::Answer { speaker } => (
            session.tree.head(),
            Under::Message(session.tree.head()),
            Vec::new(),
            speaker.clone(),
            Placement::Next(None),
        ),
        Ask::RetryReply(node_id) => {
            let node_id = *node_id;
            let node = session
                .tree
                .node(node_id)
                .ok_or(ChatError::NodeNotFound { id: node_id })?;
            let speaker = recorded_speaker(&session, &node.message);
            let answers_user = node
                .parent
                .and_then(|parent| session.tree.node(parent))
                .is_some_and(|parent| parent.message.role == Role::User);
            if node.message.role != Role::Assistant || (speaker.is_none() && !answers_user) {
                return Err(ChatError::NotRetryable { node_id });
            }
            let snapshot = node
                .message
                .pre_turn_action_points
                .as_deref()
                .filter(|_| speaker.is_some())
                .map(ActionValueSnapshot::decode)
                .transpose()
                .map_err(|source| ChatError::UnreadableSnapshot { node_id, source })?;
            let under = Under::Message(node.parent);
            let placement = Placement::Retry(snapshot);
            (node.parent, under, Vec::new(), speaker, placement)
        }
        Ask::Continue => {
            let head = session.tree.head();
            let reply = head
                .and_then(|head| session.tree.node(head))
                .filter(|node| node.message.role == Role::Assistant)
                .ok_or(ChatError::NothingToContinue)?;
            let under = Under::Message(reply.parent);
            let placement = Placement::Continue(reply.message.clone());
            let speaker = recorded_speaker(&session, &reply.message);
            (head, under, Vec::new(), speaker, placement)
        }
    };
    session.tree.set_head(head);
    for message in &posted {
        session.tree.push(session.tree.head(), message.clone());
    }
    Ok(Asked {
        session,
        posted,
        under,
        speaker,
        placement,
    })
}

/// Who writes `reply` again in `session`: in a group, the member it records. In a one-character
/// chat that is always its character, whoever the reply records.
fn recorded_speaker(session: &Session, reply: &Message) -> Option<CharacterId> {
    reply.speaker.clone().filter(|_| session.is_group())
}

/// Refuses a reply of `speaker` in `session`, or of the chat's own choice without one, that
/// nobody is there to write: with [`ChatError::CharacterDeleted`] when every character of the
/// chat is deleted, [`ChatError::SpeakerDeleted`] when a reply is to be written again and the
/// card of the member who wrote it was deleted (it keeps only its name, so the turn would be
/// written as an empty card), [`ChatError::NotAGroup`] for a speaker in a chat that is not a
/// group, and [`ChatError::SpeakerNotInCast`] for one the cast does not hold. Errors with
/// [`ChatError::Storage`] when a card cannot be read.
fn refuse_unavailable(
    db: &Database,
    session_id: &str,
    session: &Session,
    speaker: Option<&CharacterId>,
    placement: &Placement,
) -> Result<(), ChatError> {
    let Some(speaker) = speaker else {
        return match deleted_cast(session, db)? {
            Some(cast) => Err(ChatError::CharacterDeleted(cast)),
            None => Ok(()),
        };
    };
    if !session.is_group() {
        return Err(ChatError::NotAGroup {
            id: session_id.to_owned(),
        });
    }
    if let Placement::Retry(_) | Placement::Continue(_) = placement {
        let resolved = db.resolve_character(speaker)?;
        if resolved.deleted {
            return Err(ChatError::SpeakerDeleted {
                name: resolved.name,
            });
        }
    }
    if !session.characters.iter().any(|m| m.id == *speaker) {
        return Err(ChatError::SpeakerNotInCast {
            speaker: speaker.clone(),
        });
    }
    Ok(())
}

/// One reply, read and ready to stream.
struct PreparedReply {
    /// The group member who gives it, with their name.
    speaker: Option<(CharacterId, String)>,
    storage: ReplyStorage,
    prompt: TurnPrompt,
    reasoning: Option<ReasoningPreset>,
    sampling: SamplingParams,
}

/// How far a chain has gone.
#[derive(Clone)]
struct Progress {
    /// The message the next reply goes under.
    head: Option<NodeId>,
    round: Round,
    replies: u32,
    /// What is left of the message's time budget.
    budget: f32,
}

/// Who replies next, what the turn takes from the message's time budget, and how it changes the
/// action values.
#[derive(Debug)]
struct Choice {
    speaker: CharacterId,
    charged: f32,
    change: ActionValueChange,
}

/// The member the speaker mode of `session` chooses after `progress`, drawn with `rng` when the
/// choice is left to chance; or why the chain ends instead.
///
/// The time budget is measured from the chain's first reply: that reply is always allowed and is
/// not charged, so a `/next` whose first speaker waited long still leaves the others the whole
/// budget.
fn next_speaker(
    session: &Session,
    progress: &Progress,
    cap: u32,
    rng: &mut impl rand::Rng,
) -> Result<Choice, TurnEnd> {
    let nobody_eligible = || match progress.replies {
        0 => TurnEnd::NoMemberEligible,
        _ => TurnEnd::HandedBack,
    };
    if !session.is_group() {
        return Err(nobody_eligible());
    }
    let hands_back = match session.chat_mode {
        ChatMode::Directed => true,
        ChatMode::RoundRobin | ChatMode::WeightedRandom => progress.replies > 0,
        ChatMode::ActionValue => false,
    };
    if hands_back {
        return Err(TurnEnd::HandedBack);
    }
    if progress.replies >= cap {
        return Err(TurnEnd::TurnCap);
    }
    let candidates = speaker_candidates(
        &session.characters,
        session.chat_mode,
        &progress.round,
        &session.tree.branch_path(),
    )
    .ok_or_else(nobody_eligible)?;
    let elapsed = candidates.elapsed();
    if progress.replies > 0 && elapsed > progress.budget {
        return Err(TurnEnd::TimeBudgetSpent);
    }
    let speaker = candidates.draw(rng).clone();
    Ok(Choice {
        change: ActionValueChange::Turn {
            speaker: speaker.clone(),
            elapsed,
        },
        speaker,
        charged: if progress.replies == 0 { 0.0 } else { elapsed },
    })
}

/// A turn that can be answered, and whose message is stored when it is stored first. Every method
/// blocks on the database.
struct TurnSource {
    ctx: ChatContext,
    /// What is left to ask.
    turn: Turn,
    /// The stored end of the turn's branch: what it posted last, or else the session's head.
    head: Option<NodeId>,
    /// Whether the speaker mode chooses who replies, until it ends the chain.
    is_chain: bool,
}

impl TurnSource {
    /// Checks what is asked and, unless that waits for the reply, stores what it posts, all or
    /// nothing: an error stores nothing. The message a chain answers starts a new round, so the
    /// action values are renormalised with it and the lowest is zero.
    fn post(ctx: ChatContext, turn: Turn) -> Result<Self, ChatError> {
        if let Ask::Send { text, .. } | Ask::Edit { text, .. } = &turn.ask
            && text.trim().is_empty()
        {
            return Err(ChatError::EmptyMessage);
        }
        let (mut db, session) = open_turn(&ctx, &turn)?;
        let mut source = Self {
            head: session.tree.head(),
            is_chain: false,
            ctx,
            turn,
        };
        let asked = asked(session, &source.turn.ask)?;
        let (posted, under) = (asked.posted.clone(), asked.under);
        let mut renormalise = None;
        if let (true, None, Placement::Next(_)) =
            (asked.session.is_group(), &asked.speaker, &asked.placement)
        {
            source.is_chain = true;
            renormalise = Some(ActionValueChange::Renormalise);
        } else {
            db = source.answer(db, asked)?.storage.db;
        }
        if let Storing::WithReply { .. } = source.turn.storing {
            return Ok(source);
        }
        if let Some((message, files)) = posted.split_last() {
            let Turn {
                session_id,
                overrides,
                ..
            } = &mut source.turn;
            let changes = overrides.changes(renormalise);
            source.head = Some(db.append_message(session_id, under, files, message, &changes)?);
            (overrides.persona, overrides.scenario) = (None, None);
        }
        source.turn.ask = source.turn.ask.after_failure(None);
        Ok(source)
    }

    /// Reads the session as it is stored now, on the branch that ends at `head`.
    fn open(&self, head: Option<NodeId>) -> Result<(Database, Session), ChatError> {
        let (db, mut session) = open_turn(&self.ctx, &self.turn)?;
        session.tree.set_head(head);
        Ok((db, session))
    }

    /// Reads the one reply that `asked` leaves no choice of.
    fn answer(&self, db: Database, asked: Asked) -> Result<PreparedReply, ChatError> {
        let Asked {
            session,
            speaker,
            placement,
            ..
        } = &asked;
        refuse_unavailable(
            &db,
            &self.turn.session_id,
            session,
            speaker.as_ref(),
            placement,
        )?;
        let answers_user = session
            .tree
            .head()
            .and_then(|head| session.tree.node(head))
            .is_some_and(|node| node.message.role == Role::User);
        if let (None, Placement::Next(_), false) = (speaker, placement, answers_user) {
            return Err(ChatError::NothingToRetry);
        }
        self.reply(db, asked)
    }

    /// Reads the session as it is stored now and the turn of the member its speaker mode chooses
    /// after `progress`, with what that takes from the time budget; or why the chain ends.
    fn next(&self, progress: &Progress) -> Result<(PreparedReply, f32), TurnEnd> {
        let cap = self.ctx.group_chat.effective_max_consecutive_turns();
        let (db, session) = self.open(progress.head).map_err(TurnEnd::Unreadable)?;
        let choice = next_speaker(&session, progress, cap, &mut rand::rng())?;
        let asked = Asked {
            session,
            posted: Vec::new(),
            under: Under::Message(progress.head),
            speaker: Some(choice.speaker),
            placement: Placement::Next(Some(choice.change)),
        };
        let reply = self.reply(db, asked).map_err(TurnEnd::Unreadable)?;
        Ok((reply, choice.charged))
    }

    /// Reads the reply that `asked` asks for, stored with what `asked` posts.
    fn reply(&self, db: Database, asked: Asked) -> Result<PreparedReply, ChatError> {
        let Self { ctx, turn, .. } = self;
        let prompt = asked.prompt(ctx, &db, turn)?;
        let sampling =
            sampling_presets::resolve(&db, turn.stored_session(), &ctx.sampling_overrides)?;
        let Asked {
            session,
            posted,
            under,
            speaker,
            placement,
        } = asked;
        let (original, snapshot, change) = match placement {
            Placement::Next(change) => {
                let snapshot = ActionValueSnapshot::of(&session.characters);
                (None, Some(snapshot), change)
            }
            Placement::Retry(snapshot) => {
                let restore = snapshot.clone().map(ActionValueChange::Restore);
                (None, snapshot, restore)
            }
            Placement::Continue(original) => (Some(original), None, None),
        };
        let speaker = match speaker {
            Some(speaker) => {
                let name = db.load_character_name(&speaker)?;
                Some((speaker, name))
            }
            None => None,
        };
        let group = speaker.as_ref().map(|(speaker, _)| GroupReply {
            speaker: speaker.clone(),
            snapshot,
        });
        let target = match turn.stored_session() {
            Some(_) => ReplyTarget::Stored {
                // A message that waits for its reply goes on the branch the prompt was built from.
                under: match under {
                    Under::Head => Under::Message(self.head),
                    Under::Message(_) | Under::Beside(_) => under,
                },
                above: posted,
                changes: turn.overrides.changes(change),
            },
            None => ReplyTarget::New(Box::new(session)),
        };
        Ok(PreparedReply {
            speaker,
            reasoning: ctx.reasoning_preset.clone().filter(|_| original.is_none()),
            storage: ReplyStorage {
                db,
                session_id: turn.session_id.clone(),
                target,
                original,
                group,
            },
            prompt,
            sampling,
        })
    }
}

struct Runner {
    source: Arc<TurnSource>,
    lane: SessionLane,
    stop: StopHandle,
    events: mpsc::Sender<TurnEvent>,
}

impl Runner {
    async fn run(&self) -> TurnEnd {
        let Some(_lane) = self.condense().await else {
            return TurnEnd::Stopped { node_id: None };
        };
        if self.source.is_chain {
            return self.chain().await;
        }
        let source = Arc::clone(&self.source);
        let read = reading(move || {
            let (db, session) = source.open(source.head)?;
            source.answer(db, asked(session, &source.turn.ask)?)
        });
        match read.await {
            Ok(reply) => match self.reply(reply).await {
                Ok(_) => TurnEnd::HandedBack,
                Err(end) => end,
            },
            Err(error) => TurnEnd::Unreadable(error),
        }
    }

    /// Waits for the lane, then condenses the branch when the reply's prompt makes that due,
    /// unless the Summary is cancelled. Returns the lane, or `None` when the turn was stopped
    /// before it asked for a Summary.
    async fn condense(&self) -> Option<OwnedMutexGuard<()>> {
        let lane = tokio::select! {
            biased;
            () = self.stop.stopped() => return None,
            lane = Arc::clone(&self.lane).lock_owned() => lane,
        };
        let source = Arc::clone(&self.source);
        let TurnSource { ctx, turn, .. } = &*self.source;
        let planned = tokio::select! {
            biased;
            () = self.stop.stopped() => return None,
            () = self.stop.summary_cancelled() => return Some(lane),
            planned = condensing::plan_read(ctx, turn, move || source.open(source.head)) => planned,
        };
        let outcome = match planned {
            Ok(None) => return Some(lane),
            Ok(Some(plan)) => {
                // That nobody follows the turn any more is noticed as the reply starts.
                self.events.send(TurnEvent::Condensing).await.ok();
                plan.run(ctx, &self.stop).await
            }
            Err(error) => Err(error),
        };
        self.events.send(TurnEvent::Condensed(outcome)).await.ok();
        Some(lane)
    }

    /// Replies chosen by the speaker mode until it ends the chain.
    async fn chain(&self) -> TurnEnd {
        let mut progress = Progress {
            head: self.source.head,
            round: Round::new(),
            replies: 0,
            budget: DEFAULT_TURN_TIME_BUDGET,
        };
        loop {
            if self.stop.is_stopped() {
                return TurnEnd::Stopped { node_id: None };
            }
            let (source, seen) = (Arc::clone(&self.source), progress.clone());
            let next = tokio::task::spawn_blocking(move || source.next(&seen)).await;
            let interrupted = |error| Err(TurnEnd::Unreadable(ChatError::Interrupted(error)));
            let (reply, charged) = match next.unwrap_or_else(interrupted) {
                Ok(next) => next,
                Err(end) => return end,
            };
            let speaker = reply.speaker.as_ref().map(|(speaker, _)| speaker.clone());
            progress.head = match self.reply(reply).await {
                Ok(node_id) => Some(node_id),
                Err(end) => return end,
            };
            progress.round.extend(speaker);
            progress.replies += 1;
            progress.budget -= charged;
        }
    }

    /// Streams `prepared` and stores it, whole or as far as it arrived. Returns its node once it is
    /// stored whole; otherwise the end of the turn it caused. A stop asked for while the reply was
    /// read ends the turn before its speaker is announced.
    async fn reply(&self, prepared: PreparedReply) -> Result<NodeId, TurnEnd> {
        if self.stop.is_stopped() {
            return Err(TurnEnd::Stopped { node_id: None });
        }
        if let Some((speaker, name)) = prepared.speaker {
            let started = TurnEvent::SpeakerStarted { speaker, name };
            if self.events.send(started).await.is_err() {
                return Err(TurnEnd::Stopped { node_id: None });
            }
        }
        let mut reply = ReplyStream::new(prepared.reasoning);
        let mut outcome = self
            .stream(&prepared.prompt, &prepared.sampling, &mut reply)
            .await;
        if let Storing::WithReply { .. } = self.source.turn.storing {
            outcome = self.only_whole(outcome).await?;
        }
        let node_id = prepared
            .storage
            .finish(&reply, &prepared.prompt, outcome)
            .await?;
        self.events
            .send(TurnEvent::ReplyStored { node_id })
            .await
            .ok();
        Ok(node_id)
    }

    /// Lets a reply that is stored with its message through once it is whole and the receiver has
    /// handled all that came before, and otherwise returns the end of the turn, which stores
    /// nothing.
    async fn only_whole(&self, outcome: Outcome) -> Result<Outcome, TurnEnd> {
        let stopped = || TurnEnd::Stopped { node_id: None };
        match outcome {
            Outcome::Completed => {}
            Outcome::Stopped => return Err(stopped()),
            Outcome::Failed(failure) => {
                return Err(TurnEnd::Failed {
                    failure,
                    node_id: None,
                });
            }
        }
        let handled = async {
            self.events.send(TurnEvent::ReplyWhole).await.ok()?;
            // The whole buffer is free only once the receiver has taken that event too.
            self.events.reserve_many(EVENT_BUFFER).await.ok().map(drop)
        };
        tokio::select! {
            biased;
            () = self.stop.stopped() => Err(stopped()),
            handled = handled => handled.map(|()| Outcome::Completed).ok_or_else(stopped),
        }
    }

    /// Reads the answer to `prompt` into `reply` until the request ends, the turn is stopped, or
    /// nobody listens.
    async fn stream(
        &self,
        prompt: &TurnPrompt,
        sampling: &SamplingParams,
        reply: &mut ReplyStream,
    ) -> Outcome {
        let ctx = &self.source.ctx;
        let stop_tokens = prompt.stop_sequences();
        let stop_refs: Vec<&str> = stop_tokens.iter().map(String::as_str).collect();
        let request = async {
            let sent = prompt.fitted(&ctx.token_counter, ctx.context_limit).await;
            ctx.client
                .stream_completion_tokens(&sent.text, &stop_refs, sampling)
                .await
                .map(|tokens| (tokens, sent.activations))
        };
        let (tokens, activations) = tokio::select! {
            biased;
            () = self.stop.stopped() => return Outcome::Stopped,
            accepted = request => match accepted {
                Ok(accepted) => accepted,
                Err(error) => return Outcome::Failed(ReplyFailure::new(&ctx.client, &error)),
            },
        };
        let accepted = TurnEvent::PromptSent { activations };
        if self.events.send(accepted).await.is_err() {
            return Outcome::Stopped;
        }
        tokio::pin!(tokens);
        loop {
            let token = tokio::select! {
                biased;
                () = self.stop.stopped() => return Outcome::Stopped,
                token = tokens.try_next() => token,
            };
            let text = match token {
                Ok(Some(text)) => text,
                Ok(None) => return Outcome::Completed,
                Err(error) => return Outcome::Failed(ReplyFailure::new(&ctx.client, &error)),
            };
            let shown = reply.push(&text, (ctx.clock)());
            for event in [TurnEvent::Received(text)].into_iter().chain(shown) {
                if self.events.send(event).await.is_err() {
                    return Outcome::Stopped;
                }
            }
        }
    }
}

/// Runs `read`, which blocks on the database, on the blocking pool.
async fn reading<T: Send + 'static>(
    read: impl FnOnce() -> Result<T, ChatError> + Send + 'static,
) -> Result<T, ChatError> {
    let read = tokio::task::spawn_blocking(read).await;
    read.unwrap_or_else(|error| Err(ChatError::Interrupted(error)))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use adamantine_core::character::{CharacterCard, CharacterId};
    use adamantine_core::config::{Auth, GroupChatConfig};
    use adamantine_core::group_chat::{ActionValueSnapshot, CharacterAttachment, ChatMode};
    use adamantine_core::sampling::SamplingOverrides;
    use adamantine_core::session::{Message, Role, Session};
    use adamantine_protocol::client::ApiClient;
    use adamantine_storage::db::{Database, SessionChanges};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::chat::failure::FrontEnd;
    use crate::chat::tests::{
        ANSWER, FAIL_HEAD_UPDATES, FAIL_REPLIES, all_events, api_url, assert_shown, context_at,
        next_event, refusal, say, sse_body, stalled_stream, start, turn,
    };
    use crate::chat::{
        ChatConnection, ChatContext, ChatError, ServerReports, StopHandle, store_unsaved_reply,
        system_clock,
    };
    use crate::file_summarizer::SummariesInFlight;
    use crate::presets::PresetLibrary;
    use crate::settings::{Environment, NumberSetting, PromptKind, SettingChange, write_settings};

    const SESSION: &str = "group";

    struct Group {
        _dir: tempfile::TempDir,
        db: Database,
        /// The members, in cast order.
        ids: Vec<CharacterId>,
    }

    impl Group {
        fn id(&self, name: &str) -> CharacterId {
            let index = ["Alice", "Bob", "Carol"]
                .iter()
                .position(|n| *n == name)
                .unwrap();
            self.ids[index].clone()
        }

        fn stored(&self) -> Session {
            self.db.load_session(SESSION).unwrap()
        }

        /// Every member's stored action value, in cast order.
        fn action_values(&self) -> Vec<f32> {
            self.stored()
                .characters
                .iter()
                .map(|m| m.action_points)
                .collect()
        }

        /// The (speaker name, content) of every message on the stored branch path.
        fn branch(&self) -> Vec<(Role, Option<String>, String)> {
            let session = self.stored();
            session
                .tree
                .branch_path()
                .into_iter()
                .map(|m| {
                    let speaker = m
                        .speaker
                        .as_ref()
                        .map(|id| self.db.load_character_name(id).unwrap());
                    (m.role, speaker, m.content.clone())
                })
                .collect()
        }

        fn ctx(&self, api_url: &str) -> ChatContext {
            context_at(self.db.path(), api_url)
        }
    }

    /// A stored group of `cast`'s Alice, Bob and Carol (as many as given), each with its
    /// talkativeness and action value, in speaker mode `mode`, with `messages` as its branch.
    fn group(
        mode: ChatMode,
        cast: &[(f32, f32)],
        messages: &[(Role, Option<&str>, &str)],
    ) -> Group {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Database::open(&dir.path().join("data.db"), None).unwrap();
        let ids: Vec<CharacterId> = ["Alice", "Bob", "Carol"]
            .iter()
            .map(|name| {
                db.insert_character(&CharacterCard {
                    name: (*name).to_owned(),
                    ..CharacterCard::default()
                })
                .unwrap()
            })
            .collect();
        let mut session = Session {
            characters: cast
                .iter()
                .zip(&ids)
                .map(|((talkativeness, action_points), id)| CharacterAttachment {
                    id: id.clone(),
                    talkativeness: *talkativeness,
                    action_points: *action_points,
                })
                .collect(),
            chat_mode: mode,
            ..Session::default()
        };
        for (role, speaker, text) in messages {
            let speaker = speaker.map(|name| {
                let index = ["Alice", "Bob", "Carol"]
                    .iter()
                    .position(|n| *n == name)
                    .unwrap();
                ids[index].clone()
            });
            let head = session.tree.head();
            session.tree.push(
                head,
                Message {
                    speaker,
                    ..Message::new(*role, (*text).to_owned())
                },
            );
        }
        db.insert_session(SESSION, &session, None).unwrap();
        Group { _dir: dir, db, ids }
    }

    async fn replying(tokens: &[&str]) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_string(sse_body(tokens)))
            .mount(&server)
            .await;
        server
    }

    async fn prompts_sent(server: &MockServer) -> Vec<String> {
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|request| request.url.path() == "/v1/completions")
            .map(|request| {
                let body: serde_json::Value = request.body_json().unwrap();
                body["prompt"].as_str().unwrap().to_owned()
            })
            .collect()
    }

    async fn completions(server: &MockServer) -> usize {
        prompts_sent(server).await.len()
    }

    /// Runs the turn `ask` asks of the group against `ctx`, to its end. The events leave out the
    /// reports of the prompts sent.
    async fn run(ctx: &ChatContext, ask: Ask) -> Vec<TurnEvent> {
        all_events(&mut start(ctx, SESSION, ask, StopHandle::default())).await
    }

    /// Reads `events` until a fragment of a reply arrives.
    async fn first_token(events: &mut mpsc::Receiver<TurnEvent>) {
        while !matches!(next_event(events).await, Some(TurnEvent::Token(_))) {}
    }

    fn speakers(events: &[TurnEvent]) -> Vec<&str> {
        events
            .iter()
            .filter_map(|event| match event {
                TurnEvent::SpeakerStarted { name, .. } => Some(name.as_str()),
                _ => None,
            })
            .collect()
    }

    fn end(events: &[TurnEvent]) -> &TurnEnd {
        match events.last() {
            Some(TurnEvent::Ended(end)) => end,
            other => panic!("the chain ends with its reason, not {other:?}"),
        }
    }

    fn close(got: &[f32], expected: &[f32]) {
        assert_eq!(got.len(), expected.len(), "{got:?} against {expected:?}");
        for (got_value, expected_value) in got.iter().zip(expected) {
            assert!(
                got_value == expected_value || (got_value - expected_value).abs() < 1e-5,
                "{got:?} against {expected:?}"
            );
        }
    }

    #[tokio::test]
    async fn action_value_replies_in_order_until_the_time_budget_is_spent() {
        // After renormalising: Alice 0 (base 1), Bob 0.4 (base 2), Carol 3 (base 4).
        let group = group(
            ChatMode::ActionValue,
            &[(1.0, 1.0), (0.5, 1.4), (0.25, 4.0)],
            &[],
        );
        let server = replying(&["Hi."]).await;

        let events = run(&group.ctx(&api_url(&server)), say("Hello all")).await;

        assert_eq!(speakers(&events), ["Alice", "Bob"]);
        assert!(
            matches!(end(&events), TurnEnd::TimeBudgetSpent),
            "{events:?}"
        );
        assert_eq!(
            group.branch(),
            [
                (Role::User, None, "Hello all".to_owned()),
                (Role::Assistant, Some("Alice".to_owned()), "Hi.".to_owned()),
                (Role::Assistant, Some("Bob".to_owned()), "Hi.".to_owned()),
            ]
        );
        close(&group.action_values(), &[0.6, 2.0, 2.6]);
    }

    #[tokio::test]
    async fn each_reply_records_every_members_action_value_from_before_its_turn() {
        let group = group(
            ChatMode::ActionValue,
            &[(1.0, 1.0), (0.5, 1.4), (0.25, 4.0)],
            &[],
        );
        let server = replying(&["Hi."]).await;

        run(&group.ctx(&api_url(&server)), say("Hello all")).await;

        let session = group.stored();
        let snapshots: Vec<Vec<f32>> = session.tree.branch_path()[1..]
            .iter()
            .map(|reply| {
                let snapshot =
                    ActionValueSnapshot::decode(reply.pre_turn_action_points.as_deref().unwrap())
                        .unwrap();
                group
                    .ids
                    .iter()
                    .map(|id| snapshot.get(id).unwrap())
                    .collect()
            })
            .collect();
        close(&snapshots[0], &[0.0, 0.4, 3.0]);
        close(&snapshots[1], &[1.0, 0.4, 3.0]);
    }

    #[tokio::test]
    async fn the_events_announce_each_speaker_stream_its_text_and_finish_its_reply() {
        let group = group(ChatMode::RoundRobin, &[(0.5, 0.0), (0.5, 0.0)], &[]);
        let server = replying(&["Hi ", "there."]).await;

        let events = run(&group.ctx(&api_url(&server)), say("Hello")).await;

        let reply = group.stored().tree.head().unwrap();
        assert_shown(
            events,
            [
                TurnEvent::SpeakerStarted {
                    speaker: group.id("Alice"),
                    name: "Alice".to_owned(),
                },
                TurnEvent::Token("Hi ".to_owned()),
                TurnEvent::Token("there.".to_owned()),
                TurnEvent::ReplyStored { node_id: reply },
                TurnEvent::Ended(TurnEnd::HandedBack),
            ],
        );
    }

    #[tokio::test]
    async fn condensing_is_due_by_the_prompt_of_the_member_asked_for() {
        // Only a prompt that has the member with the long card reply crosses the trigger.
        for (long, due) in [("Alice", false), ("Bob", true)] {
            let mut group = group(
                ChatMode::Directed,
                &[(0.5, 0.0), (0.5, 0.0)],
                &[
                    (Role::User, None, "One"),
                    (Role::Assistant, Some("Alice"), "Two"),
                    (Role::User, None, "Three"),
                    (Role::Assistant, Some("Bob"), "Four"),
                ],
            );
            let card = CharacterCard {
                name: long.to_owned(),
                system_prompt: "Stay in character. ".repeat(200),
                ..CharacterCard::default()
            };
            group.db.update_character(&group.id(long), &card).unwrap();
            let server = replying(&["Fine."]).await;
            let mut ctx = group.ctx(&api_url(&server));
            ctx.summarization.trigger_percent = 10;
            ctx.summarization.keep_last = 1;
            let mention = Ask::Send {
                text: "And you?".to_owned(),
                attachments: Vec::new(),
                speaker: Some(group.id("Bob")),
            };

            // Each has Bob reply.
            for (asked, ask) in [
                ("Retry", Ask::RetryReply(3)),
                ("Continue", Ask::Continue),
                ("@Name", mention),
            ] {
                let events = run(&ctx, ask).await;

                let condenses = events
                    .iter()
                    .any(|event| matches!(event, TurnEvent::Condensing));
                assert_eq!(condenses, due, "{asked}, {long}'s card: {events:?}");
            }
        }
    }

    #[tokio::test]
    async fn every_reply_goes_under_the_message_it_answers_wherever_the_head_was_moved_to() {
        let forced = |speaker| Ask::Send {
            text: "Hello".to_owned(),
            attachments: Vec::new(),
            speaker: Some(speaker),
        };
        for chain in [false, true] {
            let group = group(ChatMode::ActionValue, &[(1.0, 0.0), (1.0, 0.5)], &[]);
            let server = replying(&["Hi."]).await;
            let ask = if chain {
                say("Hello")
            } else {
                forced(group.id("Bob"))
            };
            let lane = SessionLane::default();
            let held = lane.lock().await;
            let ctx = group.ctx(&api_url(&server));
            let (work, mut events) =
                run_turn(ctx, turn(SESSION, ask), lane.clone(), StopHandle::default());
            tokio::spawn(work);
            while group.stored().tree.node_count() == 0 {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }

            let elsewhere = Message::new(Role::User, "Elsewhere".to_owned());
            let mut other = Database::open(group.db.path(), None).unwrap();
            other
                .append_message(
                    SESSION,
                    Under::Message(None),
                    &[],
                    &elsewhere,
                    &SessionChanges::default(),
                )
                .unwrap();
            drop(held);
            let events = all_events(&mut events).await;

            assert!(matches!(end(&events), TurnEnd::HandedBack), "{events:?}");
            let branch = group.branch().into_iter().map(|(_, _, text)| text);
            let replies = if chain { 2 } else { 1 };
            let expected = ["Hello", "Hi.", "Hi."].map(str::to_owned);
            assert_eq!(branch.collect::<Vec<_>>(), expected[..=replies]);
        }
    }

    #[tokio::test]
    async fn every_member_speaks_at_most_once_a_round_and_then_the_chain_hands_back() {
        let group = group(ChatMode::ActionValue, &[(1.0, 0.0), (1.0, 0.0)], &[]);
        let server = replying(&["Hi."]).await;

        let events = run(&group.ctx(&api_url(&server)), say("Hello")).await;

        let mut spoke = speakers(&events);
        spoke.sort_unstable();
        assert_eq!(spoke, ["Alice", "Bob"]);
        assert!(matches!(end(&events), TurnEnd::HandedBack), "{events:?}");
    }

    #[tokio::test]
    async fn the_chain_stops_at_the_configured_number_of_consecutive_replies() {
        let group = group(
            ChatMode::ActionValue,
            &[(1.0, 0.0), (1.0, 0.0), (1.0, 0.0)],
            &[],
        );
        let server = replying(&["Hi."]).await;
        let mut ctx = group.ctx(&api_url(&server));
        ctx.group_chat = GroupChatConfig {
            max_consecutive_turns: 2,
            ..GroupChatConfig::default()
        };

        let events = run(&ctx, say("Hello")).await;

        assert_eq!(speakers(&events).len(), 2);
        assert!(matches!(end(&events), TurnEnd::TurnCap), "{events:?}");
    }

    /// The context of the group's next turn once `change` is saved from Settings, read back from
    /// `config.toml` as the desktop app reads it.
    fn ctx_after_saving(group: &Group, api_url: &str, change: SettingChange) -> ChatContext {
        let config_path = group.db.path().with_file_name("config.toml");
        write_settings(&config_path, &Environment::default(), &[change]).unwrap();
        let connection = ChatConnection {
            config_path,
            presets: Arc::new(PresetLibrary::builtin()),
            client: ApiClient::new(api_url, false, Auth::None),
            sampling_overrides: SamplingOverrides::default(),
            database_path: group.db.path().to_owned(),
            database_key: None,
            server: ServerReports::default(),
            clock: system_clock(),
            file_summaries: SummariesInFlight::default(),
        };
        connection.read_context().unwrap()
    }

    #[tokio::test]
    async fn a_cap_saved_from_settings_ends_the_next_chain() {
        let group = group(
            ChatMode::ActionValue,
            &[(1.0, 0.0), (1.0, 0.0), (1.0, 0.0)],
            &[],
        );
        let server = replying(&["Hi."]).await;
        let ctx = ctx_after_saving(
            &group,
            &api_url(&server),
            SettingChange::Number(NumberSetting::MaxConsecutiveReplies, "1".to_owned()),
        );

        let events = run(&ctx, say("Hello")).await;

        assert_eq!(speakers(&events).len(), 1);
        assert!(matches!(end(&events), TurnEnd::TurnCap), "{events:?}");
    }

    #[tokio::test]
    async fn a_nudge_saved_from_settings_is_sent_by_the_next_chain_and_an_empty_one_is_not() {
        for (typed, sent) in [("[{{char}} now.]", Some("[Alice now.]")), ("", None)] {
            let group = group(ChatMode::RoundRobin, &[(0.5, 0.0), (0.5, 0.0)], &[]);
            let server = replying(&["Hi."]).await;
            let ctx = ctx_after_saving(
                &group,
                &api_url(&server),
                SettingChange::Prompt(PromptKind::SpeakerNudge, typed.to_owned()),
            );

            run(&ctx, say("Hello")).await;

            let prompts = prompts_sent(&server).await;
            assert_eq!(prompts.len(), 1);
            assert!(
                !prompts[0].contains("Write the next reply only as"),
                "{typed:?}: {}",
                prompts[0]
            );
            if let Some(nudge) = sent {
                assert!(prompts[0].contains(nudge), "{}", prompts[0]);
            }
        }
    }

    #[tokio::test]
    async fn a_muted_member_is_never_chosen_even_first_and_the_first_reply_ignores_the_budget() {
        // A member who joined muted at action value 0 still never speaks automatically.
        let group = group(ChatMode::ActionValue, &[(0.0, 0.0), (0.2, 7.0)], &[]);
        let server = replying(&["Hi."]).await;

        let events = run(&group.ctx(&api_url(&server)), say("Hello")).await;

        assert_eq!(speakers(&events), ["Bob"]);
        assert!(matches!(end(&events), TurnEnd::HandedBack), "{events:?}");
    }

    #[tokio::test]
    async fn with_everyone_muted_the_message_is_posted_and_no_member_is_eligible() {
        for mode in [ChatMode::ActionValue, ChatMode::WeightedRandom] {
            let group = group(mode, &[(0.0, f32::INFINITY), (0.0, 0.0)], &[]);
            let server = replying(&["Hi."]).await;

            let events = run(&group.ctx(&api_url(&server)), say("Hello")).await;

            assert!(speakers(&events).is_empty(), "{mode:?}");
            assert!(
                matches!(end(&events), TurnEnd::NoMemberEligible),
                "{events:?}"
            );
            assert_eq!(completions(&server).await, 0);
            assert_eq!(group.branch(), [(Role::User, None, "Hello".to_owned())]);
        }
    }

    #[tokio::test]
    async fn weighted_random_replies_once_from_a_member_who_is_not_muted_then_hands_back() {
        let group = group(ChatMode::WeightedRandom, &[(0.0, 0.0), (1.0, 5.0)], &[]);
        let server = replying(&["Hi."]).await;

        let events = run(&group.ctx(&api_url(&server)), say("Hello")).await;

        assert_eq!(speakers(&events), ["Bob"]);
        assert!(matches!(end(&events), TurnEnd::HandedBack), "{events:?}");
    }

    #[tokio::test]
    async fn directed_posts_the_message_and_hands_back_without_a_reply() {
        let group = group(ChatMode::Directed, &[(1.0, 0.0), (1.0, 0.0)], &[]);
        let server = replying(&["Hi."]).await;

        let events = run(&group.ctx(&api_url(&server)), say("Hello")).await;

        assert!(speakers(&events).is_empty());
        assert!(matches!(end(&events), TurnEnd::HandedBack), "{events:?}");
        assert_eq!(completions(&server).await, 0);
        assert_eq!(group.branch(), [(Role::User, None, "Hello".to_owned())]);
    }

    #[tokio::test]
    async fn round_robin_rotates_through_the_cast_across_messages() {
        let group = group(
            ChatMode::RoundRobin,
            &[(0.5, 0.0), (0.5, 0.0), (0.5, 0.0)],
            &[],
        );
        let server = replying(&["Hi."]).await;
        let ctx = group.ctx(&api_url(&server));

        let mut order = Vec::new();
        for text in ["one", "two", "three", "four"] {
            let events = run(&ctx, say(text)).await;
            assert!(matches!(end(&events), TurnEnd::HandedBack), "{events:?}");
            order.extend(speakers(&events).into_iter().map(str::to_owned));
        }

        assert_eq!(order, ["Alice", "Bob", "Carol", "Alice"]);
    }

    #[tokio::test]
    async fn round_robin_follows_the_speaker_on_the_branch_path_not_the_latest_stored_reply() {
        let group = group(
            ChatMode::RoundRobin,
            &[(0.5, 0.0), (0.5, 0.0), (0.5, 0.0)],
            &[
                (Role::User, None, "Hi"),
                (Role::Assistant, Some("Alice"), "A"),
            ],
        );
        // A newer sibling by Bob exists, but the branch shown is Alice's.
        let session = group.stored();
        let reply = session.tree.head().unwrap();
        let parent = session.tree.node(reply).unwrap().parent;
        let by_bob = Message {
            speaker: Some(group.id("Bob")),
            ..Message::new(Role::Assistant, "B".to_owned())
        };
        let mut db = Database::open(group.db.path(), None).unwrap();
        db.append_message(
            SESSION,
            Under::Message(parent),
            &[],
            &by_bob,
            &SessionChanges::default(),
        )
        .unwrap();
        db.select_branch(SESSION, &[(parent.unwrap(), reply)], reply)
            .unwrap();
        let server = replying(&["Hi."]).await;

        let events = run(&group.ctx(&api_url(&server)), say("next")).await;

        assert_eq!(speakers(&events), ["Bob"]);
    }

    #[tokio::test]
    async fn a_forced_turn_replies_once_even_when_muted_and_changes_no_action_value() {
        let group = group(
            ChatMode::ActionValue,
            &[(0.0, f32::INFINITY), (1.0, 0.5)],
            &[],
        );
        let server = replying(&["Hi."]).await;

        let events = run(
            &group.ctx(&api_url(&server)),
            Ask::Send {
                text: "Alice?".to_owned(),
                attachments: Vec::new(),
                speaker: Some(group.id("Alice")),
            },
        )
        .await;

        assert_eq!(speakers(&events), ["Alice"]);
        assert!(matches!(end(&events), TurnEnd::HandedBack), "{events:?}");
        assert_eq!(group.action_values(), [f32::INFINITY, 0.5]);
        assert_eq!(
            group.branch(),
            [
                (Role::User, None, "Alice?".to_owned()),
                (Role::Assistant, Some("Alice".to_owned()), "Hi.".to_owned()),
            ]
        );
    }

    #[tokio::test]
    async fn a_forced_turn_whose_prompt_cannot_be_read_posts_nothing() {
        let group = group(ChatMode::Directed, &[(1.0, 0.0), (1.0, 0.0)], &[]);
        let bob = group.id("Bob");
        group
            .db
            .execute_batch(&format!(
                "UPDATE characters SET alternate_greetings = '[' WHERE id = '{bob}';"
            ))
            .unwrap();

        let refused = refusal(
            &group.ctx("http://127.0.0.1:9/v1"),
            SESSION,
            Ask::Send {
                text: "Bob?".to_owned(),
                attachments: Vec::new(),
                speaker: Some(bob),
            },
        )
        .await;

        assert!(matches!(refused, ChatError::Storage(_)), "{refused:?}");
        assert!(group.branch().is_empty(), "{:?}", group.branch());
    }

    #[tokio::test]
    async fn a_forced_turn_without_a_message_posts_nothing_but_the_reply() {
        let group = group(
            ChatMode::Directed,
            &[(1.0, 0.0), (1.0, 0.0)],
            &[(Role::User, None, "Hi")],
        );
        let server = replying(&["Hello."]).await;

        run(
            &group.ctx(&api_url(&server)),
            Ask::Answer {
                speaker: Some(group.id("Bob")),
            },
        )
        .await;

        assert_eq!(
            group.branch(),
            [
                (Role::User, None, "Hi".to_owned()),
                (Role::Assistant, Some("Bob".to_owned()), "Hello.".to_owned()),
            ]
        );
    }

    #[tokio::test]
    async fn a_rerun_starts_a_new_round_from_the_head_without_renormalising() {
        let group = group(
            ChatMode::ActionValue,
            &[(1.0, 0.5), (1.0, 0.75)],
            &[
                (Role::User, None, "Hi"),
                (Role::Assistant, Some("Alice"), "A"),
            ],
        );
        let server = replying(&["Hi."]).await;

        let events = run(&group.ctx(&api_url(&server)), ANSWER).await;

        assert_eq!(speakers(&events), ["Alice", "Bob"]);
        assert_eq!(group.branch().len(), 4, "nothing is posted");
        let session = group.stored();
        let first = session.tree.branch_path()[2];
        let snapshot =
            ActionValueSnapshot::decode(first.pre_turn_action_points.as_deref().unwrap()).unwrap();
        assert_eq!(snapshot.get(&group.id("Alice")), Some(0.5));
    }

    #[tokio::test]
    async fn a_rerun_after_a_full_round_lets_every_member_speak_again() {
        let group = group(ChatMode::ActionValue, &[(1.0, 0.0), (1.0, 0.0)], &[]);
        let server = replying(&["Hi."]).await;
        let ctx = group.ctx(&api_url(&server));
        let first = run(&ctx, say("Hello")).await;
        assert!(matches!(end(&first), TurnEnd::HandedBack), "{first:?}");
        let values_after_the_round = group.action_values();

        let rerun = run(&ctx, ANSWER).await;

        let mut spoke = speakers(&rerun);
        spoke.sort_unstable();
        assert_eq!(spoke, ["Alice", "Bob"]);
        assert!(matches!(end(&rerun), TurnEnd::HandedBack), "{rerun:?}");
        assert_eq!(group.branch().len(), 5, "nothing is posted");
        let session = group.stored();
        let first_of_the_rerun = session.tree.branch_path()[3];
        let snapshot = ActionValueSnapshot::decode(
            first_of_the_rerun
                .pre_turn_action_points
                .as_deref()
                .unwrap(),
        )
        .unwrap();
        let alice = snapshot.get(&group.id("Alice")).unwrap();
        let bob = snapshot.get(&group.id("Bob")).unwrap();
        close(&[alice, bob], &values_after_the_round);
    }

    #[tokio::test]
    async fn a_rerun_measures_the_time_budget_from_its_first_reply() {
        // After a round both members sit at their base action value 2; the first reply of the
        // rerun takes that long, which is not charged to the budget.
        let group = group(ChatMode::ActionValue, &[(0.5, 0.0), (0.5, 0.0)], &[]);
        let server = replying(&["Hi."]).await;
        let ctx = group.ctx(&api_url(&server));
        run(&ctx, say("Hello")).await;
        close(&group.action_values(), &[2.0, 2.0]);

        let rerun = run(&ctx, ANSWER).await;

        let mut spoke = speakers(&rerun);
        spoke.sort_unstable();
        assert_eq!(spoke, ["Alice", "Bob"]);
        assert!(matches!(end(&rerun), TurnEnd::HandedBack), "{rerun:?}");
    }

    #[tokio::test]
    async fn a_stop_requested_before_the_chain_starts_posts_the_message_and_sends_nothing() {
        let group = group(ChatMode::ActionValue, &[(1.0, 0.0), (1.0, 0.0)], &[]);
        let server = replying(&["Hi."]).await;
        let stop = StopHandle::default();
        stop.stop();

        let mut running = start(&group.ctx(&api_url(&server)), SESSION, say("Hello"), stop);
        let events = all_events(&mut running).await;

        assert!(
            matches!(end(&events), TurnEnd::Stopped { node_id: None }),
            "{events:?}"
        );
        assert!(speakers(&events).is_empty());
        assert_eq!(completions(&server).await, 0);
        assert_eq!(group.branch(), [(Role::User, None, "Hello".to_owned())]);
    }

    #[tokio::test]
    async fn stop_ends_the_chain_and_keeps_the_partial_reply_of_its_speaker() {
        let group = group(ChatMode::ActionValue, &[(1.0, 0.0), (1.0, 0.0)], &[]);
        let (url, _closed) = stalled_stream(&["Half a"]).await;
        let stop = StopHandle::default();
        let mut running = start(&group.ctx(&url), SESSION, say("Hello"), stop.clone());
        first_token(&mut running).await;

        stop.stop();
        let events = all_events(&mut running).await;

        let session = group.stored();
        let partial = session.tree.head().unwrap();
        assert!(
            matches!(end(&events), TurnEnd::Stopped { node_id: Some(id) } if *id == partial),
            "{events:?}"
        );
        assert!(speakers(&events).is_empty(), "no one else starts");
        let branch = group.branch();
        assert_eq!(branch.len(), 2);
        assert_eq!(branch[1].2, "Half a");
        assert!(branch[1].1.is_some());
    }

    #[tokio::test]
    async fn a_stop_while_the_next_speaker_is_read_starts_no_one() {
        let group = group(ChatMode::ActionValue, &[(1.0, 0.0), (1.0, 0.5)], &[]);
        let server = replying(&["Hi."]).await;
        let stop = StopHandle::default();
        let (events, mut reported) = mpsc::channel(EVENT_BUFFER);
        let runner = Runner {
            source: Arc::new(TurnSource {
                ctx: group.ctx(&api_url(&server)),
                turn: turn(SESSION, ANSWER),
                head: None,
                is_chain: true,
            }),
            lane: SessionLane::default(),
            stop: stop.clone(),
            events,
        };
        let progress = Progress {
            head: None,
            round: Round::new(),
            replies: 0,
            budget: DEFAULT_TURN_TIME_BUDGET,
        };
        let (next, _) = runner.source.next(&progress).unwrap();

        stop.stop();
        let ended = runner.reply(next).await;

        assert_shown(ended, Err::<NodeId, _>(TurnEnd::Stopped { node_id: None }));
        assert!(reported.try_recv().is_err(), "no speaker is announced");
        assert_eq!(completions(&server).await, 0);
    }

    #[tokio::test]
    async fn a_reply_that_could_not_be_stored_changes_the_action_values_once_it_is_stored() {
        // Alice speaks first, her turn taking no time: her action value becomes 1.
        let mut group = group(ChatMode::ActionValue, &[(1.0, 0.0), (1.0, 0.5)], &[]);
        let (url, _closed) = stalled_stream(&["Half a"]).await;
        let stop = StopHandle::default();
        let ctx = group.ctx(&url);
        let mut running = start(&ctx, SESSION, say("Hello"), stop.clone());
        first_token(&mut running).await;
        group.db.execute_batch(FAIL_HEAD_UPDATES).unwrap();
        stop.stop();
        let events = all_events(&mut running).await;
        let TurnEnd::StorageFailed { reply, .. } = end(&events) else {
            panic!("the reply is not stored: {events:?}");
        };
        group
            .db
            .execute_batch("DROP TRIGGER fail_head_updates;")
            .unwrap();

        store_unsaved_reply(&mut group.db, reply).unwrap();

        assert_eq!(group.branch()[1].1.as_deref(), Some("Alice"));
        close(&group.action_values(), &[1.0, 0.5]);
    }

    /// How the reply to each ask is cut short.
    #[derive(Clone, Copy, Debug)]
    enum CutShort {
        Stopped,
        Failed,
        NotStored,
    }

    #[tokio::test]
    async fn what_arrived_of_the_reply_to_any_ask_is_kept_beside_the_old_one_however_it_ends() {
        const BROKEN_OFF: &str = concat!(
            "data: {\"choices\":[{\"text\":\" half\"}]}\n\n",
            "data: {\"error\":{\"message\":\"model crashed\"}}\n\n",
        );
        let (question, answer) = (0, 1);
        let asks = |group: &Group| {
            let edit = Ask::Edit {
                node_id: question,
                text: "Other question".to_owned(),
                attachments: Vec::new(),
            };
            let bob = || Some(group.id("Bob"));
            let forced = Ask::Send {
                text: "Hello".to_owned(),
                attachments: Vec::new(),
                speaker: bob(),
            };
            let answered = Ask::Answer { speaker: bob() };
            let retry = Ask::RetryReply(answer);
            [
                say("Hello"),
                forced,
                edit,
                ANSWER,
                answered,
                retry,
                Ask::Continue,
            ]
        };
        for cut_short in [CutShort::Stopped, CutShort::Failed, CutShort::NotStored] {
            for index in 0..7 {
                let history = [
                    (Role::User, None, "Question"),
                    (Role::Assistant, Some("Alice"), "Answer"),
                ];
                let mut group = group(ChatMode::RoundRobin, &[(1.0, 0.0), (1.0, 0.0)], &history);
                let ask = asks(&group)[index].clone();
                let case = format!("{ask:?}, {cut_short:?}");

                match cut_short {
                    CutShort::Stopped => {
                        let (url, _closed) = stalled_stream(&[" half"]).await;
                        let stop = StopHandle::default();
                        let mut running =
                            start(&group.ctx(&url), SESSION, ask.clone(), stop.clone());
                        first_token(&mut running).await;
                        stop.stop();
                        all_events(&mut running).await;
                    }
                    CutShort::Failed => {
                        let server = MockServer::start().await;
                        Mock::given(method("POST"))
                            .respond_with(ResponseTemplate::new(200).set_body_string(BROKEN_OFF))
                            .mount(&server)
                            .await;
                        run(&group.ctx(&api_url(&server)), ask.clone()).await;
                    }
                    CutShort::NotStored => {
                        let server = replying(&[" half"]).await;
                        let ctx = group.ctx(&api_url(&server));
                        group.db.execute_batch(FAIL_REPLIES).unwrap();
                        let events = run(&ctx, ask.clone()).await;
                        let TurnEnd::StorageFailed { reply, .. } = end(&events) else {
                            panic!("{case}: the reply is handed back: {events:?}");
                        };
                        group
                            .db
                            .execute_batch("DROP TRIGGER fail_replies;")
                            .unwrap();
                        store_unsaved_reply(&mut group.db, reply).unwrap();
                    }
                }

                let kept = match ask {
                    Ask::Continue => "Answer half",
                    _ => " half",
                };
                let (role, _, text) = group.branch().pop().unwrap();
                assert_eq!((role, text.as_str()), (Role::Assistant, kept), "{case}");
                let old = group.stored().tree.node(answer).unwrap().message.clone();
                assert_eq!(old.content, "Answer", "{case}");
            }
        }
    }

    #[tokio::test]
    async fn a_failed_reply_ends_the_chain_and_what_arrived_is_the_speakers_turn() {
        let refused = ResponseTemplate::new(500).set_body_string("model crashed");
        let broken_off = ResponseTemplate::new(200).set_body_string(concat!(
            "data: {\"choices\":[{\"text\":\"Half a\"}]}\n\n",
            "data: {\"error\":{\"message\":\"model crashed\"}}\n\n",
        ));
        // Alice's turn takes no time, so once she has spoken her action value is 1.
        for (response, kept, action_values) in [
            (refused, None, [0.0, 0.5]),
            (broken_off, Some("Half a"), [1.0, 0.5]),
        ] {
            let group = group(ChatMode::ActionValue, &[(1.0, 0.0), (1.0, 0.5)], &[]);
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/v1/completions"))
                .respond_with(response)
                .mount(&server)
                .await;

            let events = run(&group.ctx(&api_url(&server)), say("Hello")).await;

            let TurnEnd::Failed { failure, node_id } = end(&events) else {
                panic!("the failure ends the chain: {events:?}");
            };
            let words = failure.words(FrontEnd::Admc);
            assert!(words.contains("model crashed"), "{words}");
            assert_eq!(speakers(&events), ["Alice"]);
            assert_eq!(node_id.is_some(), kept.is_some());
            let mut branch = vec![(Role::User, None, "Hello".to_owned())];
            branch.extend(
                kept.map(|text| (Role::Assistant, Some("Alice".to_owned()), text.to_owned())),
            );
            assert_eq!(group.branch(), branch);
            close(&group.action_values(), &action_values);
        }
    }

    /// Asserts that `events` end the chain after Alice, who speaks first, alone, and that the
    /// group stores only the message, its action values unchanged.
    fn assert_first_reply_ends_the_chain(group: &Group, events: &[TurnEvent]) {
        assert_eq!(speakers(events), ["Alice"]);
        assert_eq!(group.branch(), [(Role::User, None, "Hello".to_owned())]);
        close(&group.action_values(), &[0.0, 0.5]);
    }

    #[tokio::test]
    async fn an_empty_reply_ends_the_chain_and_stores_nothing_of_it() {
        let group = group(ChatMode::ActionValue, &[(1.0, 0.0), (1.0, 0.5)], &[]);
        let server = replying(&["  "]).await;

        let events = run(&group.ctx(&api_url(&server)), say("Hello")).await;

        assert!(matches!(end(&events), TurnEnd::EmptyReply), "{events:?}");
        assert_first_reply_ends_the_chain(&group, &events);
        assert_eq!(completions(&server).await, 1);
    }

    #[tokio::test]
    async fn a_reply_the_receive_rules_remove_ends_the_chain_and_stores_nothing_of_it() {
        use adamantine_core::regex_rules::{RegexRule, Scope, Target};

        let group = group(ChatMode::ActionValue, &[(1.0, 0.0), (1.0, 0.5)], &[]);
        let server = replying(&["<junk>"]).await;
        let mut ctx = group.ctx(&api_url(&server));
        ctx.regex = vec![RegexRule {
            name: "junk".to_owned(),
            pattern: "<junk>".to_owned(),
            replacement: String::new(),
            scopes: [Scope::PromptRecv].into_iter().collect(),
            targets: [Target::Assistant].into_iter().collect(),
            enabled: true,
        }];

        let events = run(&ctx, say("Hello")).await;

        assert!(
            matches!(end(&events), TurnEnd::ReplyRemovedByRules),
            "{events:?}"
        );
        assert_first_reply_ends_the_chain(&group, &events);
        assert_eq!(completions(&server).await, 1);
    }

    #[tokio::test]
    async fn a_finished_reply_that_cannot_be_stored_ends_the_chain_and_can_be_stored_later() {
        let mut group = group(ChatMode::ActionValue, &[(1.0, 0.0), (1.0, 0.5)], &[]);
        let server = replying(&["Hi."]).await;
        let ctx = group.ctx(&api_url(&server));
        group.db.execute_batch(FAIL_REPLIES).unwrap();

        let events = run(&ctx, say("Hello")).await;

        let TurnEnd::StorageFailed { reply, .. } = end(&events) else {
            panic!("the finished reply is handed back: {events:?}");
        };
        assert_first_reply_ends_the_chain(&group, &events);
        assert_eq!(completions(&server).await, 1);
        group
            .db
            .execute_batch("DROP TRIGGER fail_replies;")
            .unwrap();
        store_unsaved_reply(&mut group.db, reply).unwrap();
        assert_eq!(
            group.branch()[1],
            (Role::Assistant, Some("Alice".to_owned()), "Hi.".to_owned())
        );
    }

    #[tokio::test]
    async fn retrying_a_group_reply_adds_a_sibling_by_its_speaker_from_the_values_before_its_turn()
    {
        let group = group(
            ChatMode::ActionValue,
            &[(1.0, 1.0), (0.5, 1.4), (0.25, 4.0)],
            &[],
        );
        let server = replying(&["Hi."]).await;
        let ctx = group.ctx(&api_url(&server));
        run(&ctx, say("Hello all")).await;
        let session = group.stored();
        let bobs = session.tree.head().unwrap();
        let alices = session.tree.node(bobs).unwrap().parent;
        let server = replying(&["Again."]).await;
        let ctx = group.ctx(&api_url(&server));

        let events = run(&ctx, Ask::RetryReply(bobs)).await;

        assert_eq!(speakers(&events), ["Bob"]);
        assert!(matches!(end(&events), TurnEnd::HandedBack), "{events:?}");
        let session = group.stored();
        let retried = session.tree.head().unwrap();
        assert_eq!(session.tree.node(retried).unwrap().parent, alices);
        assert_eq!(session.tree.siblings_of(retried), [bobs, retried]);
        assert_eq!(
            group.branch()[2],
            (Role::Assistant, Some("Bob".to_owned()), "Again.".to_owned())
        );
        close(&group.action_values(), &[1.0, 0.4, 3.0]);
        let recorded = ActionValueSnapshot::decode(
            session
                .tree
                .node(retried)
                .unwrap()
                .message
                .pre_turn_action_points
                .as_deref()
                .unwrap(),
        )
        .unwrap();
        let recorded: Vec<f32> = group
            .ids
            .iter()
            .map(|id| recorded.get(id).unwrap())
            .collect();
        close(&recorded, &[1.0, 0.4, 3.0]);
    }

    #[tokio::test]
    async fn a_retry_restores_the_members_its_snapshot_holds_by_card_uuid_and_keeps_the_rest() {
        let group = group(
            ChatMode::ActionValue,
            &[(1.0, 5.0), (1.0, 7.0), (0.0, 8.0)],
            &[
                (Role::User, None, "Hi"),
                (Role::Assistant, Some("Alice"), "A"),
            ],
        );
        // Bob joined after the reply; Carol was muted then, as 3.x wrote it, and still is; Dan
        // has left.
        let snapshot = format!(
            r#"{{"{}": 1.5, "{}": null, "{}": 9.0}}"#,
            group.id("Alice"),
            group.id("Carol"),
            CharacterId::generate(),
        );
        group
            .db
            .execute_batch(&format!(
                "UPDATE messages SET pre_turn_action_points = '{snapshot}' WHERE id = 1;"
            ))
            .unwrap();
        let server = replying(&["Again."]).await;

        let events = run(&group.ctx(&api_url(&server)), Ask::RetryReply(1)).await;

        assert_eq!(speakers(&events), ["Alice"]);
        assert_eq!(group.action_values(), [1.5, 7.0, f32::INFINITY]);
    }

    #[tokio::test]
    async fn a_reply_without_a_speaker_is_retried_as_a_solo_reply() {
        let group = group(
            ChatMode::ActionValue,
            &[(1.0, 5.0), (1.0, 7.0)],
            &[(Role::User, None, "Hi"), (Role::Assistant, None, "A")],
        );
        let server = replying(&["Again."]).await;

        let events = run(&group.ctx(&api_url(&server)), Ask::RetryReply(1)).await;

        assert!(speakers(&events).is_empty(), "{events:?}");

        assert_eq!(
            group.branch(),
            [
                (Role::User, None, "Hi".to_owned()),
                (Role::Assistant, None, "Again.".to_owned()),
            ]
        );
        assert_eq!(group.action_values(), [5.0, 7.0]);
    }

    #[tokio::test]
    async fn a_reply_with_a_speaker_but_no_snapshot_is_retried_by_that_speaker_changing_nothing() {
        let group = group(
            ChatMode::ActionValue,
            &[(1.0, 5.0), (1.0, 7.0)],
            &[
                (Role::User, None, "Hi"),
                (Role::Assistant, Some("Bob"), "B"),
            ],
        );
        let server = replying(&["Again."]).await;

        let events = run(&group.ctx(&api_url(&server)), Ask::RetryReply(1)).await;

        assert_eq!(speakers(&events), ["Bob"]);
        assert!(matches!(end(&events), TurnEnd::HandedBack), "{events:?}");
        assert_eq!(
            group.branch(),
            [
                (Role::User, None, "Hi".to_owned()),
                (Role::Assistant, Some("Bob".to_owned()), "Again.".to_owned()),
            ]
        );
        assert_eq!(group.action_values(), [5.0, 7.0]);
        let session = group.stored();
        let retried = session.tree.branch_path()[1];
        assert_eq!(retried.pre_turn_action_points, None);
    }

    #[tokio::test]
    async fn a_retry_of_a_reply_whose_snapshot_cannot_be_read_is_refused_and_stores_nothing() {
        let group = group(
            ChatMode::ActionValue,
            &[(1.0, 5.0), (1.0, 7.0)],
            &[
                (Role::User, None, "Hi"),
                (Role::Assistant, Some("Alice"), "A"),
            ],
        );
        group
            .db
            .execute_batch("UPDATE messages SET pre_turn_action_points = '[1]' WHERE id = 1;")
            .unwrap();
        let server = replying(&["Again."]).await;

        let refused = refusal(&group.ctx(&api_url(&server)), SESSION, Ask::RetryReply(1)).await;

        assert!(
            matches!(refused, ChatError::UnreadableSnapshot { node_id: 1, .. }),
            "{refused:?}"
        );
        assert_eq!(group.branch().len(), 2);
        assert_eq!(completions(&server).await, 0);
    }

    #[tokio::test]
    async fn a_reply_by_a_deleted_member_is_neither_retried_nor_continued() {
        let group = group(
            ChatMode::RoundRobin,
            &[(0.5, 0.0), (0.5, 0.0), (0.5, 0.0)],
            &[],
        );
        let server = replying(&["Hi."]).await;
        let ctx = group.ctx(&api_url(&server));
        run(&ctx, say("Hello")).await;
        let alices = group.stored().tree.head().unwrap();
        let mut db = Database::open(group.db.path(), None).unwrap();
        db.delete_character(&group.id("Alice")).unwrap();
        let before = group.branch();

        for ask in [Ask::RetryReply(alices), Ask::Continue] {
            let refused = refusal(&ctx, SESSION, ask.clone()).await;
            assert!(
                matches!(&refused, ChatError::SpeakerDeleted { name } if name == "Alice"),
                "{ask:?}: {refused:?}"
            );
        }
        assert_eq!(group.branch(), before);
        assert_eq!(
            completions(&server).await,
            1,
            "only the first reply was asked for"
        );
    }

    #[tokio::test]
    async fn a_reply_by_a_member_who_left_the_cast_is_neither_retried_nor_continued() {
        let group = group(
            ChatMode::RoundRobin,
            &[(0.5, 0.0), (0.5, 0.0), (0.5, 0.0)],
            &[],
        );
        let server = replying(&["Hi."]).await;
        let ctx = group.ctx(&api_url(&server));
        run(&ctx, say("Hello")).await;
        let alices = group.stored().tree.head().unwrap();
        let alice = group.id("Alice");
        rusqlite::Connection::open(group.db.path())
            .unwrap()
            .execute(
                "DELETE FROM session_characters WHERE session_id = ?1 AND character_id = ?2",
                (SESSION, alice.to_string()),
            )
            .unwrap();
        let before = group.branch();

        for ask in [Ask::RetryReply(alices), Ask::Continue] {
            let refused = refusal(&ctx, SESSION, ask.clone()).await;
            assert!(
                matches!(&refused, ChatError::SpeakerNotInCast { speaker } if *speaker == alice),
                "{ask:?}: {refused:?}"
            );
        }
        assert_eq!(group.branch(), before);
        assert_eq!(completions(&server).await, 1);
    }

    #[tokio::test]
    async fn round_robin_after_a_retry_follows_the_retried_speaker() {
        let group = group(
            ChatMode::RoundRobin,
            &[(0.5, 0.0), (0.5, 0.0), (0.5, 0.0)],
            &[],
        );
        let server = replying(&["Hi."]).await;
        let ctx = group.ctx(&api_url(&server));
        assert_eq!(speakers(&run(&ctx, say("one")).await), ["Alice"]);
        let alices = group.stored().tree.head().unwrap();

        let retried = run(&ctx, Ask::RetryReply(alices)).await;
        let next = run(&ctx, say("two")).await;

        assert_eq!(speakers(&retried), ["Alice"]);
        assert_eq!(speakers(&next), ["Bob"]);
    }

    #[tokio::test]
    async fn continuing_a_group_reply_adds_a_sibling_by_its_speaker_holding_both_parts() {
        let group = group(ChatMode::RoundRobin, &[(0.5, 0.0), (0.5, 0.0)], &[]);
        let server = replying(&["Hi."]).await;
        run(&group.ctx(&api_url(&server)), say("Hello")).await;
        let session = group.stored();
        let original = session.tree.head().unwrap();
        let recorded = session.tree.node(original).unwrap().message.clone();
        let values = group.action_values();
        let server = replying(&[" And more."]).await;

        let events = run(&group.ctx(&api_url(&server)), Ask::Continue).await;

        assert_eq!(speakers(&events), ["Alice"]);
        assert!(matches!(end(&events), TurnEnd::HandedBack), "{events:?}");
        let prompts = prompts_sent(&server).await;
        assert!(
            prompts[0].trim_end().ends_with("Alice: Hi."),
            "{}",
            prompts[0]
        );
        let session = group.stored();
        let continued = session.tree.head().unwrap();
        assert_eq!(session.tree.siblings_of(continued), [original, continued]);
        let message = &session.tree.node(continued).unwrap().message;
        assert_eq!(message.content, "Hi. And more.");
        assert_eq!(message.speaker, recorded.speaker);
        assert_eq!(
            message.pre_turn_action_points,
            recorded.pre_turn_action_points
        );
        assert_eq!(group.action_values(), values);
    }

    #[tokio::test]
    async fn a_reply_without_a_speaker_is_continued_as_a_solo_reply() {
        let group = group(
            ChatMode::RoundRobin,
            &[(0.5, 0.0), (0.5, 0.0)],
            &[(Role::User, None, "Hi"), (Role::Assistant, None, "Half")],
        );
        let server = replying(&[" done."]).await;

        let events = run(&group.ctx(&api_url(&server)), Ask::Continue).await;

        assert!(speakers(&events).is_empty(), "{events:?}");

        assert_eq!(
            group.branch()[1],
            (Role::Assistant, None, "Half done.".to_owned())
        );
    }

    #[tokio::test]
    async fn an_edited_user_message_is_a_new_version_whose_chain_records_its_speakers() {
        let group = group(
            ChatMode::RoundRobin,
            &[(0.5, 0.0), (0.5, 0.0)],
            &[
                (Role::User, None, "Hi"),
                (Role::Assistant, Some("Alice"), "A"),
            ],
        );
        let server = replying(&["Hello."]).await;

        let events = run(
            &group.ctx(&api_url(&server)),
            Ask::Edit {
                node_id: 0,
                text: "Hi again".to_owned(),
                attachments: Vec::new(),
            },
        )
        .await;

        assert_eq!(speakers(&events), ["Alice"]);
        assert_eq!(
            group.branch(),
            [
                (Role::User, None, "Hi again".to_owned()),
                (
                    Role::Assistant,
                    Some("Alice".to_owned()),
                    "Hello.".to_owned()
                ),
            ]
        );
        let session = group.stored();
        let edited = session.tree.current_branch_ids()[0];
        assert_eq!(session.tree.siblings_of(edited), [0, edited]);
    }

    #[tokio::test]
    async fn round_robin_in_a_fork_follows_the_last_speaker_it_copied() {
        let group = group(
            ChatMode::RoundRobin,
            &[(0.5, 0.0), (0.5, 0.0), (0.5, 0.0)],
            &[],
        );
        let server = replying(&["Hi."]).await;
        let ctx = group.ctx(&api_url(&server));
        assert_eq!(speakers(&run(&ctx, say("one")).await), ["Alice"]);
        let alices = group.stored().tree.head().unwrap();
        let mut db = Database::open(group.db.path(), None).unwrap();
        let fork = crate::sessions_store::fork_session(&mut db, SESSION, alices).unwrap();

        let mut running = start(&ctx, &fork, say("two"), StopHandle::default());

        assert_eq!(speakers(&all_events(&mut running).await), ["Bob"]);
    }

    #[tokio::test]
    async fn editing_a_group_reply_changes_only_its_text() {
        let group = group(ChatMode::RoundRobin, &[(0.5, 0.0), (0.5, 0.0)], &[]);
        let server = replying(&["Hi."]).await;
        let ctx = group.ctx(&api_url(&server));
        run(&ctx, say("Hello")).await;
        let session = group.stored();
        let reply = session.tree.head().unwrap();
        let original = session.tree.node(reply).unwrap().message.clone();

        let mut db = Database::open(group.db.path(), None).unwrap();
        let edited = branches::edit_reply(&mut db, SESSION, reply, "Hello there.").unwrap();

        let session = group.stored();
        let message = &session.tree.node(edited).unwrap().message;
        assert_eq!(message.content, "Hello there.");
        assert_eq!(message.speaker, original.speaker);
        assert_eq!(
            message.pre_turn_action_points,
            original.pre_turn_action_points
        );
    }

    #[tokio::test]
    async fn a_speaker_is_refused_outside_a_group_and_outside_the_cast() {
        let group = group(ChatMode::ActionValue, &[(1.0, 0.0), (1.0, 0.0)], &[]);
        let mut db = Database::open(group.db.path(), None).unwrap();
        db.insert_session("solo", &Session::default(), None)
            .unwrap();
        let ctx = group.ctx("http://127.0.0.1:9/v1");
        let to = |name: &str| Ask::Send {
            text: "You?".to_owned(),
            attachments: Vec::new(),
            speaker: Some(group.id(name)),
        };

        let solo = refusal(&ctx, "solo", to("Alice")).await;
        let outsider = refusal(&ctx, SESSION, to("Carol")).await;

        assert!(matches!(solo, ChatError::NotAGroup { .. }), "{solo:?}");
        assert!(
            matches!(outsider, ChatError::SpeakerNotInCast { .. }),
            "{outsider:?}"
        );
        assert_eq!(db.load_session("solo").unwrap().tree.node_count(), 0);
        assert!(group.branch().is_empty(), "nothing is posted");
    }
}
