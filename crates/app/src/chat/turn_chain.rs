//! The turn chain (ADR-0019): after a user message in a group, members reply one at a time,
//! each chosen by the session's speaker mode, until the chain ends for a reason it reports.
//!
//! [`start_chain`] stores what it posts before it returns, then runs the chain on the caller's
//! tokio runtime and reports it as [`ChainEvent`]s, ending with exactly one
//! [`ChainEvent::Ended`]. Each speaker's turn prompt is the single turn prompt rendered for that
//! speaker, and each reply streams and is stored as a solo reply is (see [`super::send`]),
//! recording its speaker and the action values from before its turn. The cast, mode and action
//! values are read again before every speaker is chosen, so a change to the group made while a
//! reply streams applies from the next choice.

use adamantine_core::character::CharacterId;
use adamantine_core::group_chat::{
    ActionValueChange, ActionValueSnapshot, ChatMode, DEFAULT_TURN_TIME_BUDGET, Round,
    speaker_candidates,
};
use adamantine_core::sampling::SamplingParams;
use adamantine_core::session::{Message, NodeId, Role, Session};
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use tokio::sync::mpsc;

use crate::attachments::Attachment;
use crate::chat::{
    ChatContext, ChatError, ChatEvent, GroupReply, ReplyStorage, StopHandle, TurnOverrides,
    UnsavedReply, load_turn_prompt, open_session, push_nodes, snapshot_messages, spawn_reply,
};
use crate::prompt::TurnPrompt;
use crate::sampling_presets;

const EVENT_BUFFER: usize = 64;

/// A message the user posts: file snapshots of `attachments`, then `text`.
#[derive(Clone, Copy, Debug)]
pub struct UserMessage<'a> {
    pub text: &'a str,
    pub attachments: &'a [Attachment],
}

/// How a chain starts.
#[derive(Clone, Debug)]
pub enum ChainStart<'a> {
    /// The message is posted, a new round starts, and the action values are renormalised so the
    /// lowest is zero; then the speaker mode chooses who replies.
    AfterMessage(UserMessage<'a>),
    /// A forced turn: `speaker` replies once, after `message` when there is one, whatever the
    /// speaker mode and muting say. No action value or round changes and no chain follows.
    Forced {
        speaker: CharacterId,
        message: Option<UserMessage<'a>>,
    },
    /// The chain runs again from the head in a new round, posting nothing and renormalising
    /// nothing, as `/next` asks.
    Rerun,
}

/// What a chain reports, in order.
#[derive(Debug, Clone, PartialEq)]
pub enum ChainEvent {
    /// `speaker`, named `name`, is about to reply.
    SpeakerStarted { speaker: CharacterId, name: String },
    /// An event of the speaker's reply before it ends: [`ChatEvent::PromptSent`],
    /// [`ChatEvent::Token`], [`ChatEvent::ReasoningToken`] or [`ChatEvent::ReasoningFinished`].
    Reply(ChatEvent),
    /// The speaker's reply is complete and stored as this node.
    ReplyFinished { node_id: NodeId },
    /// The chain is over, for this reason. Always the last event.
    Ended(ChainEnd),
}

/// Why a chain ended.
#[derive(Debug, Clone, PartialEq)]
pub enum ChainEnd {
    /// The turn is the user's again: Directed always hands it back, Round robin and Weighted
    /// random after one reply, and a forced turn after its reply.
    HandedBack,
    /// No member is eligible to be chosen: each has spoken this round or is muted.
    NoMemberEligible,
    /// The chain reached `[group_chat] max_consecutive_turns` replies.
    TurnCap,
    /// In Action value mode, the next turn would take longer than the time left of the
    /// message's budget.
    TimeBudgetSpent,
    /// The user stopped the chain. The reply that was streaming is stored as this node, or
    /// `None` when none was or nothing of it had arrived.
    Stopped { node_id: Option<NodeId> },
    /// The reply's request did not complete, as [`ChatEvent::Failed`] describes it.
    StreamError {
        url: String,
        status: Option<u16>,
        body_excerpt: String,
    },
    /// The request completed without reply text; nothing is stored.
    EmptyReply,
    /// The prompt receive rules removed the whole reply; nothing is stored.
    ReplyRemovedByRules,
    /// The session could not be read to choose the next speaker, or a reply could not be stored:
    /// `reply`, when there is one, can still be stored with [`super::store_unsaved_reply`].
    StorageFailed {
        message: String,
        reply: Option<Box<UnsavedReply>>,
    },
}

/// A started chain. It is stopped through the [`StopHandle`] its caller passed to
/// [`start_chain`]: the reply that is streaming is kept as a stopped solo reply is, and no other
/// speaker starts.
pub struct Chain {
    pub events: mpsc::Receiver<ChainEvent>,
}

/// Starts a turn chain in the group `session_id`, as `start` asks, with `overrides` applied to
/// every turn prompt. A message to post is stored, all or nothing, before this returns; the rest
/// runs on the caller's tokio runtime, which must exist. A `stop` already requested ends the
/// chain before anyone replies.
///
/// Errors with [`ChatError::EmptyMessage`] for a blank message, [`ChatError::SessionNotFound`]
/// for an unknown session, [`ChatError::NotAGroup`] for a session with fewer than two members,
/// [`ChatError::SpeakerNotInCast`] for a forced speaker the cast does not hold, and
/// [`ChatError::Storage`] when the database cannot be read or written; nothing is stored then.
pub fn start_chain(
    ctx: &ChatContext,
    session_id: &str,
    start: ChainStart<'_>,
    overrides: TurnOverrides,
    stop: StopHandle,
) -> Result<Chain, ChatError> {
    let (mut db, mut session) = open_session(ctx, session_id)?;
    if !session.is_group() {
        return Err(ChatError::NotAGroup {
            id: session_id.to_owned(),
        });
    }
    let (posted, change, forced) = match start {
        ChainStart::AfterMessage(message) => {
            (Some(message), Some(ActionValueChange::Renormalise), None)
        }
        ChainStart::Forced { speaker, message } => (message, None, Some(speaker)),
        ChainStart::Rerun => (None, None, None),
    };
    if let Some(speaker) = &forced
        && !session
            .characters
            .iter()
            .any(|member| member.id == *speaker)
    {
        return Err(ChatError::SpeakerNotInCast {
            speaker: speaker.clone(),
        });
    }
    if let Some(message) = posted {
        post(&mut db, session_id, &mut session, message, change.as_ref())?;
    }
    let (events_tx, events) = mpsc::channel(EVENT_BUFFER);
    let task = ChainTask {
        ctx: ctx.clone(),
        session_id: session_id.to_owned(),
        overrides,
        stop,
        events: events_tx,
    };
    tokio::spawn(async move {
        let end = match forced {
            Some(speaker) => task.forced(speaker).await,
            None => task.automatic().await,
        };
        // A receiver that is gone has nobody left to tell.
        task.events.send(ChainEvent::Ended(end)).await.ok();
    });
    Ok(Chain { events })
}

/// Stores `message` as the next messages of `session`'s visible branch, with `change` to the
/// action values when there is one. Errors with [`ChatError::EmptyMessage`] for a blank message.
fn post(
    db: &mut Database,
    session_id: &str,
    session: &mut Session,
    message: UserMessage<'_>,
    change: Option<&ActionValueChange>,
) -> Result<(), ChatError> {
    if message.text.trim().is_empty() {
        return Err(ChatError::EmptyMessage);
    }
    let head = session.tree.head();
    let (_, nodes) = push_nodes(
        session,
        head,
        snapshot_messages(message.attachments),
        Message::new(Role::User, message.text.to_owned()),
    );
    match change {
        Some(change) => db.append_nodes_changing_action_values(session_id, &nodes, change)?,
        None => db.append_nodes(session_id, &nodes)?,
    }
    Ok(())
}

/// How far an automatic chain has gone.
#[derive(Clone)]
struct Progress {
    round: Round,
    replies: u32,
    /// What is left of the message's time budget.
    budget: f32,
}

/// Who replies next, how long the turn takes, and how it changes the action values.
struct Choice {
    speaker: CharacterId,
    elapsed: f32,
    change: Option<ActionValueChange>,
}

/// The member the speaker mode of `session` chooses after `progress`, drawn with `rng` when the
/// choice is left to chance; or why the chain ends instead.
fn next_turn(
    session: &Session,
    progress: &Progress,
    cap: u32,
    rng: &mut impl rand::Rng,
) -> Result<Choice, ChainEnd> {
    if !session.is_group() {
        return Err(ChainEnd::NoMemberEligible);
    }
    let hands_back = match session.chat_mode {
        ChatMode::Directed => true,
        ChatMode::RoundRobin | ChatMode::WeightedRandom => progress.replies > 0,
        ChatMode::ActionValue => false,
    };
    if hands_back {
        return Err(ChainEnd::HandedBack);
    }
    if progress.replies >= cap {
        return Err(ChainEnd::TurnCap);
    }
    let candidates = speaker_candidates(
        &session.characters,
        session.chat_mode,
        &progress.round,
        &session.tree.branch_path(),
    )
    .ok_or(ChainEnd::NoMemberEligible)?;
    let elapsed = candidates.elapsed();
    if progress.replies > 0 && elapsed > progress.budget {
        return Err(ChainEnd::TimeBudgetSpent);
    }
    let speaker = candidates.draw(rng).clone();
    Ok(Choice {
        change: Some(ActionValueChange::Turn {
            speaker: speaker.clone(),
            elapsed,
        }),
        speaker,
        elapsed,
    })
}

/// One speaker's turn, read and ready to stream.
struct PreparedTurn {
    speaker: CharacterId,
    name: String,
    elapsed: f32,
    storage: ReplyStorage,
    prompt: TurnPrompt,
    sampling: SamplingParams,
}

struct ChainTask {
    ctx: ChatContext,
    session_id: String,
    overrides: TurnOverrides,
    stop: StopHandle,
    events: mpsc::Sender<ChainEvent>,
}

impl ChainTask {
    /// Replies chosen by the speaker mode until it ends the chain.
    async fn automatic(&self) -> ChainEnd {
        let cap = self.ctx.group_chat.effective_max_consecutive_turns();
        let mut progress = Progress {
            round: Round::new(),
            replies: 0,
            budget: DEFAULT_TURN_TIME_BUDGET,
        };
        loop {
            if stop_requested(&self.stop).await {
                return ChainEnd::Stopped { node_id: None };
            }
            let seen = progress.clone();
            let turn = self
                .prepare(move |session| next_turn(session, &seen, cap, &mut rand::rng()))
                .await;
            let turn = match turn {
                Ok(turn) => turn,
                Err(end) => return end,
            };
            let (speaker, elapsed) = (turn.speaker.clone(), turn.elapsed);
            if let Err(end) = self.reply(turn).await {
                return end;
            }
            progress.round.insert(speaker);
            progress.replies += 1;
            progress.budget -= elapsed;
        }
    }

    /// One reply from `speaker`, changing no action value.
    async fn forced(&self, speaker: CharacterId) -> ChainEnd {
        if stop_requested(&self.stop).await {
            return ChainEnd::Stopped { node_id: None };
        }
        let forced = Choice {
            speaker,
            elapsed: 0.0,
            change: None,
        };
        let turn = self.prepare(move |_| Ok(forced)).await;
        let turn = match turn {
            Ok(turn) => turn,
            Err(end) => return end,
        };
        match self.reply(turn).await {
            Ok(()) => ChainEnd::HandedBack,
            Err(end) => end,
        }
    }

    /// Reads the session on the blocking pool, lets `choose` make the [`Choice`] from it, and
    /// reads the chosen speaker's turn.
    async fn prepare(
        &self,
        choose: impl FnOnce(&Session) -> Result<Choice, ChainEnd> + Send + 'static,
    ) -> Result<PreparedTurn, ChainEnd> {
        let (ctx, session_id, overrides) = (
            self.ctx.clone(),
            self.session_id.clone(),
            self.overrides.clone(),
        );
        let prepared = tokio::task::spawn_blocking(move || {
            let (db, session) = open_session(&ctx, &session_id).map_err(unreadable)?;
            let choice = choose(&session)?;
            read_turn(&ctx, db, &session_id, &session, &overrides, choice).map_err(unreadable)
        })
        .await;
        match prepared {
            Ok(turn) => turn,
            Err(error) => Err(unreadable(error)),
        }
    }

    /// Streams `turn`'s reply, forwarding its events. Ok once it is stored; otherwise the end of
    /// the chain it caused. A stop asked for while the turn was read ends the chain before its
    /// speaker is announced.
    async fn reply(&self, turn: PreparedTurn) -> Result<(), ChainEnd> {
        if stop_requested(&self.stop).await {
            return Err(ChainEnd::Stopped { node_id: None });
        }
        let started = ChainEvent::SpeakerStarted {
            speaker: turn.speaker,
            name: turn.name,
        };
        if self.events.send(started).await.is_err() {
            return Err(ChainEnd::Stopped { node_id: None });
        }
        let mut events = spawn_reply(
            &self.ctx,
            turn.storage,
            turn.prompt,
            self.ctx.reasoning_preset.clone(),
            turn.sampling,
            self.stop.clone(),
        );
        while let Some(event) = events.recv().await {
            let forwarded = match event {
                ChatEvent::Finished { node_id } => {
                    self.events
                        .send(ChainEvent::ReplyFinished { node_id })
                        .await
                        .ok();
                    return Ok(());
                }
                ChatEvent::Stopped { node_id } => return Err(ChainEnd::Stopped { node_id }),
                ChatEvent::Failed {
                    url,
                    status,
                    body_excerpt,
                } => {
                    return Err(ChainEnd::StreamError {
                        url,
                        status,
                        body_excerpt,
                    });
                }
                ChatEvent::EmptyReply => return Err(ChainEnd::EmptyReply),
                ChatEvent::ReplyRemovedByRules => return Err(ChainEnd::ReplyRemovedByRules),
                ChatEvent::StorageFailed { message, reply } => {
                    return Err(ChainEnd::StorageFailed {
                        message,
                        reply: Some(Box::new(reply)),
                    });
                }
                progress => self.events.send(ChainEvent::Reply(progress)).await,
            };
            if forwarded.is_err() {
                // Nobody listens: dropping the reply's events stops it, keeping what arrived.
                return Err(ChainEnd::Stopped { node_id: None });
            }
        }
        Err(ChainEnd::StorageFailed {
            message: "the reply ended without reporting its outcome".to_owned(),
            reply: None,
        })
    }
}

/// Reads the turn `choice` makes in `session`, whose reply goes under its head.
fn read_turn(
    ctx: &ChatContext,
    db: Database,
    session_id: &str,
    session: &Session,
    overrides: &TurnOverrides,
    choice: Choice,
) -> Result<PreparedTurn, ChatError> {
    let Choice {
        speaker,
        elapsed,
        change,
    } = choice;
    let prompt = load_turn_prompt(ctx, &db, session_id, session, Some(&speaker), overrides)?;
    let sampling = sampling_presets::resolve(&db, Some(session_id), &ctx.sampling_overrides)?;
    let name = db.load_character_name(&speaker)?;
    let storage = ReplyStorage {
        session_id: session_id.to_owned(),
        parent: session.tree.head(),
        original: None,
        group: Some(GroupReply {
            speaker: speaker.clone(),
            snapshot: ActionValueSnapshot::of(&session.characters),
            change,
        }),
        db,
    };
    Ok(PreparedTurn {
        speaker,
        name,
        elapsed,
        storage,
        prompt,
        sampling,
    })
}

fn unreadable(error: impl std::error::Error) -> ChainEnd {
    ChainEnd::StorageFailed {
        message: error_chain(&error),
        reply: None,
    }
}

/// Whether a stop was asked for, taking the request when it was.
async fn stop_requested(stop: &StopHandle) -> bool {
    tokio::select! {
        biased;
        () = stop.stopped() => true,
        () = std::future::ready(()) => false,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use adamantine_core::character::{CharacterCard, CharacterId};
    use adamantine_core::config::{Auth, CliOverrides, GroupChatConfig};
    use adamantine_core::group_chat::{ActionValueSnapshot, CharacterAttachment, ChatMode};
    use adamantine_core::sampling::SamplingOverrides;
    use adamantine_core::session::{Message, Role, Session};
    use adamantine_protocol::client::ApiClient;
    use adamantine_storage::db::Database;
    use tokio::time::timeout;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::chat::tests::{FAIL_HEAD_UPDATES, api_url, context_at, sse_body, stalled_stream};
    use crate::chat::{
        ChatConnection, ChatContext, ChatError, ChatEvent, ServerReports, StopHandle,
        TurnOverrides, store_unsaved_reply, system_clock,
    };
    use crate::presets::PresetLibrary;
    use crate::settings::{Environment, LimitNumber, PromptKind, SettingChange, write_settings};

    const SESSION: &str = "group";
    const WAIT: Duration = Duration::from_secs(10);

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
        db.insert_session(SESSION, &session).unwrap();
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

    async fn events_of(mut chain: Chain) -> Vec<ChainEvent> {
        let mut events = Vec::new();
        while let Some(event) = timeout(WAIT, chain.events.recv()).await.unwrap() {
            events.push(event);
        }
        events
    }

    fn after(text: &str) -> ChainStart<'_> {
        ChainStart::AfterMessage(UserMessage {
            text,
            attachments: &[],
        })
    }

    /// Runs a chain started by `start` in the group against `ctx`, to its end.
    async fn run(ctx: &ChatContext, start: ChainStart<'_>) -> Vec<ChainEvent> {
        let chain = start_chain(
            ctx,
            SESSION,
            start,
            TurnOverrides::default(),
            StopHandle::default(),
        )
        .unwrap();
        events_of(chain).await
    }

    fn speakers(events: &[ChainEvent]) -> Vec<&str> {
        events
            .iter()
            .filter_map(|event| match event {
                ChainEvent::SpeakerStarted { name, .. } => Some(name.as_str()),
                _ => None,
            })
            .collect()
    }

    fn end(events: &[ChainEvent]) -> &ChainEnd {
        match events.last() {
            Some(ChainEvent::Ended(end)) => end,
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

        let events = run(&group.ctx(&api_url(&server)), after("Hello all")).await;

        assert_eq!(speakers(&events), ["Alice", "Bob"]);
        assert_eq!(end(&events), &ChainEnd::TimeBudgetSpent);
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

        run(&group.ctx(&api_url(&server)), after("Hello all")).await;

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

        let events = run(&group.ctx(&api_url(&server)), after("Hello")).await;

        let reply = group.stored().tree.head().unwrap();
        let shape: Vec<String> = events
            .iter()
            .filter(|event| !matches!(event, ChainEvent::Reply(ChatEvent::PromptSent { .. })))
            .map(|event| format!("{event:?}"))
            .collect();
        assert_eq!(
            shape,
            [
                format!(
                    "{:?}",
                    ChainEvent::SpeakerStarted {
                        speaker: group.id("Alice"),
                        name: "Alice".to_owned()
                    }
                ),
                format!(
                    "{:?}",
                    ChainEvent::Reply(ChatEvent::Token("Hi ".to_owned()))
                ),
                format!(
                    "{:?}",
                    ChainEvent::Reply(ChatEvent::Token("there.".to_owned()))
                ),
                format!("{:?}", ChainEvent::ReplyFinished { node_id: reply }),
                format!("{:?}", ChainEvent::Ended(ChainEnd::HandedBack)),
            ]
        );
    }

    #[tokio::test]
    async fn every_member_speaks_at_most_once_a_round_and_then_no_member_is_eligible() {
        let group = group(ChatMode::ActionValue, &[(1.0, 0.0), (1.0, 0.0)], &[]);
        let server = replying(&["Hi."]).await;

        let events = run(&group.ctx(&api_url(&server)), after("Hello")).await;

        let mut spoke = speakers(&events);
        spoke.sort_unstable();
        assert_eq!(spoke, ["Alice", "Bob"]);
        assert_eq!(end(&events), &ChainEnd::NoMemberEligible);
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

        let events = run(&ctx, after("Hello")).await;

        assert_eq!(speakers(&events).len(), 2);
        assert_eq!(end(&events), &ChainEnd::TurnCap);
    }

    /// The context of the group's next turn once `change` is saved from Settings, read back from
    /// `config.toml` as the desktop app reads it.
    fn ctx_after_saving(group: &Group, api_url: &str, change: SettingChange) -> ChatContext {
        let config_path = group.db.path().with_file_name("config.toml");
        write_settings(
            &config_path,
            &Environment::default(),
            &CliOverrides::default(),
            &[change],
        )
        .unwrap();
        let connection = ChatConnection {
            config_path,
            presets: Arc::new(PresetLibrary::builtin()),
            client: ApiClient::new(api_url, false, Auth::None),
            sampling_overrides: SamplingOverrides::default(),
            database_path: group.db.path().to_owned(),
            database_key: None,
            server: ServerReports::default(),
            clock: system_clock(),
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
            SettingChange::Limit(LimitNumber::MaxConsecutiveReplies, "1".to_owned()),
        );

        let events = run(&ctx, after("Hello")).await;

        assert_eq!(speakers(&events).len(), 1);
        assert_eq!(end(&events), &ChainEnd::TurnCap);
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

            run(&ctx, after("Hello")).await;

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

        let events = run(&group.ctx(&api_url(&server)), after("Hello")).await;

        assert_eq!(speakers(&events), ["Bob"]);
        assert_eq!(end(&events), &ChainEnd::NoMemberEligible);
    }

    #[tokio::test]
    async fn with_everyone_muted_the_message_is_posted_and_no_member_is_eligible() {
        for mode in [ChatMode::ActionValue, ChatMode::WeightedRandom] {
            let group = group(mode, &[(0.0, f32::INFINITY), (0.0, 0.0)], &[]);
            let server = replying(&["Hi."]).await;

            let events = run(&group.ctx(&api_url(&server)), after("Hello")).await;

            assert!(speakers(&events).is_empty(), "{mode:?}");
            assert_eq!(end(&events), &ChainEnd::NoMemberEligible, "{mode:?}");
            assert_eq!(completions(&server).await, 0);
            assert_eq!(group.branch(), [(Role::User, None, "Hello".to_owned())]);
        }
    }

    #[tokio::test]
    async fn weighted_random_replies_once_from_a_member_who_is_not_muted_then_hands_back() {
        let group = group(ChatMode::WeightedRandom, &[(0.0, 0.0), (1.0, 5.0)], &[]);
        let server = replying(&["Hi."]).await;

        let events = run(&group.ctx(&api_url(&server)), after("Hello")).await;

        assert_eq!(speakers(&events), ["Bob"]);
        assert_eq!(end(&events), &ChainEnd::HandedBack);
    }

    #[tokio::test]
    async fn directed_posts_the_message_and_hands_back_without_a_reply() {
        let group = group(ChatMode::Directed, &[(1.0, 0.0), (1.0, 0.0)], &[]);
        let server = replying(&["Hi."]).await;

        let events = run(&group.ctx(&api_url(&server)), after("Hello")).await;

        assert!(speakers(&events).is_empty());
        assert_eq!(end(&events), &ChainEnd::HandedBack);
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
            let events = run(&ctx, after(text)).await;
            assert_eq!(end(&events), &ChainEnd::HandedBack);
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
        let mut session = group.stored();
        let reply = session.tree.head().unwrap();
        let parent = session.tree.node(reply).unwrap().parent;
        let sibling = session.tree.push(
            parent,
            Message {
                speaker: Some(group.id("Bob")),
                ..Message::new(Role::Assistant, "B".to_owned())
            },
        );
        session.tree.set_head(Some(reply));
        let mut db = Database::open(group.db.path(), None).unwrap();
        db.save_session(SESSION, &session).unwrap();
        assert_ne!(group.stored().tree.head(), Some(sibling));
        let server = replying(&["Hi."]).await;

        let events = run(&group.ctx(&api_url(&server)), after("next")).await;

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
            ChainStart::Forced {
                speaker: group.id("Alice"),
                message: Some(UserMessage {
                    text: "Alice?",
                    attachments: &[],
                }),
            },
        )
        .await;

        assert_eq!(speakers(&events), ["Alice"]);
        assert_eq!(end(&events), &ChainEnd::HandedBack);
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
    async fn a_forced_turn_without_a_message_posts_nothing_but_the_reply() {
        let group = group(
            ChatMode::Directed,
            &[(1.0, 0.0), (1.0, 0.0)],
            &[(Role::User, None, "Hi")],
        );
        let server = replying(&["Hello."]).await;

        run(
            &group.ctx(&api_url(&server)),
            ChainStart::Forced {
                speaker: group.id("Bob"),
                message: None,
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

        let events = run(&group.ctx(&api_url(&server)), ChainStart::Rerun).await;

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
        let first = run(&ctx, after("Hello")).await;
        assert_eq!(end(&first), &ChainEnd::NoMemberEligible);
        let values_after_the_round = group.action_values();

        let rerun = run(&ctx, ChainStart::Rerun).await;

        let mut spoke = speakers(&rerun);
        spoke.sort_unstable();
        assert_eq!(spoke, ["Alice", "Bob"]);
        assert_eq!(end(&rerun), &ChainEnd::NoMemberEligible);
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
    async fn a_stop_requested_before_the_chain_starts_posts_the_message_and_sends_nothing() {
        let group = group(ChatMode::ActionValue, &[(1.0, 0.0), (1.0, 0.0)], &[]);
        let server = replying(&["Hi."]).await;
        let stop = StopHandle::default();
        stop.stop();

        let chain = start_chain(
            &group.ctx(&api_url(&server)),
            SESSION,
            after("Hello"),
            TurnOverrides::default(),
            stop,
        )
        .unwrap();
        let events = events_of(chain).await;

        assert_eq!(end(&events), &ChainEnd::Stopped { node_id: None });
        assert!(speakers(&events).is_empty());
        assert_eq!(completions(&server).await, 0);
        assert_eq!(group.branch(), [(Role::User, None, "Hello".to_owned())]);
    }

    #[tokio::test]
    async fn stop_ends_the_chain_and_keeps_the_partial_reply_of_its_speaker() {
        let group = group(ChatMode::ActionValue, &[(1.0, 0.0), (1.0, 0.0)], &[]);
        let (url, _closed) = stalled_stream(&["Half a"]).await;
        let stop = StopHandle::default();
        let mut chain = start_chain(
            &group.ctx(&url),
            SESSION,
            after("Hello"),
            TurnOverrides::default(),
            stop.clone(),
        )
        .unwrap();
        loop {
            let event = timeout(WAIT, chain.events.recv()).await.unwrap().unwrap();
            if matches!(event, ChainEvent::Reply(ChatEvent::Token(_))) {
                break;
            }
        }

        stop.stop();
        let events = events_of(chain).await;

        let session = group.stored();
        let partial = session.tree.head().unwrap();
        assert_eq!(
            end(&events),
            &ChainEnd::Stopped {
                node_id: Some(partial)
            }
        );
        assert!(speakers(&events).is_empty(), "no one else starts");
        let branch = group.branch();
        assert_eq!(branch.len(), 2);
        assert_eq!(branch[1].2, "Half a");
        assert!(branch[1].1.is_some());
    }

    #[tokio::test]
    async fn a_stop_while_the_next_speaker_is_prepared_starts_no_one() {
        let group = group(ChatMode::ActionValue, &[(1.0, 0.0), (1.0, 0.5)], &[]);
        let server = replying(&["Hi."]).await;
        let stop = StopHandle::default();
        let mut chain = start_chain(
            &group.ctx(&api_url(&server)),
            SESSION,
            after("Hello"),
            TurnOverrides::default(),
            stop.clone(),
        )
        .unwrap();
        // The chain reads the next speaker's turn on the blocking pool once the first reply is
        // stored, so on this single-threaded runtime the stop lands while it does.
        loop {
            let event = timeout(WAIT, chain.events.recv()).await.unwrap().unwrap();
            if matches!(event, ChainEvent::ReplyFinished { .. }) {
                break;
            }
        }

        stop.stop();
        let events = events_of(chain).await;

        assert!(speakers(&events).is_empty(), "{events:?}");
        assert_eq!(end(&events), &ChainEnd::Stopped { node_id: None });
        assert_eq!(completions(&server).await, 1);
    }

    #[tokio::test]
    async fn a_reply_that_could_not_be_stored_changes_the_action_values_once_it_is_stored() {
        // Alice speaks first, her turn taking no time: her action value becomes 1.
        let group = group(ChatMode::ActionValue, &[(1.0, 0.0), (1.0, 0.5)], &[]);
        let (url, _closed) = stalled_stream(&["Half a"]).await;
        let stop = StopHandle::default();
        let ctx = group.ctx(&url);
        let mut chain = start_chain(
            &ctx,
            SESSION,
            after("Hello"),
            TurnOverrides::default(),
            stop.clone(),
        )
        .unwrap();
        loop {
            let event = timeout(WAIT, chain.events.recv()).await.unwrap().unwrap();
            if matches!(event, ChainEvent::Reply(ChatEvent::Token(_))) {
                break;
            }
        }
        group.db.execute_batch(FAIL_HEAD_UPDATES).unwrap();
        stop.stop();
        let events = events_of(chain).await;
        let ChainEnd::StorageFailed {
            reply: Some(reply), ..
        } = end(&events)
        else {
            panic!("the reply is not stored: {events:?}");
        };
        group
            .db
            .execute_batch("DROP TRIGGER fail_head_updates;")
            .unwrap();

        store_unsaved_reply(&ctx, reply).unwrap();

        assert_eq!(group.branch()[1].1.as_deref(), Some("Alice"));
        close(&group.action_values(), &[1.0, 0.5]);
    }

    #[tokio::test]
    async fn a_stream_error_ends_the_chain_and_keeps_the_message() {
        let group = group(ChatMode::ActionValue, &[(1.0, 0.0), (1.0, 0.0)], &[]);
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(ResponseTemplate::new(500).set_body_string("model crashed"))
            .mount(&server)
            .await;

        let events = run(&group.ctx(&api_url(&server)), after("Hello")).await;

        assert!(
            matches!(
                end(&events),
                ChainEnd::StreamError { status: Some(500), body_excerpt, .. }
                    if body_excerpt == "model crashed"
            ),
            "{events:?}"
        );
        assert_eq!(speakers(&events).len(), 1);
        assert_eq!(group.branch(), [(Role::User, None, "Hello".to_owned())]);
    }

    #[tokio::test]
    async fn a_chain_is_refused_outside_a_group_and_a_forced_speaker_outside_the_cast() {
        let group = group(ChatMode::ActionValue, &[(1.0, 0.0), (1.0, 0.0)], &[]);
        let mut db = Database::open(group.db.path(), None).unwrap();
        db.insert_session("solo", &Session::default()).unwrap();
        let ctx = group.ctx("http://127.0.0.1:9/v1");
        let start = |session: &str, start: ChainStart<'_>| {
            start_chain(
                &ctx,
                session,
                start,
                TurnOverrides::default(),
                StopHandle::default(),
            )
            .map(|_| ())
        };

        let solo = start("solo", after("Hello"));
        let outsider = start(
            SESSION,
            ChainStart::Forced {
                speaker: group.id("Carol"),
                message: Some(UserMessage {
                    text: "Carol?",
                    attachments: &[],
                }),
            },
        );

        assert!(matches!(solo, Err(ChatError::NotAGroup { .. })), "{solo:?}");
        assert!(
            matches!(outsider, Err(ChatError::SpeakerNotInCast { .. })),
            "{outsider:?}"
        );
        assert!(group.branch().is_empty(), "nothing is posted");
    }
}
