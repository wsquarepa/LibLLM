//! Sending a message and streaming the reply, with every change persisted before the event that
//! announces it.
//!
//! [`send`] stores the user message, then streams the reply on the caller's tokio runtime and
//! reports it as [`ChatEvent`]s. A generation that gets as far as sending its prompt first
//! reports [`ChatEvent::PromptSent`] once the server accepts the request. Each generation ends
//! with exactly one terminal event ([`ChatEvent::Finished`], [`ChatEvent::Failed`],
//! [`ChatEvent::EmptyReply`], [`ChatEvent::ReplyRemovedByRules`], [`ChatEvent::Stopped`] or
//! [`ChatEvent::StorageFailed`]) and then the channel closes.

mod group_turn;
pub mod one_shot;
pub mod turn_chain;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use adamantine_config::ConfigError;
use adamantine_core::author_note::AuthorNote;
use adamantine_core::character::CharacterId;
use adamantine_core::config::{Config, FilesConfig, GroupChatConfig, SummarizationConfig};
use adamantine_core::context::ContextManager;
use adamantine_core::crypto::DerivedKey;
use adamantine_core::files::build_snapshot_body;
use adamantine_core::group_chat::{
    ActionValueChange, ActionValueSnapshot, ActionValueSnapshotError,
};
use adamantine_core::preset::{ContextPreset, InstructPreset, ReasoningPreset};
use adamantine_core::regex_rules::RegexRule;
use adamantine_core::sampling::{SamplingOverrides, SamplingParams};
use adamantine_core::segmented_text::SegmentedText;
use adamantine_core::session::{Message, Node, NodeId, Role, Session};
use adamantine_core::system_block::SystemBlockInputs;
use adamantine_core::text::error_chain;
use adamantine_core::thought::{
    measured_thought_seconds, normalize_assistant_content, split_first_think_block,
};
use adamantine_protocol::ApiError;
use adamantine_protocol::client::{ApiClient, StreamToken};
use adamantine_protocol::tokenizer::{HeuristicTokenizer, TokenCounter, TokenizerBackend};
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use thiserror::Error;
use tokio::sync::{Notify, mpsc};

use crate::attachments::Attachment;
use crate::branches;
use crate::characters::{DeletedCast, deleted_cast};
use crate::chat::group_turn::{GroupTurnSettings, group_reply, load_group_turn};
use crate::presets::PresetLibrary;
use crate::prompt::{Activation, TurnPresets, TurnPrompt, global_worldbook_ids, session_card};
use crate::sessions::likely_next_speaker;
use crate::{regex_rules, sampling_presets};

const EVENT_BUFFER: usize = 64;
const TOKEN_BUFFER: usize = 32;
const BODY_EXCERPT_CHARS: usize = 500;
/// A server context size below this is taken for a misreport and ignored, as 3.x did.
const MIN_SERVER_CONTEXT_SIZE: usize = 1024;

/// Where a generation reads the time at which each fragment of a reply arrives, which is what
/// the model's thinking is measured by.
pub type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

/// The clock of the running process.
pub fn system_clock() -> Clock {
    Arc::new(Instant::now)
}

/// Everything a generation needs that outlives one message: where the data is and how to talk to
/// the model. Cloning is cheap enough to do per message.
#[derive(Clone)]
pub struct ChatContext {
    pub database_path: PathBuf,
    /// The key of an encrypted data directory. The generation opens its own connection, so the
    /// caller's database handle stays usable while a reply streams.
    pub database_key: Option<DerivedKey>,
    pub client: ApiClient,
    pub instruct_preset: InstructPreset,
    pub reasoning_preset: Option<ReasoningPreset>,
    /// The active Context preset, whose story string renders the system block.
    pub context_preset: ContextPreset,
    pub sampling_overrides: SamplingOverrides,
    /// The config's `worldbooks` entries, naming the global World books, which apply to every
    /// session ahead of a session's own. They are UUIDs once the config rewrite after the World
    /// book migration has succeeded; until then a 3.x name can only be resolved against the
    /// stored books, so they are resolved when the turn's prompt is loaded.
    pub worldbooks: Vec<String>,
    /// The regex rules stored in the database, in order, read for each turn. Those of the
    /// prompt-send scope rewrite the text sent.
    pub regex: Vec<RegexRule>,
    /// The config's `[files]` settings, which decide whether `@` tokens that name a message's
    /// own attachments are sent as `[basename]`.
    pub files: FilesConfig,
    /// The most tokens a prompt may take. The oldest messages are left out until it fits.
    pub context_limit: usize,
    pub token_counter: TokenCounter,
    pub clock: Clock,
    /// The config's `[summarization]` section, which says when and how the branch is condensed.
    pub summarization: SummarizationConfig,
    /// The config's `[group_chat]` section: the speaker nudge and the turn chain's cap.
    pub group_chat: GroupChatConfig,
}

impl ChatContext {
    /// The client summary requests go to: the main one, at `[summarization] api_url` when that
    /// is set.
    pub(crate) fn summarization_client(&self) -> ApiClient {
        match self
            .summarization
            .api_url
            .as_deref()
            .map(str::trim)
            .filter(|url| !url.is_empty())
        {
            Some(url) => self.client.at_base_url(url),
            None => self.client.clone(),
        }
    }
}

/// What the startup probes have learned about the server so far.
#[derive(Clone, Default)]
pub struct ServerReports {
    /// The counter the tokenizer probe chose. Until it has answered, prompts are measured with
    /// the character-based estimate.
    pub token_counter: Option<TokenCounter>,
    /// The context the server reported. The prompt is held to the smaller of it and the config's
    /// `summarization.context_size`, and a report under 1024 tokens is ignored.
    pub context_size: Option<usize>,
}

/// Everything a [`ChatContext`] is built from but `config.toml` and the stored regex rules, which
/// are read again for each turn, so a change to the presets the config chooses, its World books,
/// its context size or the rules applies from the next turn.
#[derive(Clone)]
pub struct ChatConnection {
    /// The `config.toml` to read. It is resolved by the caller, because a test process pins
    /// the data directory per thread and the read runs on another.
    pub config_path: PathBuf,
    pub presets: Arc<PresetLibrary>,
    pub client: ApiClient,
    pub sampling_overrides: SamplingOverrides,
    pub database_path: PathBuf,
    pub database_key: Option<DerivedKey>,
    pub server: ServerReports,
    pub clock: Clock,
}

impl ChatConnection {
    /// Reads `config.toml` and the stored regex rules and builds the context of a turn from them.
    /// This blocks on the file and the database, so call it off the UI thread. Errors with
    /// [`ChatError::Config`] when the file cannot be read or parsed, or [`ChatError::Storage`]
    /// when the rules cannot be read.
    pub fn read_context(&self) -> Result<ChatContext, ChatError> {
        let config = adamantine_config::load_at(&self.config_path).map_err(ChatError::Config)?;
        let db = Database::open_current(&self.database_path, self.database_key.as_ref())?;
        Ok(self.context(&config, regex_rules::rules(&db)?))
    }

    /// The context of a turn under `config` and `regex`, with the presets of the library that
    /// `config` chooses.
    fn context(&self, config: &Config, regex: Vec<RegexRule>) -> ChatContext {
        ChatContext {
            database_path: self.database_path.clone(),
            database_key: self.database_key.clone(),
            client: self.client.clone(),
            instruct_preset: self.presets.instruct(config).preset.clone(),
            reasoning_preset: Some(self.presets.reasoning(config).preset.clone()),
            context_preset: self.presets.context(config).preset.clone(),
            sampling_overrides: self.sampling_overrides.clone(),
            worldbooks: config.worldbooks.clone(),
            regex,
            files: config.files.clone(),
            context_limit: context_limit(
                config.summarization.context_size,
                self.server.context_size,
            ),
            token_counter: self
                .server
                .token_counter
                .clone()
                .unwrap_or_else(estimating_token_counter),
            clock: self.clock.clone(),
            summarization: config.summarization.clone(),
            group_chat: config.group_chat.clone(),
        }
    }
}

/// The configured context size, lowered to the server's when the server reports a smaller one.
fn context_limit(configured: usize, server: Option<usize>) -> usize {
    match server {
        Some(size) if size >= MIN_SERVER_CONTEXT_SIZE => size.min(configured),
        _ => configured,
    }
}

/// A counter that estimates from the character count, for use until the server's tokenizer has
/// been probed.
pub(crate) fn estimating_token_counter() -> TokenCounter {
    TokenCounter::new_with_backend(TokenizerBackend::Heuristic(HeuristicTokenizer::standard()))
}

/// What a generation reports, in order.
#[derive(Debug, Clone, PartialEq)]
pub enum ChatEvent {
    /// The server accepted the prompt, fitted to the context: `activations` are its Active
    /// entries, in injection order. Comes once, before the reply's first fragment, and never for
    /// a request the server did not accept.
    PromptSent { activations: Vec<Activation> },
    /// A fragment of the reply.
    Token(String),
    /// A fragment of the model's thinking, split from the reply by the reasoning preset.
    ReasoningToken(String),
    /// The closing marker arrived. Subsecond thinking has no recorded duration.
    ReasoningFinished { seconds: Option<u32> },
    /// The reply is complete and stored as this node.
    Finished { node_id: NodeId },
    /// The request completed without reply text. No reply node exists.
    EmptyReply,
    /// The request completed with reply text, and the prompt receive rules removed all of it. No
    /// reply node exists.
    ReplyRemovedByRules,
    /// The request did not complete. The user message stays stored; no reply node exists.
    /// `status` is the HTTP status when the server answered, and `body_excerpt` its body, or
    /// the connection error text when it did not.
    Failed {
        url: String,
        status: Option<u16>,
        body_excerpt: String,
    },
    /// Generation was stopped. The partial reply is stored as this node, or `None` when nothing
    /// had arrived yet so there is nothing to keep.
    Stopped { node_id: Option<NodeId> },
    /// A reply could not be stored. What had streamed so far is not saved, and `reply` can store
    /// it later (see [`store_unsaved_reply`]).
    StorageFailed {
        message: String,
        reply: UnsavedReply,
    },
}

/// A reply that arrived but could not be stored: the message as it would have been stored, where
/// in its session, and the change to the action values a group reply is stored with.
#[derive(Debug, Clone, PartialEq)]
pub struct UnsavedReply {
    session_id: String,
    parent: Option<NodeId>,
    message: Message,
    change: Option<ActionValueChange>,
}

/// Which neighbour of a message to move to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Previous,
    Next,
}

#[derive(Debug, Error)]
pub enum ChatError {
    #[error("a message cannot be empty")]
    EmptyMessage,
    #[error("session not found: {id}")]
    SessionNotFound { id: String },
    #[error("nothing to retry: the session's last message is not from the user")]
    NothingToRetry,
    #[error("There is no assistant reply to continue.")]
    NothingToContinue,
    #[error("message {id} does not exist in the session")]
    NodeNotFound { id: NodeId },
    #[error("message {node_id} is not a reply to a user message, so it cannot be regenerated")]
    NotRetryable { node_id: NodeId },
    #[error(
        "message {node_id} is a {role} message, and only user and assistant messages can be edited"
    )]
    NotEditable { node_id: NodeId, role: Role },
    #[error("message {node_id} has no sibling to go to in direction {direction:?}")]
    NoSibling {
        node_id: NodeId,
        direction: Direction,
    },
    /// Every character of the session is a deleted character, so no reply can be asked for
    /// until another character is chosen for it.
    #[error("{0}")]
    CharacterDeleted(DeletedCast),
    /// A turn chain was asked of a chat that is not a group.
    #[error("session {id} is not a group chat, so it has no turn chain")]
    NotAGroup { id: String },
    /// The action values a group reply records from before its turn cannot be read.
    #[error("the action values recorded with message {node_id} cannot be read")]
    UnreadableSnapshot {
        node_id: NodeId,
        #[source]
        source: ActionValueSnapshotError,
    },
    /// The character who wrote a group reply was deleted, so the reply cannot be retried or
    /// continued by them.
    #[error("{name:?}, who wrote this reply, was deleted, so they cannot write it again")]
    SpeakerDeleted { name: String },
    /// A forced turn, or a retried or continued reply, names a speaker the group's cast does not
    /// hold.
    #[error("character {speaker} is not in this group's cast")]
    SpeakerNotInCast { speaker: CharacterId },
    #[error("chat storage failed")]
    Storage(#[source] DbError),
    #[error("the settings could not be read")]
    Config(#[source] ConfigError),
}

impl From<DbError> for ChatError {
    fn from(error: DbError) -> Self {
        match error {
            DbError::SessionNotFound { id } => Self::SessionNotFound { id },
            other => Self::Storage(other),
        }
    }
}

/// Ends an in-flight generation, or cancels condensing. Cloning shares the same handle.
#[derive(Clone, Debug, Default)]
pub struct StopHandle(Arc<Notify>);

impl StopHandle {
    pub fn stop(&self) {
        self.0.notify_one();
    }

    /// Resolves once [`Self::stop`] is called, or at once when it already was.
    pub(crate) async fn stopped(&self) {
        self.0.notified().await;
    }
}

/// A started generation. It is stopped through the [`StopHandle`] its caller passed to [`send`] or
/// [`retry`] or [`continue_reply`].
pub struct Generation {
    pub events: mpsc::Receiver<ChatEvent>,
    /// The last stored message in the prompt that was sent.
    pub prompt_head: NodeId,
}

/// Stores a file snapshot of each of `attachments`, in order, then `user_text` as it is, as the
/// next messages of the session's visible branch, and starts streaming the reply to it. No file
/// is read: each snapshot stores the text its attachment was read with.
///
/// The prompt is built before anything is stored, and storing is done before this returns, all
/// or nothing, so an error means nothing was stored. Must be called from within a tokio
/// runtime, which also runs the stream. `stop` is supplied by the caller so that a stop requested
/// while this call is still storing is not lost: a generation whose handle was already stopped
/// ends as soon as it starts, with [`ChatEvent::Stopped`] and no reply. Errors with
/// [`ChatError::EmptyMessage`] for a blank message, [`ChatError::SessionNotFound`] for an unknown
/// session, [`ChatError::CharacterDeleted`] for a session whose every character is a deleted
/// character, and [`ChatError::Storage`] when the database cannot be read or written.
pub fn send(
    ctx: &ChatContext,
    session_id: &str,
    user_text: &str,
    attachments: &[Attachment],
    stop: StopHandle,
) -> Result<Generation, ChatError> {
    if user_text.trim().is_empty() {
        return Err(ChatError::EmptyMessage);
    }
    let (db, mut session) = open_session(ctx, session_id)?;
    let head = session.tree.head();
    let (user_node, nodes) = push_nodes(
        &mut session,
        head,
        snapshot_messages(attachments),
        Message::new(Role::User, user_text.to_owned()),
    );
    store_and_answer(ctx, db, &session, session_id, user_node, &nodes, stop)
}

/// Builds the prompt that answers `user_node` in `session`, where `nodes`, which end with it, are
/// pushed but not yet stored; then stores `nodes` and starts streaming the reply. The prompt is
/// built before anything is stored, and storing is all or nothing, so an error means nothing was
/// stored.
pub(crate) fn store_and_answer(
    ctx: &ChatContext,
    mut db: Database,
    session: &Session,
    session_id: &str,
    user_node: NodeId,
    nodes: &[Node],
    stop: StopHandle,
) -> Result<Generation, ChatError> {
    let prepared = prepare_generation(
        ctx,
        &db,
        session,
        session_id,
        ReplyTarget::Answer(user_node),
    )?;
    db.append_nodes(session_id, nodes)?;
    Ok(start_prepared(ctx, db, session_id, prepared, stop))
}

/// The messages a send of `user_text` with `attachments` stores, in order: a file snapshot of
/// each attachment, then `user_text` as it is.
pub fn sent_messages(user_text: &str, attachments: &[Attachment]) -> Vec<Message> {
    let mut messages = snapshot_messages(attachments);
    messages.push(Message::new(Role::User, user_text.to_owned()));
    messages
}

/// A file snapshot of each of `attachments`, in order, holding the text it was read with.
pub(crate) fn snapshot_messages(attachments: &[Attachment]) -> Vec<Message> {
    attachments
        .iter()
        .map(|attachment| {
            Message::new(
                Role::System,
                build_snapshot_body(attachment.basename(), attachment.text()),
            )
        })
        .collect()
}

/// Generates a reply to the user message that ends the session's visible branch, without adding
/// a message. This is how a reply that failed is tried again: the message stayed stored.
///
/// Same events and storage order as [`send`]. Errors with [`ChatError::NothingToRetry`] when the
/// branch does not end with a user message, plus the errors of [`send`] other than
/// [`ChatError::EmptyMessage`].
pub fn retry(
    ctx: &ChatContext,
    session_id: &str,
    stop: StopHandle,
) -> Result<Generation, ChatError> {
    let (db, session) = open_session(ctx, session_id)?;
    let user_node = session
        .tree
        .head()
        .filter(|&head| {
            session
                .tree
                .node(head)
                .is_some_and(|node| node.message.role == Role::User)
        })
        .ok_or(ChatError::NothingToRetry)?;
    start_generation(
        ctx,
        db,
        session,
        session_id,
        ReplyTarget::Answer(user_node),
        stop,
    )
}

/// Extends the head assistant reply and stores the combined text as a sibling. The original
/// stays stored even if the generation is stopped or fails.
///
/// In a group the prompt is that of the member the speaker mode would most likely choose, and
/// the reply keeps whatever speaker it records; a group reply by a recorded speaker is continued
/// by them through [`turn_chain::continue_group_reply`].
///
/// Errors for an unknown or unreadable session, or a head that is not an assistant reply. The
/// returned generation shares the storage and stop rules of [`retry`].
pub fn continue_reply(
    ctx: &ChatContext,
    session_id: &str,
    stop: StopHandle,
) -> Result<Generation, ChatError> {
    let (db, session) = open_session(ctx, session_id)?;
    let reply = session
        .tree
        .head()
        .and_then(|head| session.tree.node(head))
        .filter(|node| node.message.role == Role::Assistant)
        .ok_or(ChatError::NothingToContinue)?;
    let target = ReplyTarget::Continue {
        head: reply.id,
        parent: reply.parent,
        original: reply.message.clone(),
    };
    start_generation(ctx, db, session, session_id, target, stop)
}

/// Whether the counter's tokenizer has answered every count asked of it so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TokenizerState {
    #[default]
    Answering,
    Failed,
}

/// The size of a prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PromptTokens {
    pub count: usize,
    /// What to pass to the next count made with the same counter.
    pub state: TokenizerState,
    /// How many of the oldest messages were left out to count it. Passing it to the next count of
    /// the same session saves tokenize requests.
    pub dropped: usize,
}

/// The prompt [`send`] would build, read from the database and not yet counted.
pub struct NextPrompt {
    prompt: TurnPrompt,
    token_counter: TokenCounter,
    context_limit: usize,
}

impl NextPrompt {
    /// `prompt`, to be fitted to and counted against `ctx`'s context.
    pub(crate) fn new(ctx: &ChatContext, prompt: TurnPrompt) -> Self {
        Self {
            prompt,
            token_counter: ctx.token_counter.clone(),
            context_limit: ctx.context_limit,
        }
    }

    /// The most tokens the prompt may take, which sending it would trim it to.
    pub fn context_limit(&self) -> usize {
        self.context_limit
    }

    /// The text of the prompt with its `dropped` oldest messages left out, as
    /// [`PromptTokens::dropped`] reports them, with what the presets contribute marked as theirs.
    pub fn segments(&self, dropped: usize) -> SegmentedText {
        self.prompt.render_segments(dropped).0
    }

    /// The tokens of the prompt as sending it would fit it to the context, counted with the
    /// counter that would fit it.
    ///
    /// When the tokenizer cannot count, sending leaves nothing out, so the answer is the
    /// character estimate of the whole prompt. A [`TokenizerState::Failed`] tokenizer is not
    /// asked, because each failed request is logged as an error. `last_drop` is
    /// [`PromptTokens::dropped`] of the session's previous count, or 0; it affects only how many
    /// requests this one makes.
    pub async fn token_count(&self, state: TokenizerState, last_drop: usize) -> PromptTokens {
        if state == TokenizerState::Answering {
            match self.fitted_token_count(last_drop).await {
                Ok((count, dropped)) => {
                    return PromptTokens {
                        count,
                        state,
                        dropped,
                    };
                }
                Err(error) => {
                    tracing::warn!(result = "fallback_estimate", error = %error_chain(&error), "chat.prompt.count");
                }
            }
        }
        PromptTokens {
            count: self
                .token_counter
                .heuristic_count(&self.prompt.render(0).text, 1),
            state: TokenizerState::Failed,
            dropped: 0,
        }
    }

    /// The tokens of the fitted prompt, and how many messages fitting it leaves out.
    async fn fitted_token_count(&self, last_drop: usize) -> Result<(usize, usize), ApiError> {
        let dropped = self
            .prompt
            .drop_to_fit(&self.token_counter, self.context_limit, last_drop)
            .await?;
        let count = self
            .token_counter
            .count_authoritative(&self.prompt.render(dropped).text)
            .await?;
        Ok((count, dropped))
    }
}

/// Reads what [`send`] would build its prompt from if `draft` were sent in `session_id` now, or,
/// when `editing` names a user message, what an edit of it to `draft` would: the branch then ends
/// above that message and its file snapshots, whose files the caller counts with its own. A
/// blank `draft`, which cannot be sent, leaves the branch as the whole history. Nothing is
/// stored.
///
/// This blocks on the database, so call it off the UI thread. Errors with
/// [`ChatError::SessionNotFound`] for an unknown session, [`ChatError::NodeNotFound`] for an
/// unknown `editing`, and [`ChatError::Storage`] when the database, or a card, persona or world
/// book the prompt names, cannot be read.
pub fn next_prompt(
    ctx: &ChatContext,
    session_id: &str,
    draft: &str,
    editing: Option<NodeId>,
) -> Result<NextPrompt, ChatError> {
    let (db, mut session) = open_session(ctx, session_id)?;
    if let Some(node_id) = editing {
        let start = branches::snapshot_run(&session, node_id)
            .first()
            .copied()
            .unwrap_or(node_id);
        let parent = session
            .tree
            .node(start)
            .ok_or(ChatError::NodeNotFound { id: start })?
            .parent;
        session.tree.set_head(parent);
    }
    if !draft.trim().is_empty() {
        let head = session.tree.head();
        session
            .tree
            .push(head, Message::new(Role::User, draft.to_owned()));
    }
    Ok(NextPrompt::new(
        ctx,
        load_turn_prompt(
            ctx,
            &db,
            session_id,
            &session,
            None,
            &TurnOverrides::default(),
        )?,
    ))
}

/// What one run sets for its own turns alone, as `admc`'s `-r` and `--note` give it. The desktop
/// app sets none.
#[derive(Clone, Debug, Default)]
pub struct TurnOverrides {
    /// Replaces the system slot, winning over the card's own.
    pub system_prompt: Option<String>,
    /// Replaces the session's author's note: `Some(None)` sends none.
    pub author_note: Option<Option<AuthorNote>>,
}

/// The one way a turn's prompt is read, for sending it and for counting it. `session` is the
/// stored session `session_id` as the turn sees it, possibly with unsent messages added or its
/// head moved.
///
/// In a group the prompt is the turn prompt of `speaker` (see [`load_group_turn`]). Without a
/// speaker it is that of the member the speaker mode would most likely choose
/// ([`likely_next_speaker`]), or, when the mode chooses none (Directed, or no member eligible),
/// of the first member, which only counting and condensing ask for. Outside a group `speaker` is
/// not read.
pub(crate) fn load_turn_prompt(
    ctx: &ChatContext,
    db: &Database,
    session_id: &str,
    session: &Session,
    speaker: Option<&CharacterId>,
    overrides: &TurnOverrides,
) -> Result<TurnPrompt, DbError> {
    let linked = db.session_system_prompt(session_id)?;
    let global_worldbooks = global_worldbook_ids(&ctx.worldbooks, db)?;
    let context = ContextManager::new(ctx.context_limit);
    let presets = TurnPresets {
        instruct: &ctx.instruct_preset,
        reasoning: ctx.reasoning_preset.as_ref(),
        context: &ctx.context_preset,
    };
    let group_speaker = session.is_group().then(|| {
        speaker
            .cloned()
            .or_else(|| likely_next_speaker(session))
            .or_else(|| session.characters.first().map(|member| member.id.clone()))
    });
    let prompt = match group_speaker.flatten() {
        Some(speaker) => load_group_turn(
            session,
            db,
            &speaker,
            &GroupTurnSettings {
                context: &context,
                global_worldbooks: &global_worldbooks,
                regex: &ctx.regex,
                presets,
                linked_prompt: &linked.content,
                run_override: overrides.system_prompt.as_deref(),
                nudge: &ctx.group_chat.nudge_prompt,
            },
        )?,
        None => {
            let card = session_card(session, Some(db))?;
            TurnPrompt::load(
                session,
                Some(db),
                &context,
                &global_worldbooks,
                &ctx.regex,
                &presets,
                &SystemBlockInputs {
                    linked_prompt: &linked.content,
                    card: card.as_ref(),
                    group: None,
                    persona: None,
                    run_override: overrides.system_prompt.as_deref(),
                },
            )?
        }
    };
    let prompt = prompt.with_files(&ctx.files);
    Ok(match &overrides.author_note {
        Some(note) => prompt.with_session_note(note.clone()),
        None => prompt,
    })
}

pub(crate) fn open_session(
    ctx: &ChatContext,
    session_id: &str,
) -> Result<(Database, Session), ChatError> {
    let db = Database::open_current(&ctx.database_path, ctx.database_key.as_ref())?;
    let session = load_existing(&db, session_id)?;
    Ok((db, session))
}

pub(crate) fn load_existing(db: &Database, session_id: &str) -> Result<Session, ChatError> {
    if !db.session_exists(session_id)? {
        return Err(ChatError::SessionNotFound {
            id: session_id.to_owned(),
        });
    }
    Ok(db.load_session(session_id)?)
}

pub(crate) enum ReplyTarget {
    Answer(NodeId),
    Continue {
        head: NodeId,
        parent: Option<NodeId>,
        original: Message,
    },
}

pub(crate) fn start_generation(
    ctx: &ChatContext,
    db: Database,
    session: Session,
    session_id: &str,
    target: ReplyTarget,
    stop: StopHandle,
) -> Result<Generation, ChatError> {
    let prepared = prepare_generation(ctx, &db, &session, session_id, target)?;
    Ok(start_prepared(ctx, db, session_id, prepared, stop))
}

/// What a generation is started with once everything it reads has been read.
struct PreparedGeneration {
    prompt_head: NodeId,
    parent: Option<NodeId>,
    original: Option<Message>,
    prompt: TurnPrompt,
    reasoning: Option<ReasoningPreset>,
    sampling: SamplingParams,
}

/// Builds the prompt of the reply to `target` in `session` as it is in memory, and resolves the
/// sampling of `session_id`. Writes nothing. Errors with [`ChatError::CharacterDeleted`] when
/// every character of the session is a deleted character.
fn prepare_generation(
    ctx: &ChatContext,
    db: &Database,
    session: &Session,
    session_id: &str,
    target: ReplyTarget,
) -> Result<PreparedGeneration, ChatError> {
    if let Some(cast) = deleted_cast(session, db)? {
        return Err(ChatError::CharacterDeleted(cast));
    }
    let prompt = load_turn_prompt(
        ctx,
        db,
        session_id,
        session,
        None,
        &TurnOverrides::default(),
    )?;
    let (prompt_head, parent, original, prompt, reasoning) = match target {
        ReplyTarget::Answer(head) => (head, Some(head), None, prompt, ctx.reasoning_preset.clone()),
        ReplyTarget::Continue {
            head,
            parent,
            original,
        } => (head, parent, Some(original), prompt.continuing(), None),
    };
    let sampling = sampling_presets::resolve(db, Some(session_id), &ctx.sampling_overrides)?;
    Ok(PreparedGeneration {
        prompt_head,
        parent,
        original,
        prompt,
        reasoning,
        sampling,
    })
}

/// Starts streaming `prepared`, storing the reply through `db`.
fn start_prepared(
    ctx: &ChatContext,
    db: Database,
    session_id: &str,
    prepared: PreparedGeneration,
    stop: StopHandle,
) -> Generation {
    let storage = ReplyStorage {
        db,
        session_id: session_id.to_owned(),
        parent: prepared.parent,
        original: prepared.original,
        group: None,
    };
    Generation {
        events: spawn_reply(
            ctx,
            storage,
            prepared.prompt,
            prepared.reasoning,
            prepared.sampling,
            stop,
        ),
        prompt_head: prepared.prompt_head,
    }
}

/// Streams the reply to `prompt` on the caller's tokio runtime, storing it through `storage`, and
/// returns its events as [`send`] describes them.
pub(crate) fn spawn_reply(
    ctx: &ChatContext,
    storage: ReplyStorage,
    prompt: TurnPrompt,
    reasoning: Option<ReasoningPreset>,
    sampling: SamplingParams,
    stop: StopHandle,
) -> mpsc::Receiver<ChatEvent> {
    let (events_tx, events) = mpsc::channel(EVENT_BUFFER);
    let task = GenerationTask {
        storage,
        prompt,
        token_counter: ctx.token_counter.clone(),
        context_limit: ctx.context_limit,
        client: ctx.client.clone(),
        sampling,
        reply: ReplyStream::new(reasoning),
        clock: ctx.clock.clone(),
        events: events_tx,
        stop,
    };
    tokio::spawn(task.run());
    events
}

/// Pushes `message` under `parent` and stores the node, the branch choice at its parent, and the
/// new head.
pub(crate) fn append_message(
    db: &mut Database,
    session_id: &str,
    session: &mut Session,
    parent: Option<NodeId>,
    message: Message,
) -> Result<NodeId, DbError> {
    append_messages(db, session_id, session, parent, Vec::new(), message)
}

/// Pushes `preceding` under `parent`, each under the one before, then `message` under the last
/// of them, and stores them all with their branch choices and `message` as the new head, all or
/// nothing. Returns `message`'s id.
pub(crate) fn append_messages(
    db: &mut Database,
    session_id: &str,
    session: &mut Session,
    parent: Option<NodeId>,
    preceding: Vec<Message>,
    message: Message,
) -> Result<NodeId, DbError> {
    let (id, nodes) = push_nodes(session, parent, preceding, message);
    db.append_nodes(session_id, &nodes)?;
    Ok(id)
}

/// Pushes `preceding` under `parent` in `session`'s tree, each under the one before, then
/// `message` under the last of them. Returns `message`'s id and the pushed nodes, in order.
pub(crate) fn push_nodes(
    session: &mut Session,
    parent: Option<NodeId>,
    preceding: Vec<Message>,
    message: Message,
) -> (NodeId, Vec<Node>) {
    let mut nodes = Vec::with_capacity(preceding.len() + 1);
    let mut parent = parent;
    for message in preceding {
        parent = Some(push_node(session, &mut nodes, parent, message));
    }
    let id = push_node(session, &mut nodes, parent, message);
    (id, nodes)
}

/// Pushes `message` under `parent` in `session`'s tree and adds its node to `nodes`.
fn push_node(
    session: &mut Session,
    nodes: &mut Vec<Node>,
    parent: Option<NodeId>,
    message: Message,
) -> NodeId {
    let id = session.tree.push(parent, message.clone());
    nodes.push(Node {
        id,
        parent,
        children: Vec::new(),
        message,
    });
    id
}

enum Outcome {
    Completed,
    Stopped,
    Failed(ApiError),
}

/// Stores `reply` where it would have been stored, as the next message under the one it
/// answers, and makes it the session's head; a group reply's change to the action values is
/// applied with it, to the values as stored then. Blocks on the database, so call it off the UI
/// thread.
///
/// Errors with [`ChatError::SessionNotFound`] when its session is gone,
/// [`ChatError::NodeNotFound`] when the message it answers is gone, and [`ChatError::Storage`]
/// when the database cannot be read or written.
pub fn store_unsaved_reply(ctx: &ChatContext, reply: &UnsavedReply) -> Result<NodeId, ChatError> {
    let (mut db, mut session) = open_session(ctx, &reply.session_id)?;
    if let Some(parent) = reply.parent
        && session.tree.node(parent).is_none()
    {
        return Err(ChatError::NodeNotFound { id: parent });
    }
    let (id, nodes) = push_nodes(
        &mut session,
        reply.parent,
        Vec::new(),
        reply.message.clone(),
    );
    append_nodes(&mut db, &reply.session_id, &nodes, reply.change.as_ref())?;
    Ok(id)
}

/// Stores `nodes` in session `session_id` and, when there is a `change`, applies it to the
/// group's action values as stored, all or nothing.
pub(crate) fn append_nodes(
    db: &mut Database,
    session_id: &str,
    nodes: &[Node],
    change: Option<&ActionValueChange>,
) -> Result<(), DbError> {
    match change {
        Some(change) => db.append_nodes_changing_action_values(session_id, nodes, change),
        None => db.append_nodes(session_id, nodes),
    }
}

/// What storing a reply needs. SQLite calls block, so this moves to the blocking pool to store.
pub(crate) struct ReplyStorage {
    pub(crate) db: Database,
    pub(crate) session_id: String,
    pub(crate) parent: Option<NodeId>,
    pub(crate) original: Option<Message>,
    /// Who gives a group reply, which the stored reply records, and how it changes the action
    /// values; `None` for a reply in a chat that is not a group.
    pub(crate) group: Option<GroupReply>,
}

/// A group reply as it is stored: by `speaker`, recording `snapshot`, the action values from
/// before its turn (none for the retry of a reply that recorded none), and stored together with
/// `change`, which a forced turn does not make.
pub(crate) struct GroupReply {
    pub(crate) speaker: CharacterId,
    pub(crate) snapshot: Option<ActionValueSnapshot>,
    pub(crate) change: Option<ActionValueChange>,
}

impl ReplyStorage {
    /// The message `reply` is stored as: a new reply, or the continued one with what arrived
    /// added to it, rewritten as a whole by the prompt receive rules of `prompt`.
    fn reply_message(&self, reply: &ReplyStream, prompt: &TurnPrompt) -> Message {
        let arrived = reply.stored_content();
        match &self.original {
            Some(original) => Message {
                content: prompt
                    .received_reply(&format!("{}{arrived}", original.content))
                    .into_owned(),
                timestamp: adamantine_core::session::now_iso8601(),
                ..original.clone()
            },
            None => {
                let body = prompt.received_reply(&arrived).into_owned();
                let message = match &self.group {
                    Some(group) => group_reply(&group.speaker, group.snapshot.as_ref(), body),
                    None => Message::new(Role::Assistant, body),
                };
                message.with_thought_seconds(reply.thought_seconds())
            }
        }
    }

    fn unsaved(&self, message: Message) -> UnsavedReply {
        UnsavedReply {
            session_id: self.session_id.clone(),
            parent: self.parent,
            message,
            change: self.group.as_ref().and_then(|group| group.change.clone()),
        }
    }

    /// Stores the reply against the session as it is stored now, not as it was when the request
    /// started: condensing may have spliced a Summary in meanwhile, and the reply's id is the next
    /// free one only in the session read here. Errors with [`DbError::MessageNotFound`] when the
    /// message it answers is gone.
    ///
    /// A group reply's change to the action values is stored with it, applied to the action
    /// values as they are stored then.
    fn append_reply(mut self, message: Message) -> Result<NodeId, DbError> {
        let mut session = self.db.load_session(&self.session_id)?;
        if let Some(parent) = self.parent
            && session.tree.node(parent).is_none()
        {
            return Err(DbError::MessageNotFound {
                session_id: self.session_id,
                node_id: parent,
            });
        }
        let change = self.group.and_then(|group| group.change);
        let (id, nodes) = push_nodes(&mut session, self.parent, Vec::new(), message);
        append_nodes(&mut self.db, &self.session_id, &nodes, change.as_ref())?;
        Ok(id)
    }
}

struct GenerationTask {
    storage: ReplyStorage,
    prompt: TurnPrompt,
    token_counter: TokenCounter,
    context_limit: usize,
    client: ApiClient,
    sampling: SamplingParams,
    reply: ReplyStream,
    clock: Clock,
    events: mpsc::Sender<ChatEvent>,
    stop: StopHandle,
}

impl GenerationTask {
    async fn run(mut self) {
        let outcome = self.stream().await;
        let message = self.storage.reply_message(&self.reply, &self.prompt);
        let terminal = match outcome {
            Outcome::Completed if self.reply.raw().trim().is_empty() => ChatEvent::EmptyReply,
            Outcome::Completed if message.content.trim().is_empty() => {
                ChatEvent::ReplyRemovedByRules
            }
            Outcome::Completed => match store_reply(self.storage, message).await {
                Ok(node_id) => ChatEvent::Finished { node_id },
                Err((error, reply)) => storage_failed(&error, *reply),
            },
            Outcome::Stopped
                if self.reply.raw().is_empty() || message.content.trim().is_empty() =>
            {
                ChatEvent::Stopped { node_id: None }
            }
            Outcome::Stopped => match store_reply(self.storage, message).await {
                Ok(node_id) => ChatEvent::Stopped {
                    node_id: Some(node_id),
                },
                Err((error, reply)) => storage_failed(&error, *reply),
            },
            Outcome::Failed(error) => self.failure_event(&error),
        };
        // A receiver that is gone has nobody left to tell.
        self.events.send(terminal).await.ok();
    }

    /// Reads the reply until the request ends, the generation is stopped, or nobody listens.
    async fn stream(&mut self) -> Outcome {
        let stop_tokens = self.prompt.stop_sequences();
        let stop_refs: Vec<&str> = stop_tokens.iter().map(String::as_str).collect();
        let (token_tx, mut token_rx) = mpsc::channel(TOKEN_BUFFER);
        let client = self.client.clone();
        let prompt = self
            .prompt
            .fitted(&self.token_counter, self.context_limit)
            .await;
        let stop = self.stop.0.clone();
        // A stop asked for before the prompt goes out sends nothing, so it reports no prompt.
        tokio::select! {
            biased;
            () = stop.notified() => return Outcome::Stopped,
            () = std::future::ready(()) => {}
        }
        let mut unreported = Some(prompt.activations);
        let sampling = self.sampling.clone();
        let request =
            client.stream_completion_tokens(&prompt.text, &stop_refs, &sampling, &token_tx);
        tokio::pin!(request);
        let outcome = loop {
            tokio::select! {
                biased;
                () = stop.notified() => break Outcome::Stopped,
                Some(token) = token_rx.recv() => {
                    let delivered = match token {
                        StreamToken::Accepted => self.report_sent(&mut unreported).await,
                        StreamToken::Token(text) => self.emit_fragments(&text).await,
                        StreamToken::Done(_) | StreamToken::Error(_) => true,
                    };
                    if !delivered {
                        break Outcome::Stopped;
                    }
                }
                result = &mut request => {
                    break match result {
                        Ok(_) => Outcome::Completed,
                        Err(error) => Outcome::Failed(error),
                    };
                }
            }
        };
        // What the client queued before it ended still belongs to the generation.
        while let Ok(token) = token_rx.try_recv() {
            match (token, &outcome) {
                (StreamToken::Accepted, Outcome::Completed | Outcome::Stopped) => {
                    self.report_sent(&mut unreported).await;
                }
                (StreamToken::Token(text), Outcome::Completed) => {
                    self.emit_fragments(&text).await;
                }
                (StreamToken::Token(text), Outcome::Stopped) => {
                    self.reply.push(&text, (self.clock)());
                }
                _ => {}
            }
        }
        outcome
    }

    /// Reports the prompt sent with its Active entries, the first time only. Returns whether the
    /// receiver is still there.
    async fn report_sent(&mut self, unreported: &mut Option<Vec<Activation>>) -> bool {
        match unreported.take() {
            Some(activations) => self
                .events
                .send(ChatEvent::PromptSent { activations })
                .await
                .is_ok(),
            None => true,
        }
    }

    /// Returns whether the receiver is still there.
    async fn emit_fragments(&mut self, text: &str) -> bool {
        for event in self.reply.push(text, (self.clock)()) {
            if self.events.send(event).await.is_err() {
                return false;
            }
        }
        true
    }

    fn failure_event(&self, error: &ApiError) -> ChatEvent {
        let (status, body) = match error {
            ApiError::HttpStatus { status, body } => (Some(*status), body.clone()),
            other => (None, error_chain(other)),
        };
        ChatEvent::Failed {
            url: self.client.completions_url(),
            status,
            body_excerpt: body.chars().take(BODY_EXCERPT_CHARS).collect(),
        }
    }
}

#[derive(Debug, Error)]
enum StoreError {
    #[error(transparent)]
    Database(#[from] DbError),
    #[error("the task storing the reply did not finish")]
    Interrupted(#[source] tokio::task::JoinError),
}

/// Stores `message` on the blocking pool, where SQLite may wait on the disk. A reply that could
/// not be stored comes back with the error.
async fn store_reply(
    storage: ReplyStorage,
    message: Message,
) -> Result<NodeId, (StoreError, Box<UnsavedReply>)> {
    let unsaved = Box::new(storage.unsaved(message.clone()));
    match tokio::task::spawn_blocking(move || storage.append_reply(message)).await {
        Ok(Ok(node_id)) => Ok(node_id),
        Ok(Err(error)) => Err((StoreError::Database(error), unsaved)),
        Err(error) => Err((StoreError::Interrupted(error), unsaved)),
    }
}

fn storage_failed(error: &StoreError, reply: UnsavedReply) -> ChatEvent {
    tracing::error!(error = %error_chain(&error), "chat.store_reply");
    ChatEvent::StorageFailed {
        message: error_chain(error),
        reply,
    }
}

/// Accumulates the raw reply and turns each new fragment into events, splitting the model's
/// thinking from its answer with the reasoning preset.
struct ReplyStream {
    reasoning: Option<ReasoningPreset>,
    raw: String,
    emitted_thought_bytes: usize,
    emitted_reply_bytes: usize,
    first_fragment_at: Option<Instant>,
    thought_closed_at: Option<Instant>,
}

impl ReplyStream {
    fn new(reasoning: Option<ReasoningPreset>) -> Self {
        Self {
            reasoning,
            raw: String::new(),
            emitted_thought_bytes: 0,
            emitted_reply_bytes: 0,
            first_fragment_at: None,
            thought_closed_at: None,
        }
    }

    fn raw(&self) -> &str {
        &self.raw
    }

    /// The text to store: the raw reply with the preset's opener restored when the model did not
    /// echo it.
    fn stored_content(&self) -> String {
        normalize_assistant_content(&self.raw, self.reasoning.as_ref()).into_owned()
    }

    /// How long the model thought: from the first fragment of the reply to the one that closed
    /// the thinking. `None` while it is not closed, and when that took under a second.
    fn thought_seconds(&self) -> Option<u32> {
        measured_thought_seconds(self.first_fragment_at, self.thought_closed_at)
    }

    fn push(&mut self, fragment: &str, received_at: Instant) -> Vec<ChatEvent> {
        self.first_fragment_at.get_or_insert(received_at);
        self.raw.push_str(fragment);
        let Some(preset) = self.reasoning.as_ref().filter(|p| p.splits_thoughts()) else {
            return vec![ChatEvent::Token(fragment.to_owned())];
        };
        let opener = preset.prefix.trim();
        if self.raw.len() < opener.len() && opener.starts_with(self.raw.as_str()) {
            // The model may be echoing the opener the prompt already ends with; wait to see.
            return Vec::new();
        }
        let content = normalize_assistant_content(&self.raw, Some(preset));
        let split = split_first_think_block(&content, Some(preset));
        let thought = split.thought.unwrap_or_default();
        if thought == "\r" && !split.closed {
            return Vec::new();
        }
        let thought = thought
            .strip_prefix("\r\n")
            .or_else(|| thought.strip_prefix('\n'))
            .unwrap_or(thought);
        let visible_thought = if split.closed {
            thought
        } else {
            let held = partial_marker_len(thought, preset.suffix.trim());
            &thought[..thought.len() - held]
        };

        let mut events = Vec::new();
        if visible_thought.len() > self.emitted_thought_bytes {
            events.push(ChatEvent::ReasoningToken(
                visible_thought[self.emitted_thought_bytes..].to_owned(),
            ));
            self.emitted_thought_bytes = visible_thought.len();
        }
        if split.closed && self.thought_closed_at.is_none() {
            self.thought_closed_at = Some(received_at);
            events.push(ChatEvent::ReasoningFinished {
                seconds: self.thought_seconds(),
            });
        }
        if split.after.len() > self.emitted_reply_bytes {
            events.push(ChatEvent::Token(
                split.after[self.emitted_reply_bytes..].to_owned(),
            ));
            self.emitted_reply_bytes = split.after.len();
        }
        events
    }
}

/// The length of the longest tail of `text` that is the start of `marker`, which may be the
/// beginning of the closing marker still arriving.
fn partial_marker_len(text: &str, marker: &str) -> usize {
    (1..marker.len().min(text.len() + 1))
        .rev()
        .find(|&len| {
            marker.is_char_boundary(len)
                && text.is_char_boundary(text.len() - len)
                && text[text.len() - len..] == marker[..len]
        })
        .unwrap_or(0)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::BTreeSet;
    use std::path::Path;
    use std::time::Duration;

    use adamantine_core::author_note::AuthorNote;
    use adamantine_core::character::CharacterCard;
    use adamantine_core::config::Auth;
    use adamantine_core::files::build_snapshot_body;
    use adamantine_core::persona::{PersonaFile, PersonaId};
    use adamantine_core::preset::builtin_context_presets;
    use adamantine_core::regex_rules::{Scope, Target};
    use adamantine_core::sampling::DEFAULT_SAMPLING_PRESET_ID;
    use adamantine_core::worldinfo::{Entry, WorldBook};
    use adamantine_protocol::tokenizer::{ServerTokenizeFlavor, ServerTokenizer};
    use serde_json::json;
    use tempfile::TempDir;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::sync::oneshot;
    use tokio::time::timeout;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::sessions_store::{self, NewChat};

    const WAIT: Duration = Duration::from_secs(10);

    pub(crate) struct Store {
        _dir: TempDir,
        pub(crate) path: PathBuf,
        pub(crate) reader: Database,
        pub(crate) session_id: String,
    }

    pub(crate) fn store() -> Store {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("data.db");
        let mut reader = Database::open(&path, None).expect("database opens");
        let session_id = sessions_store::create_session(&mut reader).expect("session is stored");
        Store {
            _dir: dir,
            path,
            reader,
            session_id,
        }
    }

    pub(crate) fn context(store: &Store, api_url: &str) -> ChatContext {
        context_at(&store.path, api_url)
    }

    /// The context of turns in the plaintext database at `database_path`, against `api_url`.
    pub(crate) fn context_at(database_path: &Path, api_url: &str) -> ChatContext {
        ChatContext {
            database_path: database_path.to_owned(),
            database_key: None,
            client: ApiClient::new(api_url, false, Auth::None),
            instruct_preset: InstructPreset::default(),
            reasoning_preset: None,
            context_preset: builtin_context_presets().remove(0).preset,
            sampling_overrides: SamplingOverrides::default(),
            worldbooks: Vec::new(),
            regex: Vec::new(),
            files: FilesConfig::default(),
            context_limit: 8192,
            token_counter: estimating_token_counter(),
            clock: system_clock(),
            summarization: SummarizationConfig::default(),
            group_chat: GroupChatConfig::default(),
        }
    }

    fn deepseek() -> ReasoningPreset {
        ReasoningPreset {
            name: "deepseek".to_owned(),
            prefix: "<think>\n".to_owned(),
            suffix: "\n</think>".to_owned(),
        }
    }

    fn sse_line(token: &str) -> String {
        format!("data: {}\n\n", json!({ "choices": [{ "text": token }] }))
    }

    pub(crate) fn sse_body(tokens: &[&str]) -> String {
        let mut body: String = tokens.iter().map(|token| sse_line(token)).collect();
        body.push_str("data: [DONE]\n\n");
        body
    }

    async fn mock_completions(response: ResponseTemplate) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(response)
            .mount(&server)
            .await;
        server
    }

    pub(crate) fn api_url(server: &MockServer) -> String {
        format!("{}/v1", server.uri())
    }

    /// The next event about the reply, past the report that the prompt was sent.
    async fn next_event(generation: &mut Generation) -> Option<ChatEvent> {
        loop {
            let event = timeout(WAIT, generation.events.recv())
                .await
                .expect("an event arrives in time");
            if !matches!(event, Some(ChatEvent::PromptSent { .. })) {
                return event;
            }
        }
    }

    pub(crate) async fn all_events(generation: &mut Generation) -> Vec<ChatEvent> {
        let mut events = Vec::new();
        while let Some(event) = next_event(generation).await {
            events.push(event);
        }
        events
    }

    pub(crate) fn stored(store: &Store) -> Session {
        store
            .reader
            .load_session(&store.session_id)
            .expect("session loads")
    }

    pub(crate) fn contents(session: &Session) -> Vec<(Role, String)> {
        session
            .tree
            .nodes()
            .iter()
            .map(|node| (node.message.role, node.message.content.clone()))
            .collect()
    }

    /// Serves one streamed completion over a raw socket so a test controls when the body ends:
    /// the headers and `tokens` are sent, then the connection is held open. The receiver
    /// resolves when the client closes it.
    pub(crate) async fn stalled_stream(tokens: &[&str]) -> (String, oneshot::Receiver<()>) {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("port is bound");
        let url = format!(
            "http://{}/v1",
            listener.local_addr().expect("local address")
        );
        let (closed_tx, closed_rx) = oneshot::channel();
        let chunks: Vec<String> = tokens.iter().map(|token| sse_line(token)).collect();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("client connects");
            let mut request = Vec::new();
            let mut buffer = [0u8; 4096];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = socket.read(&mut buffer).await.expect("request is read");
                request.extend_from_slice(&buffer[..read]);
            }
            let mut response = String::from(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n",
            );
            for chunk in chunks {
                response.push_str(&format!("{:x}\r\n{chunk}\r\n", chunk.len()));
            }
            socket
                .write_all(response.as_bytes())
                .await
                .expect("response is written");
            while socket.read(&mut buffer).await.is_ok_and(|read| read > 0) {}
            closed_tx.send(()).ok();
        });
        (url, closed_rx)
    }

    #[tokio::test]
    async fn a_streamed_reply_is_stored_before_it_is_announced() {
        let store = store();
        let server = mock_completions(
            ResponseTemplate::new(200).set_body_string(sse_body(&["Hello", " world"])),
        )
        .await;
        let mut generation = send(
            &context(&store, &api_url(&server)),
            &store.session_id,
            "Hi there",
            &[],
            StopHandle::default(),
        )
        .expect("generation starts");

        assert_eq!(
            contents(&stored(&store))[0],
            (Role::User, "Hi there".to_owned()),
            "the user message is stored by the time send returns"
        );
        let first = next_event(&mut generation).await;
        assert_eq!(first, Some(ChatEvent::Token("Hello".to_owned())));
        let second = next_event(&mut generation).await;
        assert_eq!(second, Some(ChatEvent::Token(" world".to_owned())));
        let Some(ChatEvent::Finished { node_id }) = next_event(&mut generation).await else {
            panic!("the reply ends with Finished");
        };

        let session = stored(&store);
        assert_eq!(
            contents(&session),
            [
                (Role::User, "Hi there".to_owned()),
                (Role::Assistant, "Hello world".to_owned())
            ],
            "the reply is stored by the time Finished is seen"
        );
        assert_eq!(session.tree.head(), Some(node_id));
        assert_eq!(
            session.tree.node(node_id).and_then(|n| n.parent),
            Some(generation.prompt_head)
        );
        assert_eq!(next_event(&mut generation).await, None);
    }

    #[tokio::test]
    async fn the_prompt_carries_the_branch_and_the_new_message() {
        let store = store();
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&["ok"]))).await;
        let ctx = context(&store, &api_url(&server));

        let mut first = send(
            &ctx,
            &store.session_id,
            "first question",
            &[],
            StopHandle::default(),
        )
        .expect("first starts");
        all_events(&mut first).await;
        let mut second = send(
            &ctx,
            &store.session_id,
            "second question",
            &[],
            StopHandle::default(),
        )
        .expect("second starts");
        all_events(&mut second).await;

        let requests = server
            .received_requests()
            .await
            .expect("requests are recorded");
        let body: serde_json::Value =
            serde_json::from_slice(&requests[1].body).expect("request body is JSON");
        let prompt = body["prompt"].as_str().expect("prompt is text");
        assert!(prompt.contains("first question"), "prompt: {prompt}");
        assert!(prompt.contains("second question"), "prompt: {prompt}");
        assert_eq!(body["stream"], json!(true));
        let session = stored(&store);
        assert_eq!(session.tree.node_count(), 4);
        assert_eq!(session.tree.branch_path().len(), 4);
    }

    #[tokio::test]
    async fn the_prompt_of_a_character_session_carries_the_card_the_greeting_and_the_persona() {
        let mut store = store();
        let card = CharacterCard {
            name: "Ada Lovelace".to_owned(),
            description: "{{char}} is a mathematician who writes to {{user}}.".to_owned(),
            first_mes: "Good day, {{user}}.".to_owned(),
            ..CharacterCard::default()
        };
        let ada = store
            .reader
            .insert_character(&card)
            .expect("card is stored");
        let charles = store
            .reader
            .insert_persona(&PersonaFile {
                name: "Charles".to_owned(),
                persona: "An inventor of engines.".to_owned(),
            })
            .expect("persona is stored");
        let session_id = sessions_store::create_chat(
            &mut store.reader,
            &NewChat {
                character: &ada,
                persona: Some(&charles),
                sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
            },
        )
        .expect("session is created");
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&["ok"]))).await;
        let ctx = context(&store, &api_url(&server));

        let mut generation = send(
            &ctx,
            &session_id,
            "How are you?",
            &[],
            StopHandle::default(),
        )
        .expect("send starts");
        all_events(&mut generation).await;

        let requests = server
            .received_requests()
            .await
            .expect("requests are recorded");
        let body: serde_json::Value =
            serde_json::from_slice(&requests[0].body).expect("request body is JSON");
        let prompt = body["prompt"].as_str().expect("prompt is text");
        assert!(
            prompt.contains("Ada Lovelace is a mathematician who writes to Charles."),
            "prompt: {prompt}"
        );
        assert!(
            prompt.contains("\nAn inventor of engines.") && !prompt.contains("The user's name is"),
            "prompt: {prompt}"
        );
        assert!(prompt.contains("Good day, Charles."), "prompt: {prompt}");
        assert!(prompt.contains("How are you?"), "prompt: {prompt}");
    }

    /// The prompt the server receives for one message sent in `session_id` under `ctx`, whose
    /// API URL is replaced by a fresh mock server's.
    async fn sent_prompt(ctx: ChatContext, session_id: &str) -> String {
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&["ok"]))).await;
        let ctx = ChatContext {
            client: ApiClient::new(&api_url(&server), false, Auth::None),
            ..ctx
        };
        let mut generation =
            send(&ctx, session_id, "Hello.", &[], StopHandle::default()).expect("send starts");
        all_events(&mut generation).await;
        let requests = server
            .received_requests()
            .await
            .expect("requests are recorded");
        let body: serde_json::Value =
            serde_json::from_slice(&requests[0].body).expect("request body is JSON");
        body["prompt"].as_str().expect("prompt is text").to_owned()
    }

    fn insert_persona(store: &Store, name: &str, description: &str) -> PersonaId {
        store
            .reader
            .insert_persona(&PersonaFile {
                name: name.to_owned(),
                persona: description.to_owned(),
            })
            .expect("persona is stored")
    }

    #[tokio::test]
    async fn the_persona_reaches_the_prompt_exactly_once_with_and_without_a_character() {
        let mut store = store();
        let charles = insert_persona(&store, "Charles", "An inventor of engines.");
        let ada = store
            .reader
            .insert_character(&ada())
            .expect("card is stored");
        let with_character = sessions_store::create_chat(
            &mut store.reader,
            &NewChat {
                character: &ada,
                persona: Some(&charles),
                sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
            },
        )
        .expect("character session is created");
        let without_character =
            sessions_store::create_session_with(&mut store.reader, Some(&charles))
                .expect("plain session is created");

        for session_id in [with_character, without_character] {
            let prompt = sent_prompt(context(&store, "http://unused"), &session_id).await;
            assert_eq!(
                prompt.matches("An inventor of engines.").count(),
                1,
                "prompt: {prompt}"
            );
            assert!(!prompt.contains("Charles"), "prompt: {prompt}");
        }
    }

    #[tokio::test]
    async fn a_persona_with_an_empty_description_adds_nothing_to_the_prompt() {
        let mut store = store();
        let charles = insert_persona(&store, "Charles", "");
        let with_persona = sessions_store::create_session_with(&mut store.reader, Some(&charles))
            .expect("session with a persona is created");
        let without_persona = sessions_store::create_session_with(&mut store.reader, None)
            .expect("session without a persona is created");

        let ctx = context(&store, "http://unused");
        assert_eq!(
            sent_prompt(ctx.clone(), &with_persona).await,
            sent_prompt(ctx, &without_persona).await
        );
    }

    #[tokio::test]
    async fn the_story_string_accepts_the_snake_case_variable_spellings() {
        let mut store = store();
        let card = CharacterCard {
            mes_example: "<START>\n{{char}}: Good day.".to_owned(),
            ..ada()
        };
        let session_id = character_session(&mut store, &card);
        let ctx = ChatContext {
            context_preset: ContextPreset {
                story_string:
                    "[{{wi_before}}][{{wi_after}}][{{mes_examples}}][{{wiBefore}}][{{wiAfter}}]"
                        .to_owned(),
                ..ContextPreset::default()
            },
            ..context(&store, "http://unused")
        };

        let prompt = sent_prompt(ctx, &session_id).await;

        assert!(
            prompt.contains("[][][<START>\nAda Lovelace: Good day.][][]"),
            "prompt: {prompt}"
        );
    }

    #[tokio::test]
    async fn the_prompt_greeting_names_the_chats_persona() {
        let mut store = store();
        let card = CharacterCard {
            name: "Ada Lovelace".to_owned(),
            first_mes: "Good day, {{user}}.".to_owned(),
            ..CharacterCard::default()
        };
        let ada = store
            .reader
            .insert_character(&card)
            .expect("card is stored");
        let babbage = store
            .reader
            .insert_persona(&PersonaFile {
                name: "Babbage".to_owned(),
                persona: String::new(),
            })
            .expect("persona is stored");
        let session_id = sessions_store::create_chat(
            &mut store.reader,
            &NewChat {
                character: &ada,
                persona: Some(&babbage),
                sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
            },
        )
        .expect("session is created");
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&["ok"]))).await;
        let ctx = context(&store, &api_url(&server));

        let mut generation =
            send(&ctx, &session_id, "Hi", &[], StopHandle::default()).expect("send starts");
        all_events(&mut generation).await;

        let requests = server
            .received_requests()
            .await
            .expect("requests are recorded");
        let body: serde_json::Value =
            serde_json::from_slice(&requests[0].body).expect("request body is JSON");
        let prompt = body["prompt"].as_str().expect("prompt is text");
        assert!(prompt.contains("Good day, Babbage."), "prompt: {prompt}");
        assert!(!prompt.contains("{{user}}"), "prompt: {prompt}");
    }

    #[tokio::test]
    async fn a_chat_whose_character_was_deleted_refuses_to_send_until_another_card_is_chosen() {
        let mut store = store();
        let [ada, bob] = ["Ada Lovelace", "Bob"].map(|name| {
            store
                .reader
                .insert_character(&CharacterCard {
                    name: name.to_owned(),
                    description: format!("{name} is here."),
                    ..CharacterCard::default()
                })
                .expect("card is stored")
        });
        let session_id = sessions_store::create_chat(
            &mut store.reader,
            &NewChat {
                character: &ada,
                persona: None,
                sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
            },
        )
        .expect("session is created");
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&["ok"]))).await;
        let ctx = context(&store, &api_url(&server));
        crate::characters::delete_character(&mut store.reader, &ada).expect("card is deleted");

        let refused = send(&ctx, &session_id, "Hello?", &[], StopHandle::default())
            .err()
            .expect("the send is refused");

        assert!(
            matches!(&refused, ChatError::CharacterDeleted(cast) if cast.names == ["Ada Lovelace"]),
            "{refused:?}"
        );
        assert_eq!(
            refused.to_string(),
            "this chat's character \"Ada Lovelace\" was deleted; choose another character to \
             continue it"
        );
        assert!(
            store
                .reader
                .load_session(&session_id)
                .expect("session loads")
                .tree
                .nodes()
                .is_empty(),
            "nothing is stored"
        );
        let mut without_character = send(
            &ctx,
            &store.session_id,
            "Anyone?",
            &[],
            StopHandle::default(),
        )
        .expect("a chat without a character still sends");
        all_events(&mut without_character).await;

        crate::characters::replace_deleted_character(&mut store.reader, &session_id, &bob)
            .expect("the chat is relinked");
        let mut generation = send(&ctx, &session_id, "Hello?", &[], StopHandle::default())
            .expect("the relinked chat sends");
        all_events(&mut generation).await;

        let requests = server
            .received_requests()
            .await
            .expect("requests are recorded");
        assert_eq!(requests.len(), 2);
        let body: serde_json::Value =
            serde_json::from_slice(&requests[1].body).expect("request body is JSON");
        let prompt = body["prompt"].as_str().expect("prompt is text");
        assert!(prompt.contains("Bob is here."), "prompt: {prompt}");
        assert!(!prompt.contains("Ada"), "prompt: {prompt}");
    }

    /// Sends `text` in `session_id` with a context `configure` adjusts and returns the prompt the
    /// server received.
    async fn prompt_sent(
        store: &Store,
        session_id: &str,
        text: &str,
        configure: impl FnOnce(&mut ChatContext),
    ) -> String {
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&["ok"]))).await;
        let mut ctx = context(store, &api_url(&server));
        configure(&mut ctx);
        let mut generation =
            send(&ctx, session_id, text, &[], StopHandle::default()).expect("send starts");
        all_events(&mut generation).await;
        let requests = server
            .received_requests()
            .await
            .expect("requests are recorded");
        let body: serde_json::Value =
            serde_json::from_slice(&requests[0].body).expect("request body is JSON");
        body["prompt"].as_str().expect("prompt is text").to_owned()
    }

    /// Stores `card` and a session with it, and returns the session's id.
    fn character_session(store: &mut Store, card: &CharacterCard) -> String {
        let character = store.reader.insert_character(card).expect("card is stored");
        sessions_store::create_chat(
            &mut store.reader,
            &NewChat {
                character: &character,
                persona: None,
                sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
            },
        )
        .expect("session is created")
    }

    fn ada() -> CharacterCard {
        CharacterCard {
            name: "Ada Lovelace".to_owned(),
            first_mes: "Good day.".to_owned(),
            ..CharacterCard::default()
        }
    }

    /// Stores `messages` in order at the end of the session's visible branch.
    fn seed(store: &mut Store, messages: Vec<Message>) {
        let mut session = stored(store);
        for message in messages {
            let head = session.tree.head();
            append_message(
                &mut store.reader,
                &store.session_id.clone(),
                &mut session,
                head,
                message,
            )
            .expect("message is stored");
        }
    }

    #[tokio::test]
    async fn the_prompt_carries_the_world_book_entry_a_keyword_triggers() {
        let mut store = store();
        let session_id = character_session(&mut store, &ada());
        let lore = store
            .reader
            .insert_worldbook(&WorldBook {
                name: "Lore".to_owned(),
                entries: vec![Entry {
                    title: String::new(),
                    keys: vec!["dragon".to_owned()],
                    secondary_keys: Vec::new(),
                    selective: false,
                    content: "Dragons hoard {{char}}'s gold.".to_owned(),
                    constant: false,
                    enabled: true,
                    order: 0,
                    depth: 4,
                    case_sensitive: false,
                }],
            })
            .expect("World book is stored");

        let prompt = prompt_sent(&store, &session_id, "Tell me about the dragon", |ctx| {
            ctx.worldbooks = vec![lore.to_string()];
        })
        .await;

        assert!(
            prompt.contains("Dragons hoard Ada Lovelace's gold."),
            "prompt: {prompt}"
        );
    }

    #[tokio::test]
    async fn a_world_book_key_matches_the_characters_name_a_message_writes_as_char() {
        let mut store = store();
        let session_id = character_session(&mut store, &ada());
        let lore = store
            .reader
            .insert_worldbook(&WorldBook {
                name: "Names".to_owned(),
                entries: vec![
                    keyed_entry("Ada", "Lovelace", "LOVELACE-LORE"),
                    keyed_entry("Char", "{{char}}", "MACRO-LORE"),
                ],
            })
            .expect("World book is stored");

        let prompt = prompt_sent(&store, &session_id, "Good morning, {{char}}", |ctx| {
            ctx.worldbooks = vec![lore.to_string()];
        })
        .await;

        assert!(prompt.contains("LOVELACE-LORE"), "prompt: {prompt}");
        assert!(!prompt.contains("MACRO-LORE"), "prompt: {prompt}");
    }

    #[tokio::test]
    async fn the_prompt_carries_the_card_author_note_at_its_depth() {
        let mut store = store();
        let card = CharacterCard {
            author_note: Some(AuthorNote {
                text: "[Answer in one line.]".to_owned(),
                depth: 1,
                at_top: false,
            }),
            ..ada()
        };
        let session_id = character_session(&mut store, &card);

        let prompt = prompt_sent(&store, &session_id, "How are you?", |_| {}).await;

        let position = |text: &str| {
            prompt
                .find(text)
                .unwrap_or_else(|| panic!("{text:?} is missing from the prompt: {prompt}"))
        };
        assert!(
            position("Good day.") < position("[Answer in one line.]")
                && position("[Answer in one line.]") < position("How are you?"),
            "a note at depth 1 goes before the last message: {prompt}"
        );
    }

    #[test]
    fn a_turn_context_holds_the_rules_stored_in_the_database_and_none_from_the_config() {
        let store = store();
        let stored_rule = RegexRule {
            name: "stored".to_owned(),
            pattern: "a".to_owned(),
            replacement: "b".to_owned(),
            scopes: BTreeSet::from([Scope::Display]),
            targets: BTreeSet::from([Target::Assistant]),
            enabled: false,
        };
        crate::regex_rules::create(&store.reader, &stored_rule).expect("rule is stored");
        let config_path = store.path.with_file_name("config.toml");
        std::fs::write(
            &config_path,
            "[[regex]]\nname = \"config\"\npattern = \"c\"\nreplacement = \"d\"\n",
        )
        .expect("config is written");
        let connection = ChatConnection {
            config_path,
            presets: Arc::new(PresetLibrary::builtin()),
            client: ApiClient::new("http://127.0.0.1:9/v1", false, Auth::None),
            sampling_overrides: SamplingOverrides::default(),
            database_path: store.path.clone(),
            database_key: None,
            server: ServerReports::default(),
            clock: system_clock(),
        };

        let context = connection.read_context().expect("the context is read");

        assert_eq!(context.regex, [stored_rule]);
    }

    #[tokio::test]
    async fn a_prompt_send_rule_rewrites_the_text_sent_and_not_the_text_stored() {
        let store = store();

        let prompt = prompt_sent(&store, &store.session_id, "the secret word", |ctx| {
            ctx.regex = vec![RegexRule {
                name: "redact".to_owned(),
                pattern: "secret".to_owned(),
                replacement: "[redacted]".to_owned(),
                scopes: BTreeSet::from([Scope::PromptSend]),
                targets: BTreeSet::from([Target::from_role(Role::User)]),
                enabled: true,
            }];
        })
        .await;

        assert!(prompt.contains("the [redacted] word"), "prompt: {prompt}");
        assert!(!prompt.contains("secret"), "prompt: {prompt}");
        assert_eq!(
            contents(&stored(&store))[0],
            (Role::User, "the secret word".to_owned())
        );
    }

    fn rule(pattern: &str, replacement: &str, scopes: &[Scope], targets: &[Target]) -> RegexRule {
        RegexRule {
            name: pattern.to_owned(),
            pattern: pattern.to_owned(),
            replacement: replacement.to_owned(),
            scopes: scopes.iter().copied().collect(),
            targets: targets.iter().copied().collect(),
            enabled: true,
        }
    }

    fn american_spelling() -> RegexRule {
        rule(
            "colour",
            "color",
            &[Scope::PromptRecv],
            &[Target::Assistant],
        )
    }

    #[tokio::test]
    async fn a_receive_rule_rewrites_the_new_reply_as_it_is_stored_and_never_an_earlier_one() {
        let mut store = store();
        seed(
            &mut store,
            vec![
                Message::new(Role::User, "hi".to_owned()),
                Message::new(Role::Assistant, "an old colour".to_owned()),
            ],
        );
        let server = mock_completions(
            ResponseTemplate::new(200).set_body_string(sse_body(&["the col", "our red"])),
        )
        .await;
        let mut ctx = context(&store, &api_url(&server));
        ctx.regex = vec![american_spelling()];

        let mut generation = send(
            &ctx,
            &store.session_id,
            "which colour?",
            &[],
            StopHandle::default(),
        )
        .unwrap();
        let events = all_events(&mut generation).await;

        assert!(
            matches!(events.last(), Some(ChatEvent::Finished { .. })),
            "{events:?}"
        );
        assert_eq!(
            contents(&stored(&store)),
            [
                (Role::User, "hi".to_owned()),
                (Role::Assistant, "an old colour".to_owned()),
                (Role::User, "which colour?".to_owned()),
                (Role::Assistant, "the color red".to_owned()),
            ]
        );
    }

    #[tokio::test]
    async fn a_receive_rule_rewrites_a_retried_reply() {
        let mut store = store();
        seed(
            &mut store,
            vec![Message::new(Role::User, "which colour?".to_owned())],
        );
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&["colour"])))
                .await;
        let mut ctx = context(&store, &api_url(&server));
        ctx.regex = vec![american_spelling()];

        let mut generation = retry(&ctx, &store.session_id, StopHandle::default()).unwrap();
        all_events(&mut generation).await;

        assert_eq!(
            contents(&stored(&store)),
            [
                (Role::User, "which colour?".to_owned()),
                (Role::Assistant, "color".to_owned()),
            ]
        );
    }

    #[tokio::test]
    async fn a_receive_rule_rewrites_the_partial_reply_a_stop_keeps() {
        let store = store();
        let (url, _closed) = stalled_stream(&["the col", "our"]).await;
        let stop = StopHandle::default();
        let mut ctx = context(&store, &url);
        ctx.regex = vec![american_spelling()];
        let mut generation =
            send(&ctx, &store.session_id, "which colour?", &[], stop.clone()).unwrap();
        next_event(&mut generation).await;
        next_event(&mut generation).await;

        stop.stop();
        let events = all_events(&mut generation).await;

        assert!(
            matches!(events.as_slice(), [ChatEvent::Stopped { node_id: Some(_) }]),
            "{events:?}"
        );
        assert_eq!(
            contents(&stored(&store)),
            [
                (Role::User, "which colour?".to_owned()),
                (Role::Assistant, "the color".to_owned()),
            ]
        );
    }

    #[tokio::test]
    async fn a_receive_rule_rewrites_a_continued_reply_across_the_old_and_new_text() {
        let mut store = store();
        seed(
            &mut store,
            vec![Message::new(Role::Assistant, "It is col".to_owned())],
        );
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&["our red."])))
                .await;
        let mut ctx = context(&store, &api_url(&server));
        ctx.regex = vec![american_spelling()];

        let mut generation =
            continue_reply(&ctx, &store.session_id, StopHandle::default()).unwrap();
        all_events(&mut generation).await;

        assert_eq!(
            contents(&stored(&store)),
            [
                (Role::Assistant, "It is col".to_owned()),
                (Role::Assistant, "It is color red.".to_owned()),
            ]
        );
    }

    #[tokio::test]
    async fn a_reply_the_receive_rules_empty_is_not_stored() {
        let store = store();
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&["<junk>"])))
                .await;
        let mut ctx = context(&store, &api_url(&server));
        ctx.regex = vec![rule(
            "<junk>",
            "",
            &[Scope::PromptRecv],
            &[Target::Assistant],
        )];

        let mut generation =
            send(&ctx, &store.session_id, "Hello", &[], StopHandle::default()).unwrap();

        assert_eq!(
            all_events(&mut generation).await.last(),
            Some(&ChatEvent::ReplyRemovedByRules)
        );
        assert_eq!(
            contents(&stored(&store)),
            [(Role::User, "Hello".to_owned())]
        );
    }

    #[tokio::test]
    async fn a_stopped_reply_the_receive_rules_empty_is_not_stored() {
        let store = store();
        let (url, _closed) = stalled_stream(&["<junk>"]).await;
        let stop = StopHandle::default();
        let mut ctx = context(&store, &url);
        ctx.regex = vec![rule(
            "<junk>",
            "",
            &[Scope::PromptRecv],
            &[Target::Assistant],
        )];
        let mut generation = send(&ctx, &store.session_id, "Hello", &[], stop.clone()).unwrap();
        next_event(&mut generation).await;

        stop.stop();

        assert_eq!(
            all_events(&mut generation).await,
            [ChatEvent::Stopped { node_id: None }]
        );
        assert_eq!(
            contents(&stored(&store)),
            [(Role::User, "Hello".to_owned())]
        );
    }

    /// A continuation is not split into thinking and answer, so a draft built from the original
    /// text followed by what streams in holds the thinking markers where storing puts them.
    #[tokio::test]
    async fn a_continuation_streams_thinking_markers_as_reply_text_after_the_original() {
        let mut store = store();
        seed(
            &mut store,
            vec![Message::new(Role::Assistant, "Once upon".to_owned())],
        );
        let server = mock_completions(
            ResponseTemplate::new(200)
                .set_body_string(sse_body(&["<think>\nplan\n</think>", " a time"])),
        )
        .await;
        let mut ctx = context(&store, &api_url(&server));
        ctx.reasoning_preset = Some(deepseek());

        let mut generation =
            continue_reply(&ctx, &store.session_id, StopHandle::default()).unwrap();
        let events = all_events(&mut generation).await;

        let streamed: String = events
            .iter()
            .filter_map(|event| match event {
                ChatEvent::Token(token) => Some(token.as_str()),
                ChatEvent::ReasoningToken(_) => panic!("a continuation streams no thinking"),
                _ => None,
            })
            .collect();
        assert_eq!(
            contents(&stored(&store))[1],
            (Role::Assistant, format!("Once upon{streamed}"))
        );
    }

    #[tokio::test]
    async fn a_file_snapshot_is_sent_untouched_by_send_rules() {
        let mut store = store();
        let snapshot = build_snapshot_body("notes.txt", "the colour chart");
        seed(
            &mut store,
            vec![Message::new(Role::System, snapshot.clone())],
        );
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&["ok"]))).await;
        let mut ctx = context(&store, &api_url(&server));
        ctx.regex = vec![rule(
            "colour",
            "color",
            &[Scope::PromptSend],
            &[Target::System, Target::User],
        )];

        let mut generation = send(
            &ctx,
            &store.session_id,
            "read the colour chart",
            &[],
            StopHandle::default(),
        )
        .unwrap();
        all_events(&mut generation).await;

        let requests = server.received_requests().await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        let prompt = body["prompt"].as_str().unwrap();
        assert!(prompt.contains(&snapshot), "{prompt}");
        assert!(prompt.contains("read the color chart"), "{prompt}");
    }

    #[tokio::test]
    async fn history_before_the_last_summary_is_sent_as_the_summary() {
        let mut store = store();
        seed(
            &mut store,
            vec![
                Message::new(Role::User, "ancient history".to_owned()),
                Message::new(Role::Assistant, "an old reply".to_owned()),
                Message::new(Role::Summary, "The story so far.".to_owned()),
            ],
        );

        let prompt = prompt_sent(&store, &store.session_id, "a new question", |_| {}).await;

        assert!(prompt.contains("The story so far."), "prompt: {prompt}");
        assert!(prompt.contains("a new question"), "prompt: {prompt}");
        assert!(!prompt.contains("ancient history"), "prompt: {prompt}");
        assert!(!prompt.contains("an old reply"), "prompt: {prompt}");
    }

    fn keyed_entry(title: &str, key: &str, content: &str) -> Entry {
        Entry {
            title: title.to_owned(),
            keys: vec![key.to_owned()],
            content: content.to_owned(),
            depth: 20,
            ..Entry::blank()
        }
    }

    #[tokio::test]
    async fn the_active_entries_reported_are_those_of_the_prompt_sent_after_fitting() {
        let mut store = store();
        let mut history = padded_history();
        history[0].content.push_str(" the lighthouse");
        seed(&mut store, history);
        let lore = store
            .reader
            .insert_worldbook(&WorldBook {
                name: "Lore".to_owned(),
                entries: vec![
                    keyed_entry("Lighthouse", "lighthouse", "LIGHTHOUSE-LORE"),
                    keyed_entry("", "harbour", "HARBOUR-LORE"),
                ],
            })
            .expect("World book is stored");
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&["ok"]))).await;
        let mut ctx = context(&store, &api_url(&server));
        // Only the newest padded message fits beside the question, so the oldest, which names
        // the lighthouse, is left out; a trial render that kept it activated that entry.
        ctx.context_limit = 300;
        ctx.worldbooks = vec![lore.to_string()];

        let mut generation = send(
            &ctx,
            &store.session_id,
            "the harbour",
            &[],
            StopHandle::default(),
        )
        .expect("send starts");
        let first = timeout(WAIT, generation.events.recv())
            .await
            .expect("an event arrives in time");

        assert_eq!(
            first,
            Some(ChatEvent::PromptSent {
                activations: vec![Activation {
                    book: lore,
                    book_name: "Lore".to_owned(),
                    entry: 1,
                    title: String::new(),
                    keys: vec!["harbour".to_owned()],
                }],
            })
        );
        all_events(&mut generation).await;
        let requests = server
            .received_requests()
            .await
            .expect("requests are recorded");
        let body: serde_json::Value =
            serde_json::from_slice(&requests[0].body).expect("request body is JSON");
        let prompt = body["prompt"].as_str().expect("prompt is text");
        assert!(prompt.contains("HARBOUR-LORE"), "prompt: {prompt}");
        assert!(!prompt.contains("LIGHTHOUSE-LORE"), "prompt: {prompt}");
    }

    #[tokio::test]
    async fn a_history_too_long_for_the_context_loses_its_oldest_messages_first() {
        let mut store = store();
        let padding = "x".repeat(600);
        seed(
            &mut store,
            (0..6)
                .map(|i| {
                    let role = if i % 2 == 0 {
                        Role::User
                    } else {
                        Role::Assistant
                    };
                    Message::new(role, format!("message {i} {padding}"))
                })
                .collect(),
        );

        // The character estimate puts each padded message near 180 tokens, so only the newest
        // one fits beside the new question.
        let prompt = prompt_sent(&store, &store.session_id, "the newest question", |ctx| {
            ctx.context_limit = 300;
        })
        .await;

        assert!(prompt.contains("the newest question"), "prompt: {prompt}");
        assert!(prompt.contains("message 5 "), "prompt: {prompt}");
        for dropped in 0..5 {
            assert!(
                !prompt.contains(&format!("message {dropped} ")),
                "message {dropped} should be left out: {prompt}"
            );
        }
    }

    #[tokio::test]
    async fn stopping_keeps_the_partial_reply_as_a_branch_before_announcing_it() {
        let store = store();
        let (url, closed) = stalled_stream(&["partial", " text"]).await;
        let stop = StopHandle::default();
        let mut generation = send(
            &context(&store, &url),
            &store.session_id,
            "Tell me more",
            &[],
            stop.clone(),
        )
        .expect("generation starts");

        assert_eq!(
            next_event(&mut generation).await,
            Some(ChatEvent::Token("partial".to_owned()))
        );
        assert_eq!(
            next_event(&mut generation).await,
            Some(ChatEvent::Token(" text".to_owned()))
        );
        stop.stop();
        let Some(ChatEvent::Stopped {
            node_id: Some(node_id),
        }) = next_event(&mut generation).await
        else {
            panic!("stopping reports the stored partial reply");
        };

        let session = stored(&store);
        assert_eq!(
            contents(&session),
            [
                (Role::User, "Tell me more".to_owned()),
                (Role::Assistant, "partial text".to_owned())
            ]
        );
        assert_eq!(
            session.tree.node(node_id).and_then(|n| n.parent),
            Some(generation.prompt_head)
        );
        assert_eq!(session.tree.head(), Some(node_id));
        assert_eq!(next_event(&mut generation).await, None);
        timeout(WAIT, closed)
            .await
            .expect("the request is abandoned")
            .expect("the server saw the connection close");
    }

    #[tokio::test]
    async fn a_stop_requested_before_the_message_is_sent_ends_the_generation_at_once() {
        let store = store();
        let (url, _closed) = stalled_stream(&["never read"]).await;
        let stop = StopHandle::default();
        stop.stop();

        let mut generation = send(
            &context(&store, &url),
            &store.session_id,
            "Hello",
            &[],
            stop,
        )
        .expect("send starts");

        assert_eq!(
            timeout(WAIT, generation.events.recv())
                .await
                .expect("an event arrives in time"),
            Some(ChatEvent::Stopped { node_id: None }),
            "nothing is sent, so no prompt is reported"
        );
        assert_eq!(
            contents(&stored(&store)),
            [(Role::User, "Hello".to_owned())]
        );
        assert_eq!(next_event(&mut generation).await, None);
    }

    /// Every event of `generation`, the prompt report included, until its channel closes.
    async fn raw_events(generation: &mut Generation) -> Vec<ChatEvent> {
        let mut events = Vec::new();
        while let Some(event) = timeout(WAIT, generation.events.recv())
            .await
            .expect("an event arrives in time")
        {
            events.push(event);
        }
        events
    }

    #[tokio::test]
    async fn the_prompt_is_reported_sent_once_before_the_first_fragment_of_the_reply() {
        let store = store();
        let server = mock_completions(
            ResponseTemplate::new(200).set_body_string(sse_body(&["Hi", " there"])),
        )
        .await;

        let mut generation = send(
            &context(&store, &api_url(&server)),
            &store.session_id,
            "Hello",
            &[],
            StopHandle::default(),
        )
        .expect("send starts");
        let events = raw_events(&mut generation).await;

        let reports: Vec<usize> = events
            .iter()
            .enumerate()
            .filter(|(_, event)| matches!(event, ChatEvent::PromptSent { .. }))
            .map(|(position, _)| position)
            .collect();
        assert_eq!(reports, [0], "{events:?}");
        assert!(
            events
                .iter()
                .any(|event| matches!(event, ChatEvent::Token(_))),
            "{events:?}"
        );
    }

    #[tokio::test]
    async fn a_stop_before_the_server_accepts_the_prompt_reports_no_prompt_sent() {
        let store = store();
        let server = mock_completions(
            ResponseTemplate::new(200)
                .set_body_string(sse_body(&["late"]))
                .set_delay(Duration::from_secs(60)),
        )
        .await;
        let stop = StopHandle::default();
        let mut generation = send(
            &context(&store, &api_url(&server)),
            &store.session_id,
            "Hello",
            &[],
            stop.clone(),
        )
        .expect("send starts");
        timeout(WAIT, async {
            while server
                .received_requests()
                .await
                .unwrap_or_default()
                .is_empty()
            {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the request reaches the server");

        stop.stop();

        assert_eq!(
            raw_events(&mut generation).await,
            [ChatEvent::Stopped { node_id: None }]
        );
    }

    #[tokio::test]
    async fn a_request_the_server_refuses_reports_no_prompt_sent() {
        let store = store();
        let server =
            mock_completions(ResponseTemplate::new(503).set_body_string("loading model")).await;

        let mut generation = send(
            &context(&store, &api_url(&server)),
            &store.session_id,
            "Hello",
            &[],
            StopHandle::default(),
        )
        .expect("send starts");
        let events = raw_events(&mut generation).await;

        assert!(
            matches!(
                events.as_slice(),
                [ChatEvent::Failed {
                    status: Some(503),
                    ..
                }]
            ),
            "{events:?}"
        );
    }

    #[tokio::test]
    async fn stopping_before_any_text_stores_no_reply() {
        let store = store();
        let (url, _closed) = stalled_stream(&[]).await;
        let stop = StopHandle::default();
        let mut generation = send(
            &context(&store, &url),
            &store.session_id,
            "Anyone there?",
            &[],
            stop.clone(),
        )
        .expect("generation starts");

        stop.stop();

        assert_eq!(
            next_event(&mut generation).await,
            Some(ChatEvent::Stopped { node_id: None })
        );
        assert_eq!(
            contents(&stored(&store)),
            [(Role::User, "Anyone there?".to_owned())]
        );
    }

    #[tokio::test]
    async fn a_server_error_keeps_the_message_and_reports_url_and_status() {
        let store = store();
        let server =
            mock_completions(ResponseTemplate::new(500).set_body_string("model exploded")).await;
        let mut generation = send(
            &context(&store, &api_url(&server)),
            &store.session_id,
            "Hello",
            &[],
            StopHandle::default(),
        )
        .expect("generation starts");

        let events = all_events(&mut generation).await;

        assert_eq!(
            events,
            [ChatEvent::Failed {
                url: format!("{}/v1/completions", server.uri()),
                status: Some(500),
                body_excerpt: "model exploded".to_owned(),
            }]
        );
        let session = stored(&store);
        assert_eq!(contents(&session), [(Role::User, "Hello".to_owned())]);
        assert_eq!(session.tree.head(), Some(generation.prompt_head));
    }

    #[tokio::test]
    async fn retrying_a_failed_reply_adds_one_reply_and_no_second_user_message() {
        let store = store();
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(ResponseTemplate::new(500).set_body_string("not ready"))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_string(sse_body(&["Now", " ready"])))
            .mount(&server)
            .await;
        let ctx = context(&store, &api_url(&server));
        let mut failed = send(
            &ctx,
            &store.session_id,
            "Are you there?",
            &[],
            StopHandle::default(),
        )
        .expect("send starts");
        assert!(matches!(
            all_events(&mut failed).await.as_slice(),
            [ChatEvent::Failed {
                status: Some(500),
                ..
            }]
        ));

        let mut retried =
            retry(&ctx, &store.session_id, StopHandle::default()).expect("retry starts");
        let events = all_events(&mut retried).await;

        assert!(
            matches!(events.last(), Some(ChatEvent::Finished { .. })),
            "{events:?}"
        );
        assert_eq!(retried.prompt_head, failed.prompt_head);
        let session = stored(&store);
        assert_eq!(
            contents(&session),
            [
                (Role::User, "Are you there?".to_owned()),
                (Role::Assistant, "Now ready".to_owned())
            ]
        );
        assert_eq!(session.tree.head(), Some(1));
    }

    #[tokio::test]
    async fn an_empty_completion_leaves_the_user_message_available_to_retry() {
        let store = store();
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&[]))).await;
        let ctx = context(&store, &api_url(&server));

        let mut generation =
            send(&ctx, &store.session_id, "Hello", &[], StopHandle::default()).unwrap();

        assert_eq!(all_events(&mut generation).await, [ChatEvent::EmptyReply]);
        let session = stored(&store);
        assert_eq!(session.tree.head(), Some(generation.prompt_head));
        assert_eq!(contents(&session), [(Role::User, "Hello".to_owned())]);
    }

    #[tokio::test]
    async fn an_empty_continuation_leaves_the_original_reply_at_the_head() {
        let mut store = store();
        seed(
            &mut store,
            vec![Message::new(Role::Assistant, "Welcome.".to_owned())],
        );
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&[]))).await;
        let ctx = context(&store, &api_url(&server));

        let mut generation =
            continue_reply(&ctx, &store.session_id, StopHandle::default()).unwrap();

        assert_eq!(all_events(&mut generation).await, [ChatEvent::EmptyReply]);
        let session = stored(&store);
        assert_eq!(session.tree.head(), Some(generation.prompt_head));
        assert_eq!(
            contents(&session),
            [(Role::Assistant, "Welcome.".to_owned())]
        );
    }

    #[tokio::test]
    async fn continuing_a_reply_sends_an_open_assistant_turn_and_stores_a_sibling() {
        let mut store = store();
        seed(
            &mut store,
            vec![
                Message::new(Role::User, "Tell a story".to_owned()),
                Message::new(Role::Assistant, "Once upon".to_owned()),
            ],
        );
        let before = stored(&store);
        let original = before.tree.node(before.tree.head().unwrap()).unwrap();
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&[" a time"])))
                .await;
        let mut ctx = context(&store, &api_url(&server));
        ctx.instruct_preset.output_suffix = "</reply>".to_owned();
        ctx.reasoning_preset = Some(deepseek());

        let mut generation =
            continue_reply(&ctx, &store.session_id, StopHandle::default()).unwrap();
        let events = all_events(&mut generation).await;

        let [ChatEvent::Token(fragment), ChatEvent::Finished { node_id }] = events.as_slice()
        else {
            panic!("unexpected continuation events: {events:?}");
        };
        assert_eq!(fragment, " a time");
        let after = stored(&store);
        assert_eq!(
            serde_json::to_value(&after.tree.node(original.id).unwrap().message).unwrap(),
            serde_json::to_value(&original.message).unwrap()
        );
        let extended = after.tree.node(*node_id).unwrap();
        assert_eq!(extended.parent, original.parent);
        assert_eq!(extended.message.content, "Once upon a time");
        assert_eq!(after.tree.siblings_of(*node_id), [original.id, *node_id]);
        assert_eq!(after.tree.head(), Some(*node_id));

        let requests = server.received_requests().await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        let prompt = body["prompt"].as_str().unwrap();
        assert!(prompt.ends_with("Once upon"), "{prompt}");
        assert!(!prompt.ends_with("</reply>"), "{prompt}");
    }

    #[tokio::test]
    async fn retry_needs_a_branch_that_ends_with_a_user_message() {
        let store = store();
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&["Hi"]))).await;
        let ctx = context(&store, &api_url(&server));
        assert!(matches!(
            retry(&ctx, &store.session_id, StopHandle::default()),
            Err(ChatError::NothingToRetry)
        ));
        let mut answered = send(&ctx, &store.session_id, "Hello", &[], StopHandle::default())
            .expect("send starts");
        all_events(&mut answered).await;

        assert!(matches!(
            retry(&ctx, &store.session_id, StopHandle::default()),
            Err(ChatError::NothingToRetry)
        ));
        assert!(matches!(
            retry(&ctx, "no-such-session", StopHandle::default()),
            Err(ChatError::SessionNotFound { .. })
        ));
        assert_eq!(stored(&store).tree.node_count(), 2);
    }

    const LOCK_HOLD: Duration = Duration::from_millis(1500);

    /// Takes the write lock of the database at `path` from another connection, as a second
    /// window or an `admc` writing at the same time would, and holds it for [`LOCK_HOLD`].
    /// Returns once the lock is held.
    fn hold_write_lock(path: &Path) -> std::thread::JoinHandle<()> {
        let path = path.to_owned();
        let (held_tx, held_rx) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            let other = Database::open(&path, None).expect("second connection opens");
            other
                .execute_batch("BEGIN IMMEDIATE")
                .expect("the write lock is taken");
            held_tx.send(()).expect("the test waits for the lock");
            std::thread::sleep(LOCK_HOLD);
            other
                .execute_batch("COMMIT")
                .expect("the write lock is released");
        });
        held_rx.recv().expect("the lock holder starts");
        holder
    }

    #[tokio::test]
    async fn a_message_sent_while_another_connection_writes_waits_for_it_and_is_stored_once() {
        let store = store();
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&["Hi"]))).await;
        let holder = hold_write_lock(&store.path);

        let mut generation = send(
            &context(&store, &api_url(&server)),
            &store.session_id,
            "Hello",
            &[],
            StopHandle::default(),
        )
        .expect("send waits for the lock instead of failing");
        all_events(&mut generation).await;
        holder.join().expect("the lock holder ends");

        assert_eq!(
            contents(&stored(&store)),
            [
                (Role::User, "Hello".to_owned()),
                (Role::Assistant, "Hi".to_owned())
            ]
        );
    }

    #[tokio::test]
    async fn a_retried_reply_stored_while_another_connection_writes_waits_for_it() {
        let store = store();
        let failing =
            mock_completions(ResponseTemplate::new(500).set_body_string("not ready")).await;
        let mut failed = send(
            &context(&store, &api_url(&failing)),
            &store.session_id,
            "Hello",
            &[],
            StopHandle::default(),
        )
        .expect("send starts");
        all_events(&mut failed).await;
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&["Done"]))).await;
        let holder = hold_write_lock(&store.path);

        let mut retried = retry(
            &context(&store, &api_url(&server)),
            &store.session_id,
            StopHandle::default(),
        )
        .expect("retry starts");
        let events = all_events(&mut retried).await;
        holder.join().expect("the lock holder ends");

        assert!(
            matches!(events.last(), Some(ChatEvent::Finished { .. })),
            "{events:?}"
        );
        assert_eq!(
            contents(&stored(&store)),
            [
                (Role::User, "Hello".to_owned()),
                (Role::Assistant, "Done".to_owned())
            ]
        );
    }

    pub(crate) const FAIL_HEAD_UPDATES: &str = "CREATE TRIGGER fail_head_updates BEFORE UPDATE OF head_id ON sessions \
         BEGIN SELECT RAISE(ABORT, 'injected head failure'); END;";

    #[tokio::test]
    async fn a_reply_that_cannot_be_stored_leaves_the_session_untouched_so_retry_adds_one_reply() {
        let store = store();
        let (stalled_url, _closed) = stalled_stream(&["partial"]).await;
        let stop = StopHandle::default();
        let mut generation = send(
            &context(&store, &stalled_url),
            &store.session_id,
            "Hello",
            &[],
            stop.clone(),
        )
        .expect("send starts");
        assert_eq!(
            next_event(&mut generation).await,
            Some(ChatEvent::Token("partial".to_owned()))
        );
        store
            .reader
            .execute_batch(FAIL_HEAD_UPDATES)
            .expect("the failure is injected");

        stop.stop();
        let terminal = next_event(&mut generation).await;

        assert!(
            matches!(terminal, Some(ChatEvent::StorageFailed { .. })),
            "{terminal:?}"
        );
        let session = stored(&store);
        assert_eq!(
            contents(&session),
            [(Role::User, "Hello".to_owned())],
            "no node is left behind by the failed write"
        );
        assert_eq!(session.tree.head(), Some(generation.prompt_head));
        store
            .reader
            .execute_batch("DROP TRIGGER fail_head_updates;")
            .expect("the failure is removed");

        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&["Done"]))).await;
        let mut retried = retry(
            &context(&store, &api_url(&server)),
            &store.session_id,
            StopHandle::default(),
        )
        .expect("retry starts");
        let events = all_events(&mut retried).await;

        assert!(
            matches!(events.last(), Some(ChatEvent::Finished { .. })),
            "{events:?}"
        );
        assert_eq!(
            contents(&stored(&store)),
            [
                (Role::User, "Hello".to_owned()),
                (Role::Assistant, "Done".to_owned())
            ]
        );
    }

    #[tokio::test]
    async fn a_reply_that_could_not_be_stored_is_stored_as_it_arrived_once_storage_works() {
        let store = store();
        let (stalled_url, _closed) = stalled_stream(&["partial"]).await;
        let stop = StopHandle::default();
        let ctx = context(&store, &stalled_url);
        let mut generation =
            send(&ctx, &store.session_id, "Hello", &[], stop.clone()).expect("send starts");
        assert_eq!(
            next_event(&mut generation).await,
            Some(ChatEvent::Token("partial".to_owned()))
        );
        store
            .reader
            .execute_batch(FAIL_HEAD_UPDATES)
            .expect("the failure is injected");
        stop.stop();
        let Some(ChatEvent::StorageFailed { reply, .. }) = next_event(&mut generation).await else {
            panic!("the reply is not stored");
        };
        store
            .reader
            .execute_batch("DROP TRIGGER fail_head_updates;")
            .expect("the failure is removed");

        let node_id = store_unsaved_reply(&ctx, &reply).expect("the reply is stored");

        let session = stored(&store);
        assert_eq!(
            contents(&session),
            [
                (Role::User, "Hello".to_owned()),
                (Role::Assistant, "partial".to_owned())
            ]
        );
        assert_eq!(session.tree.head(), Some(node_id));
        assert_eq!(
            session.tree.node(node_id).and_then(|node| node.parent),
            Some(generation.prompt_head)
        );
    }

    #[tokio::test]
    async fn an_unreachable_server_reports_the_connection_error_without_a_status() {
        let store = store();
        let unused = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("port is bound");
        let url = format!("http://{}/v1", unused.local_addr().expect("local address"));
        drop(unused);
        let mut generation = send(
            &context(&store, &url),
            &store.session_id,
            "Hello",
            &[],
            StopHandle::default(),
        )
        .expect("generation starts");

        let events = all_events(&mut generation).await;

        let [
            ChatEvent::Failed {
                url: failed_url,
                status: None,
                body_excerpt,
            },
        ] = events.as_slice()
        else {
            panic!("a connection failure is a single Failed event, got {events:?}");
        };
        assert_eq!(failed_url, &format!("{url}/completions"));
        assert!(!body_excerpt.is_empty());
        assert_eq!(
            contents(&stored(&store)),
            [(Role::User, "Hello".to_owned())]
        );
    }

    #[tokio::test]
    async fn a_reply_is_split_into_reasoning_and_answer() {
        let store = store();
        let server = mock_completions(
            ResponseTemplate::new(200)
                .set_body_string(sse_body(&["plan A", "\n</thi", "nk>", "Answer"])),
        )
        .await;
        let mut ctx = context(&store, &api_url(&server));
        ctx.reasoning_preset = Some(deepseek());
        let mut generation = send(&ctx, &store.session_id, "Why?", &[], StopHandle::default())
            .expect("generation starts");

        let events = all_events(&mut generation).await;

        assert!(
            matches!(
                events.as_slice(),
                [
                    ChatEvent::ReasoningToken(plan),
                    ChatEvent::ReasoningToken(newline),
                    ChatEvent::ReasoningFinished { .. },
                    ChatEvent::Token(answer),
                    ChatEvent::Finished { .. },
                ] if plan == "plan A" && newline == "\n" && answer == "Answer"
            ),
            "{events:?}"
        );
        assert_eq!(
            contents(&stored(&store))[1],
            (
                Role::Assistant,
                "<think>\nplan A\n</think>Answer".to_owned()
            )
        );
    }

    #[tokio::test]
    async fn a_stream_drops_only_one_line_break_after_an_echoed_reasoning_prefix() {
        let store = store();
        let server = mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&[
            "<thi",
            "nk>\r",
            "\n\n  plan",
            "</think>",
            "Answer",
        ])))
        .await;
        let mut ctx = context(&store, &api_url(&server));
        ctx.reasoning_preset = Some(deepseek());
        let mut generation = send(&ctx, &store.session_id, "Why?", &[], StopHandle::default())
            .expect("generation starts");

        let events = all_events(&mut generation).await;

        assert!(
            matches!(
                events.as_slice(),
                [
                    ChatEvent::ReasoningToken(plan),
                    ChatEvent::ReasoningFinished { .. },
                    ChatEvent::Token(answer),
                    ChatEvent::Finished { .. },
                ] if plan == "\n  plan" && answer == "Answer"
            ),
            "{events:?}"
        );
    }

    #[tokio::test]
    async fn blank_messages_and_unknown_sessions_are_refused_before_any_request() {
        let store = store();
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&["x"]))).await;
        let ctx = context(&store, &api_url(&server));

        let blank = send(&ctx, &store.session_id, "  \n ", &[], StopHandle::default());
        let unknown = send(&ctx, "no-such-session", "Hello", &[], StopHandle::default());

        assert!(matches!(blank, Err(ChatError::EmptyMessage)));
        assert!(matches!(
            unknown,
            Err(ChatError::SessionNotFound { id }) if id == "no-such-session"
        ));
        assert!(
            server
                .received_requests()
                .await
                .expect("requests are recorded")
                .is_empty()
        );
        assert_eq!(stored(&store).tree.node_count(), 0);
    }

    async fn tokens_of_next_prompt(ctx: &ChatContext, session_id: &str, draft: &str) -> usize {
        next_prompt(ctx, session_id, draft, None)
            .expect("the next prompt is read")
            .token_count(TokenizerState::Answering, 0)
            .await
            .count
    }

    fn estimate(prompt: &str) -> usize {
        HeuristicTokenizer::standard().count(prompt, 1)
    }

    /// Six messages the character estimate puts near 180 tokens each.
    fn padded_history() -> Vec<Message> {
        let padding = "x".repeat(600);
        (0..6)
            .map(|i| {
                let role = if i % 2 == 0 {
                    Role::User
                } else {
                    Role::Assistant
                };
                Message::new(role, format!("message {i} {padding}"))
            })
            .collect()
    }

    #[tokio::test]
    async fn the_next_prompt_counts_what_sending_the_draft_then_sends() {
        for context_limit in [8192, 500] {
            let mut store = store();
            seed(&mut store, padded_history());
            let mut ctx = context(&store, "http://127.0.0.1:9/v1");
            ctx.context_limit = context_limit;

            let counted =
                tokens_of_next_prompt(&ctx, &store.session_id, "the newest question").await;
            let nodes_after_counting = stored(&store).tree.node_count();
            let sent = prompt_sent(&store, &store.session_id, "the newest question", |ctx| {
                ctx.context_limit = context_limit;
            })
            .await;

            assert_eq!(counted, estimate(&sent), "limit {context_limit}: {sent}");
            assert_eq!(nodes_after_counting, 6, "counting stores nothing");
        }
    }

    #[tokio::test]
    async fn without_a_draft_the_next_prompt_is_the_stored_history() {
        let mut store = store();
        let ctx = context(&store, "http://127.0.0.1:9/v1");
        let empty = tokens_of_next_prompt(&ctx, &store.session_id, "").await;
        seed(&mut store, padded_history());
        let history = tokens_of_next_prompt(&ctx, &store.session_id, "").await;
        let blank = tokens_of_next_prompt(&ctx, &store.session_id, " \n ").await;
        let drafted = tokens_of_next_prompt(&ctx, &store.session_id, "and more").await;

        assert!(history > empty + 6 * 180, "{history} against {empty}");
        assert!(drafted > history, "{drafted} against {history}");
        assert_eq!(blank, history, "a blank draft cannot be sent");
    }

    #[tokio::test]
    async fn a_tokenizer_that_stops_answering_is_replaced_by_the_estimate_and_not_asked_again() {
        let mut store = store();
        seed(&mut store, padded_history());
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/tokenize"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        let mut ctx = context(&store, &api_url(&server));
        ctx.token_counter = TokenCounter::new_with_backend(TokenizerBackend::Server(
            ServerTokenizer::new(ctx.client.clone(), ServerTokenizeFlavor::LlamaCpp),
        ));
        // Sending trims nothing when the prompt cannot be counted.
        ctx.context_limit = 300;
        let whole = load_turn_prompt(
            &ctx,
            &store.reader,
            &store.session_id,
            &stored(&store),
            None,
            &TurnOverrides::default(),
        )
        .expect("the prompt loads")
        .render(0)
        .text;

        let prompt =
            next_prompt(&ctx, &store.session_id, "", None).expect("the next prompt is read");
        let first = prompt.token_count(TokenizerState::Answering, 0).await;
        let second = prompt.token_count(first.state, first.dropped).await;

        let expected = PromptTokens {
            count: estimate(&whole),
            state: TokenizerState::Failed,
            dropped: 0,
        };
        assert_eq!(first, expected);
        assert_eq!(second, expected);
        let requests = server
            .received_requests()
            .await
            .expect("requests are recorded");
        assert_eq!(requests.len(), 1, "the failed tokenizer is left alone");
    }

    #[test]
    fn the_desktop_sends_a_token_naming_an_attachment_as_its_basename_only_while_enabled() {
        let mut store = store();
        seed(
            &mut store,
            vec![
                Message::new(
                    Role::System,
                    adamantine_core::files::build_snapshot_body("notes.md", "the notes"),
                ),
                Message::new(Role::User, "read @notes.md".to_owned()),
            ],
        );
        let enabled = context(&store, "http://127.0.0.1:9/v1");
        let disabled = ChatContext {
            files: FilesConfig {
                enabled: false,
                ..FilesConfig::default()
            },
            ..enabled.clone()
        };
        let sent = |ctx: &ChatContext| {
            next_prompt(ctx, &store.session_id, "", None)
                .expect("the next prompt is read")
                .prompt
                .render(0)
                .text
        };

        assert!(sent(&enabled).contains("read [notes.md]"));
        assert!(sent(&disabled).contains("read @notes.md"));
    }

    #[tokio::test]
    async fn the_next_prompt_of_an_unknown_session_is_refused() {
        let store = store();
        let ctx = context(&store, "http://127.0.0.1:9/v1");

        let refused = next_prompt(&ctx, "no-such-session", "", None);

        assert!(matches!(
            refused,
            Err(ChatError::SessionNotFound { id }) if id == "no-such-session"
        ));
    }

    fn push_all(stream: &mut ReplyStream, fragments: &[&str]) -> Vec<ChatEvent> {
        let now = Instant::now();
        fragments.iter().flat_map(|f| stream.push(f, now)).collect()
    }

    #[test]
    fn a_server_context_report_under_1024_tokens_is_ignored() {
        assert_eq!(context_limit(8192, Some(1023)), 8192);
        assert_eq!(context_limit(8192, Some(1024)), 1024);
        assert_eq!(context_limit(8192, Some(16_384)), 8192);
        assert_eq!(context_limit(8192, None), 8192);
    }

    #[test]
    fn the_thinking_is_timed_from_the_first_fragment_to_the_closing_marker() {
        let mut stream = ReplyStream::new(Some(deepseek()));
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);

        stream.push("idea", start);
        stream.push(" more", after(5));
        assert_eq!(stream.thought_seconds(), None, "still thinking");
        stream.push("\n</think>reply", after(12));
        stream.push(" and more", after(30));

        assert_eq!(stream.thought_seconds(), Some(12));
    }

    #[test]
    fn a_reply_without_a_reasoning_preset_has_no_thinking_time() {
        let mut stream = ReplyStream::new(None);
        let start = Instant::now();

        stream.push("<think>a", start);
        stream.push("</think>b", start + Duration::from_secs(3));

        assert_eq!(stream.thought_seconds(), None);
    }

    #[test]
    fn without_a_reasoning_preset_every_fragment_is_reply_text() {
        let mut stream = ReplyStream::new(None);

        let events = push_all(&mut stream, &["<think>", "a"]);

        assert_eq!(
            events,
            [
                ChatEvent::Token("<think>".to_owned()),
                ChatEvent::Token("a".to_owned())
            ]
        );
        assert_eq!(stream.stored_content(), "<think>a");
    }

    #[test]
    fn a_closing_marker_split_across_fragments_is_never_shown_as_reasoning() {
        let mut stream = ReplyStream::new(Some(deepseek()));

        let events = push_all(&mut stream, &["idea\n</th", "ink>reply"]);

        assert_eq!(
            events,
            [
                ChatEvent::ReasoningToken("idea\n".to_owned()),
                ChatEvent::ReasoningFinished { seconds: None },
                ChatEvent::Token("reply".to_owned())
            ]
        );
    }

    #[test]
    fn a_model_that_echoes_the_opener_is_not_shown_it_twice() {
        let mut stream = ReplyStream::new(Some(deepseek()));

        let events = push_all(&mut stream, &["<thi", "nk>\nidea"]);

        assert_eq!(events, [ChatEvent::ReasoningToken("idea".to_owned())]);
        assert_eq!(stream.stored_content(), "<think>\nidea");
    }
}
